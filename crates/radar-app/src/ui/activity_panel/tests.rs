use super::*;
use crate::ui::tests::{app, dispatch};
use iced::futures::{StreamExt, stream};
use iced_runtime::futures::subscription;

async fn report_message(app: &App) -> Message {
    let mut updates = stream::select_all(
        subscription::into_recipes(app.activity_subscription())
            .into_iter()
            .map(|recipe| recipe.stream(stream::pending().boxed())),
    );
    updates.next().await.expect("activity report")
}

#[tokio::test]
async fn overview_records_limits_while_closed_and_ignores_stale_polls() {
    let mut app = app();
    let store = app.harness.as_ref().unwrap().store.clone();
    let login = |id: &str| {
        store
            .write(
                "auth.json",
                &radar_core::auth::Credentials {
                    access_token: "fixture".into(),
                    refresh_token: "fixture".into(),
                    expires_at: 0,
                    account_id: Some(id.into()),
                    email: None,
                },
            )
            .unwrap();
        Harness::new(store.clone(), vec![]).unwrap()
    };
    app.harness = Some(login("one"));
    dispatch(&mut app, Message::Account(Some("account".into()))).await;
    let poll = Message::AccountLimits(
        app.account_generation,
        Ok(AccountLimits {
            weekly: Some(radar_core::auth::limits::Window {
                remaining: 67,
                resets_at: None,
            }),
            ..Default::default()
        }),
    );
    dispatch(&mut app, poll.clone()).await;
    dispatch(&mut app, msg(Action::Toggle)).await;
    let Message::Activity(Action::Report(_, Ok(first))) = report_message(&app).await else {
        panic!()
    };
    assert_eq!(first.limits.weekly.points[0].remaining, 67);
    assert!(first.limits.five_hour.points.is_empty());

    app.harness = Some(login("two"));
    dispatch(&mut app, Message::Account(Some("account".into()))).await;
    dispatch(&mut app, poll).await;
    let Message::Activity(Action::Report(_, Ok(second))) = report_message(&app).await else {
        panic!()
    };
    assert!(second.limits.weekly.points.is_empty());
}

#[tokio::test]
async fn activity_follows_the_open_panel_and_rejects_stale_results() {
    let mut app = app();
    let path = app.smoke_dir.clone().unwrap();
    let store = app.harness.as_ref().unwrap().store.clone();
    let mut session = Session::new(path.clone(), &app.catalog.settings);
    session.accept("Explore this project".into());
    store.commit_new_session(&session).unwrap();

    let open = app
        .panel_buttons()
        .find(|p| p.kind == PanelShortcut::Activity)
        .unwrap()
        .toggle;
    dispatch(&mut app, open).await;
    let first = report_message(&app).await;
    assert!(
        matches!(&first,Message::Activity(Action::Report(_,Ok(report))) if report.totals.prompts==1)
    );
    dispatch(&mut app, msg(Action::Filters)).await;
    dispatch(&mut app, msg(Action::Project(Some(path.clone())))).await;
    dispatch(&mut app, msg(Action::Agents(Agents::Subagents))).await;
    assert!(matches!(
        app.context_menu,
        Some(ContextMenu::ActivityFilters { .. })
    ));
    dispatch(
        &mut app,
        crate::ui::tests::footer_key(keyboard::key::Named::Escape),
    )
    .await;
    assert!(app.context_menu.is_none());
    let filtered = report_message(&app).await;
    dispatch(&mut app, filtered).await;
    dispatch(&mut app, first).await;
    let (filter, report) = app.activity_panel.report.as_ref().unwrap();
    assert_eq!(filter.project.as_ref(), Some(&path));
    assert_eq!(report.as_ref().unwrap().totals.prompts, 0);

    let date = NaiveDate::from_ymd_opt(2024, 2, 29).unwrap();
    dispatch(&mut app, msg(Action::Tab(Tab::Calendar))).await;
    dispatch(&mut app, msg(Action::Month(date))).await;
    let response = report_message(&app).await;
    let Message::Activity(Action::Report(month, Ok(_))) = &response else {
        panic!()
    };
    assert_eq!(month.dates, date.with_day(1).unwrap()..=date);
    assert_eq!(month.agents, Agents::Subagents);
    assert_eq!(month.project, Some(path));
    dispatch(&mut app, response.clone()).await;
    dispatch(&mut app, msg(Action::Day(date))).await;
    assert!(app.activity_panel.scope == calendar::Scope::Day(date));
    dispatch(&mut app, msg(Action::Day(date))).await;
    assert!(app.activity_panel.scope == calendar::Scope::Month(*month.dates.start()));
    assert!(app.activity_panel.report.is_some());
    dispatch(&mut app, msg(Action::Reset)).await;
    dispatch(&mut app, msg(Action::Metric(Metric::Time))).await;
    dispatch(&mut app, msg(Action::More)).await;
    assert!(app.activity_panel.shown > PAGE);
    dispatch(&mut app, msg(Action::Reset)).await;
    assert_eq!(app.activity_panel.shown, PAGE);
    assert!(app.activity_filter_label().is_none());
    let response = report_message(&app).await;
    dispatch(&mut app, response.clone()).await;
    assert!(app.activity_panel.report.is_some());
    dispatch(&mut app, Message::ToggleAgents).await;
    dispatch(&mut app, response).await;
    assert!(app.activity_panel.report.is_none());
    assert!(subscription::into_recipes(app.activity_subscription()).is_empty());
}

#[tokio::test]
async fn refreshed_turn_list_releases_removed_timelines() {
    use radar_core::store::activity::{Outcome, Turn};
    let mut app = app();
    dispatch(&mut app, msg(Action::Toggle)).await;
    dispatch(&mut app, msg(Action::Tab(Tab::Performance))).await;
    let mut report = Report::default();
    report.performance.turns.push(Turn {
        id: "turn".into(),
        session: "session".into(),
        anchor: None,
        started_ms: 0,
        duration: None,
        outcome: Outcome::Running,
        model: "fixture".into(),
        effort: "high".into(),
        fast: false,
    });
    let filter = app.activity_panel.filter(Local::now().date_naive());
    dispatch(
        &mut app,
        msg(Action::Report(filter.clone(), Ok(Arc::new(report)))),
    )
    .await;
    dispatch(&mut app, msg(Action::Expand("turn".into()))).await;
    assert!(app.activity_panel.detail.is_some());
    dispatch(&mut app, msg(Action::Report(filter, Ok(Arc::default())))).await;
    dispatch(
        &mut app,
        msg(Action::Timeline(
            "turn".into(),
            Ok(Arc::new(Timeline::new(vec![]))),
        )),
    )
    .await;
    assert!(app.activity_panel.detail.is_none());
}

#[test]
fn top_sessions_rank_by_the_selected_metric_including_short_turns() {
    let mut report = Report::default();
    for (id, prompts, ms) in [("first", 4, 310), ("second", 1, 920), ("other", 0, 0)] {
        report.sessions.insert(
            id.to_owned(),
            radar_core::store::activity::ActivitySession {
                project: "workspace".into(),
                child: None,
                title: Some(id.to_owned()),
                totals: Totals {
                    prompts,
                    working_time: Duration::from_millis(ms),
                    ..Totals::default()
                },
            },
        );
    }
    let ranked = |metric| {
        calendar::top_sessions(&report, metric)
            .into_iter()
            .map(|(s, n)| (s.as_str(), n))
            .collect::<Vec<_>>()
    };
    assert_eq!(ranked(Metric::Time), [("second", 920), ("first", 310)]);
    assert_eq!(ranked(Metric::Prompts), [("first", 4), ("second", 1)]);
}
