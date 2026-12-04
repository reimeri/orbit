use super::*;

#[tokio::test]
async fn delayed_harness_changes_refresh_only_live_parts_of_a_smoke_frame() {
    let mut app = app();
    let root = app.smoke_dir.clone().unwrap();
    stored_session(&mut app, root.clone()).await;
    let owner = app.selected.clone().unwrap();
    let harness = app.harness.as_ref().unwrap().clone();
    // The capture index is for sequencing screenshots, not choosing a data source.
    app.smoke_stage = usize::MAX;

    harness
        .edit(&owner, |s| s.title = "Live edit".into())
        .unwrap();
    let request = r#"{"questions":[{"id":"q","kind":"text","question":"Which project?"}]}"#;
    harness
        .edit(&owner, |s| {
            smoke::post_fixture_question(s, "real-ask", request)
        })
        .unwrap();
    app.stage_smoke_questionnaire(orbit_core::questionnaire::Request::parse(request).unwrap());
    let question = app.active_questionnaire.clone().unwrap();
    dispatch(&mut app, Message::Changed).await;
    assert_eq!(app.active_questionnaire.as_ref(), Some(&question));
    assert!(app.questionnaires.contains_key(&question));
    assert_eq!(app.current().unwrap().title, "Live edit");

    let fixture = Session::new(root, &app.catalog.settings);
    let fixture_id = fixture.id.clone();
    app.stage_smoke_transcript(fixture);
    harness
        .edit(&owner, |s| s.title = "New sidebar title".into())
        .unwrap();
    dispatch(&mut app, Message::Changed).await;
    assert_eq!(app.current().unwrap().id, fixture_id);
    assert!(
        app.sessions
            .iter()
            .any(|s| s.id == owner && s.title == "New sidebar title")
    );

    dispatch(&mut app, Message::Select(owner.clone())).await;
    assert_eq!(app.current().unwrap().id, owner);
    assert_eq!(app.current().unwrap().title, "New sidebar title");
    assert_eq!(app.active_questionnaire.as_deref(), Some("real-ask"));
    assert!(!app.questionnaires.contains_key(&question));
}

#[tokio::test]
async fn window_subscription_ignores_motion_and_redraws() {
    use iced::futures::{StreamExt, stream};
    use iced_runtime::futures::subscription;
    let events = [
        iced::Event::Mouse(mouse::Event::CursorMoved {
            position: iced::Point::new(125., 77.),
        }),
        iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        iced::Event::Window(window::Event::RedrawRequested(std::time::Instant::now())),
        iced::Event::Window(window::Event::CloseRequested),
    ];
    let mut messages = Vec::new();
    for recipe in subscription::into_recipes(window_events()) {
        let input = stream::iter(
            events
                .clone()
                .map(|event| subscription::Event::Interaction {
                    window: window::Id::unique(),
                    event,
                    status: iced::event::Status::Ignored,
                }),
        )
        .boxed();
        messages.extend(recipe.stream(input).collect::<Vec<_>>().await);
    }
    assert!(matches!(
        messages.as_slice(),
        [Message::Event(iced::Event::Window(
            window::Event::CloseRequested
        ))]
    ));
}

