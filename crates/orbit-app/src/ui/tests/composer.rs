use super::*;

#[tokio::test]
async fn session_row_press_and_pending_load_keep_the_composer_focused() {
    use iced::advanced::widget::{Id, operation::focusable};
    use iced::futures::StreamExt;
    use iced_runtime::{UserInterface, user_interface::Cache};

    let mut app = app();
    let project = app.smoke_dir.clone().unwrap();
    stored_session(&mut app, project.clone()).await;
    let target = app.selected.clone().unwrap();
    app.harness
        .as_ref()
        .unwrap()
        .edit(&target, |s| {
            s.title = "Destination".into();
            s.draft = "incoming draft".into();
        })
        .unwrap();
    stored_session(&mut app, project).await;
    let outgoing = app.selected.clone().unwrap();
    type_message(&mut app, "outgoing draft").await;

    let mut renderer = header_renderer();
    let size = iced::Size::new(app.window_width, app.window_height);
    let mut ui = UserInterface::build(app.view(), size, Cache::new(), &mut renderer);
    ui.operate(&renderer, &mut focusable::focus("composer".into()));
    let mut bounds = UiBounds::default();
    ui.operate(&renderer, &mut bounds);
    let messages = click_at(&mut ui, &mut renderer, bounds.label("Destination").center());
    let mut bounds = UiBounds::default();
    ui.operate(&renderer, &mut bounds);
    assert_eq!(bounds.focused, Some(Id::new("composer")));
    let cache = ui.into_cache();
    let [select @ Message::Select(id)] = messages.as_slice() else {
        panic!("expected a row selection: {messages:?}");
    };
    assert_eq!(id, &target);
    let pending = app.update(select.clone());
    // A core change can arrive before the UI receives the selection result. It must not unmount the outgoing editor.
    let mut actions = iced_runtime::task::into_stream(pending).unwrap();
    let selected = loop {
        if let iced_runtime::Action::Output(message @ Message::Selected(_)) =
            actions.next().await.unwrap()
        {
            break message;
        }
    };
    dispatch(&mut app, Message::Changed).await;
    assert_eq!(app.current().unwrap().id, outgoing);
    assert_eq!(app.editor.text(), "outgoing draft");
    let mut ui = UserInterface::build(app.view(), size, cache, &mut renderer);
    let mut bounds = UiBounds::default();
    ui.operate(&renderer, &mut bounds);
    assert_eq!(bounds.focused, Some(Id::new("composer")));
    let cache = ui.into_cache();
    dispatch(&mut app, selected).await;
    assert_eq!(app.editor.text(), "incoming draft");
    let mut ui = UserInterface::build(app.view(), size, cache, &mut renderer);
    let mut bounds = UiBounds::default();
    ui.operate(&renderer, &mut bounds);
    assert_eq!(bounds.focused, Some(Id::new("composer")));
    drop(ui);

    // A row click must not give an unfocused composer focus.
    let mut ui = UserInterface::build(app.view(), size, Cache::new(), &mut renderer);
    let mut bounds = UiBounds::default();
    ui.operate(&renderer, &mut bounds);
    let messages = click_at(&mut ui, &mut renderer, bounds.label("Destination").center());
    assert!(matches!(messages.as_slice(), [Message::Select(id)] if id == &target));
    let mut bounds = UiBounds::default();
    ui.operate(&renderer, &mut bounds);
    assert_eq!(bounds.focused, None);
}

