use super::*;

#[test]
fn token_counts_use_three_digits_and_promote_rounded_units() {
    for (tokens, expected) in [
        (0, "0"),
        (9, "9"),
        (121, "121"),
        (999, "999"),
        (1000, "1.00k"),
        (1201, "1.20k"),
        (22_600, "22.6k"),
        (754_600, "755k"),
        (4_299_000, "4.30M"),
        (100_000, "100k"),
        (9_994, "9.99k"),
        (9_995, "10.0k"),
        (9_999, "10.0k"),
        (99_949, "99.9k"),
        (99_950, "100k"),
        (999_499, "999k"),
        (999_500, "1.00M"),
        (999_500_000, "1.00B"),
        (1_234_000_000_000, "1.23T"),
        (1_235_000_000_000_000, "1.24Q"),
        (999_500_000_000_000_000, "1.00Qi"),
        (u64::MAX, "18.4Qi"),
    ] {
        assert_eq!(compact_tokens(tokens), expected, "{tokens}");
    }
}

#[tokio::test]
async fn git_refreshes_on_selection_idle_ticks_and_refocus() {
    let mut app = app();
    let repo = tempfile::tempdir().unwrap();
    let output = std::process::Command::new("git")
        .args(["init", "--template=", "--initial-branch=main"])
        .current_dir(repo.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let file = repo.path().join("new.txt");
    std::fs::write(&file, "one\ntwo\n").unwrap();

    dispatch(&mut app, Message::Create(repo.path().to_owned())).await;
    assert!(!app.running());
    assert!(matches!(
        app.git_info(),
        Some(crate::git::Info::Changes {
            added: 2,
            removed: 0,
            ..
        })
    ));

    std::fs::write(&file, "one\ntwo\nthree\n").unwrap();
    dispatch(
        &mut app,
        Message::Event(iced::Event::Window(window::Event::Unfocused)),
    )
    .await;

    dispatch(&mut app, Message::GitTick).await;
    assert!(matches!(
        app.git_info(),
        Some(crate::git::Info::Changes {
            added: 3,
            removed: 0,
            ..
        })
    ));

    std::fs::remove_file(file).unwrap();
    dispatch(
        &mut app,
        Message::Event(iced::Event::Window(window::Event::Focused)),
    )
    .await;
    assert!(matches!(
        app.git_info(),
        Some(crate::git::Info::Changes { added: 0, .. })
    ));
}

#[tokio::test(start_paused = true)]
async fn unfocused_checkout_still_polls_at_a_reduced_rate() {
    use iced::futures::{StreamExt, stream};
    use iced_runtime::futures::subscription;

    let mut app = app();
    let path = app.smoke_dir.clone().unwrap();
    let _ = app.update(Message::Selected(Ok((
        Selection::Draft(path.clone(), None),
        None,
    ))));
    let _ = app.update(Message::Event(iced::Event::Window(window::Event::Focused)));
    let _ = app.update(Message::Git(path.clone(), None));

    let next_tick = |app: &App| {
        let mut ticks = stream::select_all(
            subscription::into_recipes(app.subscription())
                .into_iter()
                .map(|recipe| recipe.stream(stream::pending().boxed())),
        )
        .filter(|m| std::future::ready(matches!(m, Message::GitTick)));
        async move { ticks.next().await.unwrap() }
    };
    let snapshot = || Message::Changes(changes::Action::Snapshot(path.clone(), None, None));
    let start = tokio::time::Instant::now();
    let _ = app.update(Message::Changes(changes::Action::Toggle));
    let _ = app.update(snapshot());
    let tick = next_tick(&app).await;
    assert_eq!(start.elapsed(), ACTIVE_GIT_POLL_INTERVAL);
    let _ = app.update(tick);
    let _ = app.update(snapshot());

    // Closing Changes partway through the next poll must not restart the clock.
    let start = tokio::time::Instant::now();
    tokio::time::advance(ACTIVE_GIT_POLL_INTERVAL / 2).await;
    let _ = app.update(Message::Changes(changes::Action::Toggle));
    let tick = next_tick(&app).await;
    assert_eq!(start.elapsed(), GIT_POLL_INTERVAL);

    let _ = app.update(tick);
    let _ = app.update(Message::Git(path, None));
    let _ = app.update(Message::Event(iced::Event::Window(
        window::Event::Unfocused,
    )));
    let start = tokio::time::Instant::now();
    next_tick(&app).await;
    assert_eq!(start.elapsed(), BACKGROUND_GIT_POLL_INTERVAL);
}

#[tokio::test]
async fn git_cache_follows_projects_and_retains_background_results() {
    let mut app = app();
    let a = PathBuf::from("/project-a");
    let b = PathBuf::from("/project-b");
    let changes = |added| {
        Some(crate::git::Info::Changes {
            unreadable: 0,
            branch: "main".into(),
            added,
            removed: 0,
        })
    };
    let assert_added = |app: &App, expected: u64| {
        assert!(
            matches!(
                app.git_info(),
                Some(crate::git::Info::Changes {
                    branch,
                    added,
                    removed: 0,
                    ..
                }) if branch == "main" && *added == expected
            ),
            "expected main +{expected}, got {:?}",
            app.git_info()
        );
    };

    // Drop capture tasks and deliver their results explicitly to model
    // switching projects while Git is still running, without timing races.
    let _ = app.update(Message::Selected(Ok((
        Selection::Draft(a.clone(), None),
        None,
    ))));
    assert!(app.git_info().is_none());
    let _ = app.update(Message::Git(a.clone(), changes(2)));
    assert_added(&app, 2);
    let _ = app.update(Message::GitTick);

    let _ = app.update(Message::Selected(Ok((
        Selection::Draft(b.clone(), None),
        None,
    ))));
    assert!(
        app.git_info().is_none(),
        "never display another project's counts"
    );
    let _ = app.update(Message::Git(b.clone(), changes(7)));
    let _ = app.update(Message::Git(a.clone(), changes(3)));
    assert_added(&app, 7);

    let _ = app.update(Message::Selected(Ok((
        Selection::Draft(a.clone(), None),
        None,
    ))));
    assert_added(&app, 3);
    let _ = app.update(Message::Git(a, None));
    assert!(
        app.git_info().is_none(),
        "a non-repository result clears the cache"
    );
    let _ = app.update(Message::Selected(Ok((Selection::Draft(b, None), None))));
    assert_added(&app, 7);
}

#[tokio::test]
async fn footer_hides_whole_items_in_priority_order_without_wrapping() {
    let mut app = app();
    let path = PathBuf::from("/footer-project");
    dispatch(&mut app, Message::Create(path.clone())).await;
    app.git.insert(
        path,
        crate::git::Info::Changes {
            unreadable: 0,
            branch: "main".into(),
            added: 0,
            removed: 0,
        },
    );
    let mut renderer = header_renderer();
    let mut label_counts = Vec::new();
    for width in [20., 180., 380., 700.] {
        let mut ui = iced_runtime::UserInterface::build(
            app.footer_content(app.current().unwrap(), width),
            iced::Size::new(width, 100.),
            Default::default(),
            &mut renderer,
        );
        let mut bounds = UiBounds::default();
        ui.operate(&renderer, &mut bounds);
        label_counts.push(bounds.labels.len());
        if let Some((_, first)) = bounds.labels.first() {
            let baseline = first.center_y();
            assert!(
                bounds.labels.iter().all(|(_, b)| {
                    (b.center_y() - baseline).abs() < 2. && b.x + b.width <= width + 1.
                }),
                "footer items wrapped or overflowed at width {width}: {:?}",
                bounds.labels
            );
        }
    }
    assert_eq!(label_counts[0], 0, "tiny width drops all footer items");
    assert!(
        label_counts.windows(2).all(|w| w[0] <= w[1]),
        "wider footers must not show fewer items: {label_counts:?}"
    );
    assert!(
        label_counts[1] < *label_counts.last().unwrap(),
        "narrow widths should drop some items gracefully: {label_counts:?}"
    );
}

#[tokio::test]
async fn persistent_picker_reserves_the_full_shaped_label_width() {
    let app = app();
    let mut session = Session::new("/picker".into(), &app.catalog.settings);
    session.select_model(orbit_core::models::ASTRA.id, &app.catalog.settings);
    session.effort = PERSISTENT.into();
    let size = Size::new(600., 60.);
    for fast in [false, true] {
        session.fast = fast;
        let picker = ui_bounds(app.model_selector(&session, false), size);
        let (label, allocated) = &picker.labels[0];
        let natural = ui_bounds(
            crate::ellipsized_text::shrinking_ellipsized_text(label, 12., None),
            size,
        );
        assert!(
            allocated.width >= natural.labels[0].1.width,
            "{label} was clipped (fast={fast})"
        );
    }
}

#[tokio::test]
async fn footer_selector_outside_click_focuses_editor_and_activates_buttons() {
    use iced_runtime::{UserInterface, user_interface::Cache};

    let mut app = app();
    dispatch(&mut app, Message::Create(PathBuf::from("/footer-project"))).await;
    dispatch(&mut app, Message::ToggleFooterMenu).await;
    let mut renderer = header_renderer();
    let size = iced::Size::new(app.window_width, app.window_height);
    let mut ui = UserInterface::build(app.view(), size, Cache::new(), &mut renderer);
    let mut bounds = UiBounds::default();
    ui.operate(&renderer, &mut bounds);
    let editor = bounds.composer.expect("composer bounds");
    // Click the editor on the side opposite the toolbar's model picker.
    let point = iced::Point::new(
        editor.x + editor.width - crate::growing_editor::PADDING,
        editor.center_y(),
    );
    let messages = click_at(&mut ui, &mut renderer, point);
    let cache = ui.into_cache();
    for message in messages {
        dispatch(&mut app, message).await;
    }
    assert!(!app.footer_menu_open);

    // Rebuild as the application does after dismissal, keeping widget focus.
    // Typing must work without a second click or a programmatic focus operation.
    let mut ui = UserInterface::build(app.view(), size, cache, &mut renderer);
    let mut messages = Vec::new();
    ui.update(
        &[iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Character("x".into()),
            modified_key: keyboard::Key::Character("x".into()),
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::KeyX),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: Some("x".into()),
            repeat: false,
        })],
        mouse::Cursor::Unavailable,
        &mut renderer,
        &mut iced::advanced::clipboard::Null,
        &mut messages,
    );
    let cache = ui.into_cache();
    for message in messages {
        dispatch(&mut app, message).await;
    }
    assert_eq!(app.editor.text(), "x");

    // A real event loop may rebuild between the selector press and release.
    dispatch(&mut app, Message::ToggleFooterMenu).await;
    let mut ui = UserInterface::build(app.view(), size, cache, &mut renderer);
    let mut bounds = UiBounds::default();
    ui.operate(&renderer, &mut bounds);
    let session = app.current().unwrap();
    let selector = bounds
        .label(&format!(
            "{} {}",
            model(&session.model).unwrap().name,
            effort_name(&session.effort)
        ))
        .center();
    let mut cache = ui.into_cache();
    for event in [
        mouse::Event::ButtonPressed(mouse::Button::Left),
        mouse::Event::ButtonReleased(mouse::Button::Left),
    ] {
        let mut ui = UserInterface::build(app.view(), size, cache, &mut renderer);
        let mut messages = Vec::new();
        ui.update(
            &[iced::Event::Mouse(event)],
            mouse::Cursor::Available(selector),
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        cache = ui.into_cache();
        for message in messages {
            dispatch(&mut app, message).await;
        }
        assert!(!app.footer_menu_open);
    }

    dispatch(&mut app, Message::ToggleSettings).await;
    dispatch(&mut app, Message::ToggleFooterMenu).await;
    let mut ui = UserInterface::build(app.view(), size, cache, &mut renderer);
    let mut bounds = UiBounds::default();
    ui.operate(&renderer, &mut bounds);
    let close = bounds.top_rail_control(size.width);
    let messages = click_at(&mut ui, &mut renderer, close.center());
    drop(ui);
    for message in messages {
        dispatch(&mut app, message).await;
    }
    assert!(!app.footer_menu_open);
    assert!(app.right_panel != Some(RightPanel::Settings));
}

