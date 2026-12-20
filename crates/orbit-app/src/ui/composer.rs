use super::*;

impl App {
    pub(super) fn take_draft(&mut self) -> Option<(String, UserMessage)> {
        if !self.draft_dirty {
            return None;
        }
        let id = self.selected.clone()?;
        self.draft_dirty = false;
        Some((id, self.composer_message()))
    }
    pub(super) fn queue_new_draft_save(&mut self, draft: NewSessionDraft) {
        let Some(h) = &self.harness else {
            return;
        };
        if let Some(previous) = &self.saving_new_draft {
            previous.cancel.store(true, Ordering::Release);
        }
        self.draft_save_serial += 1;
        let generation = self.draft_save_serial;
        let cancel = Arc::new(AtomicBool::new(false));
        self.saving_new_draft = Some(DraftSave {
            generation,
            cancel: cancel.clone(),
        });
        let h = h.clone();
        self.tasks.push(self.io.run_in([Lane::NewDraft], move || {
            if cancel.load(Ordering::Acquire) {
                return Message::NewDraftSaved(generation, Ok(()));
            }
            Message::NewDraftSaved(
                generation,
                h.store.save_new_draft_background(&draft).map_err(|e| {
                    format!("Could not save new-session draft: {e:#}. Keep Orbit open and retry after fixing storage.")
                }),
            )
        }));
    }
    pub(super) fn queue_session_draft_save(&mut self, id: String, draft: UserMessage) {
        let Some(h) = &self.harness else {
            return;
        };
        if let Some(previous) = self.saving_session_drafts.get(&id) {
            previous.cancel.store(true, Ordering::Release);
        }
        self.draft_save_serial += 1;
        let generation = self.draft_save_serial;
        let cancel = Arc::new(AtomicBool::new(false));
        self.saving_session_drafts.insert(
            id.clone(),
            DraftSave {
                generation,
                cancel: cancel.clone(),
            },
        );
        let h = h.clone();
        let task = self.io.run_in([Lane::Family(h.family_id(&id))], move || {
            if cancel.load(Ordering::Acquire) {
                return Message::DraftSaved(id, generation, Ok(()));
            }
            let result = h.edit_background(&id, |s| s.set_draft(draft)).map_err(|e| {
                format!(
                    "Could not save draft: {e:#}. Keep Orbit open and retry after fixing storage."
                )
            });
            Message::DraftSaved(id, generation, result)
        });
        self.tasks.push(task);
    }
    pub(super) fn save_draft(&mut self) {
        if self.io_busy {
            return;
        }
        if self.new_draft_dirty && self.saving_new_draft.is_none() {
            let draft = self.new_draft.clone();
            self.new_draft_dirty = false;
            self.queue_new_draft_save(draft);
        }
        if self
            .selected
            .as_ref()
            .is_some_and(|id| !self.saving_session_drafts.contains_key(id))
            && let Some((id, draft)) = self.take_draft()
        {
            self.queue_session_draft_save(id, draft);
        }
    }
    pub(super) fn restore_draft(&mut self) {
        let workspace = self
            .current()
            .filter(|s| s.child.is_none())
            .map(|s| (s.id.clone(), s.project.clone()));
        let cache = if let Some(dir) = &self.smoke_dir {
            dir.join("file-cache")
        } else {
            orbit_core::file_index::cache_dir()
        };
        if let Err(error) = self.file_completion.workspace(workspace, cache) {
            self.error = Some(format!("Could not start file search: {error:#}"));
        }
        let mut editor = text_editor::Content::with_text(if self.draft_session.is_some() {
            &self.new_draft.message
        } else {
            self.current_session.as_ref().map_or("", |s| &s.draft.text)
        });
        let owner = self.draft_key();
        self.histories.switch(&self.editor, owner, &mut editor);
        self.editor = editor;
        self.file_completion.scan_skills(&self.editor);
        self.attachment_epoch += 1;
        self.attachments = if self.draft_session.is_some() {
            self.new_draft.attachments.clone()
        } else {
            self.current_session
                .as_ref()
                .map_or_else(Vec::new, |s| s.draft.attachments.clone())
        };
        self.draft_dirty = false;
        if self.active_questionnaire.is_none() {
            self.spellcheck.draft.clear();
        }
        self.prepare_visible();
    }
    pub(super) fn spelling_editor(
        &self,
        field: spellcheck::Field,
    ) -> Option<&text_editor::Content> {
        if field == spellcheck::Field::Notes {
            return self.note_for_correction();
        }
        if let Some(id) = &self.active_questionnaire {
            let draft = &self.questionnaires[id];
            (self.editor_available() && draft.can_correct()).then(|| draft.editor())
        } else {
            (self.composer_available() && !self.imports.text_paste_pending())
                .then_some(&self.editor)
        }
    }
    pub(super) fn composer_edited(&mut self, change: spellcheck::Recheck) {
        self.imports.selection_epoch += 1;
        if self.active_questionnaire.is_none() {
            self.spellcheck.draft.update(&self.editor, Some(change));
        }
        if self.draft_session.is_some() {
            self.new_draft.message = self.editor.text();
            self.new_draft_dirty = true;
        } else {
            self.draft_dirty = true;
        }
        self.draft_retry_secs = 1;
    }
    pub(super) fn composer_message(&self) -> UserMessage {
        UserMessage {
            text: self.editor.text(),
            attachments: self.attachments.clone(),
            ..Default::default()
        }
    }
    pub(super) fn attachment_changed(&mut self) {
        self.attachment_epoch += 1;
        if self.draft_session.is_some() {
            self.new_draft.attachments = self.attachments.clone();
            self.new_draft_dirty = true;
        } else {
            self.draft_dirty = true;
        }
        self.draft_retry_secs = 1;
        self.prepare_visible();
    }
    pub(super) fn editor_available(&self) -> bool {
        !self.closing
            && !self.close_requested
            && !self.io_busy
            && self.modal.is_none()
            && self.context_menu.is_none()
            && !self.footer_menu_open
            && self.worktrees.popup.is_none()
    }
    pub(super) fn composer_available(&self) -> bool {
        self.editor_available() && self.draft_editable()
    }
    pub(super) fn draft_editable(&self) -> bool {
        !self.io_busy
            && self.dictation.is_none()
            && self.current().is_some_and(|s| s.child.is_none())
            && self.active_questionnaire.is_none()
    }
    pub(super) fn send(&mut self, owner: String) {
        if self.current().is_none_or(|s| s.id != owner) {
            self.notice = Some((
                "Not sent: the active draft changed.".into(),
                std::time::Instant::now(),
            ));
            return;
        };
        if self.io_busy {
            if !self.sending_message {
                let reason = if self.switching_session {
                    "the session is changing"
                } else {
                    "another operation is in progress"
                };
                self.notice = Some((
                    format!("Not sent: {reason}. Press Enter again when ready."),
                    std::time::Instant::now(),
                ));
            }
            return;
        }
        if !self.composer_available() {
            self.notice = Some((
                "Not sent: return to the composer and press Enter again.".into(),
                std::time::Instant::now(),
            ));
            return;
        }
        if self.composer_importing() {
            self.send_after_import = Some(owner);
            self.file_completion.dismiss();
            return;
        }
        let message = self.composer_message();
        if message.is_empty() {
            self.notice = Some((
                "Not sent: type a message or attach a file first.".into(),
                std::time::Instant::now(),
            ));
            return;
        }
        let Some(h) = self.harness.clone() else {
            return;
        };
        let id = owner;
        let draft = self.draft_session.clone();
        self.file_completion.dismiss();
        let settings = self.catalog.settings.clone();
        self.io_busy = true;
        if message.text == crate::file_completion::COMPACT {
            if draft.is_some() || !message.attachments.is_empty() {
                self.io_busy = false;
                self.error = Some(
                    if !message.attachments.is_empty() {
                        "Remove the attachments before running /compact."
                    } else {
                        "There is no conversation context to compact yet."
                    }
                    .into(),
                );
                return;
            }
            self.tasks
                .push(self.io.run_in([Lane::Family(h.family_id(&id))], move || {
                    let result = h.compact(&id, &settings).map_err(|e| format!("{e:#}"));
                    Message::Sent(id, message, result)
                }));
            return;
        }
        self.sending_message = true;
        let submission = self
            .submissions
            .entry(id.clone())
            .or_insert_with(|| (message.clone(), orbit_core::store::id()));
        if submission.0 != message {
            *submission = (message.clone(), orbit_core::store::id());
        }
        let submission = submission.1.clone();
        let queued = orbit_core::send_trace::queued();
        if let Some(save) = self.saving_session_drafts.get(&id) {
            save.cancel.store(true, Ordering::Release);
        }
        let mut lanes = vec![Lane::Family(h.family_id(&id))];
        if draft.is_some() {
            if let Some(save) = &self.saving_new_draft {
                save.cancel.store(true, Ordering::Release);
            }
            lanes.push(Lane::NewDraft);
        }
        self.tasks.push(self.io.run_in(lanes, move || {
            let result = orbit_core::send_trace::run(queued, || {
                if let Some(draft) = draft {
                    h.send_new(draft, &submission, message.clone(), settings)
                } else {
                    h.send(&id, &submission, message.clone(), settings)
                }
            }).map_err(|e| format!("Could not send message: {e:#}. Your message is preserved; fix the problem and retry."));
            Message::Sent(id, message, result)
        }));
    }
    pub(super) fn file_completion_enabled(&self) -> bool {
        self.composer_available() && !self.imports.text_paste_pending()
    }
    pub(super) fn composer_editor<'a>(
        &'a self,
        owner: &'a str,
        running: bool,
    ) -> Element<'a, Message> {
        let line_height = self.catalog.settings.font_size * COMPOSER_LINE_HEIGHT_FACTOR;
        let spelling = self
            .catalog
            .settings
            .spellcheck
            .enabled
            .then_some(&self.spellcheck.draft);
        let editor = text_editor(&self.editor)
            .on_context_menu(move |point| {
                crate::growing_editor::editor_menu(
                    spellcheck::Field::Draft,
                    &self.editor,
                    spelling,
                    point,
                )
                .into()
            })
            .id("composer")
            .highlight_with::<crate::file_completion::SkillHighlight>(
                self.file_completion.skill_spans.clone(),
                |matched, theme| iced::advanced::text::highlighter::Format {
                    color: matched.then(|| theme::colors(theme).accent),
                    font: None,
                },
            )
            .style(theme::transparent_editor)
            .placeholder(if running {
                "Steer the agent…"
            } else {
                "Message Orbit…"
            })
            .on_action(Message::Editor)
            .key_binding(move |event| {
                if self.file_completion_enabled()
                    && self.file_completion.is_open()
                    && event.key == keyboard::Key::Named(keyboard::key::Named::Escape)
                {
                    return None;
                }
                self.file_completion_enabled()
                    .then(|| self.file_completion.binding(&event))
                    .flatten()
                    .map(|message| text_editor::Binding::Custom(Message::FileCompletion(message)))
                    .or_else(|| composer_key_binding(owner, event))
            })
            .line_height(iced::widget::text::LineHeight::Absolute(line_height.into()))
            .min_height(COMPOSER_MIN_LINES as f32 * line_height)
            .max_height(
                COMPOSER_MAX_LINES as f32 * line_height + 2. * crate::growing_editor::PADDING,
            )
            .size(self.catalog.settings.font_size);
        let editor = crate::growing_editor::growing_editor(
            editor,
            &self.editor,
            spelling.map(|document| crate::growing_editor::Spelling::new(document, Message::from)),
            Message::EditorScroll,
            |message| match message {
                Message::Editor(text_editor::Action::Scroll { lines }) => Some(*lines),
                _ => None,
            },
        );
        self.session_list_focus.composer(editor)
    }
}