#[tokio::test]
async fn image_paste_preserves_composer_focus_across_attachment_changes() {
    use iced::advanced::widget::operation::focusable;
    use iced_runtime::{UserInterface, user_interface::Cache};

    let mut app = app();
    let root = app.smoke_dir.clone().unwrap();
    dispatch(&mut app, Message::Create(root.clone())).await;
    let image = orbit_core::media::MediaStore::new(root.join("focus-images"))
        .image(include_bytes!("../../fixtures/media.png"))
        .unwrap();
    let mut renderer = header_renderer();
    let size = iced::Size::new(930., 800.);
    let mut ui = UserInterface::build(app.center(), size, Cache::new(), &mut renderer);
    ui.operate(&renderer, &mut focusable::focus("composer".into()));
    let mut cache = ui.into_cache();

    // Keep the real widget cache through the first image, another image,
    // and removal of the strip. Typing must work without refocusing.
    let mut expected = String::new();
    for (change, keys) in ["@x ", "y", "z", "w"].into_iter().enumerate() {
        match change {
            0 | 1 => {
                let _ = app.update(Message::Paste);
                dispatch(
                    &mut app,
                    Message::AttachmentLoaded(Ok(crate::attachments::Input::Attachment(
                        orbit_core::chat_attachment::ChatAttachment::Image(image.clone()),
                    ))),
                )
                .await;
            }
            _ => {
                let msg = Message::RemoveAttachment(0, app.attachment_epoch);
                dispatch(&mut app, msg).await
            }
        }
        assert_eq!(app.attachments.len(), [1, 2, 1, 0][change]);
        for ch in keys.chars() {
            let mut ui = UserInterface::build(app.center(), size, cache, &mut renderer);
            let mut messages = Vec::new();
            ui.update(
                &[iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Character(ch.to_string().into()),
                    modified_key: keyboard::Key::Character(ch.to_string().into()),
                    physical_key: keyboard::key::Physical::Unidentified(
                        keyboard::key::NativeCode::Unidentified,
                    ),
                    location: keyboard::Location::Standard,
                    modifiers: keyboard::Modifiers::empty(),
                    text: Some(ch.to_string().into()),
                    repeat: false,
                })],
                mouse::Cursor::Unavailable,
                &mut renderer,
                &mut iced::advanced::clipboard::Null,
                &mut messages,
            );
            cache = ui.into_cache();
            assert!(
                matches!(messages.as_slice(), [Message::Editor(_)]),
                "composer must still accept typing after attachment change {change}"
            );
            for message in messages {
                dispatch(&mut app, message).await;
            }
            expected.push(ch);
            assert_eq!(app.editor.text(), expected);
            assert_eq!(app.file_completion.is_open(), matches!(ch, '@' | 'x'));
        }
    }
}

#[tokio::test]
async fn composer_tabs_indent_at_caret_or_across_selection_as_one_edit() {
    use text_editor::{Cursor, Position};

    let tab = |modifiers| {
        let key = keyboard::Key::Named(keyboard::key::Named::Tab);
        let Some(text_editor::Binding::Custom(message)) = composer_key_binding(
            "fixture",
            text_editor::KeyPress {
                key: key.clone(),
                modified_key: key,
                physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Tab),
                modifiers,
                text: None,
                status: text_editor::Status::Focused { is_hovered: false },
            },
        ) else {
            panic!("expected composer Tab binding")
        };
        message
    };
    let mut app = app();
    let root = app.smoke_dir.clone().unwrap();
    dispatch(&mut app, Message::Create(root)).await;
    let original = "  λ z\r\n\t界\n\nlast";
    app.editor = text_editor::Content::with_text(original);
    let pos = |line, column| Position { line, column };
    app.editor.move_to(Cursor {
        position: pos(0, "  λ ".len()),
        selection: None,
    });
    dispatch(&mut app, tab(keyboard::Modifiers::NONE)).await;
    assert_eq!(app.new_draft.message, "  λ     z\r\n\t界\n\nlast");
    assert_eq!(app.editor.cursor().position, pos(0, "  λ     ".len()));
    dispatch(&mut app, Message::ComposerHistory(Direction::Undo)).await;

    // Backward selection starts inside a partial indent and ends at column zero.
    let selected = Cursor {
        position: pos(0, 1),
        selection: Some(pos(3, 0)),
    };
    app.editor.move_to(selected);
    dispatch(&mut app, tab(keyboard::Modifiers::NONE)).await;
    assert_eq!(app.editor.text(), "      λ z\r\n    \t界\n    \nlast");
    assert_eq!(
        app.editor.cursor(),
        Cursor {
            position: pos(0, 5),
            ..selected
        }
    );
    dispatch(&mut app, tab(keyboard::Modifiers::SHIFT)).await;
    assert_eq!(app.editor.text(), original);
    assert_eq!(app.editor.cursor(), selected);
    dispatch(&mut app, tab(keyboard::Modifiers::SHIFT)).await;
    assert_eq!(app.editor.text(), "λ z\r\n界\n\nlast");
    assert_eq!(
        app.editor.cursor(),
        Cursor {
            position: pos(0, 0),
            ..selected
        }
    );
    dispatch(&mut app, Message::ComposerHistory(Direction::Undo)).await;
    assert_eq!(app.editor.text(), original);
    assert_eq!(app.editor.cursor(), selected);
}