#[tokio::test]
async fn escape_dismisses_ui_before_stopping_only_the_selected_running_agent() {
    let mut app = app();
    let path = app.smoke_dir.clone().unwrap();
    stored_session(&mut app, path.clone()).await;
    let h = app.harness.as_ref().unwrap();
    let selected = h.get(app.selected.as_ref().unwrap()).unwrap();
    let other = h.insert(Session::new(path, &app.catalog.settings));
    let escape = Message::Event(iced::Event::Keyboard(keyboard::Event::KeyPressed {
        key: keyboard::Key::Named(keyboard::key::Named::Escape),
        modified_key: keyboard::Key::Named(keyboard::key::Named::Escape),
        physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Escape),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::empty(),
        text: None,
        repeat: false,
    }));
    let idle_status = selected.status();
    dispatch(&mut app, escape.clone()).await;
    assert_eq!(selected.status(), idle_status);

    selected.running.store(true, Ordering::Release);
    other.running.store(true, Ordering::Release);
    app.right_panel = Some(RightPanel::Settings);
    dispatch(&mut app, Message::ToggleSearch).await;
    dispatch(&mut app, Message::Search("no matches".into())).await;
    app.modal = Some(Modal::AddProject);
    app.context_menu = Some(ContextMenu::At(
        MenuTarget::Session(other.id.clone()),
        iced::Point::ORIGIN,
    ));
    dispatch(&mut app, escape.clone()).await;
    assert!(app.context_menu.is_none());
    assert!(app.modal.is_some());
    assert!(app.right_panel == Some(RightPanel::Settings));
    assert_eq!(selected.status(), idle_status);
    dispatch(&mut app, escape.clone()).await;
    assert!(app.modal.is_none());
    assert!(app.search_active);
    assert!(app.right_panel == Some(RightPanel::Settings));
    assert_eq!(selected.status(), idle_status);
    dispatch(&mut app, escape.clone()).await;
    assert!(!app.search_active);
    assert!(app.search.is_empty());
    assert!(app.right_panel == Some(RightPanel::Settings));
    assert_eq!(selected.status(), idle_status);
    dispatch(&mut app, escape.clone()).await;
    assert!(app.right_panel != Some(RightPanel::Settings));
    assert_eq!(selected.status(), idle_status);
    app.right_panel = Some(RightPanel::Browser);
    dispatch(&mut app, escape.clone()).await;
    assert!(app.right_panel != Some(RightPanel::Browser));
    assert_eq!(
        selected.status(),
        idle_status,
        "hiding the browser must not stop the turn"
    );
    let other_status = other.status();
    // Hold an earlier session job open. Both stop controls must return to
    // the event loop without overtaking it or disabling unrelated input.
    for (message, target) in [
        (escape, &selected),
        (Message::StopAgent(other.id.clone()), &other),
    ] {
        let (release, gate) = std::sync::mpsc::channel();
        let barrier = app.io.run_in([Lane::Family(target.id.clone())], move || {
            gate.recv().expect("UI stayed responsive");
            Message::External(Ok(()))
        });
        let status = target.status();
        let stop = app.update(message);
        let was_open = app.search_active;
        dispatch(&mut app, Message::ToggleSearch).await;
        assert_ne!(app.search_active, was_open);
        assert_eq!(target.status(), status, "Stop overtook an earlier job");
        release.send(()).unwrap();
        drain(&mut app, Task::batch([barrier, stop])).await;
        assert_eq!(target.status(), ConversationStatus::Stopping);
        if target.id == selected.id {
            assert_eq!(other.status(), other_status);
        }
    }
    selected.running.store(false, Ordering::Release);
    other.running.store(false, Ordering::Release);
}