#[tokio::test]
async fn footer_selector_persists_changes_and_refreshes_model_defaults() {
    let mut app = app();
    let mut models = orbit_core::models::MODELS
        .iter()
        .filter(|m| app.catalog.settings.models.contains_key(m.family) && m.efforts.len() >= 2);
    let first = *models.next().expect("first configured model");
    let second = *models.next().expect("second configured model");
    let first_default_effort = first.efforts[0];
    let second_default_effort = *second.efforts.last().unwrap();
    let second_override_effort = second.efforts[0];
    assert_ne!(second_default_effort, second_override_effort);

    app.catalog
        .settings
        .models
        .get_mut(first.family)
        .unwrap()
        .effort = first_default_effort.into();
    app.catalog
        .settings
        .models
        .get_mut(first.family)
        .unwrap()
        .fast = false;
    app.catalog
        .settings
        .models
        .get_mut(second.family)
        .unwrap()
        .effort = second_default_effort.into();
    app.catalog
        .settings
        .models
        .get_mut(second.family)
        .unwrap()
        .fast = true;

    stored_session(&mut app, PathBuf::from("/footer-persist")).await;
    dispatch(&mut app, Message::ToggleFooterMenu).await;
    dispatch(&mut app, Message::SessionModel(first.id.into())).await;
    assert_eq!(app.current().unwrap().effort, first_default_effort);
    assert!(!app.current().unwrap().fast);
    dispatch(
        &mut app,
        Message::SessionEffort((*first.efforts.last().unwrap()).into()),
    )
    .await;
    dispatch(&mut app, Message::SessionModel(second.id.into())).await;
    assert_eq!(app.current().unwrap().effort, second_default_effort);
    assert!(app.current().unwrap().fast);
    dispatch(
        &mut app,
        Message::SessionEffort(second_override_effort.into()),
    )
    .await;
    dispatch(&mut app, Message::SessionFast(false)).await;
    dispatch(&mut app, Message::SessionModel(second.id.into())).await;
    assert!(app.footer_menu_open);
    let saved = app
        .harness
        .as_ref()
        .unwrap()
        .store
        .load_session(app.selected.as_ref().unwrap())
        .unwrap();
    assert_eq!(saved.model, second.id);
    assert_eq!(saved.effort, second_override_effort);
    assert!(!saved.fast);
    assert_eq!(
        app.catalog.settings.models[second.family].effort,
        second_default_effort
    );
    assert!(app.catalog.settings.models[second.family].fast);
}