#[tokio::test]
async fn slash_picker_completes_without_sending_and_only_exact_compact_is_local() {
    let mut app = app();
    let root = app.smoke_dir.clone().unwrap();
    stored_session(&mut app, root).await;
    type_message(&mut app, "/com").await;
    assert!(app.file_completion.is_open());
    let accept = app.file_completion.accept_selected();
    dispatch(&mut app, Message::FileCompletion(accept)).await;
    assert_eq!(app.editor.text(), "/compact");
    assert!(!app.file_completion.is_open());
    assert!(app.current().unwrap().entries.is_empty());
    send_current(&mut app).await;
    assert!(app.error.is_some());
    assert!(app.current().unwrap().entries.is_empty());
    assert_eq!(app.editor.text(), "/compact");

    type_message(&mut app, "\n/tmp/notes").await;
    send_current(&mut app).await;
    let entry = &app.current().unwrap().entries[0];
    assert!(matches!(entry.kind, EntryKind::User { .. }));
    assert_eq!(entry.text, "/compact\n/tmp/notes");
}

#[tokio::test]
async fn completed_tag_for_a_deleted_file_sends_as_authored_text() {
    use iced::futures::{StreamExt, stream};
    use iced_runtime::futures::subscription;
    let mut app = app();
    let root = app.smoke_dir.clone().unwrap();
    std::fs::write(root.join("source notes.md"), "tagged contents").unwrap();
    dispatch(&mut app, Message::Create(root.clone())).await;
    // Before the first index response, the complete-looking tag is still
    // being checked. Don't send it and don't accept a stale suggestion.
    let enter_before_rebuild = composer_enter(&app);
    type_message(&mut app, "Compare @source").await;
    dispatch(&mut app, enter_before_rebuild).await;
    assert_eq!(app.editor.text(), "Compare @source");
    assert!(app.notice.is_some());
    assert!(app.current().unwrap().entries.is_empty());

    let mut messages = stream::select_all(
        subscription::into_recipes(app.file_completion.subscription())
            .into_iter()
            .map(|recipe| recipe.stream(stream::pending().boxed())),
    );
    loop {
        let message = messages.next().await.unwrap();
        let ready = matches!(&message, crate::file_completion::Message::Results(r)
            if r.phase != orbit_core::file_index::SearchPhase::Pending
                && r.paths.contains(&"@\"source notes.md\"".to_owned()));
        dispatch(&mut app, Message::FileCompletion(message)).await;
        if ready && app.file_completion.is_open() {
            break;
        }
    }
    press_composer_enter(&mut app).await;
    assert_eq!(app.editor.text(), "Compare @\"source notes.md\"");
    assert!(!app.file_completion.is_open());

    dispatch(&mut app, Message::ComposerHistory(Direction::Undo)).await;
    assert_eq!(app.editor.text(), "Compare @source");
    dispatch(&mut app, Message::ComposerHistory(Direction::Redo)).await;
    assert_eq!(app.editor.text(), "Compare @\"source notes.md\"");
    type_message(&mut app, " ").await;
    let draft = app.editor.text();

    std::fs::remove_file(root.join("source notes.md")).unwrap();
    send_current(&mut app).await;
    dispatch(&mut app, Message::ComposerHistory(Direction::Undo)).await;
    assert!(app.editor.text().is_empty());
    let saved = app
        .harness
        .as_ref()
        .unwrap()
        .store
        .load_session(app.selected.as_ref().unwrap())
        .unwrap();
    assert_eq!(saved.entries[0].text, draft);
    let EntryKind::User {
        tagged_files: files,
        ..
    } = &saved.entries[0].kind
    else {
        panic!("user entry")
    };
    assert!(files.is_empty());
}

