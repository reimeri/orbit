use super::*;

#[tokio::test]
async fn launcher_opens_panels_independently_of_persistent_shortcuts() {
    let mut app = app();
    let size = Size::new(app.window_width, app.window_height);
    let mut renderer = header_renderer();
    let mut click = |app: &App, point| {
        let mut ui =
            iced_runtime::UserInterface::build(app.view(), size, Default::default(), &mut renderer);
        click_at(&mut ui, &mut renderer, point)
    };
    let bounds = ui_bounds(app.view(), size);
    let launcher = bounds
        .containers
        .iter()
        .filter(|r| r.x >= size.width - RAIL_WIDTH)
        .max_by(|a, b| a.center_y().total_cmp(&b.center_y()))
        .unwrap()
        .center();
    let [open] = click(&app, launcher).try_into().unwrap();
    dispatch(&mut app, open).await;
    let menu = ui_bounds(app.view(), size);
    let notes = menu.label("Notes").center();
    let pin = menu.rightmost_control_at(notes.y).center();
    let [pin_action] = click(&app, pin).try_into().unwrap();
    dispatch(&mut app, pin_action).await;
    assert!(matches!(app.context_menu, Some(ContextMenu::Panels(_))));
    assert!(app.right_panel.is_none());
    let saved = app.harness.as_ref().unwrap().store.load().unwrap().0;
    assert_eq!(saved.pinned_panels, [PanelShortcut::Notes].into());

    // Opening a different panel neither pins it nor replaces the Notes shortcut.
    let agents = menu.label("Agents").center();
    let [open] = click(&app, agents).try_into().unwrap();
    dispatch(&mut app, open).await;
    assert!(app.context_menu.is_none());
    assert!(app.right_panel == Some(RightPanel::Agents));
    dispatch(&mut app, Message::CloseRightPanel).await;
    let bounds = ui_bounds(app.view(), size);
    let shortcut = bounds
        .containers
        .iter()
        .filter(|r| r.x >= size.width - RAIL_WIDTH && r.center_y() < launcher.y)
        .max_by(|a, b| a.center_y().total_cmp(&b.center_y()))
        .unwrap()
        .center();
    let [open] = click(&app, shortcut).try_into().unwrap();
    dispatch(&mut app, open).await;
    assert!(app.right_panel == Some(RightPanel::Notes));

    let [open] = click(&app, launcher).try_into().unwrap();
    dispatch(&mut app, open).await;
    let [unpin] = click(&app, pin).try_into().unwrap();
    dispatch(&mut app, unpin).await;
    dispatch(&mut app, footer_key(keyboard::key::Named::Escape)).await;
    assert!(app.context_menu.is_none());
    assert!(app.right_panel == Some(RightPanel::Notes));
    assert!(
        app.harness
            .as_ref()
            .unwrap()
            .store
            .load()
            .unwrap()
            .0
            .pinned_panels
            .is_empty()
    );
    assert!(click(&app, shortcut).is_empty());
    dispatch(&mut app, Message::ShowPanelMenu).await;
    assert!(matches!(
        click(&app, launcher).as_slice(),
        [Message::CloseMenu]
    ));
}

#[tokio::test]
async fn keyboard_launcher_respects_session_availability_and_shutdown() {
    use keyboard::key::Named;
    let mut app = app();
    let dir = app.smoke_dir.clone().unwrap();
    stored_session(&mut app, dir).await;
    let session = app.selected.clone().unwrap();
    for key in [Named::F4, Named::Space, Named::ArrowDown, Named::Enter] {
        dispatch(&mut app, footer_key(key)).await;
    }
    assert!(app.right_panel == Some(RightPanel::Notes));
    assert!(app.catalog.pinned_panels.contains(&PanelShortcut::Browser));
    dispatch(&mut app, Message::New).await;
    dispatch(&mut app, footer_key(Named::F4)).await;
    let menu_labels = |app: &App| displayed_text(app.panel_menu(None), Size::new(300., 400.));
    assert!(!menu_labels(&app).contains("Browser"));
    dispatch(&mut app, footer_key(Named::Escape)).await;
    dispatch(&mut app, Message::Select(session)).await;
    assert!(menu_labels(&app).contains("Browser"));
    assert!(app.catalog.pinned_panels.contains(&PanelShortcut::Browser));

    let shutdown = app.quit();
    dispatch(&mut app, Message::TogglePanelPin(PanelShortcut::Browser)).await;
    drain(&mut app, shutdown).await;
    assert!(app.catalog.pinned_panels.contains(&PanelShortcut::Browser));
}

