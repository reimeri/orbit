use super::*;
use orbit_core::models::{ASTRA, LUNA};

#[tokio::test]
async fn dismissing_settings_discards_drafts_but_keeps_saved_values() {
    for dismiss in [
        Message::CancelSettings,
        Message::ToggleSettings,
        Message::ToggleAgents,
        footer_key(keyboard::key::Named::Escape),
    ] {
        let mut app = app();
        let model = ASTRA.id;
        for saved_fast in [false, true] {
            dispatch(&mut app, Message::ToggleSettings).await;
            dispatch(&mut app, Message::ModelFast(model.into(), saved_fast)).await;
            dispatch(&mut app, Message::Context("128000".into())).await;
            dispatch(&mut app, Message::Threshold("75".into())).await;
            dispatch(&mut app, Message::ApplySettings).await;
            assert!(app.right_panel != Some(RightPanel::Settings));

            dispatch(&mut app, Message::ToggleSettings).await;
            dispatch(&mut app, Message::ModelFast(model.into(), !saved_fast)).await;
            dispatch(&mut app, Message::Context("invalid".into())).await;
            dispatch(&mut app, Message::Threshold("42".into())).await;
            dispatch(&mut app, Message::ApiKey("unsaved-key".into())).await;
            dispatch(&mut app, Message::Font(19.)).await;
            assert_eq!(app.catalog.settings.models[model].fast, saved_fast);

            dispatch(&mut app, dismiss.clone()).await;
            assert!(app.right_panel != Some(RightPanel::Settings));
            assert!(app.api_key_draft.is_empty());
            dispatch(&mut app, Message::ToggleSettings).await;
            assert!(app.right_panel == Some(RightPanel::Settings));
            assert_eq!(app.settings.models[model].fast, saved_fast);
            assert_eq!(app.context_text, "128000");
            assert_eq!(app.threshold_text, "75");
            assert_eq!(app.settings.font_size, 19.);
            let saved = app.harness.as_ref().unwrap().store.load().unwrap().0;
            assert_eq!(saved.settings.models[model].fast, saved_fast);
            assert_eq!(saved.settings.font_size, 19.);
            dispatch(&mut app, Message::CancelSettings).await;
        }
    }
}

#[tokio::test]
async fn save_closes_settings_only_after_success_and_autosave_keeps_it_open() {
    let mut app = app();
    app.right_panel = Some(RightPanel::Settings);
    dispatch(&mut app, Message::Font(17.)).await;
    assert!(app.right_panel == Some(RightPanel::Settings));
    dispatch(&mut app, Message::Context("invalid".into())).await;
    dispatch(&mut app, Message::ApplySettings).await;
    assert!(app.right_panel == Some(RightPanel::Settings));
    assert!(
        app.error
            .as_ref()
            .unwrap()
            .contains("numeric context limit")
    );
    dispatch(&mut app, Message::Context("128000".into())).await;
    let settings_path = app
        .harness
        .as_ref()
        .unwrap()
        .store
        .root()
        .join("settings.json");
    std::fs::remove_file(&settings_path).unwrap();
    std::fs::create_dir(&settings_path).unwrap();
    dispatch(&mut app, Message::ApplySettings).await;
    assert!(app.right_panel == Some(RightPanel::Settings));
    assert!(
        app.error
            .as_ref()
            .unwrap()
            .contains("Could not save settings")
    );
    std::fs::remove_dir(&settings_path).unwrap();
    dispatch(&mut app, Message::ErrorDismiss).await;
    let epoch = app.view_epoch;
    let save = app.update(Message::ApplySettings);
    assert!(
        app.right_panel == Some(RightPanel::Settings),
        "wait for persistence before closing"
    );
    drain(&mut app, save).await;
    assert!(app.right_panel != Some(RightPanel::Settings));
    assert_ne!(app.view_epoch, epoch);
    assert!(app.error.is_none());
    assert_eq!(
        app.harness
            .as_ref()
            .unwrap()
            .store
            .load()
            .unwrap()
            .0
            .settings
            .context_limit,
        128000
    );
}