#[test]
fn composer_grows_and_shrinks_within_its_configured_limits() {
    use iced::advanced::{layout, widget::Tree};

    let mut app = app();
    let renderer = header_renderer();
    let measure = |app: &App, width| {
        let mut editor = app.composer_editor("fixture", false);
        let mut tree = Tree::new(editor.as_widget());
        editor
            .as_widget_mut()
            .layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(iced::Size::ZERO, iced::Size::new(width, f32::INFINITY)),
            )
            .size()
            .height
    };
    for font_size in [app.catalog.settings.font_size, 20.] {
        app.catalog.settings.font_size = font_size;
        app.editor = text_editor::Content::new();
        let min_height = measure(&app, 400.);
        assert!(min_height > 0.);
        let overflow_lines = COMPOSER_MAX_LINES + 7;
        let mut previous = min_height;
        let mut max_height = min_height;
        for lines in [
            0,
            1,
            COMPOSER_MIN_LINES,
            COMPOSER_MIN_LINES + 1,
            COMPOSER_MAX_LINES - 1,
            COMPOSER_MAX_LINES,
            overflow_lines,
        ] {
            let value = vec!["line"; lines].join("\n");
            app.editor = text_editor::Content::with_text(&value);
            let h = measure(&app, 400.);
            assert!(
                h >= previous,
                "height shrank from {previous} to {h} at {lines} lines"
            );
            if lines <= COMPOSER_MIN_LINES {
                assert!((h - min_height).abs() < 1.);
            }
            if lines == COMPOSER_MAX_LINES {
                max_height = h;
                if COMPOSER_MAX_LINES > COMPOSER_MIN_LINES {
                    assert!(max_height > min_height);
                }
            }
            if lines == overflow_lines {
                assert!((h - max_height).abs() < 1.);
            }
            previous = h;
        }
        app.editor
            .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        assert_eq!(app.editor.line_count(), overflow_lines);
        app.editor.perform(text_editor::Action::Select(
            text_editor::Motion::DocumentStart,
        ));
        app.editor
            .perform(text_editor::Action::Edit(text_editor::Edit::Backspace));
        assert!(app.editor.is_empty());
        assert!((measure(&app, 400.) - min_height).abs() < 1.);

        let wrapped = "Words that wrap naturally. ".repeat(8);
        app.editor = text_editor::Content::with_text(&wrapped);
        let height = measure(&app, 400.);
        let narrow = measure(&app, 100.);
        let wide = measure(&app, wrapped.chars().count() as f32 * font_size);
        if COMPOSER_MAX_LINES > COMPOSER_MIN_LINES {
            assert!(
                narrow > wide,
                "wrapping grows the composer when its limits allow growth"
            );
        }
        assert!(
            min_height <= wide && wide <= height && height <= narrow && narrow <= max_height + 1.
        );
        assert_eq!(app.editor.text(), wrapped);
    }
}

