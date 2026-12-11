use super::*;
use crate::ui::sidebar::{
    COLLAPSED_ROW_GAP, COLLAPSED_ROW_HEIGHT, COLLAPSED_VISIBLE_ROWS, CollapsedSection,
};

#[tokio::test]
async fn deferring_keeps_selection_and_draft_and_requires_opening_unread_completion() {
    let mut app = app();
    let path = app.smoke_dir.clone().unwrap();
    stored_session(&mut app, path.clone()).await;
    let id = app.selected.clone().unwrap();
    stored_session(&mut app, path).await;
    let other = app.selected.clone();
    let h = app.harness.as_ref().unwrap().clone();
    h.edit(&id, |s| s.unchecked_completion = true).unwrap();
    dispatch(&mut app, Message::Changed).await;
    dispatch(
        &mut app,
        Message::FileSession(id.clone(), FilingAction::File(FilingKind::Deferred)),
    )
    .await;
    assert!(app.error.is_some());
    assert!(
        app.collapsed[CollapsedSection::Deferred as usize]
            .rows
            .is_empty()
    );
    assert_eq!(app.selected, other);
    app.error = None;

    dispatch(&mut app, Message::Select(id.clone())).await;
    assert!(!app.current().unwrap().unchecked_completion);
    app.editor = text_editor::Content::with_text("Keep my draft λ");
    app.draft_dirty = true;
    let updated = app.current().unwrap().updated;
    dispatch(
        &mut app,
        Message::FileSession(id.clone(), FilingAction::File(FilingKind::Deferred)),
    )
    .await;
    assert_eq!(app.selected.as_deref(), Some(id.as_str()));
    assert_eq!(app.editor.text(), "Keep my draft λ");
    assert_eq!(app.current().unwrap().updated, updated);
    assert_eq!(
        app.current().unwrap().filing.unwrap().kind,
        FilingKind::Deferred
    );
    assert!(
        app.collapsed[CollapsedSection::Settled as usize]
            .rows
            .is_empty()
    );
    assert!(!app.collapsed_expanded(CollapsedSection::Deferred));
    assert_eq!(
        app.collapsed[CollapsedSection::Deferred as usize]
            .rows
            .len(),
        1
    );
    assert!(!app.sidebar_rows.iter().any(|row| {
        matches!(row, SidebarRow::Session(index, _) if app.sessions[*index].id == id)
    }));
    dispatch(
        &mut app,
        Message::ToggleCollapsed(CollapsedSection::Deferred),
    )
    .await;
    assert!(app.collapsed_expanded(CollapsedSection::Deferred));
    dispatch(
        &mut app,
        Message::FileSession(id.clone(), FilingAction::Undo),
    )
    .await;
    assert!(
        app.collapsed[CollapsedSection::Deferred as usize]
            .rows
            .is_empty()
    );
    assert_eq!(app.current().unwrap().updated, updated);
    assert_eq!(app.selected.as_deref(), Some(id.as_str()));

    dispatch(
        &mut app,
        Message::FileSession(id.clone(), FilingAction::File(FilingKind::Deferred)),
    )
    .await;
    send_current(&mut app).await;
    assert!(app.current().unwrap().filing.is_none());
    assert!(
        app.collapsed[CollapsedSection::Deferred as usize]
            .rows
            .is_empty()
    );
    assert_eq!(app.selected.as_deref(), Some(id.as_str()));
    let c = h.get(&id).unwrap();
    let mut changes = h.subscribe();
    while c.is_executing() {
        changes.changed().await.unwrap();
    }
}

#[tokio::test]
async fn defer_confirmation_uses_clicked_row_not_selected_session() {
    let mut app = app();
    let path = app.smoke_dir.clone().unwrap();
    stored_session(&mut app, path.clone()).await;
    let clicked = app.selected.clone().unwrap();
    stored_session(&mut app, path).await;
    let selected = app.selected.clone();
    let h = app.harness.clone().unwrap();
    dispatch(
        &mut app,
        Message::RunningCommandsAtFile(clicked.clone(), FilingKind::Deferred),
    )
    .await;
    assert!(
        matches!(&app.modal, Some(Modal::StopCommandsAndFile(id, FilingKind::Deferred)) if *id == clicked)
    );
    dispatch(&mut app, Message::Dismiss).await;
    assert!(h.load(&clicked).unwrap().snapshot().filing.is_none());
    // The command may already be gone by the time the user confirms.
    dispatch(
        &mut app,
        Message::RunningCommandsAtFile(clicked.clone(), FilingKind::Deferred),
    )
    .await;
    dispatch(&mut app, Message::Confirm).await;
    assert!(app.modal.is_none());
    assert_eq!(
        h.load(&clicked).unwrap().snapshot().filing.unwrap().kind,
        FilingKind::Deferred
    );
    assert_eq!(app.selected, selected);
    assert!(app.current().unwrap().filing.is_none());
}