#[tokio::test]
async fn delayed_settings_reply_respects_new_edits_and_overlapping_autosaves() {
    // Hold the real worker's reply, not the write itself. No timing sleeps.
    for (fail, reopen) in [(false, false), (false, true), (true, true)] {
        let mut app = app();
        let store = app.harness.as_ref().unwrap().store.clone();
        let path = store.root().join("settings.json");
        let original = app.catalog.settings.context_limit;
        dispatch(&mut app, Message::ToggleSettings).await;
        dispatch(&mut app, Message::Context("96000".into())).await;
        if fail {
            std::fs::create_dir(&path).unwrap(); // Atomic rename must fail.
        }
        let apply = app.update(Message::ApplySettings);
        assert_eq!(app.catalog.settings.context_limit, original);
        if reopen {
            dispatch(&mut app, Message::CancelSettings).await;
            dispatch(&mut app, Message::ToggleSettings).await;
            assert_eq!(app.context_text, "96000", "reopen the submitted draft");
        }
        dispatch(&mut app, Message::Context("144000".into())).await;
        if fail {
            let barrier = app.io.run(|| Message::External(Ok(())));
            drain(&mut app, barrier).await;
            std::fs::remove_dir(&path).unwrap();
        }
        // The autosave runs after Apply on disk, but before its reply in the UI.
        dispatch(&mut app, Message::Font(21.)).await;
        dispatch(&mut app, Message::Theme("Solarized Light")).await;
        let expected = if fail { original } else { 96_000 };
        let saved = store.load().unwrap().0.settings;
        assert_eq!((saved.context_limit, saved.font_size), (expected, 21.));
        assert_eq!(saved.theme, "Solarized Light");
        drain(&mut app, apply).await;
        assert!(
            app.right_panel == Some(RightPanel::Settings),
            "the reply must not close the current edit"
        );
        assert_eq!(app.context_text, "144000");
        assert_eq!(app.catalog.settings.context_limit, expected);
        assert_eq!(app.catalog.settings.font_size, 21.);
        assert_eq!(app.theme(), Theme::SolarizedLight);
        if fail {
            assert!(
                app.error
                    .as_deref()
                    .unwrap()
                    .contains("Could not save settings")
            );
        }
        dispatch(&mut app, Message::CancelSettings).await;
        dispatch(&mut app, Message::ToggleSettings).await;
        assert_eq!(app.context_text, expected.to_string());
    }
}

#[tokio::test]
async fn successful_settings_save_does_not_close_an_untouched_reopened_panel() {
    let mut app = app();
    dispatch(&mut app, Message::ToggleSettings).await;
    dispatch(&mut app, Message::Threshold("65".into())).await;
    let apply = app.update(Message::ApplySettings);
    dispatch(&mut app, Message::CancelSettings).await;
    dispatch(&mut app, Message::ToggleSettings).await;
    drain(&mut app, apply).await;
    assert!(app.right_panel == Some(RightPanel::Settings));
    assert_eq!(app.threshold_text, "65");
    assert_eq!(app.catalog.settings.compact_percent, 65);
}

#[tokio::test]
async fn subagent_edits_are_staged_and_saved_independently() {
    let mut app = app();
    let review = Profile::Review;
    dispatch(&mut app, Message::ToggleSettings).await;
    dispatch(&mut app, Message::SubagentModel(review, LUNA)).await;
    dispatch(&mut app, Message::SubagentEffort(review, "none".into())).await;
    dispatch(&mut app, Message::SubagentFast(review, true)).await;
    dispatch(&mut app, Message::SubagentModel(review, ASTRA)).await;
    assert!(
        ASTRA
            .efforts
            .contains(&app.settings.subagents[&review].effort.as_str())
    );
    dispatch(&mut app, Message::SubagentEffort(review, "max".into())).await;
    assert_eq!(app.catalog.settings.subagents[&review], review.defaults());
    dispatch(&mut app, Message::ApplySettings).await;
    let saved = app
        .harness
        .as_ref()
        .unwrap()
        .store
        .load()
        .unwrap()
        .0
        .settings;
    let config = &saved.subagents[&review];
    assert_eq!(
        (config.model.as_str(), config.effort.as_str(), config.fast),
        (ASTRA.id, "max", true)
    );
    assert_eq!(
        saved.subagents[&Profile::Explore],
        Profile::Explore.defaults()
    );
    assert_eq!(saved.models, Settings::default().models);
}