#[tokio::test]
async fn text_fields_delete_words_or_selection_with_both_shortcuts() {
    use iced::advanced::widget::operation::{focusable, text_input as input};
    let mut renderer = header_renderer();
    for ctrl_w in [false, true] {
        // Cursor/selection columns here are grapheme indices, not bytes.
        for (value, start, end, expected) in [
            ("prefix foo/bar tail", 14, 14, "prefix foo/ tail"),
            ("prefix foo/ tail", 11, 11, "prefix foo tail"),
            ("אחד שני שלישי", 8, 8, "אחד שלישי"),
            ("keep cafe\u{301}  tail", 11, 11, "keep tail"),
            ("prefix foobar tail", 9, 11, "prefix foar tail"),
            ("unchanged", 0, 0, "unchanged"),
        ] {
            let view = pointer_input(
                text_input("", value)
                    .id("field")
                    .on_input(Message::Search)
                    .into(),
                false,
                Default::default(),
            );
            let mut ui = iced_runtime::UserInterface::build(
                view,
                iced::Size::new(400., 40.),
                iced_runtime::user_interface::Cache::new(),
                &mut renderer,
            );
            ui.operate(&renderer, &mut focusable::focus("field".into()));
            ui.operate(
                &renderer,
                &mut input::select_range("field".into(), start, end),
            );
            let mut messages = Vec::new();
            ui.update(
                &word_delete_events(ctrl_w),
                mouse::Cursor::Unavailable,
                &mut renderer,
                &mut iced::advanced::clipboard::Null,
                &mut messages,
            );
            assert!(
                matches!(messages.as_slice(), [Message::Search(text)] if text == expected),
                "Ctrl+{} on {value:?}: {messages:?}",
                if ctrl_w { "W" } else { "Backspace" }
            );
        }
    }

    // Composer integration: preserves suffix/selection, joins lines, and saves drafts.
    let mut app = app();
    let root = app.smoke_dir.clone().unwrap();
    stored_session(&mut app, root).await;
    for (ctrl_w, value, line, column, selection, expected) in [
        (
            false,
            "first\nkeep cafe\u{301}  tail",
            1,
            13,
            None,
            "first\nkeep tail",
        ),
        (
            true,
            "prefix foobar tail",
            0,
            9,
            Some((0, 11)),
            "prefix foar tail",
        ),
        (true, "first\nsecond tail", 1, 0, None, "firstsecond tail"),
    ] {
        app.editor = text_editor::Content::with_text(value);
        app.editor.move_to(text_editor::Cursor {
            position: text_editor::Position { line, column },
            selection: selection.map(|(line, column)| text_editor::Position { line, column }),
        });
        delete_word_in_composer(&mut app, ctrl_w);
        assert_eq!(app.editor.text(), expected);
        dispatch(&mut app, Message::SaveDraft).await;
        let saved = app
            .harness
            .as_ref()
            .unwrap()
            .store
            .load_session(app.selected.as_ref().unwrap())
            .unwrap();
        assert_eq!(saved.draft, expected);
    }
}