#[tokio::test]
async fn settlement_buttons_swap_locally_and_capture_only_their_own_clicks() {
    use iced_runtime::{UserInterface, user_interface::Cache};
    let mut app = app();
    let path = app.smoke_dir.clone().unwrap();
    stored_session(&mut app, path).await;
    let id = app.selected.clone().unwrap();
    let mut renderer = header_renderer();
    let size = iced::Size::new(180., 600.);
    for settled in [false, true] {
        if settled {
            dispatch(
                &mut app,
                Message::FileSession(id.clone(), FilingAction::File(FilingKind::Settled)),
            )
            .await;
            dispatch(
                &mut app,
                Message::ToggleCollapsed(CollapsedSection::Settled),
            )
            .await;
        }
        let title = app.current().unwrap().title.clone();
        let mut ui = UserInterface::build(app.sidebar(), size, Cache::new(), &mut renderer);
        let mut bounds = UiBounds::default();
        ui.operate(&renderer, &mut bounds);
        let action = if settled {
            bounds.label("now")
        } else {
            let label = bounds.label("Settle");
            *bounds
                .containers
                .iter()
                .filter(|b| {
                    b.x < label.x
                        && b.y <= label.y
                        && b.x + b.width >= label.x + label.width
                        && b.y + b.height >= label.y + label.height
                })
                .min_by(|a, b| a.width.total_cmp(&b.width))
                .expect("Settle button")
        };
        let label = bounds.label(&title);
        let defer = (!settled).then(|| {
            bounds
                .containers
                .iter()
                .filter(|b| {
                    (b.center_y() - action.center_y()).abs() < 1. && b.x + b.width < action.x
                })
                .max_by(|a, b| (a.x + a.width).total_cmp(&(b.x + b.width)))
                .expect("defer icon button")
                .center()
        });
        let messages = click_at(&mut ui, &mut renderer, action.center());
        assert!(
            matches!(messages.as_slice(), [Message::FileSession(clicked, action)] if clicked == &id && *action == if settled {FilingAction::Undo} else {FilingAction::File(FilingKind::Settled)}),
            "action must not select the row: {messages:?}"
        );
        if let Some(clock) = defer {
            let messages = click_at(&mut ui, &mut renderer, clock);
            assert!(
                matches!(messages.as_slice(), [Message::FileSession(clicked, FilingAction::File(FilingKind::Deferred))] if clicked == &id)
            );
        }
        let messages = click_at(&mut ui, &mut renderer, label.center());
        assert!(matches!(messages.as_slice(), [Message::Select(clicked)] if clicked == &id));
    }
}