#[tokio::test]
async fn model_defaults_footer_fast_and_retired_session_recovery_persist() {
    let mut app = app();
    let h = app.harness.as_ref().unwrap().clone();
    dispatch(
        &mut app,
        Message::ModelEffort(LUNA.id.into(), "medium".into()),
    )
    .await;
    dispatch(&mut app, Message::ModelFast(LUNA.id.into(), false)).await;
    dispatch(
        &mut app,
        Message::ModelEffort(ASTRA.id.into(), "max".into()),
    )
    .await;
    dispatch(&mut app, Message::ModelFast(ASTRA.id.into(), true)).await;
    dispatch(&mut app, Message::Model(ASTRA.id.into())).await;
    dispatch(&mut app, Message::ApplySettings).await;
    let (catalog, _, _) = h.store.load().unwrap();
    assert_eq!(catalog.settings.model, ASTRA.id);
    assert!(catalog.settings.models[ASTRA.id].fast);
    dispatch(&mut app, Message::Create(PathBuf::from("/models"))).await;
    assert_eq!(app.current().unwrap().effort, "max");
    assert!(app.current().unwrap().fast);
    dispatch(&mut app, Message::SessionModel(LUNA.id.into())).await;
    assert_eq!(app.current().unwrap().effort, "medium");
    assert!(!app.current().unwrap().fast);
    dispatch(&mut app, Message::SessionFast(true)).await;
    assert!(app.current().unwrap().fast);
    assert_eq!(app.current().unwrap().effort, "medium");
    // The persisted session uses a retired model and must recover without losing history.
    let mut session = Session::new(PathBuf::from("/models"), &catalog.settings);
    session.model = "gpt-6.1-sol".into();
    session.effort = "low".into();
    session.fast = false;
    session.entries.push(Entry::new(
        EntryKind::User {
            questionnaire: None,
            skills: vec![],
            tagged_files: vec![],
            attachments: vec![],
            sent_at: 1_750_000_123,
            steering: false,
        },
        "Keep this transcript",
    ));
    session.draft = "Keep this draft".into();
    let id = session.id.clone();
    h.store.save_session(&session).unwrap();
    dispatch(&mut app, Message::Select(id.clone())).await;
    let saved = h.store.load_session(&id).unwrap();
    assert_eq!(saved.model, ASTRA.id);
    assert_eq!(saved.effort, "max");
    assert!(saved.fast);
    assert_eq!(saved.entries[0].text, "Keep this transcript");
    assert_eq!(app.editor.text(), "Keep this draft");
    let notice = &app.notice.as_ref().unwrap().0;
    assert!(notice.contains(ASTRA.name));
    assert!(!notice.contains("gpt-"));
    dispatch(&mut app, Message::SessionEffort("high".into())).await;
    dispatch(&mut app, Message::SessionFast(false)).await;
    assert!(!h.store.load_session(&id).unwrap().fast);
    dispatch(&mut app, Message::NoticeDismiss).await;
    dispatch(&mut app, Message::New).await;
    dispatch(&mut app, Message::Select(id)).await;
    assert!(app.notice.is_none());
    assert_eq!(app.current().unwrap().effort, "high");
    assert!(!app.current().unwrap().fast);
}