#[tokio::test]
async fn context_menu_icons_keep_labels_aligned_and_actions_reachable() {
    let mut app = app();
    let project = PathBuf::from("/icon-menu-project");
    app.catalog.projects = vec![Project {
        path: project.clone(),
        display_name: None,
        favorite: false,
        stashed: false,
    }];
    let mut renderer = header_renderer();
    for (width, height) in [(900., 620.), (360., 280.)] {
        app.window_width = width;
        app.window_height = height;
        for kind in 0..3 {
            app.catalog.projects[0].stashed = kind == 2;
            let target = if kind == 0 {
                MenuTarget::Session("icon-menu-session".into())
            } else {
                MenuTarget::Project(project.clone())
            };
            let middle = match kind {
                0 => "Copy session ID",
                1 => "Stash",
                _ => "Restore",
            };
            app.context_menu = Some(ContextMenu::At(
                target,
                iced::Point::new(width - 1., height - 1.),
            ));
            let mut ui = iced_runtime::UserInterface::build(
                app.view(),
                iced::Size::new(width, height),
                iced_runtime::user_interface::Cache::new(),
                &mut renderer,
            );
            let mut bounds = UiBounds::default();
            ui.operate(&renderer, &mut bounds);
            use iced::advanced::Renderer as _;
            ui.update(
                &[iced::Event::Window(window::Event::RedrawRequested(
                    iced::time::Instant::now(),
                ))],
                mouse::Cursor::Unavailable,
                &mut renderer,
                &mut iced::advanced::clipboard::Null,
                &mut Vec::new(),
            );
            renderer.reset(iced::Rectangle::with_size(iced::Size::new(width, height)));
            ui.draw(
                &mut renderer,
                &theme::app(),
                &iced::advanced::renderer::Style {
                    text_color: theme::default_colors().text,
                },
                mouse::Cursor::Unavailable,
            );
            let pixels = crate::test_renderer::screenshot(
                &mut renderer,
                iced::Size::new(width as u32, height as u32),
                1.,
                theme::default_colors().background,
            );
            let rename = bounds.label("Rename");
            for label in ["Rename", middle, "Delete"] {
                let text = bounds.label(label);
                assert_eq!(text.x, rename.x, "menu label column");
                assert_eq!(text.height, rename.height, "menu labels must not wrap");
                assert!(text.x >= 0. && text.x + text.width <= width);
                assert!(text.y >= 0. && text.y + text.height <= height);
                // Click the icon side of the action rather than only its label.
                let button = bounds
                    .containers
                    .iter()
                    .filter(|b| {
                        b.x < text.x
                            && b.x + b.width >= text.x + text.width
                            && (b.center_y() - text.center_y()).abs() < 0.5
                    })
                    .min_by(|a, b| a.width.total_cmp(&b.width))
                    .unwrap();
                assert!(button.x >= 0. && button.x + button.width <= width);
                assert!(
                    button.y >= 0. && button.y + button.height <= height,
                    "menu {kind} {label}: button {button:?}, text {text:?}, viewport {width}x{height}"
                );
                // Both the icon column and the text must actually paint, not
                // merely report correct layout bounds to widget operations.
                for region in [
                    text,
                    iced::Rectangle {
                        x: button.x,
                        y: text.y,
                        width: text.x - button.x,
                        height: text.height,
                    },
                ] {
                    let mut colors = (region.y.ceil() as u32
                        ..(region.y + region.height).floor() as u32)
                        .flat_map(|y| {
                            (region.x.ceil() as u32..(region.x + region.width).floor() as u32)
                                .map(move |x| ((y * width as u32 + x) * 4) as usize)
                        })
                        .map(|offset| &pixels[offset..offset + 3]);
                    let first = colors.next().expect("nonempty painted region");
                    assert!(
                        colors.any(|color| color != first),
                        "menu {kind}: {label} must paint text and icon"
                    );
                }
                let messages = click_at(
                    &mut ui,
                    &mut renderer,
                    iced::Point::new((button.x + text.x) / 2., text.center_y()),
                );
                match (kind, label, messages.as_slice()) {
                    (0, "Rename", [Message::Rename(id)])
                    | (0, "Copy session ID", [Message::CopySessionId(id)])
                    | (0, "Delete", [Message::Delete(id)]) => {
                        assert_eq!(id, "icon-menu-session")
                    }
                    (1 | 2, "Rename", [Message::RenameProject(path)])
                    | (1 | 2, "Stash" | "Restore", [Message::StashProject(path)])
                    | (1 | 2, "Delete", [Message::DeleteProject(path)]) => {
                        assert_eq!(path, &project)
                    }
                    _ => panic!("wrong action for menu {kind}: {label}"),
                }
            }
        }
    }
}