#[tokio::test]
async fn changes_counts_toggle_panel_and_refresh_expanded_file_after_same_size_edit() {
    use super::changes::Action;
    let mut app = app();
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    assert!(
        std::process::Command::new("git")
            .args(["init", "-q", "--template="])
            .current_dir(root)
            .status()
            .unwrap()
            .success()
    );
    let directory = "src/nested/component/with/a/long/directory/name";
    std::fs::create_dir_all(root.join(directory)).unwrap();
    let path = Path::new(directory).join("new.txt");
    std::fs::write(root.join(&path), "first version\nline 2\n").unwrap();
    dispatch(&mut app, Message::Create(root.to_owned())).await;
    let click_count = |app: &App| {
        let mut renderer = header_renderer();
        let mut ui = iced_runtime::UserInterface::build(
            app.footer_content(app.current().unwrap(), 900.),
            Size::new(900., 100.),
            Default::default(),
            &mut renderer,
        );
        let mut bounds = UiBounds::default();
        ui.operate(&renderer, &mut bounds);
        click_at(&mut ui, &mut renderer, bounds.label("+2").center())
            .pop()
            .unwrap()
    };
    for expected_open in [true, false, true] {
        let click = click_count(&app);
        dispatch(&mut app, click).await;
        assert_eq!(app.right_panel == Some(RightPanel::Changes), expected_open);
    }
    let expand = {
        let size = Size::new(app.panel_width(), 440.);
        let mut renderer = header_renderer();
        let mut ui = iced_runtime::UserInterface::build(
            app.changes_panel(),
            size,
            Default::default(),
            &mut renderer,
        );
        let mut bounds = UiBounds::default();
        ui.operate(&renderer, &mut bounds);
        let name = bounds.label("new.txt");
        click_at(&mut ui, &mut renderer, name.center())
            .pop()
            .unwrap()
    };
    assert!(matches!(&expand, Message::Changes(Action::File(clicked)) if clicked == &path));
    dispatch(&mut app, expand).await;
    let panel = |app: &App| displayed_text(app.changes_panel(), Size::new(480., 800.));
    assert!(panel(&app).contains("first version"));

    std::fs::write(root.join(&path), "other version\nline 2\n").unwrap();
    dispatch(&mut app, Message::GitTick).await;
    assert!(
        panel(&app).contains("other version"),
        "expanded patch must follow edits even with identical counts"
    );

    // Hold a real patch completion until after close; a stale result must not repopulate its diff.
    dispatch(&mut app, Message::Changes(Action::File(path.clone()))).await; // collapse
    let expand = app.update(Message::Changes(Action::File(path.clone())));
    let mut stream = iced_runtime::task::into_stream(expand).unwrap();
    let Some(iced_runtime::Action::Output(late @ Message::Changes(Action::Patch(..)))) =
        iced::futures::StreamExt::next(&mut stream).await
    else {
        panic!("patch completion")
    };
    let _ = app.update(Message::CloseRightPanel);
    let _ = app.update(late);
    let outgoing = panel(&app);
    assert!(outgoing.contains("new.txt") && !outgoing.contains("other version"));
    dispatch(&mut app, Message::Changes(Action::Toggle)).await;
    assert!(
        !panel(&app).contains("other version"),
        "reopen starts with collapsed files"
    );
    let queued = app.update(Message::Changes(Action::File(path.clone())));
    let _ = app.update(Message::CloseRightPanel);
    assert!(
        iced::futures::StreamExt::next(&mut iced_runtime::task::into_stream(queued).unwrap())
            .await
            .is_none(),
        "close cancels outstanding patch work without waiting for the animation"
    );
    std::fs::remove_file(root.join(path)).unwrap();
    dispatch(&mut app, Message::Changes(Action::Toggle)).await;
    dispatch(&mut app, Message::GitTick).await;
    assert!(!panel(&app).contains("new.txt"));
    dispatch(&mut app, Message::ToggleSettings).await;
    assert!(app.right_panel == Some(RightPanel::Settings));
}