#[tokio::test]
async fn retired_model_recovery_retries_failed_selection_without_losing_notice() {
    let mut app = app();
    let h = app.harness.as_ref().unwrap().clone();
    let defaults = app.catalog.settings.models[&app.catalog.settings.model].clone();
    let mut session = Session::new(PathBuf::from("/recovery"), &app.catalog.settings);
    session.model = "retired-model".into();
    session.effort = "low".into();
    session.fast = true;
    let id = session.id.clone();
    h.store.save_session(&session).unwrap();
    let db = rusqlite::Connection::open(h.store.root().join("sessions.sqlite3")).unwrap();
    // An unchanged shared draft no longer needs a write on navigation.
    dispatch(&mut app, Message::Create(session.project.clone())).await;
    type_message(&mut app, "Unsaved outgoing draft").await;
    sqlite::fail_writes(&db, "new_session_draft", "fixture draft failure");
    let pending_autosave = app.update(Message::SaveDraft);
    dispatch(&mut app, Message::Select(id.clone())).await;
    assert!(
        app.error
            .as_ref()
            .unwrap()
            .contains("fixture draft failure")
    );
    assert!(app.selected.is_none() && app.notice.is_none());
    assert_eq!(app.editor.text(), "Unsaved outgoing draft");
    assert_eq!(h.store.load_session(&id).unwrap().model, "retired-model");
    drain(&mut app, pending_autosave).await;
    sqlite::allow_writes(&db, "new_session_draft");

    stored_session(&mut app, session.project.clone()).await;
    let outgoing = app.selected.clone().unwrap();
    sqlite::fail_writes(&db, "sessions", "fixture model failure");
    dispatch(&mut app, Message::Select(id.clone())).await;
    assert!(
        app.error
            .as_ref()
            .unwrap()
            .contains("fixture model failure")
    );
    dispatch(&mut app, Message::Changed).await;
    assert_eq!(app.current().unwrap().id, outgoing);
    assert!(app.notice.is_none());
    assert_eq!(h.store.load_session(&id).unwrap().model, "retired-model");
    sqlite::allow_writes(&db, "sessions");
    dispatch(&mut app, Message::ErrorDismiss).await;
    dispatch(&mut app, Message::Select(id.clone())).await;
    assert_eq!(app.selected.as_ref(), Some(&id));
    assert!(app.error.is_none());
    assert!(app.notice.as_ref().unwrap().0.contains("previous model"));
    let saved = h.store.load_session(&id).unwrap();
    assert_eq!(saved.model, app.catalog.settings.model);
    assert_eq!(saved.effort, defaults.effort);
    assert_eq!(saved.fast, defaults.fast);
    // Deterministic expiry, without sleeping or an always-on timer.
    app.notice.as_mut().unwrap().1 = std::time::Instant::now() - NOTICE_DURATION;
    dispatch(&mut app, Message::NoticeTick).await;
    assert!(app.notice.is_none());
}

#[tokio::test]
async fn billing_choices_link_to_account_only_when_a_key_is_needed() {
    use orbit_core::image_tools::Backend;
    let mut app = app();
    app.settings_tab = SettingsTab::Images;
    let mut renderer = header_renderer();
    for (backend, configured, needs_key) in [
        (Backend::Codex, false, false),
        (Backend::Api, false, true),
        (Backend::Api, true, false),
    ] {
        app.settings.images.backend = backend;
        app.api_key_configured = configured;
        let mut ui = iced_runtime::UserInterface::build(
            app.settings_panel(),
            iced::Size::new(app.panel_width(), 740.),
            iced_runtime::user_interface::Cache::new(),
            &mut renderer,
        );
        let mut bounds = UiBounds::default();
        ui.operate(&renderer, &mut bounds);
        for (label, target) in [("Codex", Backend::Codex), ("OpenAI API", Backend::Api)] {
            let messages = click_at(&mut ui, &mut renderer, bounds.label(label).center());
            assert!(matches!(messages.as_slice(), [Message::ImageBackend(b)] if *b == target));
        }
        let link = bounds
            .labels
            .iter()
            .find(|(s, _)| s == "Add key in Account");
        assert_eq!(link.is_some(), needs_key);
        if let Some((_, rect)) = link {
            assert!(matches!(
                click_at(&mut ui, &mut renderer, rect.center()).as_slice(),
                [Message::SettingsTab(SettingsTab::Account)]
            ));
        }
    }
}

