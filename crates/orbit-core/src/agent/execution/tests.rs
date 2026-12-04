use super::*;
use crate::test_support::{StreamingRequest, completed, sqlite, streaming_server, until};

struct Fixture {
    dir: tempfile::TempDir,
    h: Arc<Harness>,
    c: Arc<Conversation>,
    endpoint: String,
    requests: tokio::sync::mpsc::UnboundedReceiver<StreamingRequest>,
    server: tokio::task::JoinHandle<()>,
}
impl Fixture {
    async fn new() -> Self {
        Self::with_clock(Default::default()).await
    }
    async fn with_clock(clock: crate::test_support::FixtureClock) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_support::authenticated_store(dir.path().join("state"));
        let (endpoint, requests, server) = streaming_server().await;
        let mut provider = Provider::fixture(store.clone(), endpoint.clone());
        provider.retry_clock = Some(clock);
        let h = Harness::with_provider(store, vec![], provider).unwrap();
        let mut session = Session::new(dir.path().into(), &Settings::default());
        session.rename("Early execution fixture".into());
        session.accept("Run the task".into());
        session.consume_pending();
        let c = h.insert(session);
        h.start(&c.id, Settings::default()).unwrap();
        Self {
            dir,
            h,
            c,
            endpoint,
            requests,
            server,
        }
    }
    async fn request(&mut self) -> StreamingRequest {
        self.requests.recv().await.unwrap()
    }
    fn saved(&self) -> Session {
        self.h.store.load_session(&self.c.id).unwrap()
    }
    async fn release_cell(&self) {
        let c = self.c.clone();
        tokio::task::spawn_blocking(move || {
            c.code.exec_output(
                "store('release', true)",
                "test-control",
                &CancellationToken::new(),
            )
        })
        .await
        .unwrap()
        .unwrap();
    }
    async fn settled(&self) {
        until(self.h.subscribe(), || !self.c.is_turn_active()).await;
        self.c.code.settle_stopped_calls().await;
        self.c.code.shell().settled().await;
        assert!(!self.c.is_executing());
    }
    async fn finish(&mut self) {
        self.request()
            .await
            .reply
            .send(completed(json!([{
                "type":"message", "id":"final", "role":"assistant", "phase":"final_answer",
                "content":[{"type":"output_text", "text":"Finished"}]
            }])))
            .unwrap();
        until(self.h.subscribe(), || !self.c.is_turn_active()).await;
        assert!(!self.c.snapshot().needs_attention);
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.h.stop_all();
        self.server.abort();
    }
}
#[tokio::test]
async fn late_streamed_text_during_stop_is_kept_without_resuming_progress() {
    let mut f = Fixture::new().await;
    let _stream = f.request().await;
    {
        // Hold the final checkpoint to reproduce a callback that was already
        // in flight when Stop won the session lock.
        let _checkpoint = f.c.persisted.foreground();
        f.c.cancel();
        record_text(&f.c, "partial", "Last words".into(), false);
        assert_eq!(f.c.status(), ConversationStatus::Stopping);
    }
    f.settled().await;
    assert_eq!(
        f.saved().entries.by_id("partial").unwrap().text,
        "Last words"
    );
}

#[tokio::test]
async fn final_prose_replaces_retry_or_tool_progress_without_a_text_delta() {
    for after_tool in [false, true] {
        let mut f = Fixture::new().await;
        let mut request = f.request().await;
        let mut output = vec![];
        if after_tool {
            let item = call("tool", "text('checked')");
            request.reply.send(done(0, &item)).unwrap();
            until(f.c.checkpoints.subscribe(), || {
                result(&f.saved(), "tool").is_some()
            })
            .await;
            output.push(item);
        } else {
            request
                .reply
                .send(
                    json!({"type":"response.failed","response":{
                        "error":{"code":"server_overloaded","message":"Please retry."}
                    }})
                    .to_string(),
                )
                .unwrap();
            request = f.request().await;
            assert!(matches!(f.c.status(), ConversationStatus::Retrying(_)));
        }
        output.push(json!({"type":"message","id":"answer","content":[
            {"type":"output_text","text":"Done"}
        ]}));
        // Observe the published reply before checkpointing can advance to
        // another request or to the terminal status.
        let checkpoint = f.c.persisted.foreground();
        request.reply.send(completed(output.into())).unwrap();
        until(f.h.subscribe(), || {
            f.c.snapshot().entries.by_id("answer").is_some()
        })
        .await;
        let status = f.c.status();
        drop(checkpoint);
        assert_eq!(status, ConversationStatus::Writing("answer".into()));
        if after_tool {
            f.finish().await;
        } else {
            f.settled().await;
        }
    }
}

#[tokio::test]
async fn provider_text_id_cannot_replace_a_user_entry() {
    let mut f = Fixture::new().await;
    let user = f.c.snapshot().entries[0].clone();
    let before = crate::store::now();
    f.request().await.reply.send(format!("{}\n\n{}",
        json!({"type":"response.output_text.delta","item_id":user.id,"delta":"Part"}),
        completed(json!([{"type":"message","id":user.id,"role":"assistant","content":[{"type":"output_text","text":"Complete reply"}]}])))).unwrap();
    until(f.h.subscribe(), || !f.c.is_turn_active()).await;
    let saved = f.saved();
    assert_eq!(saved.entries.by_id(&user.id), Some(&user));
    let mut replies = saved
        .entries
        .iter()
        .filter(|entry| matches!(entry.kind, EntryKind::Reply { .. }));
    let reply = replies.next().expect("reconciled reply");
    assert!(
        replies.next().is_none(),
        "streamed text and final text must share one row"
    );
    assert_eq!(reply.text, "Complete reply");
    assert!(matches!(reply.kind, EntryKind::Reply { final_at: Some(at) }
        if (before..=crate::store::now()).contains(&at)));
}

