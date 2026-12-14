//! Turn orchestration, context preparation, and automatic/manual compaction.
use super::*;

impl Harness {
    pub fn start(self: &Arc<Self>, id: &str, settings: Settings) -> Result<()> {
        crate::send_trace::phase("lifecycle lock");
        let (_library, family) = self.admit(id);
        let mut coordinator = family.lock().expect("family lifecycle");
        let conversation = self.load(id)?;
        anyhow::ensure!(
            conversation
                .state
                .lock()
                .expect("session lock")
                .child
                .is_none(),
            "Start child assignments through their parent"
        );
        self.start_inner(conversation, settings)?;
        coordinator.parent_stopped = false;
        Ok(())
    }

    pub(super) fn start_inner(
        self: &Arc<Self>,
        conversation: Arc<Conversation>,
        settings: Settings,
    ) -> Result<()> {
        crate::send_trace::phase("turn start");
        anyhow::ensure!(
            !conversation.is_manually_compacting(),
            "Wait for compaction to finish before starting a turn"
        );
        self.start_turn(conversation, settings);
        Ok(())
    }

    pub(super) fn start_turn(
        self: &Arc<Self>,
        conversation: Arc<Conversation>,
        settings: Settings,
    ) {
        *conversation.last_settings.lock().expect("settings lock") = settings.clone();
        let (cancel, after_stop, is_child, generation) = {
            let mut state = conversation.state.lock().expect("session lock");
            if conversation.is_running() {
                // A stopping tool may itself need family admission to settle.
                // Record a restart instead of waiting here with admission held.
                if conversation
                    .cancel
                    .lock()
                    .expect("cancel lock")
                    .is_cancelled()
                {
                    conversation
                        .restart_after_stop
                        .store(true, Ordering::Release);
                }
                return;
            }
            conversation
                .restart_after_stop
                .store(false, Ordering::Release);
            let cancel = CancellationToken::new();
            let after_stop = std::mem::replace(
                &mut *conversation.cancel.lock().expect("cancel lock"),
                cancel.clone(),
            )
            .is_cancelled();
            *conversation.turn_usage.lock().expect("turn usage lock") = TurnUsage::default();
            conversation.set_status(ConversationStatus::Connecting);
            // cancel() takes the same state lock: it cannot cancel an obsolete
            // token between publishing a running turn and installing its token.
            let generation = conversation.turn_generation.fetch_add(1, Ordering::AcqRel) + 1;
            state.reconcile_model(&settings);
            state.start_budget(chrono::Utc::now());
            state.unchecked_completion = false;
            // All starts, including automatic child-completion wakeups, return
            // the conversation to the main list before publishing active work.
            state.filing = None;
            conversation.running.store(true, Ordering::Release);
            conversation.notifications.clear_terminal(&conversation.id);
            (cancel, after_stop, state.child.is_some(), generation)
        };
        conversation.changed();
        self.catalog_revision.fetch_add(1, Ordering::Release);
        let harness = self.clone();
        let activity = conversation.activity_guard(generation);
        self.runtime
            .as_ref()
            .expect("live runtime")
            .spawn(async move {
                if after_stop {
                    // Don't take the next request snapshot ahead of a stopped shell read
                    // that has consumed its bytes but not yet published their recovery.
                    tokio::select! {
                        _ = conversation.code.settle_stopped_calls() => {}
                        _ = cancel.cancelled() => {}
                    }
                }
                let mut recovery = execution::Recovery::default();
                loop {
                    let submission = conversation.submissions.load(Ordering::Acquire);
                    let result =
                        futures_util::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(
                            harness.run(&conversation, &settings, &cancel, &mut recovery),
                        ))
                        .await
                        .unwrap_or_else(|_| {
                            Err(anyhow::anyhow!(
                                "Turn worker panicked. Inspect tool results before retrying."
                            ))
                        });
                    if result.is_err() || cancel.is_cancelled() {
                        harness.provider.discard_continuation(&conversation.id);
                        recovery.stopped(&conversation, cancel.is_cancelled());
                    }
                    let c = conversation.clone();
                    let token = cancel.clone();
                    let Some((result, save_result)) = tokio::task::spawn_blocking(move || {
                        c.finish_turn(result, submission, generation, &token)
                    })
                    .await
                    .expect("turn checkpoint worker") else {
                        continue;
                    };
                    if !is_child {
                        let failed = result.is_err() || save_result.is_err();
                        let harness = harness.clone();
                        let conversation = conversation.clone();
                        let cancel = cancel.clone();
                        tokio::task::spawn_blocking(move || {
                            let (_library, family) = harness.admit(&conversation.id);
                            let _coordinator = family.lock().expect("family lifecycle");
                            let mut state = conversation.state.lock().expect("session lock");
                            if conversation.turn_generation.load(Ordering::Acquire) == generation {
                                if !cancel.is_cancelled() {
                                    if failed {
                                        conversation
                                            .notifications
                                            .publish(&state, notifications::Kind::Failed);
                                    } else if state.async_questions.is_empty()
                                        && harness.active_children(&conversation.id) == 0
                                    {
                                        // This sidebar hint uses ordinary session saves (eviction,
                                        // edits, shutdown), not a separate completion transaction.
                                        state.unchecked_completion = true;
                                        state.updated = crate::store::now();
                                        conversation
                                            .notifications
                                            .publish(&state, notifications::Kind::Finished);
                                    }
                                }
                                // A newer turn may already be finishing. An old task must
                                // not clear its eviction/deletion guard after releasing this lock.
                                conversation.finishing.store(false, Ordering::Release);
                                drop(state);
                                if conversation
                                    .restart_after_stop
                                    .swap(false, Ordering::AcqRel)
                                {
                                    let settings = conversation
                                        .last_settings
                                        .lock()
                                        .expect("settings lock")
                                        .clone();
                                    harness.start_turn(conversation.clone(), settings);
                                }
                            }
                        })
                        .await
                        .expect("parent completion worker");
                    } else {
                        let finish_harness = harness.clone();
                        let child = conversation.clone();
                        let cancelled = cancel.is_cancelled();
                        // A delivery failure is recorded on the child inside finish_assignment.
                        tokio::task::spawn_blocking(move || {
                            finish_harness.finish_assignment(&child, result, cancelled, generation)
                        })
                        .await
                        .expect("assignment completion worker")
                        .ok();
                    }
                    harness.catalog_revision.fetch_add(1, Ordering::Release);
                    conversation.changed();
                    break;
                }
                scopeguard::ScopeGuard::into_inner(activity);
            });
    }

    /// Compact the current context without accepting a submission or starting an agent turn.
    pub fn compact(self: &Arc<Self>, id: &str, settings: &Settings) -> Result<()> {
        let (_library, family) = self.admit(id);
        let _coordinator = family.lock().expect("family lifecycle");
        let conversation = self.load(id)?;
        anyhow::ensure!(
            !conversation.is_executing() && self.active_children(id) == 0,
            "Wait for session activity to finish before compacting"
        );
        let cancel = CancellationToken::new();
        let generation = {
            let mut state = conversation.state.lock().expect("session lock");
            anyhow::ensure!(state.child.is_none(), "Child sessions are read-only");
            anyhow::ensure!(
                !state.input.is_empty(),
                "There is no conversation context to compact yet"
            );
            anyhow::ensure!(
                state.pending_submissions.is_empty() && state.subagent_notices.is_empty(),
                "Resume the pending work before compacting"
            );
            state.reconcile_model(settings);
            *conversation.cancel.lock().expect("cancel lock") = cancel.clone();
            let generation = conversation.turn_generation.fetch_add(1, Ordering::AcqRel) + 1;
            conversation
                .manual_compaction
                .store(true, Ordering::Release);
            conversation.set_status(ConversationStatus::CompactingContext);
            generation
        };
        self.catalog_revision.fetch_add(1, Ordering::Release);
        conversation.changed();
        let harness = self.clone();
        let runtime = self.runtime.as_ref().expect("live runtime");
        let activity = conversation.activity_guard(generation);
        runtime.spawn(async move {
            let result = async {
                let instructions = harness.prepare_context(&conversation, &cancel).await?;
                let mut snapshot = conversation.snapshot();
                // This user-requested operation is outside the previous turn's budget.
                snapshot.persistent_deadline = None;
                harness
                    .compact_context(&conversation, &snapshot, &instructions, &cancel)
                    .await
            }
            .await;
            let mut status = ConversationStatus::Ready;
            if let Err(error) = result {
                status = if cancel.is_cancelled() {
                    ConversationStatus::Stopped
                } else {
                    ConversationStatus::NeedsAttention
                };
                {
                    let mut state = conversation.state.lock().expect("session lock");
                    state.needs_attention |= !cancel.is_cancelled();
                    state.entries.push(error_notice(
                        &error,
                        format!("Could not finish manual compaction: {error:#}. The transcript is preserved."),
                    ));
                }
                if let Err(error) = conversation.save_async().await {
                    conversation
                        .state
                        .lock()
                        .expect("session lock")
                        .entries
                        .push(Entry::new(
                            EntryKind::Notice,
                            format!("Could not save session: {error:#}. Keep Orbit open, fix storage, and retry saving."),
                        ));
                    status = ConversationStatus::NeedsAttention;
                }
            }
            {
                let _state = conversation.state.lock().expect("session lock");
                conversation.set_status(status);
                conversation
                    .manual_compaction
                    .store(false, Ordering::Release);
            }
            harness.catalog_revision.fetch_add(1, Ordering::Release);
            conversation.changed();
            scopeguard::ScopeGuard::into_inner(activity);
        });
        Ok(())
    }

    async fn prepare_context(
        &self,
        conversation: &Arc<Conversation>,
        cancel: &CancellationToken,
    ) -> Result<String> {
        let credentials = self.auth.token(None).await?;
        let account = credentials.account_id.or(credentials.email);
        {
            let mut s = conversation.state.lock().expect("session lock");
            if s.context_account != account && s.context_account.is_some() {
                s.consume_pending();
                s.input = plaintext_context(&s).into();
                s.reported_drops = Default::default();
                s.effort_baseline = None;
                s.usage.input = 0;
                s.entries.push(Entry::new(EntryKind::Notice, "ChatGPT account changed. Rebuilt context from the preserved transcript; encrypted provider context was not sent to the new account."));
            }
            s.context_account = account;
            conversation.changed();
        }
        conversation.save_async().await?;
        let (cwd, profile, persistent) = {
            let session = conversation.state.lock().expect("session lock");
            (
                session.project.clone(),
                session.child.as_ref().map(|child| child.profile),
                session.effort == crate::models::PERSISTENT,
            )
        };
        let workspace = cwd.clone();
        let home = self.home.clone();
        let (project_guidance, catalog) = tokio::select! {
            _ = cancel.cancelled() => bail!("Turn cancelled"),
            result = tokio::task::spawn_blocking(move || -> Result<_> {
                Ok((
                    crate::project_guidance::read(&workspace)?,
                    crate::skills::discover_with_home(&workspace, home.as_deref())?.developer_text(),
                ))
            }) => result.context("Project context worker")??,
        };
        {
            let mut s = conversation.state.lock().expect("session lock");
            s.prepare_effort();
            if !persistent {
                crate::project_guidance::Fragment::Clock.apply(&mut s.input, None);
            }
            crate::project_guidance::Fragment::Skills.apply(&mut s.input, catalog.as_deref());
            crate::project_guidance::Fragment::Project
                .apply(&mut s.input, project_guidance.as_deref());
        }
        let mut instructions = format!(
            "You are a Codex, an agent based on GPT. You and the user share a workspace: {}. Return a concise explanation of changes and tests.\n",
            cwd.display()
        );
        if let Some(profile) = profile {
            instructions.push_str(profile.instructions());
        } else {
            instructions.push_str(
                "Answer narrow codebase questions directly when a targeted search and a few reads are likely to suffice. \
                 Use an explore subagent for a distinct investigation. Once delegated, don't investigate the same question in parallel: \
                 work on something independent, or wait for the result. Follow up on specific gaps rather than repeating the search.\n",
            );
            instructions.push_str("For larger changes, run a review subagent on the diff and address its findings before handoff.\n");
            instructions.push_str(crate::questionnaire::INSTRUCTIONS);
        }
        if persistent {
            instructions.push_str(persistent::INSTRUCTIONS);
        }
        Ok(instructions)
    }

    async fn run(
        &self,
        conversation: &Arc<Conversation>,
        settings: &Settings,
        cancel: &CancellationToken,
        recovery: &mut execution::Recovery,
    ) -> Result<(String, Option<String>)> {
        {
            let mut s = conversation.state.lock().expect("session lock");
            repair_calls(&mut s);
            s.interrupted = true;
            s.needs_attention = false;
            conversation.changed();
        }
        conversation.save_async().await?;
        let instructions = self.prepare_context(conversation, cancel).await?;
        let mut compacted_size = None;
        loop {
            if cancel.is_cancelled() {
                bail!("Turn cancelled");
            }
            let snapshot = {
                let mut s = conversation.state.lock().expect("session lock");
                s.prepare_effort();
                s.consume_pending();
                s.remind_time(chrono::Utc::now())?;
                conversation.changed();
                s.clone()
            };
            conversation.save_async().await?;
            // A fresh time reminder after compaction isn't new work. If the
            // shortened context still fails, don't compact it in a loop.
            let can_compact = compacted_size.is_none_or(|size| {
                snapshot
                    .input
                    .range(size)
                    .any(|item| !crate::project_guidance::is_fragment(item))
            });
            // Serialized provider context includes opaque encrypted payloads, whose byte
            // size does not represent model tokens. Use the provider's reported usage.
            if snapshot.usage.input
                > settings.context_limit * u64::from(settings.compact_percent) / 100
                && can_compact
            {
                conversation.set_status(ConversationStatus::CompactingContext);
                conversation.changed();
                compacted_size = Some(
                    self.compact_context(conversation, &snapshot, &instructions, cancel)
                        .await?,
                );
                continue;
            }
            conversation.set_status(ConversationStatus::Thinking);
            conversation.changed();
            let result = self
                .respond_and_execute(conversation, &snapshot, &instructions, cancel, recovery)
                .await;
            let (response, last_answer) = match result {
                Ok(response) => {
                    recovery.resumed(conversation);
                    response
                }
                Err(error)
                    if crate::provider::FailureKind::Interrupted.matches(&error)
                        && !cancel.is_cancelled() =>
                {
                    {
                        let mut session = conversation.state.lock().expect("session lock");
                        commit_progress(&mut session);
                        conversation.changed();
                    }
                    recovery
                        .retry(&self.provider, error, conversation, cancel)
                        .await?;
                    continue;
                }
                Err(error)
                    if crate::provider::FailureKind::ContextLimit.matches(&error)
                        && conversation
                            .state
                            .lock()
                            .expect("session lock")
                            .in_progress_response
                            .as_ref()
                            .is_some_and(|response| response.items.is_empty())
                        && can_compact =>
                {
                    conversation
                        .state
                        .lock()
                        .expect("session lock")
                        .in_progress_response = None;
                    conversation.set_status(ConversationStatus::RecoveringContext);
                    conversation.changed();
                    compacted_size = Some(
                        self.compact_context(conversation, &snapshot, &instructions, cancel)
                            .await?,
                    );
                    continue;
                }
                Err(error) => return Err(error),
            };
            let final_text = crate::provider::final_text(&response.output);
            let has_calls = response.output.iter().any(is_tool_call);
            {
                let mut s = conversation.state.lock().expect("session lock");
                s.input.extend(response.output);
                let progress = s.in_progress_response.take().expect("active response");
                s.input
                    .extend(progress.results.into_iter().map(|(_, value)| value));
                conversation.changed();
            }
            conversation.save_async().await?;
            if !has_calls
                && !conversation
                    .state
                    .lock()
                    .expect("session lock")
                    .has_pending_input()
            {
                return Ok((final_text, last_answer));
            }
        }
    }

    async fn compact_context(
        &self,
        conversation: &Arc<Conversation>,
        snapshot: &Session,
        instructions: &str,
        cancel: &CancellationToken,
    ) -> Result<usize> {
        let manual = conversation.is_manually_compacting();
        let (input, omitted) = self
            .provider
            .compact(snapshot, instructions, cancel, &|response| {
                let mut session = conversation.state.lock().expect("session lock");
                session.usage.total_input += response.usage.input;
                session.usage.total_cached += response.usage.cached;
                session.usage.total_output += response.usage.output;
                if !manual {
                    conversation
                        .turn_usage
                        .lock()
                        .expect("turn usage lock")
                        .record_response(response);
                }
            })
            .await?;
        let size = {
            let mut session = conversation.state.lock().expect("session lock");
            anyhow::ensure!(!cancel.is_cancelled(), "Compaction cancelled");
            session.input = input.into();
            session.reported_drops = Default::default();
            if let Some(update) = snapshot.latest_effort_update() {
                session.input.push(update.clone());
            }
            for fragment in [
                crate::project_guidance::Fragment::Skills,
                crate::project_guidance::Fragment::Project,
            ] {
                if let Some(item) = fragment.latest(&snapshot.input) {
                    session.input.push(item.clone());
                }
            }
            session
                .input
                .extend(snapshot.unanswered_submissions.iter().map(|id| {
                    snapshot
                        .entries
                        .by_id(id)
                        .expect("accepted submission")
                        .user_input()
                }));
            session.usage.input = 0;
            let mut notice = if manual {
                String::from("Context compacted.")
            } else {
                String::from("Context compacted automatically.")
            };
            if omitted > 0 {
                notice.push_str(&format!(
                    " The server's context limit required omitting {omitted} older context items."
                ));
            }
            notice.push_str(" The complete transcript is preserved.");
            session.entries.push(Entry::new(EntryKind::Notice, notice));
            conversation.set_status(if manual {
                ConversationStatus::Ready
            } else {
                ConversationStatus::Thinking
            });
            session.input.len()
        };
        conversation.save_async().await?;
        conversation.changed();
        Ok(size)
    }
}