#[tokio::test]
async fn model_switches_align_with_header_and_edit_their_own_row() {
    let mut app = app();
    app.settings_tab = SettingsTab::Models;
    let mut renderer = header_renderer();
    app.window_width = 1800.;
    for width in [260., 700.] {
        app.catalog.settings.settings_width = width;
        let mut ui = iced_runtime::UserInterface::build(
            app.settings_panel(),
            iced::Size::new(width, 760.),
            iced_runtime::user_interface::Cache::new(),
            &mut renderer,
        );
        let mut bounds = UiBounds::default();
        ui.operate(&renderer, &mut bounds);
        let fast_x = bounds.label("FAST").center_x();
        assert!(fast_x < width);
        let name_x = bounds.label(MODELS[0].name).x;
        for model in MODELS {
            let name = bounds.label(model.name);
            assert_eq!(name.x, name_x);
            let id = bounds.label(model.id);
            let row_y = (name.y + id.y + id.height) / 2.;
            let messages = click_at(&mut ui, &mut renderer, iced::Point::new(fast_x, row_y));
            assert!(
                matches!(messages.as_slice(), [Message::ModelFast(id, on)]
                if id == model.id && *on != app.settings.models[model.id].fast),
                "wrong switch at {width} for {}: {messages:?}",
                model.name
            );
        }
        for profile in Profile::ALL {
            let name = bounds.label(profile.label());
            assert_eq!(name.x, name_x);
            let y = name.center_y();
            let messages = click_at(&mut ui, &mut renderer, iced::Point::new(fast_x, y));
            assert!(
                matches!(messages.as_slice(), [Message::SubagentFast(p, on)]
                if *p == profile && *on != app.settings.subagents[&profile].fast),
                "wrong switch at {width} for {profile:?}: {messages:?}"
            );
        }
    }
}

#[test]
fn settings_dropdown_outside_click_activates_controls() {
    use iced_runtime::{UserInterface, user_interface::Cache};
    let mut renderer = header_renderer();
    // Exercise targets before and after the dropdown in widget traversal:
    // capturing the close event must not suppress either target's press.
    for target in ["Before", "After"] {
        let view = row![
            theme::button(text("Before")).on_press(Message::ToggleSettings),
            theme::dropdown(["Selected", "Other"], Some("Selected"), |value| {
                Message::ImageQuality(value.into())
            })
            .on_open(Message::ToggleFooterMenu)
            .on_close(Message::CloseMenu)
            .width(iced::Shrink),
            theme::button(text("After")).on_press(Message::ToggleSettings),
        ]
        .spacing(20);
        let mut ui = UserInterface::build(
            view,
            iced::Size::new(600., 300.),
            Cache::new(),
            &mut renderer,
        );
        let mut bounds = UiBounds::default();
        ui.operate(&renderer, &mut bounds);
        let before = bounds.label("Before");
        let after = bounds.label("After");
        let selector =
            iced::Point::new((before.x + before.width + after.x) / 2., before.center_y());
        assert!(matches!(
            click_at(&mut ui, &mut renderer, selector).as_slice(),
            [Message::ToggleFooterMenu]
        ));
        let messages = click_at(&mut ui, &mut renderer, bounds.label(target).center());
        assert!(
            matches!(
                messages.as_slice(),
                [Message::CloseMenu, Message::ToggleSettings]
            ),
            "{target}: {messages:?}"
        );
        assert!(matches!(
            click_at(&mut ui, &mut renderer, selector).as_slice(),
            [Message::ToggleFooterMenu]
        ));
        assert!(matches!(
            click_at(&mut ui, &mut renderer, selector).as_slice(),
            [Message::CloseMenu]
        ));
    }
}

#[tokio::test]
async fn hide_working_sessions_setting_toggles_live_persists_and_defaults_off() {
    let mut app = app();
    assert!(!app.catalog.settings.hide_working_sessions);
    app.right_panel = Some(RightPanel::Settings);
    app.settings_tab = SettingsTab::General;
    let mut renderer = header_renderer();
    let width = app.panel_width();
    let messages = {
        let mut ui = iced_runtime::UserInterface::build(
            app.settings_panel(),
            iced::Size::new(width, 760.),
            iced_runtime::user_interface::Cache::new(),
            &mut renderer,
        );
        let mut bounds = UiBounds::default();
        ui.operate(&renderer, &mut bounds);
        let label = bounds.label("Hide working sessions");
        let switch = bounds
            .containers
            .iter()
            .filter(|b| {
                b.y <= label.center_y() && b.y + b.height >= label.center_y() && b.x > label.x
            })
            .min_by(|a, b| a.width.total_cmp(&b.width))
            .expect("Hide working sessions switch");
        click_at(
            &mut ui,
            &mut renderer,
            iced::Point::new(switch.x + switch.width - 10., label.center_y()),
        )
    };
    assert!(matches!(messages.as_slice(), [Message::HideWorking(true)]));
    dispatch(&mut app, Message::HideWorking(true)).await;
    dispatch(&mut app, Message::CancelSettings).await;
    assert!(
        app.catalog.settings.hide_working_sessions,
        "live appearance toggle must survive cancelling staged settings"
    );
    let saved = app
        .harness
        .as_ref()
        .unwrap()
        .store
        .load()
        .unwrap()
        .0
        .settings;
    assert!(saved.hide_working_sessions);
}