#[tokio::test]
async fn pending_transitions_block_stale_edits_autosaves_and_measurements() {
    let mut app = app();
    let path = app.smoke_dir.clone().unwrap();
    stored_session(&mut app, path.clone()).await;
    let first = app.selected.clone().unwrap();
    dispatch(
        &mut app,
        Message::Editor(text_editor::Action::Edit(text_editor::Edit::Insert('a'))),
    )
    .await;
    let mut renderer = header_renderer();
    let mut animating = |app: &App| {
        let mut ui = iced_runtime::UserInterface::build(
            app.center(),
            Size::new(800., 600.),
            Default::default(),
            &mut renderer,
        );
        let (state, _) = ui.update(
            &[iced::Event::Window(window::Event::RedrawRequested(
                std::time::Instant::now(),
            ))],
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut vec![],
        );
        matches!(
            state,
            iced_runtime::user_interface::State::Updated {
                redraw_request: window::RedrawRequest::NextFrame,
                ..
            }
        )
    };
    let task = app.update(Message::Create(path));
    assert!(app.io_busy);
    assert!(!animating(&app), "navigation is not a pending send");
    press_composer_enter(&mut app).await;
    assert!(
        app.notice
            .as_ref()
            .is_some_and(|(text, _)| text.contains("Not sent"))
    );
    dispatch(
        &mut app,
        Message::Editor(text_editor::Action::Edit(text_editor::Edit::Insert('b'))),
    )
    .await;
    assert_eq!(app.editor.text(), "a");
    let old_epoch = app.view_epoch;
    drain(&mut app, task).await;
    type_message(&mut app, "other draft").await;
    dispatch(&mut app, Message::Send(first.clone())).await;
    assert!(
        app.selected.is_none(),
        "a stale Enter cannot submit the new session"
    );
    assert_eq!(app.editor.text(), "other draft");
    let offset = app.transcript.offset;
    dispatch(
        &mut app,
        Message::Scroll(
            old_epoch,
            ChatViewport {
                top: 0.,
                offset: 200000.,
                height: 300.,
                content_height: 201000.,
            },
        ),
    )
    .await;
    dispatch(&mut app, Message::RowSize(old_epoch, 0, 100000.)).await;
    assert_eq!(app.transcript.offset, offset);
    dispatch(&mut app, Message::Select(first.clone())).await;
    assert_eq!(app.editor.text(), "a");
    let send = app.update(Message::Send(app.current().unwrap().id.clone()));
    assert!(animating(&app), "show the spinner before acknowledgement");
    dispatch(&mut app, Message::SaveDraft).await;
    dispatch(
        &mut app,
        Message::Editor(text_editor::Action::Edit(text_editor::Edit::Insert('c'))),
    )
    .await;
    assert_eq!(app.editor.text(), "a");
    drain(&mut app, send).await;
    assert!(!animating(&app), "stop the spinner on acknowledgement");
    assert!(app.editor.text().is_empty());
    assert!(
        app.harness
            .as_ref()
            .unwrap()
            .store
            .load_session(&first)
            .unwrap()
            .draft
            .is_empty()
    );
}
#[tokio::test]
async fn shutdown_waits_for_submission_and_reports_catalog_failure() {
    let mut app = app();
    let path = app.smoke_dir.clone().unwrap();
    dispatch(&mut app, Message::Create(path)).await;
    dispatch(
        &mut app,
        Message::Editor(text_editor::Action::Edit(text_editor::Edit::Insert('x'))),
    )
    .await;
    let send = app.update(Message::Send(app.current().unwrap().id.clone()));
    let _ = app.quit();
    assert!(app.close_requested);
    let settings = app
        .harness
        .as_ref()
        .unwrap()
        .store
        .root()
        .join("settings.json");
    std::fs::remove_file(&settings).unwrap();
    std::fs::create_dir(&settings).unwrap();
    drain(&mut app, send).await;
    assert!(!app.closing);
    assert!(
        app.error
            .as_ref()
            .unwrap()
            .contains("Could not finish saving")
    );
    assert!(
        app.harness
            .as_ref()
            .unwrap()
            .all()
            .iter()
            .all(|c| !c.is_running())
    );
    std::fs::remove_dir(settings).unwrap();
    let quit = app.quit();
    drain(&mut app, quit).await;
    assert!(app.closing);
}