#[tokio::test]
async fn filed_lists_cap_height_scrolls_and_search_reveals_matches_temporarily() {
    use iced_runtime::{UserInterface, user_interface::Cache};
    let mut app = app();
    let mut renderer = header_renderer();
    let count = COLLAPSED_VISIBLE_ROWS * 30;
    let pitch = COLLAPSED_ROW_HEIGHT + COLLAPSED_ROW_GAP;
    let now = orbit_core::store::now();
    app.sessions = (0..count)
        .map(|i| {
            let mut session = Session::new(PathBuf::from("/project"), &app.catalog.settings);
            session.title = format!("Filed session {i}");
            session.updated = now;
            session.filing = Some(Filing {
                kind: FilingKind::Settled,
                at: now - i as u64 * 86400,
            });
            Arc::new(SessionSummary::from(&session))
        })
        .collect();
    for i in (0..count / 2).rev() {
        let mut session = Session::new(PathBuf::from("/later"), &app.catalog.settings);
        session.title = format!("Later session {i}");
        session.filing = Some(Filing {
            kind: FilingKind::Deferred,
            at: now - i as u64 * 3600,
        });
        app.sessions.push(Arc::new(SessionSummary::from(&session)));
    }
    app.prepare_sidebar();
    assert_eq!(
        app.collapsed[CollapsedSection::Settled as usize].rows,
        (0..count).collect::<Vec<_>>()
    );
    assert!(app.sidebar_rows.is_empty());
    assert!(!app.collapsed_expanded(CollapsedSection::Settled));
    assert!(!app.collapsed_expanded(CollapsedSection::Deferred));
    dispatch(&mut app, Message::Search("session 1".into())).await;
    for (section, first) in [
        (CollapsedSection::Deferred, "Later session 1"),
        (CollapsedSection::Settled, "Filed session 1"),
    ] {
        assert!(app.collapsed_expanded(section));
        let rows = &app.collapsed[section as usize].rows;
        assert_eq!(app.sessions[rows[0]].title, first);
        assert!(
            rows.iter()
                .all(|&i| app.sessions[i].title.contains("session 1"))
        );
    }
    dispatch(
        &mut app,
        Message::ToggleCollapsed(CollapsedSection::Settled),
    )
    .await;
    assert!(!app.collapsed_expanded(CollapsedSection::Settled));
    assert!(app.collapsed_expanded(CollapsedSection::Deferred));
    dispatch(&mut app, Message::Search(String::new())).await;
    assert!(!app.collapsed_expanded(CollapsedSection::Deferred));
    assert!(
        !app.collapsed_expanded(CollapsedSection::Settled),
        "search must not change the normal expansion preference"
    );
    dispatch(
        &mut app,
        Message::ToggleCollapsed(CollapsedSection::Settled),
    )
    .await;

    let mut cache = Cache::new();
    for height in [800., 560.] {
        app.window_height = height;
        app.collapsed[CollapsedSection::Settled as usize]
            .list
            .offset = 0.;
        let mut ui = UserInterface::build(
            app.sidebar(),
            iced::Size::new(300., height),
            cache,
            &mut renderer,
        );
        let mut before = UiBounds::default();
        ui.operate(&renderer, &mut before);
        cache = ui.into_cache();
        dispatch(
            &mut app,
            Message::ToggleCollapsed(CollapsedSection::Deferred),
        )
        .await;
        let mut ui = UserInterface::build(
            app.sidebar(),
            iced::Size::new(300., height),
            cache,
            &mut renderer,
        );
        ui.operate(
            &renderer,
            &mut iced::advanced::widget::operation::scrollable::scroll_to::<()>(
                iced::advanced::widget::Id::new("settled-sessions"),
                scrollable::AbsoluteOffset {
                    x: None,
                    y: Some(0.),
                },
            ),
        );
        let mut bounds = UiBounds::default();
        ui.operate(&renderer, &mut bounds);
        let viewport = bounds.scroll("settled-sessions");
        let previous_viewport = before.scroll("settled-sessions");
        assert_eq!(
            viewport.height, previous_viewport.height,
            "opening Deferred resized Settled"
        );
        assert!(bounds.label("Deferred").y < before.label("Deferred").y);
        let main = bounds.scroll("sessions");
        assert!(viewport.height <= pitch * COLLAPSED_VISIBLE_ROWS as f32);
        assert!(viewport.height > pitch && main.height > pitch);
        let deferred = bounds.scroll("deferred-sessions");
        assert!(main.y + main.height <= bounds.label("Deferred").y);
        assert!(deferred.height > pitch && deferred.intersects(&bounds.label("Later session 0")));
        assert!(deferred.y + deferred.height <= bounds.label("Settled").y);
        assert!(viewport.y + viewport.height <= height);
        assert!(viewport.intersects(&bounds.label("Filed session 0")));
        assert!(bounds.labels.iter().any(|(label, _)| label == "now"));
        assert!(
            app.collapsed[CollapsedSection::Settled as usize]
                .list
                .visible()
                .len()
                < count / 2,
            "virtualization must bound mounted work"
        );
        let mut messages = vec![];
        let cursor = mouse::Cursor::Available(viewport.center());
        ui.update(
            &[iced::Event::Window(window::Event::RedrawRequested(
                iced::time::Instant::now(),
            ))],
            cursor,
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        messages.clear();
        ui.update(
            &[iced::Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Lines { x: 0., y: -3. },
            })],
            cursor,
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        assert!(messages.iter().any(
            |m| matches!(m, Message::CollapsedScroll(CollapsedSection::Settled, _, offset, _) if *offset > 0.)
        ));
        assert!(
            !messages
                .iter()
                .any(|m| matches!(m, Message::SidebarScroll(..))),
            "wheel input over settled sessions must not scroll the main list"
        );
        cache = ui.into_cache();

        let offset = app.collapsed[CollapsedSection::Settled as usize]
            .list
            .total()
            - viewport.height;
        let epoch = app.sidebar_epoch;
        dispatch(
            &mut app,
            Message::CollapsedScroll(CollapsedSection::Settled, epoch, offset, viewport.height),
        )
        .await;
        let mut ui = UserInterface::build(
            app.sidebar(),
            iced::Size::new(300., height),
            cache,
            &mut renderer,
        );
        ui.operate(
            &renderer,
            &mut iced::advanced::widget::operation::scrollable::scroll_to::<()>(
                iced::advanced::widget::Id::new("settled-sessions"),
                scrollable::AbsoluteOffset {
                    x: None,
                    y: Some(offset),
                },
            ),
        );
        let mut bounds = UiBounds::default();
        ui.operate(&renderer, &mut bounds);
        let last = bounds.label(&format!("Filed session {}", count - 1));
        assert!(viewport.intersects(&(last - iced::Vector::new(0., offset))));
        assert!(
            bounds
                .labels
                .iter()
                .any(|(label, _)| label == &format!("{}d", count - 1)),
            "age must use the filing time, not the last submission"
        );
        let last_id = app.sessions[count - 1].id.clone();
        let point = last.center() - iced::Vector::new(0., offset);
        cache = ui.into_cache();
        dispatch(
            &mut app,
            Message::ToggleCollapsed(CollapsedSection::Deferred),
        )
        .await;
        let mut ui = UserInterface::build(
            app.sidebar(),
            iced::Size::new(300., height),
            cache,
            &mut renderer,
        );
        assert!(
            click_at(&mut ui, &mut renderer, point)
                .iter()
                .any(|m| matches!(m, Message::Select(id) if id == &last_id)),
            "closing Deferred must leave the same Settled row under the pointer"
        );
        cache = ui.into_cache();
    }
}