#[tokio::test]
async fn account_limits_display_and_do_not_cross_logins() {
    use orbit_core::auth::limits::Window;
    let mut app = app();
    dispatch(&mut app, Message::Account(Some("first".into()))).await;
    let generation = app.account_generation;
    dispatch(&mut app, Message::ResetCredits(generation, Ok(vec![]))).await;
    let limits = AccountLimits {
        plan_type: Some("pro".into()),
        five_hour: None,
        weekly: Some(Window {
            remaining: 63,
            resets_at: Some(orbit_core::store::now() + 3 * 3600),
        }),
    };
    dispatch(
        &mut app,
        Message::AccountLimits(generation, Ok(limits.clone())),
    )
    .await;
    dispatch(&mut app, Message::ToggleSettings).await;
    let mut renderer = header_renderer();
    let labels = |app: &App, renderer: &mut iced::Renderer| {
        let mut ui = iced_runtime::UserInterface::build(
            app.view(),
            Size::new(1050., 720.),
            Default::default(),
            renderer,
        );
        let mut bounds = UiBounds::default();
        ui.operate(renderer, &mut bounds);
        bounds
            .labels
            .into_iter()
            .map(|(label, _)| label)
            .collect::<Vec<_>>()
    };
    let visible = labels(&app, &mut renderer);
    for label in ["PRO", "63%", "Weekly", "USAGE LIMITS"] {
        assert!(visible.iter().any(|s| s == label), "{label}");
    }
    assert!(!visible.iter().any(|s| s == "5-hour" || s == "Not reported"));
    dispatch(
        &mut app,
        Message::AccountLimits(
            generation,
            Ok(AccountLimits {
                plan_type: Some("pro".into()),
                ..Default::default()
            }),
        ),
    )
    .await;
    let visible = labels(&app, &mut renderer);
    assert!(visible.iter().any(|s| s == "PRO"));
    assert!(!visible.iter().any(|s| s == "USAGE LIMITS" || s == "Weekly"));
    dispatch(&mut app, Message::Account(None)).await;
    dispatch(&mut app, Message::Account(Some("second".into()))).await;
    dispatch(&mut app, Message::AccountLimits(generation, Ok(limits))).await;
    let visible = labels(&app, &mut renderer);
    assert!(visible.iter().any(|s| s == "Checking limits…"));
    assert!(!visible.iter().any(|s| s == "63%" || s == "PRO"));
}

