use super::*;

#[test]
fn tool_dots_share_status_style_and_track_command_processes() {
    assert_eq!(
        activity::tool_status(false, false, None),
        CommandStatus::Running
    );
    assert_eq!(
        activity::tool_status(true, false, None),
        CommandStatus::Succeeded
    );
    assert_eq!(
        activity::tool_status(true, true, None),
        CommandStatus::Failed
    );
    for command in [
        CommandStatus::Running,
        CommandStatus::Succeeded,
        CommandStatus::Failed,
        CommandStatus::Interrupted,
    ] {
        assert_eq!(activity::tool_status(true, false, Some(command)), command);
    }
}

#[tokio::test]
async fn formatted_tool_copy_and_raw_disclosure_survive_viewport_eviction() {
    let mut app = app();
    let path = app.smoke_dir.clone().unwrap();
    stored_session(&mut app, path).await;
    let id = app.selected.clone().unwrap();
    let h = app.harness.as_ref().unwrap().clone();
    let input = r#"{ "cmd": "printf 'λ\n'", "workdir": "/tmp/a b" }"#;
    let output = "  result β\tend\r\n";
    let after = "After the tool.";
    h.edit(&id, |s| {
        s.entries = vec![
            Entry {
                id: "formatted-tool".into(),
                text: String::new(),
                kind: EntryKind::Tool {
                    name: "exec_command".into(),
                    input: input.into(),
                    output: output.into(),
                    complete: true,
                    failed: false,
                    command_status: None,
                    cell_id: None,
                    parent: Some("outer-call".into()),
                    media: vec![],
                    web: None,
                },
            },
            Entry::new(EntryKind::Reply { final_at: None }, after),
        ]
        .into();
    })
    .unwrap();
    dispatch(&mut app, Message::Changed).await;
    dispatch(&mut app, Message::ToggleEntry("formatted-tool".into())).await;
    for raw in [false, true, false] {
        if app.details.raw_tool_inputs.contains("formatted-tool") != raw {
            dispatch(&mut app, Message::ToggleToolRaw("formatted-tool".into())).await;
            assert!(
                app.chat_selection.borrow().range().is_none(),
                "format changes invalidate old byte positions"
            );
        }
        assert_eq!(entry_text(&app, 0).contains("outer-call"), raw);
        app.transcript.viewport = 1.;
        app.transcript.measure(ActivityRole::Entry.at(1), 2000.);
        app.transcript.end();
        app.prepare_visible();
        assert!(!app.outputs.contains_key("formatted-tool"));
        {
            let mut selection = app.chat_selection.borrow_mut();
            selection.anchor = Some(Position {
                entry: 0,
                block: 0,
                byte: 0,
            });
            selection.focus = Some(Position {
                entry: 1,
                block: 0,
                byte: after.len(),
            });
        }
        let copied = copied_text(app.update_inner(Message::CopySelection)).await;
        assert!(copied.contains("printf 'λ\n'"));
        assert!(copied.contains("workdir") && copied.contains("/tmp/a b"));
        assert!(copied.contains(output));
        assert_eq!(copied.contains("outer-call"), raw);
        assert!(copied.contains(after));
        assert_eq!(copied.contains(input), raw);
    }
    let menu = Message::TextMenu(
        text_menu::Target::Chat {
            entry: 0,
            selected: true,
            link: None,
            part: None,
        },
        iced::Point::ORIGIN,
    );
    dispatch(&mut app, menu.clone()).await;
    let selection = copied_text(app.update(Message::TextAction(text_menu::Action::Copy))).await;
    assert_eq!(
        selection,
        copied_text(app.update(Message::CopySelection)).await
    );
    dispatch(&mut app, menu).await;
    assert_eq!(
        copied_text(app.update(Message::TextAction(text_menu::Action::CopyOutput))).await,
        output
    );
    let saved = h.store.load_session(&id).unwrap();
    assert!(
        matches!(&saved.entries[0].kind, EntryKind::Tool { input: original, output: result, .. } if original == input && result == output)
    );
}