fn delete_word_in_composer(app: &mut App, ctrl_w: bool) {
    let mut renderer = header_renderer();
    let messages = {
        let view = pointer_input(
            app.composer_editor("fixture", false),
            false,
            Default::default(),
        );
        let mut ui = iced_runtime::UserInterface::build(
            view,
            iced::Size::new(400., 100.),
            iced_runtime::user_interface::Cache::new(),
            &mut renderer,
        );
        // Focus the real widget, but keep the cursor/selection set by the case.
        ui.update(
            &[iced::Event::Mouse(mouse::Event::ButtonPressed(
                mouse::Button::Left,
            ))],
            mouse::Cursor::Available(iced::Point::new(10., 10.)),
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut Vec::new(),
        );
        let mut messages = Vec::new();
        ui.update(
            &word_delete_events(ctrl_w),
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        messages
    };
    for message in messages {
        let _ = app.update(message);
    }
}

#[tokio::test]
async fn sidebar_search_shares_the_window_with_composer_completions() {
    let mut app = app();
    let root = app.smoke_dir.clone().unwrap();
    stored_session(&mut app, root).await;
    type_message(&mut app, "/com").await;
    let size = Size::new(app.window_width, app.window_height);
    let mut renderer = header_renderer();
    let mut cache = Default::default();
    let escape = footer_key(keyboard::key::Named::Escape);

    // A modal owns Escape even while a composer completion is open underneath.
    app.modal = Some(Modal::AddProject);
    dispatch(&mut app, escape.clone()).await;
    assert!(app.modal.is_none());
    assert!(app.file_completion.is_open());

    // Escape in the search input closes search, not the visible suggestion.
    drive_ui_messages(
        App::view,
        &mut app,
        &mut renderer,
        &mut cache,
        size,
        vec![Message::ToggleSearch, escape.clone()],
    )
    .await;
    assert!(!app.search_active);
    assert!(app.file_completion.is_open());

    drive_ui_messages(
        App::view,
        &mut app,
        &mut renderer,
        &mut cache,
        size,
        vec![Message::ToggleSearch],
    )
    .await;
    let clicks = {
        let mut ui = iced_runtime::UserInterface::build(app.view(), size, cache, &mut renderer);
        let mut bounds = UiBounds::default();
        ui.operate(&renderer, &mut bounds);
        assert_eq!(bounds.focused, Some("session-search".into()));
        let messages = click_at(&mut ui, &mut renderer, bounds.label("/compact").center());
        cache = ui.into_cache();
        messages
    };
    drive_ui_messages(App::view, &mut app, &mut renderer, &mut cache, size, clicks).await;
    assert_eq!(app.editor.text(), "/compact");
    assert!(app.search_active);

    // Undo restores the partial command. The clicked suggestion returned focus
    // to the composer, so this Escape dismisses only its picker.
    dispatch(&mut app, Message::ComposerHistory(Direction::Undo)).await;
    assert_eq!(app.editor.text(), "/com");
    assert!(app.file_completion.is_open());
    drive_ui_messages(
        App::view,
        &mut app,
        &mut renderer,
        &mut cache,
        size,
        vec![escape],
    )
    .await;
    assert!(app.search_active);
    assert!(!app.file_completion.is_open());
}

#[tokio::test]
async fn spelling_menu_corrects_only_the_clicked_occurrence_as_one_edit() {
    use iced_runtime::{UserInterface, user_interface::Cache};
    let mut app = app();
    let root = app.smoke_dir.clone().unwrap();
    app.spellcheck = spellcheck::tests::pair(&root, "fixture", "2\nreceive\nrésumé\n");
    stored_session(&mut app, root).await;
    app.catalog.settings.spellcheck.enabled = true;
    app.catalog.settings.spellcheck.language = "fixture".into();
    let original = "recieve résumé\r\nrecieve!";
    type_message(&mut app, original).await;
    redraw_editors(&mut app, Some(spellcheck::Field::Draft)).await;
    let pos = |column| text_editor::Position { line: 0, column };
    let selection = text_editor::Cursor {
        position: pos(0),
        selection: Some(pos("recieve résumé".len())),
    };
    app.editor.move_to(selection);
    let mark = app
        .spellcheck
        .draft
        .marks
        .iter()
        .find(|m| m.line == 1)
        .expect("second misspelled occurrence")
        .clone();
    let target = spellcheck::Target {
        revision: app.spellcheck.draft.revision(),
        mark,
    };
    dispatch(
        &mut app,
        Message::SpellingMenu(target, iced::Point::new(120., 120.)),
    )
    .await;
    assert_eq!(app.editor.cursor(), selection);

    let size = iced::Size::new(app.window_width, app.window_height);
    let mut renderer = header_renderer();
    let mut ui = UserInterface::build(app.view(), size, Cache::new(), &mut renderer);
    let mut bounds = UiBounds::default();
    ui.operate(&renderer, &mut bounds);
    let choice = bounds.label("receive");
    assert!(iced::Rectangle::with_size(size).contains(choice.center()));
    let choices = click_at(&mut ui, &mut renderer, choice.center());
    drop(ui);
    let [accept @ Message::CorrectSpelling(..)] = &choices[..] else {
        panic!("expected a correction, got {choices:?}")
    };
    dispatch(&mut app, accept.clone()).await;
    assert_eq!(app.editor.text(), "recieve résumé\r\nreceive!");
    dispatch(&mut app, Message::ComposerHistory(Direction::Undo)).await;
    assert_eq!(app.editor.text(), original);
    assert_eq!(app.editor.cursor(), selection);
    dispatch(&mut app, Message::ComposerHistory(Direction::Redo)).await;
    assert_eq!(app.editor.text(), "recieve résumé\r\nreceive!");
}