#[tokio::test]
async fn reset_buttons_select_their_credit_and_spent_rows_cannot_return_from_an_old_poll() {
    let mut app = app();
    dispatch(&mut app, Message::Account(Some("first".into()))).await;
    let generation = app.account_generation;
    dispatch(
        &mut app,
        Message::AccountLimits(generation, Ok(AccountLimits::default())),
    )
    .await;
    let credits: Vec<ResetCredit> = serde_json::from_value(serde_json::json!([
        {"id":"first","status":"available","expires_at": chrono::Utc::now() + chrono::TimeDelta::hours(60)},
        {"id":"second","status":"available","expires_at":null}
    ]))
    .unwrap();
    let poll = Message::ResetCredits(generation, Ok(credits));
    dispatch(&mut app, poll.clone()).await;
    dispatch(&mut app, Message::ToggleSettings).await;
    let size = Size::new(app.panel_width(), 900.);
    let mut renderer = header_renderer();
    let messages = {
        let mut ui = iced_runtime::UserInterface::build(
            app.settings_panel(),
            size,
            Default::default(),
            &mut renderer,
        );
        let mut bounds = UiBounds::default();
        ui.operate(&renderer, &mut bounds);
        assert!(
            bounds
                .labels
                .iter()
                .any(|(text, _)| text == "Expires in 2d")
        );
        let permanent = bounds.label("No expiration date");
        let buttons: Vec<_> = bounds
            .labels
            .iter()
            .filter(|(text, _)| text == "Use reset")
            .collect();
        assert_eq!(buttons.len(), 2);
        let button = buttons
            .into_iter()
            .min_by_key(|(_, b)| (b.center_y() - permanent.center_y()).abs() as u32)
            .unwrap();
        click_at(&mut ui, &mut renderer, button.1.center())
    };
    let [use_reset] = messages.as_slice() else {
        panic!("expected a reset action: {messages:?}")
    };
    dispatch(&mut app, use_reset.clone()).await;
    assert!(matches!(&app.modal, Some(Modal::UseReset(id)) if id == "second"));
    // Leave the network task unpolled and deliver its result as the service would.
    drop(app.update(Message::Confirm));
    assert!(displayed_text(app.settings_panel(), size).contains("Applying…"));
    dispatch(
        &mut app,
        Message::ResetUsed(generation, Ok(ResetOutcome::Reset)),
    )
    .await;
    dispatch(&mut app, poll.clone()).await;
    let panel = displayed_text(app.settings_panel(), size);
    assert!(panel.contains("Reset applied."));
    assert!(!panel.contains("Use reset"));

    dispatch(&mut app, Message::Account(Some("second account".into()))).await;
    dispatch(&mut app, poll).await;
    let panel = displayed_text(app.settings_panel(), size);
    assert!(!panel.contains("Use reset") && !panel.contains("Reset applied."));
}

#[tokio::test]
async fn hovering_settings_reveals_both_limits_without_intercepting_settings_click() {
    use iced::advanced::Renderer as _;
    use orbit_core::auth::limits::Window;
    let mut app = app();
    let now = orbit_core::store::now();
    app.account = Some("fixture".into());
    app.account_limits = Some(Ok(AccountLimits {
        plan_type: None,
        five_hour: Some(Window {
            remaining: 64,
            resets_at: Some(now + 7800),
        }),
        weekly: Some(Window {
            remaining: 18,
            resets_at: Some(now + 273600),
        }),
    }));
    let size = Size::new(400., 260.);
    let colors = &app.preset().colors;
    let mut renderer = header_renderer();
    let control = app.settings_control();
    let mut ui = iced_runtime::UserInterface::build(
        container(control)
            .align_right(Fill)
            .align_bottom(Fill)
            .padding(10),
        size,
        Default::default(),
        &mut renderer,
    );
    let mut bounds = UiBounds::default();
    ui.operate(&renderer, &mut bounds);
    let control = bounds
        .containers
        .iter()
        .min_by(|a, b| a.area().total_cmp(&b.area()))
        .unwrap();
    let target = control.center();
    let mut frame = |cursor: mouse::Cursor| {
        ui.update(
            &[iced::Event::Window(window::Event::RedrawRequested(
                iced::time::Instant::now(),
            ))],
            cursor,
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut vec![],
        );
        renderer.reset(iced::Rectangle::with_size(size));
        ui.draw(
            &mut renderer,
            &app.preset().theme,
            &iced::advanced::renderer::Style {
                text_color: colors.text,
            },
            cursor,
        );
        crate::test_renderer::screenshot(&mut renderer, Size::new(800, 520), 2., colors.background)
    };
    let idle = frame(mouse::Cursor::Unavailable);
    let hovered = frame(mouse::Cursor::Available(target));
    // Each ring's tint is present on the gear when idle and on its corresponding
    // progress bar to the left only when the tooltip is visible.
    for (tint, wraps_past_half) in [(colors.accent, true), (colors.warning, false)] {
        let rgb = tint.into_rgba8();
        let painted_between = |frame: &[u8], x: std::ops::Range<f32>| {
            frame.as_chunks::<4>().0.iter().enumerate().any(|(i, c)| {
                x.contains(&((i % 800) as f32 / 2.))
                    && c[..3].iter().zip(rgb).all(|(a, b)| a.abs_diff(b) <= 2)
            })
        };
        assert!(painted_between(&idle, target.x..size.width));
        // Clockwise from noon: 64% reaches the left half, 18% does not.
        assert_eq!(painted_between(&idle, control.x..target.x), wraps_past_half);
        assert!(!painted_between(&idle, 0.0..control.x));
        assert!(painted_between(&hovered, 0.0..control.x));
    }
    assert!(matches!(
        click_at(&mut ui, &mut renderer, target).as_slice(),
        [Message::ToggleSettings]
    ));
}