#[tokio::test]
async fn activity_expansion_streaming_selection_and_details_preserve_source_entries() {
    let mut app = app();
    let path = app.smoke_dir.clone().unwrap();
    stored_session(&mut app, path).await;
    let id = app.selected.clone().unwrap();
    let h = app.harness.as_ref().unwrap().clone();
    h.edit(&id, |s| {
        s.entries = vec![
            Entry {
                id: "r1".into(),
                kind: EntryKind::Reasoning,
                text: "**First title**\n\nFirst full body λ".into(),
            },
            Entry {
                id: "r2".into(),
                kind: EntryKind::Reasoning,
                text: "**Second title**\n\nSecond full body β".into(),
            },
            Entry {
                id: "outer".into(),
                text: String::new(),
                kind: EntryKind::Tool {
                    name: "exec".into(),
                    input: "await tools.exec_command({cmd:'exit 7'})".into(),
                    output: "Script completed".into(),
                    complete: true,
                    failed: false,
                    command_status: None,
                    cell_id: None,
                    parent: None,
                    media: vec![],
                    web: None,
                },
            },
            Entry {
                id: "shell".into(),
                text: String::new(),
                kind: EntryKind::Tool {
                    name: "exec_command".into(),
                    input: r#"{"cmd":"exit 7"}"#.into(),
                    output: String::new(),
                    complete: false,
                    failed: false,
                    command_status: None,
                    cell_id: None,
                    parent: Some("outer".into()),
                    media: vec![],
                    web: None,
                },
            },
            Entry::new(
                EntryKind::Reply { final_at: None },
                "I will examine the result.",
            ),
        ]
        .into();
    })
    .unwrap();
    dispatch(&mut app, Message::Changed).await;
    let collapsed = chat_text(&app);
    assert!(collapsed.contains("I will examine the result."));
    assert!(!collapsed.contains("First full body λ") && !collapsed.contains("Second full body β"));
    dispatch(&mut app, Message::ToggleGroup("r1".into())).await;
    dispatch(&mut app, Message::ToggleEntry("r1".into())).await;
    let expanded = chat_text(&app);
    assert!(expanded.contains("First full body λ") && expanded.contains("Second full body β"));
    assert!(
        !expanded.contains("await tools.exec_command"),
        "successful wrapper is secondary"
    );
    {
        let mut selection = app.chat_selection.borrow_mut();
        selection.anchor = Some(Position {
            entry: 0,
            block: 0,
            byte: 0,
        });
        selection.focus = Some(Position {
            entry: 1,
            block: 1,
            byte: "Second full body β".len(),
        });
    }
    let copied = copied_text(app.update_inner(Message::CopySelection)).await;
    assert!(copied.contains("First full body λ") && copied.contains("Second full body β"));
    dispatch(&mut app, Message::ToggleEntry("shell".into())).await;
    assert!(chat_text(&app).contains("Waiting for output"));
    h.edit(&id, |s| {
        if let EntryKind::Tool {
            output,
            complete,
            failed,
            ..
        } = &mut s.entries[3].kind
        {
            *output = "Process exited with code 7\ncomplete output β".into();
            *complete = true;
            *failed = true;
        }
    })
    .unwrap();
    dispatch(&mut app, Message::Changed).await;
    assert!(
        chat_text(&app).contains("complete output β"),
        "streaming must preserve expanded details"
    );
    assert_eq!(app.activity.block(0).unwrap().summary.failed, 1);
    dispatch(&mut app, Message::ToggleExecution("r1".into())).await;
    assert!(chat_text(&app).contains("await tools.exec_command"));
    dispatch(&mut app, Message::ToggleGroup("r1".into())).await;
    let collapsed = chat_text(&app);
    assert!(!collapsed.contains("First full body λ") && !collapsed.contains("complete output β"));
    assert!(collapsed.contains("I will examine the result."));
    assert!(app.outputs.is_empty());
    assert!(app.chat_selection.borrow().range().is_none());
    dispatch(&mut app, Message::ToggleGroup("r1".into())).await;
    assert!(
        chat_text(&app).contains("complete output β"),
        "manual detail state survives group collapse"
    );
    let saved = h.store.load_session(&id).unwrap();
    assert_eq!(saved.entries.len(), 5);
    assert!(
        matches!(&saved.entries[3].kind, EntryKind::Tool { failed: true, parent: Some(parent), output, .. } if parent == "outer" && output.ends_with("complete output β"))
    );
}

#[tokio::test]
async fn reasoning_drop_details_are_visible_and_copyable_only_when_expanded() {
    let mut app = app();
    let path = app.smoke_dir.clone().unwrap();
    stored_session(&mut app, path).await;
    let summary = "Fixture summary";
    let notice = Entry::new(
        EntryKind::ReasoningDrops {
            items: vec![radar_core::store::ReasoningDrop {
                id: Some("rs_detail".into()),
                reason: Some("prefix_mismatch".into()),
            }],
        },
        summary,
    );
    let id = notice.id.clone();
    app.harness
        .as_ref()
        .unwrap()
        .edit(app.selected.as_ref().unwrap(), |s| {
            s.entries = vec![
                Entry::new(EntryKind::Reasoning, "prior reasoning"),
                notice,
                Entry::new(EntryKind::Reply { final_at: None }, "Done"),
            ]
            .into();
        })
        .unwrap();
    dispatch(&mut app, Message::Changed).await;

    for expanded in [false, true, false] {
        let visible = chat_text(&app);
        assert!(visible.contains(summary));
        assert_eq!(visible.contains("rs_detail"), expanded);
        assert_eq!(visible.contains("prefix_mismatch"), expanded);
        assert!(app.details.groups.is_empty());
        {
            let mut selection = app.chat_selection.borrow_mut();
            selection.anchor = Some(Position {
                entry: 1,
                block: 0,
                byte: 0,
            });
            selection.focus = Some(Position {
                entry: 2,
                block: 0,
                byte: 4,
            });
        }
        let copied = copied_text(app.update_inner(Message::CopySelection)).await;
        assert!(copied.contains(summary));
        assert!(copied.contains("Done"));
        assert_eq!(copied.contains("rs_detail"), expanded);
        assert_eq!(copied.contains("prefix_mismatch"), expanded);
        dispatch(&mut app, Message::ToggleEntry(id.clone())).await;
    }
}