#[tokio::test]
async fn modal_backdrop_masks_controls_but_keeps_dialog_interactive() {
    use iced_runtime::{
        UserInterface,
        user_interface::{Cache, State},
    };
    let mut app = app();
    app.right_panel = Some(RightPanel::Settings);
    app.modal = Some(Modal::Quit);
    let mut renderer = header_renderer();
    let size = iced::Size::new(app.window_width, app.window_height);
    let mut ui = UserInterface::build(app.view(), size, Cache::new(), &mut renderer);
    let mut bounds = UiBounds::default();
    ui.operate(&renderer, &mut bounds);
    let covered = bounds.top_rail_control(size.width).center();
    let confirm = bounds.label("Stop and quit").center();
    for (point, interaction) in [
        (covered, mouse::Interaction::Idle),
        (confirm, mouse::Interaction::Pointer),
    ] {
        let (state, _) = ui.update(
            &[iced::Event::Mouse(mouse::Event::CursorMoved {
                position: point,
            })],
            mouse::Cursor::Available(point),
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut Vec::new(),
        );
        assert!(
            matches!(state, State::Updated { mouse_interaction, .. } if mouse_interaction == interaction),
            "{state:?}"
        );
    }
    assert!(matches!(
        click_at(&mut ui, &mut renderer, covered).as_slice(),
        [Message::Dismiss]
    ));
    assert!(matches!(
        click_at(&mut ui, &mut renderer, confirm).as_slice(),
        [Message::Confirm]
    ));
}