#[tokio::test]
async fn steering_accepted_at_the_idle_boundary_dates_only_the_last_answer() {
    let mut f = Fixture::new().await;
    let harness = f.h.clone();
    let id = f.c.id.clone();
    // Exercise the last admission window deterministically, after the response
    // checkpoint but before the running worker has committed to going idle.
    *f.c.before_idle_check.lock().unwrap() = Some(Box::new(move || {
        harness
            .send(&id, "late", "One more check".into(), Settings::default())
            .unwrap();
    }));
    f.request()
        .await
        .reply
        .send(completed(json!([{
            "type":"message", "id":"first", "phase":"final_answer",
            "content":[{"type":"output_text","text":"First result"}]
        }])))
        .unwrap();

    let next = f.request().await;
    assert_eq!(
        next.body["input"].as_array().unwrap().last().unwrap()["content"],
        "One more check"
    );
    next.reply
        .send(completed(json!([{
            "type":"message", "id":"last", "phase":"final_answer",
            "content":[{"type":"output_text","text":"Revised result"}]
        }])))
        .unwrap();
    until(f.h.subscribe(), || !f.c.is_turn_active()).await;
    let saved = f.saved();
    assert!(matches!(
        saved.entries.by_id("first").unwrap().kind,
        EntryKind::Reply { final_at: None }
    ));
    assert!(matches!(
        saved.entries.by_id("last").unwrap().kind,
        EntryKind::Reply { final_at: Some(_) }
    ));
}

