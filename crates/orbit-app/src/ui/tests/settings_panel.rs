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
        let model = ASTRA.family;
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
    assert!(app.error.is_some());
    dispatch(&mut app, Message::Context("128000".into())).await;
    dispatch(&mut app, Message::ErrorDismiss).await;
    let save = app.update(Message::ApplySettings);
    assert!(
        app.right_panel == Some(RightPanel::Settings),
        "wait for persistence before closing"
    );
    drain(&mut app, save).await;
    assert!(app.right_panel != Some(RightPanel::Settings));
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
    let luna_effort = LUNA
        .efforts
        .iter()
        .copied()
        .find(|e| !ASTRA.efforts.contains(e))
        .unwrap_or(LUNA.efforts[0]);
    let astra_effort = *ASTRA.efforts.last().unwrap();
    dispatch(&mut app, Message::ToggleSettings).await;
    dispatch(&mut app, Message::SubagentModel(review, LUNA)).await;
    dispatch(
        &mut app,
        Message::SubagentEffort(review, luna_effort.into()),
    )
    .await;
    dispatch(&mut app, Message::SubagentFast(review, true)).await;
    dispatch(&mut app, Message::SubagentModel(review, ASTRA)).await;
    assert!(
        ASTRA
            .efforts
            .contains(&app.settings.subagents[&review].effort.as_str())
    );
    dispatch(
        &mut app,
        Message::SubagentEffort(review, astra_effort.into()),
    )
    .await;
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
        (ASTRA.id, astra_effort, true)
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
    let luna_effort = LUNA.efforts[LUNA.efforts.len() / 2];
    let astra_effort = *ASTRA.efforts.last().unwrap();
    let next_effort = LUNA
        .efforts
        .iter()
        .copied()
        .find(|&e| e != luna_effort)
        .unwrap();
    dispatch(
        &mut app,
        Message::ModelEffort(LUNA.family.into(), luna_effort.into()),
    )
    .await;
    dispatch(&mut app, Message::ModelFast(LUNA.family.into(), false)).await;
    dispatch(
        &mut app,
        Message::ModelEffort(ASTRA.family.into(), astra_effort.into()),
    )
    .await;
    dispatch(&mut app, Message::ModelFast(ASTRA.family.into(), true)).await;
    dispatch(&mut app, Message::Model(ASTRA.id.into())).await;
    dispatch(&mut app, Message::ApplySettings).await;
    let (catalog, _, _) = h.store.load().unwrap();
    assert_eq!(catalog.settings.model, ASTRA.id);
    assert!(catalog.settings.models[ASTRA.family].fast);

    dispatch(&mut app, Message::Create(PathBuf::from("/models"))).await;
    assert_eq!(app.current().unwrap().effort, astra_effort);
    assert!(app.current().unwrap().fast);
    dispatch(&mut app, Message::SessionModel(LUNA.id.into())).await;
    assert_eq!(app.current().unwrap().effort, luna_effort);
    assert!(!app.current().unwrap().fast);
    dispatch(&mut app, Message::SessionFast(true)).await;
    assert!(app.current().unwrap().fast);
    assert_eq!(app.current().unwrap().effort, luna_effort);

    stored_session(&mut app, PathBuf::from("/models")).await;
    let id = app.selected.clone().unwrap();
    dispatch(&mut app, Message::SessionModel(LUNA.id.into())).await;
    dispatch(&mut app, Message::SessionEffort(next_effort.into())).await;
    dispatch(&mut app, Message::SessionFast(false)).await;
    assert!(!h.store.load_session(&id).unwrap().fast);
    dispatch(&mut app, Message::New).await;
    dispatch(&mut app, Message::Select(id.clone())).await;
    assert_eq!(app.current().unwrap().model, LUNA.id);
    assert_eq!(app.current().unwrap().effort, next_effort);
    assert!(!app.current().unwrap().fast);

    // A previous Terra stays Terra, not the configured Astra default. Its
    // session overrides are independent of both families' preferences.
    h.edit(&id, |s| {
        s.model = "gpt-5.6-terra".into();
        s.effort = "low".into();
        s.fast = true;
    })
    .unwrap();
    dispatch(&mut app, Message::New).await;
    dispatch(&mut app, Message::NoticeDismiss).await;
    dispatch(&mut app, Message::Select(id.clone())).await;
    assert!(app.notice.is_some());
    let saved = h.store.load_session(&id).unwrap();
    assert_eq!(
        (saved.model.as_str(), saved.effort.as_str(), saved.fast),
        (orbit_core::models::TERRA.id, "low", true)
    );
    let live = app.current().unwrap();
    assert_eq!(
        (live.model.as_str(), live.effort.as_str(), live.fast),
        (saved.model.as_str(), saved.effort.as_str(), saved.fast)
    );

    h.edit(&id, |s| s.model = "retired-fixture-model".into())
        .unwrap();
    dispatch(&mut app, Message::New).await;
    dispatch(&mut app, Message::NoticeDismiss).await;
    dispatch(&mut app, Message::Select(id.clone())).await;
    assert!(app.notice.is_some());
    let saved = h.store.load_session(&id).unwrap();
    assert_eq!(saved.model, ASTRA.id);
    assert_eq!(saved.effort, astra_effort);
    assert!(saved.fast);
    dispatch(&mut app, Message::New).await;
    dispatch(&mut app, Message::NoticeDismiss).await;
    dispatch(&mut app, Message::Select(id)).await;
    assert!(app.notice.is_none());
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
    let size = Size::new(app.panel_width(), 720.);
    assert!(displayed_text(app.settings_panel(), size).contains("63%"));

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
    assert!(!displayed_text(app.settings_panel(), size).contains("63%"));

    dispatch(&mut app, Message::Account(None)).await;
    dispatch(&mut app, Message::Account(Some("second".into()))).await;
    assert_ne!(app.account_generation, generation);
    dispatch(&mut app, Message::AccountLimits(generation, Ok(limits))).await;
    assert!(app.account_limits.is_none());
    assert!(!displayed_text(app.settings_panel(), size).contains("63%"));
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
        {"id":"first","title":"First credit","status":"available","expires_at": chrono::Utc::now() + chrono::TimeDelta::hours(60)},
        {"id":"second","title":"Second credit","status":"available","expires_at":null}
    ]))
    .unwrap();
    let poll = Message::ResetCredits(generation, Ok(credits));
    dispatch(&mut app, poll.clone()).await;
    dispatch(&mut app, Message::ToggleSettings).await;
    let size = Size::new(app.panel_width(), 900.);
    let mut renderer = header_renderer();
    let mut actions = Vec::new();
    {
        let mut ui = iced_runtime::UserInterface::build(
            app.settings_panel(),
            size,
            Default::default(),
            &mut renderer,
        );
        let mut bounds = UiBounds::default();
        ui.operate(&renderer, &mut bounds);
        for (_, rect) in &bounds.labels {
            if let [msg @ Message::UseReset(..)] =
                click_at(&mut ui, &mut renderer, rect.center()).as_slice()
            {
                actions.push(msg.clone());
            }
        }
    }
    assert_eq!(actions.len(), 2);
    assert!(
        actions
            .iter()
            .any(|m| matches!(m, Message::UseReset(_, id) if id == "first"))
    );
    let use_second = actions
        .into_iter()
        .find(|m| matches!(m, Message::UseReset(_, id) if id == "second"))
        .expect("reset button targeting second credit");
    dispatch(&mut app, use_second).await;
    assert!(matches!(&app.modal, Some(Modal::UseReset(id)) if id == "second"));
    // Leave the network task unpolled and deliver its result as the service would.
    drop(app.update(Message::Confirm));
    assert_eq!(app.resets.pending.as_deref(), Some("second"));
    dispatch(
        &mut app,
        Message::ResetUsed(generation, Ok(ResetOutcome::Reset)),
    )
    .await;
    assert!(app.resets.pending.is_none());
    assert!(app.resets.feedback.is_none());
    dispatch(&mut app, poll.clone()).await;
    assert!(app.resets.list.is_none());

    dispatch(&mut app, Message::Account(Some("second account".into()))).await;
    dispatch(&mut app, poll).await;
    assert!(app.resets.list.is_none());
}