#[tokio::test]
async fn context_menu_outside_click_activates_controls_and_retargets_menu() {
    use iced_runtime::{UserInterface, user_interface::Cache};
    let mut app = app();
    app.account = Some("fixture account".into());
    let project = PathBuf::from("/outside-click-project");
    app.catalog.projects = vec![Project {
        path: project.clone(),
        display_name: Some("Outside click project".into()),
        favorite: false,
        stashed: false,
    }];
    let mut renderer = header_renderer();
    let size = iced::Size::new(app.window_width, app.window_height);
    for target in [
        MenuTarget::Session("context-session".into()),
        MenuTarget::Project(project.clone()),
    ] {
        // Keep the menu away from the project row and rail close button.
        app.context_menu = Some(ContextMenu::At(target, iced::Point::ORIGIN));
        app.right_panel = Some(RightPanel::Settings);
        let mut ui = UserInterface::build(app.view(), size, Cache::new(), &mut renderer);
        let mut bounds = UiBounds::default();
        ui.operate(&renderer, &mut bounds);
        let close = bounds.top_rail_control(size.width);
        let messages = click_at(&mut ui, &mut renderer, close.center());
        assert!(
            matches!(
                messages.as_slice(),
                [Message::CloseMenu, Message::CloseRightPanel]
            ),
            "{messages:?}"
        );
        drop(ui);
        let original = app.context_menu.clone();
        for message in messages {
            dispatch(&mut app, message).await;
        }
        assert!(app.context_menu.is_none());
        assert!(app.right_panel != Some(RightPanel::Settings));

        app.context_menu = original;
        let mut ui = UserInterface::build(app.view(), size, Cache::new(), &mut renderer);
        let mut bounds = UiBounds::default();
        ui.operate(&renderer, &mut bounds);
        let point = bounds.label("Outside click project").center();
        let mut messages = Vec::new();
        ui.update(
            &[iced::Event::Mouse(mouse::Event::ButtonPressed(
                mouse::Button::Right,
            ))],
            mouse::Cursor::Available(point),
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        assert!(
            matches!(messages.as_slice(),
            [Message::CloseMenu, Message::ProjectMenu(path, position)]
            if path == &project && *position == point),
            "{messages:?}"
        );
        drop(ui);
        for message in messages {
            dispatch(&mut app, message).await;
        }
        assert!(matches!(&app.context_menu,
            Some(ContextMenu::At(MenuTarget::Project(path), position)) if path == &project && *position == point));
    }
}

#[tokio::test]
async fn right_panels_share_a_close_button_at_the_top_of_the_rail() {
    use iced_runtime::{UserInterface, user_interface::Cache};
    let mut app = app();
    let mut renderer = header_renderer();
    for width in [1200., 860.] {
        app.window_width = width;
        let size = iced::Size::new(width, 560.);
        let mut headers = Vec::new();
        let mut close_buttons = Vec::new();
        for (name, panel) in [
            ("Settings", RightPanel::Settings),
            ("Agents", RightPanel::Agents),
            ("Notes", RightPanel::Notes),
            ("Worktrees", RightPanel::Worktrees),
            ("Changes", RightPanel::Changes),
        ] {
            app.set_right_panel(Some(panel));
            settle_panel(&mut app);
            let mut ui = UserInterface::build(app.view(), size, Cache::new(), &mut renderer);
            let mut bounds = UiBounds::default();
            ui.operate(&renderer, &mut bounds);
            let close = bounds.top_rail_control(width);
            if app.right_panel != Some(RightPanel::Notes) {
                let title = bounds.label(name);
                assert!(close.center_y() < title.y + title.height);
                headers.push(title);
            }
            close_buttons.push(close);

            let messages = click_at(&mut ui, &mut renderer, close.center());
            assert!(matches!(messages.as_slice(), [Message::CloseRightPanel]));
            drop(ui);
            for message in messages {
                dispatch(&mut app, message).await;
            }
            assert!(app.right_panel.is_none());
            let mut ui = UserInterface::build(app.view(), size, Cache::new(), &mut renderer);
            assert!(click_at(&mut ui, &mut renderer, close.center()).is_empty());
        }
        assert!(
            headers.iter().all(|header| header == &headers[0]),
            "headers differ at width {width}: {headers:?}"
        );
        assert!(
            close_buttons
                .iter()
                .all(|button| button == &close_buttons[0])
        );
    }
}

#[tokio::test]
async fn divider_drag_targets_straddle_flush_panel_edges() {
    let mut app = app();
    let (left, right) = (237, 309);
    app.catalog.settings.sidebar_width = left as f32;
    app.catalog.settings.settings_width = right as f32;
    app.right_panel = Some(RightPanel::Settings);
    let size = Size::new(app.window_width, app.window_height);
    let mut renderer = header_renderer();
    let mut ui =
        iced_runtime::UserInterface::build(app.view(), size, Default::default(), &mut renderer);
    ui.draw(
        &mut renderer,
        &theme::app(),
        &Default::default(),
        mouse::Cursor::Unavailable,
    );
    let colors = theme::default_colors();
    let pixels = crate::test_renderer::screenshot(
        &mut renderer,
        Size::new(size.width as u32, size.height as u32),
        1.,
        colors.background,
    );
    let scanlines = pixels.as_chunks::<4>().0.chunks_exact(size.width as usize);
    for (edge, right_side) in [
        (left, false),
        ((size.width - RAIL_WIDTH) as usize - right - 1, true),
    ] {
        for scanline in scanlines.clone() {
            assert_eq!(scanline[edge], colors.border.into_rgba8());
        }
        let top = scanlines.clone().next().unwrap();
        assert_ne!(top[edge - 1], top[edge]);
        assert_ne!(top[edge + 1], top[edge]);
        let center = edge as f32 + 0.5;
        let reach = DIVIDER_HIT_WIDTH / 2.;
        for offset in [-reach - 0.5, -reach + 0.5, 0., reach - 0.5, reach + 0.5] {
            let messages = click_at(
                &mut ui,
                &mut renderer,
                iced::Point::new(center + offset, 4.),
            );
            let resized = messages
                .iter()
                .any(|msg| matches!(msg, Message::ResizeStart(r, _) if *r == right_side));
            assert_eq!(
                resized,
                offset.abs() < reach,
                "right={right_side} offset={offset}"
            );
        }
    }
}

#[tokio::test]
async fn resizing_uses_press_position_and_saves_both_panel_widths() {
    let mut app = app();
    app.catalog.settings.sidebar_width = 260.;
    app.catalog.settings.settings_width = 340.;
    for (right, start, end) in [(false, 262., 315.), (true, 808., 777.)] {
        dispatch(
            &mut app,
            Message::ResizeStart(right, iced::Point::new(start, 50.)),
        )
        .await;
        dispatch(
            &mut app,
            Message::Event(iced::Event::Mouse(mouse::Event::CursorMoved {
                position: iced::Point::new(end, 70.),
            })),
        )
        .await;
        dispatch(
            &mut app,
            Message::Event(iced::Event::Mouse(mouse::Event::ButtonReleased(
                mouse::Button::Left,
            ))),
        )
        .await;
        assert!(app.drag.is_none());
    }
    assert_eq!(app.catalog.settings.sidebar_width, 313.);
    assert_eq!(app.catalog.settings.settings_width, 371.);
    let (saved, _, _) = app.harness.as_ref().unwrap().store.load().unwrap();
    assert_eq!(saved.settings.sidebar_width, 313.);
    assert_eq!(saved.settings.settings_width, 371.);
}

#[tokio::test]
async fn right_panel_resizes_from_its_visible_width_up_to_half_the_window() {
    let mut app = app();
    app.window_width = 1920.;
    app.right_panel = Some(RightPanel::Browser);
    app.browser.expanded = true;
    let half = app.window_width / 2.;
    assert_eq!(app.panel_width(), half);

    let start_drag = |x| Message::ResizeStart(true, iced::Point::new(x, 50.));
    let move_to = |x| {
        Message::Event(iced::Event::Mouse(mouse::Event::CursorMoved {
            position: iced::Point::new(x, 50.),
        }))
    };
    let divider = half - RAIL_WIDTH;
    dispatch(&mut app, start_drag(divider)).await;
    dispatch(&mut app, move_to(divider + 80.)).await;
    assert_eq!(app.panel_width(), half - 80.);
    dispatch(&mut app, move_to(divider - 120.)).await;
    assert_eq!(app.panel_width(), half);
    dispatch(
        &mut app,
        Message::Event(iced::Event::Mouse(mouse::Event::ButtonReleased(
            mouse::Button::Left,
        ))),
    )
    .await;
    let (saved, _, _) = app.harness.as_ref().unwrap().store.load().unwrap();
    assert_eq!(saved.settings.settings_width, half);

    app.window_width = 1000.;
    let half = app.window_width / 2.;
    let divider = half - RAIL_WIDTH;
    assert_eq!(app.panel_width(), half);
    dispatch(&mut app, start_drag(divider)).await;
    dispatch(&mut app, move_to(divider + 25.)).await;
    assert_eq!(app.panel_width(), half - 25.);
}

#[tokio::test]
async fn spelling_menu_scrolls_after_five_single_line_suggestions() {
    let mut app = app();
    let words: Vec<_> = [
        "first",
        "a very long spelling suggestion that cannot fit on one line in the menu",
        "third",
        "fourth",
        "fifth",
        "sixth",
        "last",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let target = spellcheck::Target {
        revision: 0,
        mark: spellcheck::Mark {
            line: 0,
            bytes: 0..1,
        },
    };
    app.context_menu = Some(ContextMenu::At(
        MenuTarget::Spelling(target, Some(words.clone())),
        iced::Point::ORIGIN,
    ));
    let mut renderer = header_renderer();
    let mut ui = iced_runtime::UserInterface::build(
        app.view(),
        iced::Size::new(app.window_width, app.window_height),
        iced_runtime::user_interface::Cache::new(),
        &mut renderer,
    );
    let mut bounds = UiBounds::default();
    ui.operate(&renderer, &mut bounds);
    let first = bounds.label(&words[0]);
    let long = bounds.label(&words[1]);
    assert_eq!(long.height, first.height);
    let fifth = bounds.label("fifth").center();
    assert!(matches!(
        click_at(&mut ui, &mut renderer, fifth).as_slice(),
        [Message::CorrectSpelling(_, 4)]
    ));
    assert!(
        !click_at(&mut ui, &mut renderer, bounds.label("sixth").center())
            .iter()
            .any(|m| matches!(m, Message::CorrectSpelling(..)))
    );
    let mut messages = Vec::new();
    ui.update(
        &[iced::Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels {
                x: 0.,
                y: -app.window_height,
            },
        })],
        mouse::Cursor::Available(fifth),
        &mut renderer,
        &mut iced::advanced::clipboard::Null,
        &mut messages,
    );
    assert!(!messages.iter().any(|m| matches!(m, Message::CloseMenu)));
    assert!(matches!(
        click_at(&mut ui, &mut renderer, fifth).as_slice(),
        [Message::CorrectSpelling(_, 6)]
    ));
}