#[tokio::test]
async fn reasoning_drop_notices_survive_clean_continuation_and_full_replay() -> Result<()> {
    let mut f = Fixture::new().await;
    let a = json!({"type":"reasoning","action":"removed","id":"rs_a","reason":"prefix_mismatch"});
    let b = json!({"type":"reasoning","action":"removed","id":"rs_b","reason":"other_reason"});
    let completion = |id: &str, output: Value, transformations: Value| {
        json!({"type":"response.completed","response":{"status":"completed","id":id,
            "output":output,"input_transformations":transformations}})
        .to_string()
    };
    f.request().await.reply.send(completion(
        "tool-response",
        json!([call("run", "text('done')")]),
        json!([
            null, {"type":"reasoning","action":"kept"}, {"type":"message","action":"removed"},
            {"type":"reasoning","action":"removed","reason":"turn_boundary"}, a, a, b
        ]),
    ))?;
    let chained = f.request().await;
    assert_eq!(chained.body["previous_response_id"], "tool-response");
    assert_eq!(chained.body["input"][0]["call_id"], "run");
    let notices = |session: &Session| {
        session
            .entries
            .iter()
            .filter_map(|entry| {
                if let EntryKind::ReasoningDrops { items } = &entry.kind {
                    Some((
                        entry.text.clone(),
                        items.iter().map(|item| item.id.clone()).collect::<Vec<_>>(),
                    ))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
    };
    let first = (
        "OpenAI dropped 2 reasoning items: prefix_mismatch, other_reason".into(),
        vec![Some("rs_a".into()), Some("rs_b".into())],
    );
    assert_eq!(notices(&f.saved()), std::slice::from_ref(&first));
    chained.reply.send(completed(json!([])))?;
    f.settled().await;

    // A new harness reads the durable session and has no parked socket.
    let store = f.h.store.clone();
    let reopened = Harness::with_provider(
        store.clone(),
        vec![],
        Provider::fixture(store, f.endpoint.clone()),
    )?;
    let id = f.c.id.clone();
    reopened.send(&id, "more", "Continue".into(), Settings::default())?;
    let full = f.request().await;
    assert!(full.body.get("previous_response_id").is_none());
    assert!(
        full.body["input"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["type"] == "custom_tool_call_output")
    );
    assert!(!full.body.to_string().contains("prefix_mismatch"));
    full.reply
        .send(completion("replay", json!([]), json!([a, b])))?;
    until(reopened.subscribe(), || {
        !reopened.get(&id).unwrap().is_turn_active()
    })
    .await;
    assert_eq!(
        notices(&reopened.store.load_session(&id)?),
        std::slice::from_ref(&first)
    );

    reopened.send(&id, "next", "One more".into(), Settings::default())?;
    let next = f.request().await;
    next.reply.send(completion(
        "last",
        json!([]),
        json!([b, {"type":"reasoning","action":"removed","id":"rs_c"}]),
    ))?;
    until(reopened.subscribe(), || {
        !reopened.get(&id).unwrap().is_turn_active()
    })
    .await;
    assert_eq!(
        notices(&reopened.store.load_session(&id)?),
        [
            first,
            (
                "OpenAI dropped 1 reasoning item".into(),
                vec![Some("rs_c".into())]
            )
        ]
    );
    Ok(())
}

#[tokio::test]
async fn anonymous_reasoning_drops_only_reset_when_context_is_replaced() -> Result<()> {
    let mut f = Fixture::new().await;
    let settings = Settings::default();
    let id = f.c.id.clone();
    let anonymous = json!({"type":"reasoning","action":"removed","reason":"prefix_mismatch"});
    let unknown = json!({"type":"reasoning","action":"removed","id":123,"reason":false});
    let completion = |items: Value, output: Value| {
        json!({"type":"response.completed","response":{
            "status":"completed","output":output,"input_transformations":items
        }})
        .to_string()
    };
    f.request().await.reply.send(completion(
        json!([anonymous, anonymous, unknown]),
        json!([]),
    ))?;
    f.settled().await;
    // A decrease and rebound is not a new high, even without identifiable items.
    for (submission, reports) in [
        ("decrease", json!([anonymous, unknown])),
        ("rebound", json!([anonymous, anonymous, unknown])),
    ] {
        f.h.send(&id, submission, "Continue".into(), settings.clone())?;
        f.request()
            .await
            .reply
            .send(completion(reports, json!([])))?;
        f.settled().await;
    }
    let mut expected = vec!["OpenAI dropped 3 reasoning items: prefix_mismatch"];
    for boundary in [
        "failed compaction",
        "successful compaction",
        "account change",
    ] {
        if boundary == "account change" {
            f.h.edit(&id, |s| s.context_account = Some("previous account".into()))?;
        } else {
            f.h.compact(&id, settings.clone())?;
            let req = f.request().await;
            req.reply.send(if boundary == "failed compaction" {
                json!({"type":"response.failed","response":{"error":{"message":"fixture failure"}}})
                    .to_string()
            } else {
                // A drop on the compaction request itself doesn't belong in chat.
                completion(
                    json!([{"type":"reasoning","action":"removed","id":"compaction-only"}]),
                    json!([{"type":"compaction","encrypted_content":"opaque"}]),
                )
            })?;
            f.settled().await;
        }
        f.h.send(&id, boundary, "Continue".into(), settings.clone())?;
        let req = f.request().await;
        assert!(!req.body.to_string().contains("prefix_mismatch"));
        req.reply.send(completion(
            json!([unknown, anonymous, anonymous, anonymous]),
            json!([]),
        ))?;
        f.settled().await;
        expected.push(if boundary == "failed compaction" {
            "OpenAI dropped 1 reasoning item: prefix_mismatch"
        } else {
            "OpenAI dropped 4 reasoning items: prefix_mismatch"
        });
        let saved = f.saved();
        assert_eq!(
            saved
                .entries
                .iter()
                .filter(|e| matches!(e.kind, EntryKind::ReasoningDrops { .. }))
                .map(|e| e.text.as_str())
                .collect::<Vec<_>>(),
            expected
        );
    }
    Ok(())
}

fn call(id: &str, source: &str) -> Value {
    json!({"type":"custom_tool_call", "id":format!("item-{id}"), "call_id":id,
        "name":"exec", "input":source, "status":"completed"})
}
fn done(index: usize, item: &Value) -> String {
    format!(
        "{}\n\n",
        json!({"type":"response.output_item.done", "output_index":index, "item":item})
    )
}
fn result(session: &Session, id: &str) -> Option<String> {
    session
        .entries
        .by_id(id)
        .and_then(|entry| match &entry.kind {
            EntryKind::Tool {
                output,
                complete: true,
                ..
            } => Some(output.clone()),
            _ => None,
        })
}
const HOLD: &str = "__waitForStore('release');";

#[tokio::test]
async fn context_limit_recovery_keeps_the_request_and_later_steering_in_order() {
    let mut f = Fixture::new().await;
    f.finish().await;
    f.h.send(
        &f.c.id,
        "one",
        "Stop editing and show the diff.".into(),
        Settings::default(),
    )
    .unwrap();
    f.request()
        .await
        .reply
        .send(json!({"type":"error","error":{"code":"context_length_exceeded"}}).to_string())
        .unwrap();
    let native = f.request().await;
    assert_eq!(
        native.body["input"].as_array().unwrap().last().unwrap()["type"],
        "compaction_trigger"
    );
    native.reply.send(completed(json!([]))).unwrap();
    let summary = f.request().await;
    assert_eq!(summary.body["tool_choice"], "none");
    summary.reply.send(completed(json!([{"type":"message","content":[{"type":"refusal","refusal":"No summary available."}]}]))).unwrap();
    until(f.h.subscribe(), || !f.c.is_turn_active()).await;
    assert_eq!(f.c.status(), ConversationStatus::NeedsAttention);
    let id = f.c.id.clone();
    f.h.evict_idle(&id).unwrap();
    f.c = f.h.load(&id).unwrap();
    f.h.send(&id, "retry", "Retry.".into(), Settings::default())
        .unwrap();
    f.request()
        .await
        .reply
        .send(json!({"type":"error","error":{"code":"context_length_exceeded"}}).to_string())
        .unwrap();
    f.request().await.reply.send(completed(json!([]))).unwrap();
    let summary = f.request().await;
    assert_eq!(summary.body["tool_choice"], "none");
    f.h.send(
        &f.c.id,
        "two",
        "Only the Rust files.".into(),
        Settings::default(),
    )
    .unwrap();
    summary
        .reply
        .send(completed(
            json!([{"type":"message","content":[{"type":"output_text","text":"Earlier work."}]}]),
        ))
        .unwrap();
    let retry = f.request().await;
    let input = retry.body["input"].as_array().unwrap();
    let messages: Vec<_> = input
        .iter()
        .filter(|v| v["type"] == "message" && v["role"] == "user")
        .map(|v| v["content"].as_str().unwrap())
        .collect();
    assert_eq!(
        messages,
        [
            "Stop editing and show the diff.",
            "Retry.",
            "Only the Rust files."
        ]
    );
    retry.reply.send(completed(json!([]))).unwrap();
    until(f.h.subscribe(), || !f.c.is_turn_active()).await;
}

#[tokio::test]
async fn next_turn_leaves_yielded_nested_tool_live_until_it_finishes() {
    let mut f = Fixture::new().await;
    crate::test_support::fifo(&f.dir.path().join("release"));
    let js = r#"await yield_control();
text(await tools.exec_command({cmd:"cat release >/dev/null; printf done",login:false,yield_time_ms:30000}));"#;
    f.request()
        .await
        .reply
        .send(completed(json!([call("bg", js)])))
        .unwrap();
    let nested = |s: &Session| {
        s.entries
            .iter()
            .find(|e| matches!(&e.kind, EntryKind::Tool{name,..} if name=="exec_command"))
            .cloned()
    };
    until(f.h.subscribe(), || nested(&f.c.snapshot()).is_some()).await;
    f.finish().await;
    f.h.send(
        &f.c.id,
        "follow",
        "Check progress".into(),
        Settings::default(),
    )
    .unwrap();
    let next = f.request().await;
    assert!(matches!(
        nested(&f.saved()).unwrap().kind,
        EntryKind::Tool {
            complete: false,
            ..
        }
    ));
    std::fs::write(f.dir.path().join("release"), "").unwrap();
    next.reply.send(completed(json!([]))).unwrap();
    f.settled().await;
    assert!(
        matches!(nested(&f.saved()).unwrap().kind, EntryKind::Tool{complete:true,failed:false,output,..} if output.ends_with("done"))
    );
}

#[tokio::test]
async fn manual_compaction_is_exclusive_and_does_not_start_a_turn() {
    let mut f = Fixture::new().await;
    let id = f.c.id.clone();
    let settings = Settings::default();
    assert!(
        f.h.compact(&id, settings.clone()).is_err(),
        "a turn is active"
    );
    f.finish().await;
    let before = f.saved();
    let turn_output = f.c.turn_usage.lock().unwrap().output;

    f.h.compact(&id, settings.clone()).unwrap();
    let request = f.request().await;
    assert_eq!(
        request.body["input"].as_array().unwrap().last().unwrap()["type"],
        "compaction_trigger"
    );
    assert!(!request.body.to_string().contains("/compact"));
    assert!(
        f.h.send(&id, "too-early", "Next task".into(), settings.clone())
            .is_err()
    );
    let compacted = json!({"type":"compaction","encrypted_content":"compacted fixture"});
    request.reply.send(completed(json!([compacted]))).unwrap();
    until(f.h.subscribe(), || !f.c.is_turn_active()).await;

    let saved = f.saved();
    assert_eq!(saved.input[0], compacted);
    assert!(saved.usage.total_output > before.usage.total_output);
    assert_eq!(
        f.h.store.activity_summary().unwrap().tokens[0].output,
        turn_output,
        "compaction updates session totals, not picker activity"
    );
    assert_eq!(f.c.turn_usage.lock().unwrap().output, turn_output);
    assert_eq!(saved.entries.len(), before.entries.len() + 1);
    assert!(
        before
            .entries
            .iter()
            .eq(saved.entries.iter().take(before.entries.len()))
    );
    assert!(matches!(
        saved.entries[before.entries.len()].kind,
        EntryKind::Notice
    ));
    assert!(
        f.requests.try_recv().is_err(),
        "no assistant response was requested"
    );
    f.h.send(&id, "after", "Next task".into(), settings)
        .unwrap();
    f.finish().await;
}

#[tokio::test]
async fn failed_manual_compaction_is_not_hidden_by_an_earlier_acknowledgement() {
    let mut f = Fixture::new().await;
    f.finish().await;
    let before = f.saved();
    f.h.edit(&f.c.id, |s| s.needs_attention = true).unwrap();
    let acknowledgement = f.h.attention(&f.c.id).unwrap();
    f.h.auth.logout().await.unwrap();
    f.h.compact(&f.c.id, Settings::default()).unwrap();
    until(f.h.subscribe(), || !f.c.is_turn_active()).await;
    f.h.acknowledge_attention(acknowledgement).unwrap();

    let saved = f.saved();
    assert!(saved.needs_attention);
    assert!(saved.input.iter().eq(before.input.iter()));
    assert_eq!(f.c.status(), ConversationStatus::NeedsAttention);
}

#[tokio::test]
async fn stopping_manual_compaction_preserves_context_for_the_next_turn() {
    let mut f = Fixture::new().await;
    f.finish().await;
    let before = f.saved();
    f.h.compact(&f.c.id, Settings::default()).unwrap();
    let _request = f.request().await;
    f.h.stop(&f.c.id);
    until(f.h.subscribe(), || !f.c.is_turn_active()).await;
    assert_eq!(f.c.status(), ConversationStatus::Stopped);
    let saved = f.saved();
    assert!(saved.input.iter().eq(before.input.iter()));
    assert_eq!(saved.summary, before.summary);
    assert!(matches!(
        saved.entries[saved.entries.len() - 1].kind,
        EntryKind::Notice
    ));
    f.h.send(
        &f.c.id,
        "after-stop",
        "Continue".into(),
        Settings::default(),
    )
    .unwrap();
    f.finish().await;
}

#[tokio::test]
async fn calls_execute_before_response_completion_exclusively_and_commit_in_model_order() {
    let mut f = Fixture::new().await;
    let stream = f.request().await;
    let a = call(
        "a",
        &format!(
            "// @exec: {{\"yield_time_ms\":300000}}\nnotify('A started'); {HOLD} store('a_finished',true); text('A result');"
        ),
    );
    stream.reply.send(done(0, &a)).unwrap();
    until(f.c.checkpoints.subscribe(), || {
        f.saved()
            .pending_tool_outputs
            .iter()
            .any(|v| v["call_id"] == "a")
    })
    .await;
    assert!(result(&f.c.snapshot(), "a").is_none());
    let commentary = json!({"type":"message","id":"commentary","role":"assistant","content":[{"type":"output_text","text":"Still streaming"}]});
    let b = call("b", "text(load('a_finished')); text('B result');");
    stream
        .reply
        .send(format!(
            "{}{}{}",
            done(1, &commentary),
            done(2, &b),
            done(2, &b)
        ))
        .unwrap();
    until(f.c.checkpoints.subscribe(), || {
        f.saved()
            .in_progress_response
            .as_ref()
            .unwrap()
            .items
            .contains_key(&2)
    })
    .await;
    assert!(f.c.snapshot().entries.by_id("b").is_none());
    f.release_cell().await;
    until(f.c.checkpoints.subscribe(), || {
        f.saved()
            .in_progress_response
            .as_ref()
            .is_some_and(|progress| progress.results.len() == 2)
    })
    .await;
    assert!(
        result(&f.saved(), "b").unwrap().contains("true\nB result"),
        "B must observe A's completed work, not run alongside its invocation"
    );
    let output = json!([a, commentary, b]);
    stream.reply.send(completed(output.clone())).unwrap();
    let next = f.request().await;
    let input = next.body["input"].as_array().unwrap();
    assert_eq!(&input[2..5], output.as_array().unwrap());
    assert_eq!(input[5]["call_id"], "a");
    assert!(input[5]["output"].as_str().unwrap().contains("A result"));
    assert_eq!(input[6]["call_id"], "b");
    for id in ["a", "b"] {
        assert_eq!(
            f.c.snapshot()
                .entries
                .iter()
                .filter(|entry| entry.id == id)
                .count(),
            1
        );
    }
    next.reply.send(completed(json!([]))).unwrap();
    until(f.h.subscribe(), || !f.c.is_turn_active()).await;
    assert!(f.saved().in_progress_response.is_none());
    assert!(!f.saved().needs_attention);
}

#[tokio::test]
async fn missing_earlier_items_cannot_reverse_execution_order() {
    let mut f = Fixture::new().await;
    let stream = f.request().await;
    let a = call("a", "store('ordered', 'first call finished');");
    let b = call("b", "text(load('ordered'));");
    stream.reply.send(done(1, &b)).unwrap();
    until(f.c.checkpoints.subscribe(), || {
        f.saved()
            .in_progress_response
            .as_ref()
            .is_some_and(|progress| progress.items.contains_key(&1))
    })
    .await;
    assert!(f.c.snapshot().entries.by_id("b").is_none());
    // The final response supplies the missing earlier item.
    stream.reply.send(completed(json!([a, b]))).unwrap();
    let next = f.request().await;
    assert!(
        result(&f.saved(), "b")
            .unwrap()
            .contains("first call finished")
    );
    assert_eq!(next.body["input"][4]["call_id"], "a");
    assert_eq!(next.body["input"][5]["call_id"], "b");
    next.reply.send(completed(json!([]))).unwrap();
    until(f.h.subscribe(), || !f.c.is_turn_active()).await;
    assert!(!f.saved().needs_attention);
}

#[tokio::test]
async fn yielding_releases_the_invocation_slot_without_stopping_the_cell() {
    let mut f = Fixture::new().await;
    let stream = f.request().await;
    let a = call(
        "a",
        &format!("yield_control(); {HOLD} text('background finished');"),
    );
    let b = call("b", "text('second invocation finished');");
    stream
        .reply
        .send(format!("{}{}", done(0, &a), done(1, &b)))
        .unwrap();
    until(f.c.checkpoints.subscribe(), || {
        f.saved()
            .in_progress_response
            .as_ref()
            .is_some_and(|progress| progress.results.len() == 2)
    })
    .await;
    assert!(
        result(&f.saved(), "a")
            .unwrap()
            .contains("Script running with cell ID")
    );
    assert!(
        result(&f.saved(), "b")
            .unwrap()
            .contains("second invocation finished")
    );
    assert!(
        f.c.code.is_executing(),
        "yielded cell must still be running"
    );
    f.release_cell().await;
    f.c.code.settle_stopped_calls().await;
    assert!(!f.c.code.is_executing());
    stream.reply.send(completed(json!([a, b]))).unwrap();
    f.finish().await;
}

#[tokio::test]
async fn stream_failure_stop_and_invalid_completion_preserve_results_without_replaying_calls() {
    for failure in [
        "disconnect",
        "context-limit",
        "stop",
        "stop-after-completion",
        "changed-call",
    ] {
        let mut f = Fixture::new().await;
        let stream = f.request().await;
        std::fs::write(
            f.dir.path().join("buffered.png"),
            crate::media::tests::png(),
        )
        .unwrap();
        let a = call(
            "a",
            "text(await tools.exec_command({cmd:\"printf 'once\\n' >> effects; printf 'saved result'\",login:false}));",
        );
        stream.reply.send(done(0, &a)).unwrap();
        until(f.c.checkpoints.subscribe(), || {
            f.saved()
                .in_progress_response
                .as_ref()
                .is_some_and(|progress| progress.results.contains_key(&0))
        })
        .await;
        let expected = result(&f.saved(), "a").unwrap();
        assert!(expected.contains("saved result"));
        let b = call(
            "b",
            &format!(
                "// @exec: {{\"yield_time_ms\":300000}}\nimage(await tools.view_image({{path:'buffered.png'}})); text('partial recovery information'); notify('B started'); {HOLD} text('must not finish normally');"
            ),
        );
        stream.reply.send(done(1, &b)).unwrap();
        until(f.c.checkpoints.subscribe(), || {
            f.saved()
                .pending_tool_outputs
                .iter()
                .any(|v| v["call_id"] == "b")
        })
        .await;
        let c = call(
            "c",
            "text(await tools.exec_command({cmd:'touch forbidden',login:false}));",
        );
        stream.reply.send(format!("{}{}\n\n", done(2, &c), json!({"type":"response.custom_tool_call_input.delta","item_id":"partial","delta":"text('never execute partial input')"}))).unwrap();
        until(f.c.checkpoints.subscribe(), || {
            f.saved()
                .in_progress_response
                .as_ref()
                .unwrap()
                .items
                .contains_key(&2)
        })
        .await;
        let crash_checkpoint = f.saved();
        match failure {
            "disconnect" => {
                drop(stream);
                until(f.h.subscribe(), || {
                    f.c.snapshot()
                        .entries
                        .iter()
                        .any(|e| e.text.contains("Waiting for the running tool"))
                })
                .await;
                assert!(f.requests.try_recv().is_err());
                f.release_cell().await;
                let retry = f.request().await;
                assert!(retry.body.get("previous_response_id").is_none());
                let input = retry.body["input"].as_array().unwrap();
                assert!(input.iter().any(|i| i["call_id"] == "b"
                    && i["output"].to_string().contains("must not finish normally")));
                assert!(input.iter().any(
                    |i| i["call_id"] == "c" && i["output"].to_string().contains("Not executed")
                ));
                retry.reply.send(completed(json!([]))).unwrap();
            }
            "context-limit" => stream
                .reply
                .send(format!(
                    "{}\n\n",
                    json!({"type":"error","error":{"code":"context_length_exceeded"}})
                ))
                .unwrap(),
            "stop" => f.h.stop(&f.c.id),
            "stop-after-completion" => {
                // Capture the very first completion save, before any subsequent item save
                // can hide a checkpoint that recorded usage but omitted known output.
                f.h.store
                    .db
                    .foreground()
                    .execute_batch(
                        "CREATE TABLE completion_checkpoint(metadata TEXT);
                    CREATE TRIGGER capture_completion AFTER UPDATE ON sessions
                    WHEN json_extract(NEW.metadata, '$.usage.total_output') = 11
                        AND NOT EXISTS (SELECT 1 FROM completion_checkpoint)
                    BEGIN INSERT INTO completion_checkpoint VALUES (NEW.metadata); END;",
                    )
                    .unwrap();
                let reasoning = json!({"type":"reasoning","id":"late-reasoning","summary":[],"encrypted_content":"opaque-final-only-context"});
                stream
                    .reply
                    .send(completed(json!([a, b, c, reasoning])))
                    .unwrap();
                until(f.c.checkpoints.subscribe(), || {
                    f.saved().usage.total_output == 11
                })
                .await;
                let metadata: String =
                    f.h.store
                        .db
                        .foreground()
                        .query_row("SELECT metadata FROM completion_checkpoint", [], |row| {
                            row.get(0)
                        })
                        .unwrap();
                let checkpoint: Session = serde_json::from_str(&metadata).unwrap();
                assert_eq!(
                    checkpoint.in_progress_response.unwrap().items[&3],
                    reasoning
                );
                f.h.stop(&f.c.id);
            }
            "changed-call" => {
                let mut changed = a;
                changed["input"] = json!("text('different call')");
                stream
                    .reply
                    .send(completed(json!([changed, b, c])))
                    .unwrap();
            }
            _ => unreachable!(),
        }
        f.settled().await;
        assert_eq!(
            std::fs::read_to_string(f.dir.path().join("effects")).unwrap(),
            "once\n"
        );
        assert!(!f.dir.path().join("forbidden").exists());
        assert!(
            f.requests.try_recv().is_err(),
            "failed response must not be retried or compacted from a stale snapshot"
        );
        assert_eq!(result(&f.saved(), "a").unwrap(), expected);
        assert!(
            result(&f.saved(), "b")
                .unwrap()
                .contains("partial recovery information")
        );
        assert!(matches!(&f.saved().entries.by_id("b").unwrap().kind,
            EntryKind::Tool { media, failed, .. } if media.len() == 1 && *failed == (failure != "disconnect")));
        assert!(f.saved().in_progress_response.is_none());
        assert_eq!(
            f.saved().needs_attention,
            !matches!(failure, "stop" | "stop-after-completion" | "disconnect")
        );
        if failure == "stop-after-completion" {
            assert_eq!(
                f.saved().usage.total_output,
                11,
                "completed response usage survives cancellation while tools are active"
            );
        }

        // Reproduce an actual restart checkpoint, not just a gracefully failed turn.
        if failure == "disconnect" {
            f.h.store.save_session(&crash_checkpoint).unwrap();
        }
        let recovered = Harness::with_provider(
            f.h.store.clone(),
            vec![],
            Provider::fixture(f.h.store.clone(), f.endpoint.clone()),
        )
        .unwrap();
        let restored = recovered.load(&f.c.id).unwrap();
        let state = restored.snapshot();
        assert!(state.in_progress_response.is_none());
        assert_eq!(result(&state, "a").unwrap(), expected);
        for id in ["a", "b", "c"] {
            assert_eq!(
                state
                    .input
                    .iter()
                    .filter(|item| item["call_id"] == id && item.get("output").is_some())
                    .count(),
                1
            );
        }
        assert!(!state.input.iter().any(|item| item["id"] == "partial"));
        recovered.start(&restored.id, Settings::default()).unwrap();
        f.request().await.reply.send(completed(json!([]))).unwrap();
        until(recovered.subscribe(), || !restored.is_turn_active()).await;
        assert_eq!(
            std::fs::read_to_string(f.dir.path().join("effects")).unwrap(),
            "once\n"
        );
        assert!(!f.dir.path().join("forbidden").exists());
    }
}

#[tokio::test]
async fn failed_response_checkpoint_retries_activity_once_and_notifies_only_on_commit() {
    let mut f = Fixture::new().await;
    let mut changes = f.h.store.subscribe_activity();
    let request = f.request().await;
    sqlite::fail_writes(
        &f.h.store.db.foreground(),
        "response_activity",
        "activity disk failure",
    );
    request.reply.send(completed(json!([]))).unwrap();
    until(f.h.subscribe(), || !f.c.is_turn_active()).await;
    assert!(f.c.snapshot().needs_attention);
    assert_eq!(f.h.store.activity_summary().unwrap().tokens[0].output, 0);
    assert!(!changes.has_changed().unwrap());

    sqlite::allow_writes(&f.h.store.db.foreground(), "response_activity");
    f.h.flush().unwrap();
    assert!(changes.has_changed().unwrap());
    changes.borrow_and_update();
    f.h.flush().unwrap();
    assert!(!changes.has_changed().unwrap());
    assert_eq!(f.h.store.activity_summary().unwrap().tokens[0].output, 11);
}

#[tokio::test]
async fn failed_tool_start_commit_rolls_back_without_dispatch() {
    let mut f = Fixture::new().await;
    let stream = f.request().await;
    // The raw call can commit. Writing its transcript entry succeeds too, but
    // the deferred constraint rejects COMMIT (including the terminal save).
    f.h.store.db.foreground().execute_batch("
        CREATE TABLE commit_guard (missing TEXT REFERENCES sessions(id) DEFERRABLE INITIALLY DEFERRED);
        CREATE TRIGGER reject_start AFTER INSERT ON entries WHEN json_extract(NEW.data,'$.id')='guarded'
        BEGIN INSERT INTO commit_guard VALUES ('absent'); END;
    ").unwrap();
    let call = call("guarded", "store('dispatched', true);");
    stream.reply.send(done(0, &call)).unwrap();
    until(f.h.subscribe(), || !f.c.is_turn_active()).await;

    let durable = f.saved();
    assert_eq!(durable.in_progress_response.unwrap().items[&0], call);
    assert!(durable.entries.by_id("guarded").is_none());
    assert!(f.c.snapshot().needs_attention);

    f.h.store
        .db
        .foreground()
        .execute_batch("DROP TRIGGER reject_start")
        .unwrap();
    f.h.flush().unwrap();
    let saved = f.saved();
    assert!(saved.in_progress_response.is_none());
    assert!(matches!(
        saved.entries.by_id("guarded").unwrap().kind,
        EntryKind::Tool {
            complete: true,
            failed: true,
            ..
        }
    ));
    let c = f.c.clone();
    let check = tokio::task::spawn_blocking(move || {
        c.code.exec(
            "text(load('dispatched') === true ? 'ran' : 'skipped');",
            "check",
            &CancellationToken::new(),
        )
    })
    .await
    .unwrap()
    .unwrap();
    assert!(check.contains("skipped"));
}

#[tokio::test]
async fn storage_failures_prevent_dispatch_and_retain_completed_results_for_save_retry() {
    for fail_after_start in [false, true] {
        let mut f = Fixture::new().await;
        let stream = f.request().await;
        let a = if fail_after_start {
            call(
                "a",
                &format!(
                    "// @exec: {{\"yield_time_ms\":300000}}\nnotify('started'); {HOLD} text('result retained despite storage failure');"
                ),
            )
        } else {
            call(
                "a",
                "text(await tools.exec_command({cmd:'touch forbidden',login:false}));",
            )
        };
        if fail_after_start {
            stream.reply.send(done(0, &a)).unwrap();
            until(f.c.checkpoints.subscribe(), || {
                !f.saved().pending_tool_outputs.is_empty()
            })
            .await;
        }
        sqlite::fail_writes(
            &f.h.store.db.foreground(),
            "sessions",
            "injected disk failure",
        );
        if fail_after_start {
            f.release_cell().await;
        } else {
            stream.reply.send(done(0, &a)).unwrap();
        }
        until(f.h.subscribe(), || !f.c.is_turn_active()).await;
        assert!(!f.dir.path().join("forbidden").exists());
        let state = f.c.snapshot();
        assert!(state.needs_attention);
        if fail_after_start {
            assert!(
                result(&state, "a")
                    .unwrap()
                    .contains("result retained despite storage failure")
            );
        } else {
            assert!(
                state.entries.by_id("a").is_none(),
                "failed call persistence must precede execution"
            );
        }
        sqlite::allow_writes(&f.h.store.db.foreground(), "sessions");
        f.h.flush().unwrap();
        assert!(f.saved().in_progress_response.is_none());
        if fail_after_start {
            assert!(f.saved().input.iter().any(|item| item["call_id"] == "a"
                && item["output"].as_str().is_some_and(|output| {
                    output.contains("result retained despite storage failure")
                })));
        }
    }
}

#[tokio::test]
async fn failed_transcript_checkpoint_does_not_leave_a_phantom_running_cell() {
    let mut f = Fixture::new().await;
    let stream = f.request().await;
    // The raw provider item can be saved; fail only when the tool row is checkpointed.
    sqlite::fail_writes(
        &f.h.store.db.foreground(),
        "entries",
        "cannot save tool row",
    );
    let a = call(
        "a",
        "await tools.exec_command({cmd:'touch forbidden',login:false});",
    );
    stream.reply.send(done(0, &a)).unwrap();
    until(f.h.subscribe(), || !f.c.is_turn_active()).await;
    sqlite::allow_writes(&f.h.store.db.foreground(), "entries");
    f.h.flush().unwrap();
    assert!(matches!(
        f.saved().entries.by_id("a").unwrap().kind,
        EntryKind::Tool {
            complete: true,
            failed: true,
            command_status: None,
            ..
        }
    ));
    assert!(!f.dir.path().join("forbidden").exists());
}

#[tokio::test]
async fn dropped_partial_output_retries_from_history_until_stopped_or_exhausted() {
    for stop in [true, false] {
        let (tx, mut steps) = tokio::sync::mpsc::unbounded_channel();
        let mut f = Fixture::with_clock(crate::test_support::FixtureClock(Some(tx))).await;
        let first = f.request().await;
        let original = first.body["input"].clone();
        first.reply.send(json!({"type":"response.output_text.delta","item_id":"partial","delta":"unfinished sentence"}).to_string()).unwrap();
        drop(first);
        until(f.c.checkpoints.subscribe(), || {
            f.saved()
                .entries
                .iter()
                .any(|e| e.text.contains("Reconnecting from saved progress"))
        })
        .await;
        let (delay, advance) = steps.recv().await.unwrap();
        assert_eq!(delay, Duration::from_secs(1));
        if stop {
            f.h.stop(&f.c.id);
        } else {
            advance.send(()).unwrap();
            for attempt in 0..MAX_RECOVERIES {
                if attempt > 0 {
                    let (delay, advance) = steps.recv().await.unwrap();
                    assert_eq!(delay, Duration::from_secs(1 << attempt));
                    advance.send(()).unwrap();
                }
                let retry = f.request().await;
                assert_eq!(retry.body["input"], original);
                assert!(retry.body.get("previous_response_id").is_none());
                drop(retry);
            }
        }
        until(f.h.subscribe(), || !f.c.is_turn_active()).await;
        assert!(f.requests.try_recv().is_err());
        let saved = f.saved();
        assert_eq!(saved.needs_attention, !stop);
        assert!(
            saved
                .entries
                .iter()
                .any(|e| matches!(e.kind, EntryKind::Notice)
                    && e.text.contains("unfinished sentence"))
        );
        assert_eq!(
            saved
                .entries
                .iter()
                .filter(|e| e.text.contains("exhausted"))
                .count(),
            usize::from(!stop)
        );
    }
}

/// Group makespan, not model latency: the peer replies immediately over loopback.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "offline release timing probe; run alone on the target filesystem"]
async fn local_turn_benchmark() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = crate::test_support::authenticated_store(dir.path().join("state"));
    let (tx, timings) = std::sync::mpsc::channel();
    store.save_trace = Some(tx);
    let (endpoint, mut requests, server) = streaming_server().await;
    let h =
        Harness::with_provider(store.clone(), vec![], Provider::fixture(store, endpoint)).unwrap();
    let source = call("audit-call", "text(42)");
    let first = json!({"type":"response.completed","response":{"id":"audit-response","status":"completed","output":[source]}}).to_string();
    let piece = "local stream λ ";
    let answer = piece.repeat(64);
    let delta = json!({"type":"response.output_text.delta","item_id":"answer","delta":piece});
    let final_batch = format!("{delta}\n").repeat(64)
        + &completed(json!([{
            "type":"message","role":"assistant","id":"answer","content":[{"type":"output_text","text":answer}]
        }]));
    for sample in 0..4 {
        for n in [1, 8] {
            let conversations: Vec<_> = (0..n)
                .map(|_| {
                    let mut session = Session::new(dir.path().into(), &Settings::default());
                    session.rename("Local benchmark".into());
                    session.accept("Run an offline tool".into());
                    h.insert(session)
                })
                .collect();
            let start = std::time::Instant::now();
            for c in &conversations {
                h.start(&c.id, Settings::default()).unwrap();
            }
            let mut chained = 0;
            {
                for _ in 0..2 * n {
                    let request = requests.recv().await.unwrap();
                    let reply = if request.body["previous_response_id"] == "audit-response" {
                        chained += 1;
                        assert!(
                            request.body["input"].as_array().unwrap().iter().any(
                                |item| item["call_id"] == "audit-call"
                                    && item["output"]
                                        .as_str()
                                        .is_some_and(|text| text.contains("42"))
                            )
                        );
                        &final_batch
                    } else {
                        &first
                    };
                    request.reply.send(reply.clone()).unwrap();
                }
                until(h.subscribe(), || {
                    conversations.iter().all(|c| !c.is_turn_active())
                })
                .await;
            };
            let elapsed = start.elapsed();
            assert_eq!(chained, n);
            for (id, timing) in timings.try_iter() {
                use crate::test_support::SaveTiming;
                let turn = conversations.iter().position(|c| c.id == id).unwrap();
                match timing {
                    SaveTiming::WorkerQueue(wait) => println!(
                        "SAVE sample={sample} conversations={n} turn={turn} worker_queue_us={:.3}",
                        wait.as_secs_f64() * 1e6
                    ),
                    SaveTiming::Database { wait, body, commit } => println!(
                        "TX sample={sample} conversations={n} turn={turn} db_wait_us={:.3} body_us={:.3} commit_us={:.3}",
                        wait.as_secs_f64() * 1e6,
                        body.as_secs_f64() * 1e6,
                        commit.as_secs_f64() * 1e6
                    ),
                }
            }
            for c in conversations {
                let persisted = h.store.load_session(&c.id).unwrap();
                assert_eq!(persisted.entries.by_id("answer").unwrap().text, answer);
            }
            println!(
                "TURN sample={sample} conversations={n} group_ms={:.3}",
                elapsed.as_secs_f64() * 1000.
            );
        }
    }
    server.abort();
}

#[tokio::test]
async fn restart_during_stop_does_not_hold_admission_waiting_for_final_save() {
    for stop_again in [false, true] {
        let mut f = Fixture::new().await;
        let _old_request = f.request().await;
        std::thread::scope(|scope| {
            let disk = f.c.persisted.foreground();
            f.h.stop(&f.c.id);
            let (started, result) = std::sync::mpsc::channel();
            let h = &f.h;
            let id = &f.c.id;
            scope.spawn(move || started.send(h.start(id, Settings::default())).unwrap());
            let admitted = result.recv();
            if admitted.is_ok() && stop_again {
                h.stop(id);
            }
            drop(disk);
            admitted
                .expect("start should reserve, not wait for terminal persistence")
                .unwrap();
        });
        if !stop_again {
            f.request().await.reply.send(completed(json!([]))).unwrap();
        }
        f.settled().await;
        assert!(
            f.requests.try_recv().is_err(),
            "Stop must cancel an armed restart"
        );
    }
}

#[tokio::test]
async fn panel_stop_wait_leaves_yielded_cell_and_its_unread_output_intact() {
    use crate::code_mode::ToolStop;
    let mut f = Fixture::new().await;
    let stream = f.request().await;
    let owner = call(
        "owner",
        &format!(
            "await yield_control(); {HOLD} text('unread after yield'); notify('buffered'); await new Promise(() => {{}});"
        ),
    );
    stream.reply.send(done(0, &owner)).unwrap();
    until(f.c.checkpoints.subscribe(), || {
        result(&f.saved(), "owner").is_some()
    })
    .await;
    let original = result(&f.saved(), "owner").unwrap();
    let session = f.saved();
    let EntryKind::Tool {
        cell_id: Some(cell),
        ..
    } = &session.entries.by_id("owner").unwrap().kind
    else {
        panic!("yielded cell")
    };
    let wait = |id: &str| {
        json!({"type":"function_call", "id":format!("item-{id}"), "call_id":id, "name":"wait",
        "arguments": json!({"cell_id": cell, "yield_time_ms":300000}).to_string(), "status":"completed"})
    };
    f.release_cell().await;
    until(f.h.subscribe(), || {
        f.c.snapshot()
            .pending_tool_outputs
            .iter()
            .any(|v| v["output"] == "buffered")
    })
    .await;
    let first = wait("just-waiting");
    stream.reply.send(done(1, &first)).unwrap();
    until(f.h.subscribe(), || {
        f.c.tool_stop_state("just-waiting") == Some(ToolStop::Available)
    })
    .await;
    f.c.stop_tool("just-waiting");
    until(f.c.checkpoints.subscribe(), || {
        result(&f.saved(), "just-waiting").is_some()
    })
    .await;
    assert!(result(&f.saved(), "just-waiting").unwrap().contains(cell));
    assert_eq!(f.c.tool_stop_state("owner"), Some(ToolStop::Available));
    f.c.stop_tool("owner");
    until(f.h.subscribe(), || f.c.tool_stop_state("owner").is_none()).await;
    until(f.c.checkpoints.subscribe(), || {
        matches!(
            f.saved().entries.by_id("owner").unwrap().kind,
            EntryKind::Tool {
                command_status: Some(crate::shell::CommandStatus::Interrupted),
                ..
            }
        )
    })
    .await;
    let collect = wait("collect");
    stream
        .reply
        .send(completed(json!([owner, first, collect])))
        .unwrap();
    f.finish().await;
    assert_eq!(result(&f.saved(), "owner").unwrap(), original);
    let last = result(&f.saved(), "collect").unwrap();
    assert!(
        last.contains("unread after yield") && last.contains("terminated"),
        "{last}"
    );
}

#[tokio::test]
async fn panel_stop_shell_poll_then_yielded_command_preserves_output_and_sibling() {
    use crate::{code_mode::ToolStop, shell::CommandStatus};
    let mut f = Fixture::new().await;
    let stream = f.request().await;
    for name in ["go", "ready", "release", "hold"] {
        crate::test_support::fifo(&f.dir.path().join(name));
    }
    let outer = call(
        "outer",
        r#"
const cmd = await tools.exec_command({cmd:"cat go >/dev/null; printf 'unread bytes'; printf x >ready; cat hold >/dev/null",login:false,yield_time_ms:0});
const id = Number(cmd.match(/session ID (\d+)/)[1]);
const [poll,sibling] = await Promise.allSettled([
    tools.write_stdin({session_id:id, yield_time_ms:300000}),
    tools.exec_command({cmd:"cat release >/dev/null; printf 'sibling finished'",login:false,yield_time_ms:300000})
]);
text(String(poll.reason)); text(sibling.value);
text(await tools.write_stdin({session_id:id,yield_time_ms:300000}));
"#,
    );
    stream.reply.send(done(0, &outer)).unwrap();
    until(f.c.checkpoints.subscribe(), || {
        f.saved()
            .entries
            .iter()
            .filter(|entry| {
                matches!(
                    &entry.kind,
                    EntryKind::Tool {
                        parent: Some(_),
                        ..
                    }
                )
            })
            .count()
            == 3
    })
    .await;
    let session = f.saved();
    let entry = |name: &str, needle: &str| {
        session.entries.iter().find(|e| matches!(&e.kind, EntryKind::Tool {name:n, input,..} if n == name && input.contains(needle))).unwrap().id.clone()
    };
    let command = entry("exec_command", "unread bytes");
    let poll = entry("write_stdin", "session_id");
    let sibling = entry("exec_command", "sibling finished");
    let original = result(&session, &command).unwrap();
    std::fs::write(f.dir.path().join("go"), "").unwrap();
    assert_eq!(std::fs::read(f.dir.path().join("ready")).unwrap(), b"x");
    f.c.stop_tool(&poll);
    until(f.c.checkpoints.subscribe(), || {
        result(&f.saved(), &poll).is_some()
    })
    .await;
    assert!(matches!(
        &f.saved().entries.by_id(&poll).unwrap().kind,
        EntryKind::Tool { failed: true, .. }
    ));
    assert_eq!(f.c.tool_stop_state(&command), Some(ToolStop::Available));
    f.c.stop_tool(&command);
    until(f.c.checkpoints.subscribe(), || {
        matches!(
            &f.saved().entries.by_id(&command).unwrap().kind,
            EntryKind::Tool {
                command_status: Some(CommandStatus::Interrupted),
                ..
            }
        )
    })
    .await;
    assert_eq!(result(&f.saved(), &command).unwrap(), original);
    assert_eq!(f.c.tool_stop_state(&sibling), Some(ToolStop::Available));
    std::fs::write(f.dir.path().join("release"), "").unwrap();
    stream.reply.send(completed(json!([outer]))).unwrap();
    f.finish().await;
    let out = result(&f.saved(), "outer").unwrap();
    assert!(
        out.contains("sibling finished") && out.contains("unread bytes"),
        "{out}"
    );
    assert_eq!(f.c.tool_stop_state(&command), None);
}
