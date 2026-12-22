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
    dispatch(&mut app, msg(Action::Project(Some(path.clone())))).await;
    dispatch(&mut app, msg(Action::Agents(Agents::Subagents))).await;
    let filtered = report_message(&app).await;
    dispatch(&mut app, filtered).await;
    dispatch(&mut app, first).await;
    let (filter, report) = app.activity_panel.report.as_ref().unwrap();
    assert_eq!(filter.project.as_ref(), Some(&path));
    assert_eq!(report.as_ref().unwrap().totals.prompts, 0);

    let date = NaiveDate::from_ymd_opt(2024, 2, 29).unwrap();
    dispatch(&mut app, msg(Action::Day(date))).await;
    let response = report_message(&app).await;
    let Message::Activity(Action::Report(month, Ok(_))) = &response else {
        panic!()
    };
    assert_eq!(month.dates, date.with_day(1).unwrap()..=date);
    assert_eq!(month.agents, Agents::Subagents);
    assert_eq!(month.project, Some(path));
    dispatch(&mut app, response.clone()).await;
    assert!(app.activity_panel.report.is_some());
    dispatch(&mut app, Message::ToggleAgents).await;
    dispatch(&mut app, response).await;
    assert!(app.activity_panel.report.is_none());
    assert!(subscription::into_recipes(app.activity_subscription()).is_empty());
}

#[tokio::test]
async fn refreshed_turn_list_releases_removed_timelines() {
    use orbit_core::store::activity::{Outcome, Turn};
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