#[tokio::test]
async fn panel_slides_from_the_rail_and_reverses_without_resetting() {
    let mut app = app();
    let size = Size::new(app.window_width, app.window_height);
    let frame = |app: &mut App, elapsed| {
        let now = app.panel_motion.as_ref().unwrap().last + Duration::from_millis(elapsed);
        let _ = app.update(Message::PanelFrame(now));
    };
    let title = |app: &App| ui_bounds(app.view(), size).label("Agents");

    let _ = app.update(Message::ToggleAgents);
    let hidden = title(&app);
    assert!(hidden.x >= size.width - RAIL_WIDTH);
    frame(&mut app, 60);
    let entering = title(&app);
    settle_panel(&mut app);
    let shown = title(&app);
    assert!(shown.x < entering.x && entering.x < hidden.x);
    assert_eq!(
        entering.width, shown.width,
        "the panel slides without squeezing its contents"
    );

    let _ = app.update(Message::ToggleSettings);
    assert!(app.panel_motion.is_none(), "switch in place");
    let bounds = ui_bounds(app.view(), size);
    let account = bounds.label("Account");
    let title_bounds = bounds.label("Settings");
    let shown_center = app.center_dimensions().1;
    let _ = app.update(Message::CloseRightPanel);
    frame(&mut app, 60);
    let (_, expanding_chat) = app.center_dimensions();
    let shift = iced::Vector::new(expanding_chat - shown_center, 0.);
    let mut renderer = header_renderer();
    let mut ui =
        iced_runtime::UserInterface::build(app.view(), size, Default::default(), &mut renderer);
    let colors = theme::default_colors();
    ui.draw(
        &mut renderer,
        &theme::app(),
        &iced::advanced::renderer::Style {
            text_color: colors.text,
        },
        mouse::Cursor::Unavailable,
    );
    let pixels = crate::test_renderer::screenshot(
        &mut renderer,
        Size::new(size.width as u32, size.height as u32),
        1.,
        colors.background,
    );
    // At a partial reveal, the empty panel and rail form one continuous surface.
    // Sample the top edge, away from controls, and the moving one-pixel divider.
    let top = &pixels.as_chunks::<4>().0[..size.width as usize];
    let edge = (app.center_dimensions().0 + expanding_chat).round() as usize;
    let surface = top[edge + 1];
    assert_eq!(surface, top[top.len() - 1]);
    let background = colors.background.into_rgba8();
    for (sample, open) in [(surface, colors.right_panel), (top[edge], colors.border)] {
        let open = open.into_rgba8();
        assert_ne!(sample, background, "the moving chrome is already invisible");
        assert_ne!(sample, open, "the moving chrome is still fully opaque");
        assert!((0..3).all(|i| {
            (background[i].min(open[i])..=background[i].max(open[i])).contains(&sample[i])
        }));
    }
    let heading = title_bounds + shift;
    assert!(
        (heading.y as usize..(heading.y + heading.height) as usize).any(|y| (heading.x as usize
            ..(heading.x + heading.width) as usize)
            .any(|x| {
                let i = (y * size.width as usize + x) * 4;
                pixels[i..i + 4] == colors.text.into_rgba8()
            })),
        "the outgoing panel must still paint its heading at the moving edge"
    );
    assert!(
        click_at(&mut ui, &mut renderer, account.center() + shift).is_empty(),
        "the outgoing panel is no longer interactive"
    );
    drop(ui);
    let _ = app.update(Message::ToggleAgents);
    let reversed = title(&app);
    assert!(shown.x < reversed.x && reversed.x < hidden.x);
    assert_eq!(app.center_dimensions().1, expanding_chat);
    settle_panel(&mut app);
    assert_eq!(title(&app), shown);

    let _ = app.update(Message::CloseRightPanel);
    settle_panel(&mut app);
    assert!(app.presented_panel().is_none());
    assert!(app.center_dimensions().1 > expanding_chat);
}

