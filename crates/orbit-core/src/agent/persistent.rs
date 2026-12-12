//! Codex Persistent uses a local turn budget and interruptible clock, not a hosted tool.
use super::*;
use crate::{media::Output, models::PERSISTENT, project_guidance::Fragment};
use chrono::{DateTime, TimeDelta, Utc};

pub(super) const INSTRUCTIONS: &str = "
<persistent_mode>
Work toward the user's goal across tool calls. Verify results and try other approaches when needed.
Stay within the authorized scope. Finish when the goal is met or user input is required; the deadline
is a limit, not a target. For monitoring, prefer completion notifications or clock.sleep over busy
polling. Follow the latest time reminder and report progress before the deadline if work remains.
</persistent_mode>
";

const UTC_FORMAT: &str = "%Y-%m-%d %H:%M:%S UTC";

pub(crate) const EXPIRED: &str = "The 24-hour Persistent deadline was reached. Progress and tool results are saved. Send a message to continue with a new budget.";

impl Session {
    pub(super) fn start_budget(&mut self, now: DateTime<Utc>) {
        if self.effort != PERSISTENT {
            self.persistent_deadline = None;
        } else if !self.pending_submissions.is_empty() || self.persistent_deadline.is_none() {
            // A new user turn or child assignment gets a fresh budget. Steering,
            // retries, compaction and automatic wakeups do not.
            self.persistent_deadline = Some(now + TimeDelta::hours(24));
        }
    }

    pub(super) fn remind_time(&mut self, now: DateTime<Utc>) -> Result<()> {
        let Some(deadline) = self.persistent_deadline else {
            return Ok(());
        };
        anyhow::ensure!(now < deadline, EXPIRED);
        let reminder = format!(
            "<current_time_reminder>It is {}.</current_time_reminder>\nFinish by {}.",
            now.format(UTC_FORMAT),
            deadline.format(UTC_FORMAT)
        );
        Fragment::Clock.apply(&mut self.input, Some(&reminder));
        Ok(())
    }
}

pub(crate) fn clock_tools() -> Value {
    json!({
        "type":"namespace", "name":"clock", "description":"Tools for reading and waiting on time.",
        "tools":[
            {"type":"function", "name":"curr_time", "description":"Read the current UTC time.",
             "parameters":{"type":"object","properties":{},"additionalProperties":false}},
            {"type":"function", "name":"sleep", "description":"Wait for a duration in milliseconds. New input wakes you early.",
             "parameters":{"type":"object","properties":{"duration_ms":{"type":"integer","minimum":0}},"required":["duration_ms"],"additionalProperties":false}}
        ]
    })
}

impl Conversation {
    pub(super) async fn clock_call(
        &self,
        name: &str,
        input: &str,
        id: &str,
        cancel: &CancellationToken,
        deadline: Option<DateTime<Utc>>,
    ) -> Result<Output> {
        let deadline = deadline.context("Clock tools require Persistent mode")?;
        match name {
            "curr_time" => Ok(Output::text(format!(
                "It is {}.",
                Utc::now().format(UTC_FORMAT)
            ))),
            "sleep" => {
                #[derive(serde::Deserialize)]
                struct Sleep {
                    duration_ms: u64,
                }
                let Sleep { duration_ms } = serde_json::from_str(input)?;
                let remaining = (deadline - Utc::now())
                    .to_std()
                    .context("Persistent deadline reached")?;
                let requested = Duration::from_millis(duration_ms);
                let sleep = tokio::time::sleep(requested.min(remaining));
                tokio::pin!(sleep);
                let mut changes = self.changes.subscribe();
                let stop = cancel.child_token();
                let _live = self.live_calls.register(id.into(), &stop);
                loop {
                    if self.state.lock().expect("session lock").has_pending_input() {
                        return Ok(Output::text("Sleep interrupted by new input."));
                    }
                    tokio::select! {
                        _ = stop.cancelled() => bail!("Sleep stopped"),
                        _ = &mut sleep => {
                            anyhow::ensure!(requested <= remaining, "Sleep interrupted by the Persistent deadline");
                            return Ok(Output::text("Sleep completed."));
                        }
                        result = changes.changed() => result?,
                    }
                }
            }
            _ => bail!("Unknown clock tool: {name}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn clock_distinguishes_completion_from_expiry_and_stop() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let harness = Harness::new(Store::open(dir.path().into())?, vec![])?;
        let conversation = harness.insert(Session::new(dir.path().into(), &Settings::default()));
        let cancel = CancellationToken::new();
        for (ms, completed) in [(200, true), (120_000, false)] {
            let deadline = Utc::now() + TimeDelta::minutes(1);
            let result = conversation
                .clock_call(
                    "sleep",
                    &json!({"duration_ms":ms}).to_string(),
                    "wait",
                    &cancel,
                    Some(deadline),
                )
                .await;
            assert_eq!(result.is_ok(), completed);
        }
        let deadline = Utc::now() + TimeDelta::hours(1);
        let (sleep, ()) = tokio::join!(
            conversation.clock_call(
                "sleep",
                r#"{"duration_ms":90000}"#,
                "nap",
                &cancel,
                Some(deadline)
            ),
            async {
                crate::test_support::until(harness.subscribe(), || {
                    conversation.tool_stop_state("nap").is_some()
                })
                .await;
                conversation.stop_tool("nap");
            }
        );
        assert!(sleep.is_err());
        assert!(!cancel.is_cancelled());
        Ok(())
    }

    #[test]
    fn only_a_new_submission_renews_a_persistent_budget() -> Result<()> {
        let start = DateTime::parse_from_rfc3339("2026-12-10T18:24:31Z")?.to_utc();
        let mut session = Session::new(".".into(), &Settings::default());
        session.model = crate::models::ASTRA.id.into();
        session.effort = PERSISTENT.into();
        session.start_budget(start);
        session.remind_time(start + TimeDelta::hours(23))?;
        let tomorrow = start + TimeDelta::days(1);
        session.start_budget(tomorrow);
        assert!(session.remind_time(tomorrow).is_err());
        session.accept("Continue".into());
        session.start_budget(tomorrow);
        session.remind_time(tomorrow + TimeDelta::hours(1))?;
        Ok(())
    }
}