fn weekly_limit_app() -> App {
    use orbit_core::auth::limits::Window;
    let mut app = app();
    app.account = Some("fixture".into());
    app.account_limits = Some(Ok(AccountLimits {
        plan_type: None,
        weekly: Some(Window {
            remaining: 100,
            resets_at: None,
        }),
        five_hour: None,
    }));
    app
}

#[tokio::test]
async fn typing_a_marked_word_keeps_the_settings_gear_visible() {
    let mut app = weekly_limit_app();
    app.catalog.pinned_panels.insert(PanelShortcut::Settings);
    let mut session = Session::new("/chat".into(), &app.catalog.settings);
    session.accept("Review this change".into());
    app.selected = Some(session.id.clone());
    app.current_session = Some(session);
    // Leave room next to the transcript for the prompt rail to draw.
    app.window_width +=
        app.catalog.settings.chat_width - app.center_dimensions().1 + app.panel_width();
    app.rebuild_transcript();
    app.prepare_visible();
    app.editor = text_editor::Content::with_text("recieve");
    app.spellcheck.marks = vec![spellcheck::Mark {
        line: 0,
        bytes: 0..7,
    }];
    let size = Size::new(app.window_width, app.window_height);
    let mut renderer = header_renderer();
    let mut cache = iced_runtime::user_interface::Cache::new();
    let mut gear = |app: &App| {
        let mut ui = iced_runtime::UserInterface::build(
            app.view(),
            size,
            std::mem::take(&mut cache),
            &mut renderer,
        );
        let mut bounds = UiBounds::default();
        ui.operate(&renderer, &mut bounds);
        let control = bounds
            .containers
            .iter()
            .filter(|r| r.x >= size.width - RAIL_WIDTH)
            .find(|r| {
                matches!(
                    click_at(&mut ui, &mut renderer, r.center()).as_slice(),
                    [Message::ToggleSettings]
                )
            })
            .expect("pinned Settings gear");
        let colors = &app.preset().colors;
        ui.draw(
            &mut renderer,
            &app.preset().theme,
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
        cache = ui.into_cache();
        // Sample the middle of the button, inside the limit ring. The scanline
        // crosses the gear's hub as well as its transparent center.
        let start = control.center_y() as usize * size.width as usize;
        let left = (control.x + control.width * 0.25) as usize;
        let right = (control.x + control.width * 0.75) as usize;
        pixels.as_chunks::<4>().0[start + left..start + right].to_vec()
    };
    let before = gear(&app);
    assert!(
        before.iter().any(|pixel| pixel != &before[0]),
        "baseline gear must be visible"
    );
    // While typing, only the mark under the caret is suppressed.
    app.spellcheck.typing_at = Some(text_editor::Position { line: 0, column: 7 });
    let during = gear(&app);
    assert!(
        before == during,
        "Suppressing the composing word's underline must not clip the Settings gear"
    );
}

#[tokio::test]
async fn settings_gear_and_limit_ring_snap_as_one_icon() {
    let app = weekly_limit_app();
    let mut renderer = header_renderer();
    let size = Size::new(64., 64.);
    for scale in [1., 1.5] {
        let mut at = |inset: f32| {
            let mut ui = iced_runtime::UserInterface::build(
                container(app.settings_control()).padding(inset),
                size,
                Default::default(),
                &mut renderer,
            );
            ui.draw(
                &mut renderer,
                &app.preset().theme,
                &iced::advanced::renderer::Style {
                    text_color: app.preset().colors.text,
                },
                mouse::Cursor::Unavailable,
            );
            crate::test_renderer::screenshot(
                &mut renderer,
                Size::new((size.width * scale) as u32, (size.height * scale) as u32),
                scale,
                app.preset().colors.background,
            )
        };
        // Both edges of the icon land on the same physical pixels at these
        // two origins. The hub shouldn't shift independently inside the ring.
        assert!(
            at(8.) == at(7.8),
            "gear shifted within its ring at {scale}×"
        );
    }
}