#[tokio::test]
async fn reopening_before_exit_finishes_does_not_restore_dismissed_focus() {
    let mut app = app();
    let size = Size::new(app.window_width, app.window_height);
    let mut renderer = header_renderer();
    let mut cache = Default::default();
    let address = iced::advanced::widget::Id::new("browser-location");
    app.set_right_panel(Some(RightPanel::Browser));
    settle_panel(&mut app);
    for first_open in [true, false] {
        let mut ui = iced_runtime::UserInterface::build(app.view(), size, cache, &mut renderer);
        if first_open {
            ui.operate(
                &renderer,
                &mut iced::advanced::widget::operation::focusable::focus::<()>(address.clone()),
            );
        }
        let mut bounds = UiBounds::default();
        ui.operate(&renderer, &mut bounds);
        assert!(bounds.browser_field.is_some());
        assert_eq!(bounds.focused.as_ref() == Some(&address), first_open);
        cache = ui.into_cache();
        if first_open {
            app.set_right_panel(None);
            app.set_right_panel(Some(RightPanel::Browser));
        }
    }
}

#[tokio::test]
async fn rail_click_survives_the_last_frame_of_a_panel_exit() {
    use iced_runtime::UserInterface;
    let mut app = app();
    app.catalog.pinned_panels.insert(PanelShortcut::Settings);
    dispatch(&mut app, Message::ToggleSettings).await;
    let size = Size::new(app.window_width, app.window_height);
    let mut renderer = header_renderer();
    let mut ui = UserInterface::build(app.view(), size, Default::default(), &mut renderer);
    let mut bounds = UiBounds::default();
    ui.operate(&renderer, &mut bounds);
    let gear = bounds
        .containers
        .iter()
        .filter(|r| r.x >= size.width - RAIL_WIDTH)
        .map(|r| r.center())
        .find(|&p| {
            matches!(
                click_at(&mut ui, &mut renderer, p).as_slice(),
                [Message::ToggleSettings]
            )
        })
        .expect("pinned Settings button");

    let mut cache = ui.into_cache();
    let _ = app.update(Message::ToggleSettings);
    let mut messages = vec![];
    for event in [
        mouse::Event::ButtonPressed(mouse::Button::Left),
        mouse::Event::ButtonReleased(mouse::Button::Left),
    ] {
        let mut ui = UserInterface::build(app.view(), size, cache, &mut renderer);
        ui.update(
            &[iced::Event::Mouse(event)],
            mouse::Cursor::Available(gear),
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        cache = ui.into_cache();
        // The press lands while the panel is leaving, but release lands after it is gone.
        settle_panel(&mut app);
    }
    assert!(
        matches!(messages.as_slice(), [Message::ToggleSettings]),
        "one click must reopen Settings: {messages:?}"
    );
}

#[test]
fn settled_panel_dropdown_works_even_when_the_parent_constrains_its_width() {
    // The parent can allocate less than the nominal width without the panel
    // being mid-animation. Choose an option in its actual overlay.
    let full = 300.;
    let view = Element::new(panel_slide::Slide {
        mount: 1,
        open: true,
        full,
        visible: full,
        content: widget::column![
            theme::dropdown(["other", "selected"], Some("selected"), |v| {
                Message::ImageQuality(v.into())
            }),
            text("below selector"),
        ]
        .into(),
    });
    let mut renderer = header_renderer();
    let mut ui = iced_runtime::UserInterface::build(
        view,
        Size::new(full / 2., 240.),
        Default::default(),
        &mut renderer,
    );
    let mut bounds = UiBounds::default();
    ui.operate(&renderer, &mut bounds);
    let below = bounds.label("below selector");
    let selector = iced::Point::new(below.center_x(), below.y / 2.);
    click_at(&mut ui, &mut renderer, selector);
    let first = iced::Point::new(selector.x, below.y + selector.y);
    let mut messages = vec![];
    ui.update(
        &[
            iced::Event::Mouse(mouse::Event::CursorMoved { position: first }),
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        ],
        mouse::Cursor::Available(first),
        &mut renderer,
        &mut iced::advanced::clipboard::Null,
        &mut messages,
    );
    assert!(matches!(messages.as_slice(), [Message::ImageQuality(v)] if v == "other"));
}

#[tokio::test]
async fn narrower_panel_is_already_revealed_when_it_interrupts_an_expanded_browser_exit() {
    let mut app = app();
    app.window_width = 1200.;
    app.catalog.settings.settings_width = 300.;
    app.right_panel = Some(RightPanel::Browser);
    app.browser.expanded = true;
    app.browser.mounted = Some("outgoing-browser".into());

    let _ = app.update(Message::CloseRightPanel);
    assert!(
        app.browser.mounted.is_none(),
        "close detaches the live surface"
    );
    app.window_width += 120.;
    let page = ui_bounds(
        app.browser_panel(),
        Size::new(app.window_width, app.window_height),
    )
    .browser_page
    .expect("outgoing surface still drawn");
    assert_eq!(page.width, app.max_panel_width());
    let start = app.panel_motion.as_ref().unwrap().last;
    let _ = app.update(Message::PanelFrame(start + Duration::from_millis(40)));
    let target = app.catalog.settings.settings_width + DIVIDER_LINE_WIDTH;
    assert!(app.revealed_panel_width() > target);

    let _ = app.update(Message::ToggleSettings);
    let reopened = std::time::Instant::now();
    for elapsed in [0, 60, 160, 600] {
        let _ = app.update(Message::PanelFrame(
            reopened + Duration::from_millis(elapsed),
        ));
        assert_eq!(
            app.revealed_panel_width(),
            target,
            "the new panel should never retreat"
        );
    }
}

#[test]
fn sliding_panel_paints_hover_only_in_its_interactive_strip() {
    let size = Size::new(120., 60.);
    let visible = size.width / 2.;
    let mut renderer = header_renderer();
    let mut render = |open, x| {
        let view = Element::new(panel_slide::Slide {
            mount: 1,
            open,
            full: size.width,
            visible,
            content: widget::hover(
                container(space().width(Fill).height(Fill))
                    .style(|_| container::background(Color::from_rgb(1., 0., 0.))),
                container(space().width(Fill).height(Fill))
                    .style(|_| container::background(Color::WHITE)),
            ),
        });
        let mut ui =
            iced_runtime::UserInterface::build(view, size, Default::default(), &mut renderer);
        ui.draw(
            &mut renderer,
            &theme::app(),
            &Default::default(),
            mouse::Cursor::Available(iced::Point::new(x, size.height / 2.)),
        );
        let pixels = crate::test_renderer::screenshot(
            &mut renderer,
            Size::new(size.width as u32, size.height as u32),
            1.,
            Color::BLACK,
        );
        let row = &pixels.as_chunks::<4>().0[(size.height as usize / 2) * size.width as usize..];
        [row[visible as usize / 2], row[(visible * 1.5) as usize]]
    };
    let clear = Color::BLACK.into_rgba8();
    let base = Color::from_rgb(1., 0., 0.).into_rgba8();
    assert_eq!(
        render(true, visible / 2.),
        [Color::WHITE.into_rgba8(), clear]
    );
    assert_eq!(render(true, visible * 1.5), [base, clear]);
    assert_eq!(render(false, visible / 2.), [base, clear]);
}

#[test]
fn reveal_masks_new_taps_but_preserves_an_editors_existing_drag() {
    let size = Size::new(240., 80.);
    let visible = size.width / 2.;
    let content = text_editor::Content::with_text("Select across the edge of the opening panel");
    let view = Element::new(panel_slide::Slide {
        mount: 1,
        open: true,
        full: size.width,
        visible,
        content: mouse_area(text_editor(&content).on_action(Message::Editor))
            .on_press(Message::ToggleSettings)
            .into(),
    });
    let mut renderer = header_renderer();
    let mut ui = iced_runtime::UserInterface::build(view, size, Default::default(), &mut renderer);
    let mut send = |events: &[iced::Event], at| {
        let mut messages = vec![];
        ui.update(
            events,
            mouse::Cursor::Available(at),
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        messages
    };
    let inside = iced::Point::new(visible / 2., 12.);
    let behind_rail = iced::Point::new(visible * 1.5, inside.y);
    let tap = |position| {
        iced::Event::Touch(iced::touch::Event::FingerPressed {
            id: iced::touch::Finger(1),
            position,
        })
    };
    assert!(matches!(
        send(&[tap(inside)], inside).as_slice(),
        [Message::ToggleSettings]
    ));
    assert!(
        send(&[tap(behind_rail)], inside).is_empty(),
        "use the tap location, not the last cursor in the batch"
    );
    let down = iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    assert!(matches!(
        send(&[down], inside).as_slice(),
        [Message::Editor(text_editor::Action::Click(_))]
    ));
    let moved = iced::Event::Mouse(mouse::Event::CursorMoved {
        position: behind_rail,
    });
    assert!(matches!(
        send(&[moved], behind_rail).as_slice(),
        [Message::Editor(text_editor::Action::Drag(_))]
    ));
}
