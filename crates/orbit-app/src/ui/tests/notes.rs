use super::*;
use crate::ui::notes::{Action, Input};

fn paste(path: &Path, value: &str) -> Message {
    Message::Notes(Action::Edit(
        path.into(),
        Input::Editor(text_editor::Action::Edit(text_editor::Edit::Paste(
            Arc::new(value.into()),
        ))),
    ))
}

#[tokio::test]
async fn project_notes_follow_the_project_not_the_chat_and_flush_on_quit() {
    let mut app = app();
    let root = app.smoke_dir.clone().unwrap();
    let alpha = root.join("alpha");
    let beta = root.join("beta");
    let checkout = root.join("worktree");
    app.catalog
        .worktree_origins
        .insert(checkout.clone(), alpha.clone());
    stored_session(&mut app, checkout).await;
    let other_chat = app.selected.clone().unwrap();
    type_message(&mut app, "unsent worktree chat").await;
    stored_session(&mut app, alpha.clone()).await;
    type_message(&mut app, "unsent chat").await;
    let mut renderer = header_renderer();
    let size = Size::new(app.window_width, app.window_height);
    let mut cache = Default::default();
    drive_ui_messages(
        App::view,
        &mut app,
        &mut renderer,
        &mut cache,
        size,
        vec![Message::Notes(Action::Toggle)],
    )
    .await;
    dispatch(&mut app, paste(&alpha, "λ checklist")).await;
    // Switching conversations must not steal focus and turn Enter into a chat submission.
    drive_ui_messages(
        App::view,
        &mut app,
        &mut renderer,
        &mut cache,
        size,
        vec![Message::Select(other_chat)],
    )
    .await;
    // Send Enter through the real focused widget while a nonempty chat draft is mounted.
    let mut ui = iced_runtime::UserInterface::build(app.view(), size, cache, &mut renderer);
    let mut bounds = UiBounds::default();
    ui.operate(&renderer, &mut bounds);
    let editor = bounds.note_editor.expect("mounted notes editor");
    assert_eq!(editor.y, 0.);
    assert_eq!(editor.height, size.height);
    assert_eq!(editor.width, app.panel_width());
    let Message::Event(enter) = footer_key(keyboard::key::Named::Enter) else {
        unreachable!()
    };
    let mut input = vec![];
    ui.update(
        &[enter],
        mouse::Cursor::Unavailable,
        &mut renderer,
        &mut iced::advanced::clipboard::Null,
        &mut input,
    );
    drop(ui);
    for message in input {
        dispatch(&mut app, message).await;
    }
    assert_eq!(app.editor.text(), "unsent worktree chat");
    // The first save's acknowledgement must not discard edits made while it was in flight.
    let save = app.update(Message::Notes(Action::Autosave(
        std::time::Instant::now() + Duration::from_secs(60),
    )));
    dispatch(&mut app, paste(&alpha, "from worktree")).await;
    drain(&mut app, save).await;
    assert_eq!(
        app.harness
            .as_ref()
            .unwrap()
            .store
            .load_project_note(&alpha)
            .unwrap(),
        "λ checklist\n"
    );
    dispatch(&mut app, Message::Create(beta.clone())).await;
    dispatch(&mut app, paste(&beta, "independent scratchpad")).await;
    let quit = app.quit();
    drain(&mut app, quit).await;
    assert!(app.closing);
    app.smoke_dir = None; // Keep the test database for the restart.
    drop(app);
    let reopened = Store::open(root.clone()).unwrap();
    assert_eq!(
        reopened.load_project_note(&alpha).unwrap(),
        "λ checklist\nfrom worktree"
    );
    assert_eq!(
        reopened.load_project_note(&beta).unwrap(),
        "independent scratchpad"
    );
    assert!(reopened.load_new_draft().unwrap().message.is_empty());
    drop(reopened);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn project_notes_survive_a_failed_background_save_and_retry() {
    let mut app = app();
    let path = app.smoke_dir.clone().unwrap();
    let store = app.harness.as_ref().unwrap().store.clone();
    store.save_project_note(&path, "before").unwrap();
    dispatch(&mut app, Message::Create(path.clone())).await;
    dispatch(&mut app, Message::Notes(Action::Toggle)).await;
    dispatch(
        &mut app,
        Message::Notes(Action::Edit(
            path.clone(),
            Input::Editor(text_editor::Action::SelectAll),
        )),
    )
    .await;
    dispatch(&mut app, paste(&path, "new\ntext")).await;
    let db = rusqlite::Connection::open(path.join("sessions.sqlite3")).unwrap();
    sqlite::fail_writes(&db, "project_notes", "note disk failure");
    let close = app.update(Message::CloseRightPanel);
    drain(&mut app, close).await; // Save completes while the outgoing note is still drawn.
    assert!(displayed_text(app.notes_panel(), Size::new(320., 520.)).contains("Retry"));
    assert!(app.error.as_ref().unwrap().contains("note disk failure"));
    assert_eq!(store.load_project_note(&path).unwrap(), "before");
    let quit = app.quit();
    drain(&mut app, quit).await;
    assert!(!app.closing, "must not exit with unsaved notes");
    dispatch(&mut app, Message::Notes(Action::Toggle)).await;
    assert!(displayed_text(app.notes_panel(), Size::new(320., 520.)).contains("Retry"));
    sqlite::allow_writes(&db, "project_notes");
    dispatch(&mut app, Message::Notes(Action::Retry(path.clone()))).await;
    assert_eq!(store.load_project_note(&path).unwrap(), "new\ntext");
}

#[tokio::test]
async fn focused_note_word_deletions_are_dirty_and_individually_undoable() {
    let mut app = app();
    let path = app.smoke_dir.clone().unwrap();
    let store = app.harness.as_ref().unwrap().store.clone();
    store
        .save_project_note(&path, "keep café checklist")
        .unwrap();
    stored_session(&mut app, path.clone()).await;
    let mut renderer = header_renderer();
    let size = Size::new(app.window_width, app.window_height);
    let mut cache = Default::default();
    drive_ui_messages(
        App::view,
        &mut app,
        &mut renderer,
        &mut cache,
        size,
        vec![Message::Notes(Action::Toggle)],
    )
    .await;
    dispatch(
        &mut app,
        Message::Notes(Action::Edit(
            path.clone(),
            Input::Editor(text_editor::Action::Move(text_editor::Motion::DocumentEnd)),
        )),
    )
    .await;

    for (ctrl_w, expected) in [(false, "keep café "), (true, "keep ")] {
        let mut ui = iced_runtime::UserInterface::build(app.view(), size, cache, &mut renderer);
        let mut messages = Vec::new();
        ui.update(
            &word_delete_events(ctrl_w),
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        cache = ui.into_cache();
        for message in messages {
            dispatch(&mut app, message).await;
        }
        assert_eq!(app.notes.unsaved(), [(path.clone(), expected.into())]);
    }
    dispatch(
        &mut app,
        Message::Notes(Action::Edit(path.clone(), Input::History(Direction::Undo))),
    )
    .await;
    assert_eq!(app.notes.unsaved(), [(path, "keep café ".into())]);
}

#[tokio::test]
async fn closing_clean_notes_keeps_the_editor_for_exit_but_reloads_on_next_visit() {
    let mut app = app();
    let path = app.smoke_dir.clone().unwrap();
    let store = app.harness.as_ref().unwrap().store.clone();
    store.save_project_note(&path, "original").unwrap();
    stored_session(&mut app, path.clone()).await;
    dispatch(&mut app, Message::Notes(Action::Toggle)).await;
    let _ = app.update(Message::CloseRightPanel);
    assert!(
        ui_bounds(app.notes_panel(), Size::new(360., 500.))
            .note_editor
            .is_some()
    );
    settle_panel(&mut app);

    store.save_project_note(&path, "updated elsewhere").unwrap();
    dispatch(&mut app, Message::Notes(Action::Toggle)).await;
    dispatch(
        &mut app,
        Message::Notes(Action::Edit(
            path.clone(),
            Input::Editor(text_editor::Action::Move(text_editor::Motion::DocumentEnd)),
        )),
    )
    .await;
    dispatch(&mut app, paste(&path, "!")).await;
    dispatch(&mut app, Message::CloseRightPanel).await;
    assert_eq!(
        store.load_project_note(&path).unwrap(),
        "updated elsewhere!"
    );
}