#[tokio::test(start_paused = true)]
async fn change_stream_delivers_pre_subscription_and_coalesced_updates() {
    use iced::futures::StreamExt;
    let mut app = app();
    let path = app.smoke_dir.clone().unwrap();
    stored_session(&mut app, path).await;
    let id = app.selected.clone().unwrap();
    let h = app.harness.as_ref().unwrap().clone();
    h.edit(&id, |s| s.title = "before subscription".into())
        .unwrap();
    let mut stream = updates(&Updates(h.clone()));
    let event = stream.next().await.unwrap();
    dispatch(&mut app, event).await;
    assert_eq!(app.current().unwrap().title, "before subscription");
    h.edit(&id, |s| s.title = "first change".into()).unwrap();
    let event = stream.next().await.unwrap();
    h.edit(&id, |s| s.title = "latest change while event queued".into())
        .unwrap();
    dispatch(&mut app, event).await;
    assert_eq!(
        app.current().unwrap().title,
        "latest change while event queued"
    );
    // A refresh may acknowledge the newer revision too. Permit either
    // coalescing it away or delivering one already-queued notification.
    let queued = {
        let next = stream.next();
        tokio::pin!(next);
        assert!(iced::futures::poll!(&mut next).is_pending());
        tokio::time::advance(Duration::from_secs(1)).await;
        iced::futures::poll!(&mut next)
    };
    if let std::task::Poll::Ready(Some(event)) = queued {
        dispatch(&mut app, event).await;
    }
    assert!(
        !app.refresh(),
        "unchanged sessions should not be resnapshotted"
    );
    let next = stream.next();
    tokio::pin!(next);
    assert!(iced::futures::poll!(&mut next).is_pending());
    tokio::time::advance(Duration::from_secs(1)).await;
    assert!(
        iced::futures::poll!(&mut next).is_pending(),
        "idle subscription must stay asleep"
    );
}

#[tokio::test]
async fn send_bypasses_another_sessions_filing_wait() {
    let mut app = app();
    let root = app.smoke_dir.clone().unwrap();
    stored_session(&mut app, root.clone()).await;
    let other = app.selected.clone().unwrap();
    stored_session(&mut app, root).await;
    type_message(&mut app, "Send while the other session drains").await;
    // A controlled wait in the filing lane: exercise the real UI Send and
    // keep the wait open until Send is acknowledged.
    let (release, wait) = std::sync::mpsc::channel();
    let filing = app.io.run_in([Lane::Family(other.clone())], move || {
        let _ = wait.recv();
        Message::External(Ok(()))
    });
    app.io.require_independent_of(&Lane::Family(other.clone()));
    send_current(&mut app).await;
    let independent = release.send(()).is_ok();
    drain(&mut app, filing).await;
    assert!(independent, "Send queued behind a wait for {other}");
    assert_eq!(
        app.current().unwrap().entries[0].text,
        "Send while the other session drains"
    );
}

#[tokio::test]
async fn stop_bypasses_a_blocked_sqlite_write_but_not_its_own_send() {
    let mut app = app();
    let root = app.smoke_dir.clone().unwrap();
    stored_session(&mut app, root.clone()).await;
    let h = app.harness.as_ref().unwrap().clone();
    let other = h.get(app.selected.as_ref().unwrap()).unwrap();
    other.running.store(true, Ordering::Release);
    stored_session(&mut app, root).await;
    let owner = h.get(app.selected.as_ref().unwrap()).unwrap();
    type_message(&mut app, "Durably accepted before Stop").await;

    let db = rusqlite::Connection::open(h.store.root().join("sessions.sqlite3")).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    let send = app.update(Message::Send(owner.id.clone()));
    let same_stop = app.update(Message::StopAgent(owner.id.clone()));
    dispatch(&mut app, Message::StopAgent(other.id.clone())).await;
    assert_eq!(other.status(), ConversationStatus::Stopping);
    assert_eq!(
        owner.status(),
        ConversationStatus::Ready,
        "same-family Stop passed Send"
    );
    assert!(h.store.load_session(&owner.id).unwrap().entries.is_empty());

    db.execute_batch("ROLLBACK").unwrap();
    drain(&mut app, Task::batch([send, same_stop])).await;
    other.running.store(false, Ordering::Release);
    assert_eq!(
        h.store.load_session(&owner.id).unwrap().entries[0].text,
        "Durably accepted before Stop"
    );
}
