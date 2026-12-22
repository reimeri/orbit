use super::*;
use chrono::TimeZone;
use iced::theme::palette::mix;
use iced::widget::column;

fn arrow(icon: Icon, day: Option<NaiveDate>) -> Element<'static, Message> {
    theme::button(icon.view(14.))
        .padding(4)
        .style(theme::text_button)
        .on_press_maybe(day.map(|date| msg(Action::Day(date))))
        .into()
}

pub(super) fn month_controls(selected: NaiveDate, today: NaiveDate) -> Element<'static, Message> {
    let earliest = today - Months::new(12);
    let start = selected.with_day(1).unwrap();
    row![
        arrow(
            Icon::ArrowLeft,
            (start > earliest).then_some((selected - Months::new(1)).max(earliest))
        ),
        panel_tip(
            theme::button(
                text(selected.format("%b %Y").to_string())
                    .size(12)
                    .width(Fill)
                    .center()
            )
            .width(Fill)
            .padding([6, 0])
            .on_press(msg(Action::Day(today)))
            .style(theme::text_button),
            "Today",
            tooltip::Position::Bottom
        ),
        arrow(
            Icon::ArrowRight,
            (start + Months::new(1) <= today).then_some((selected + Months::new(1)).min(today))
        )
    ]
    .align_y(Center)
    .into()
}

pub(super) fn view(
    app: &App,
    report: &Report,
    selected: NaiveDate,
    today: NaiveDate,
) -> Element<'static, Message> {
    let metric = app.activity_panel.calendar;
    let first = selected.with_day(1).unwrap();
    let last = first + Months::new(1) - Days::new(1);
    let earliest = today - Months::new(12);
    let value = |date| {
        report
            .calendar
            .get(&date)
            .map_or(0, |day| metric.value(&day.totals))
    };
    let peak = report
        .calendar
        .values()
        .map(|d| metric.value(&d.totals))
        .max()
        .unwrap_or(0)
        .max(1);
    let active = report
        .calendar
        .values()
        .filter(|d| metric.value(&d.totals) > 0)
        .count();
    let title = row![
        text(format!(
            "{} {}",
            metric.format(metric.value(&report.totals)),
            metric.label().to_lowercase()
        ))
        .size(15)
        .width(Fill),
        muted(format!("{active} active days"))
    ]
    .align_y(Center);
    let weekdays =
        row(["M", "T", "W", "T", "F", "S", "S"].map(|d| muted(d).center().width(Fill).into()))
            .spacing(4);
    let mut grid = column![weekdays].spacing(4);
    let mut date = first - Days::new(first.weekday().num_days_from_monday() as u64);
    let c = &app.preset().colors;
    let heat = |ratio: f32| {
        if ratio == 0. {
            c.secondary
        } else {
            mix(c.panel, c.accent, 0.18 + 0.82 * ratio)
        }
    };
    while date <= last {
        let mut week = row![].spacing(4);
        for _ in 0..7 {
            if date < first || date > last {
                week = week.push(space().width(Fill));
            } else {
                let v = value(date);
                let background = heat(v as f32 / peak as f32);
                let enabled = (earliest..=today).contains(&date);
                let color =
                    theme::contrasting_ink(if v == 0 { c.muted } else { c.text }, background);
                let day = if selected == date {
                    text(date.day()).font(iced::Font {
                        weight: iced::font::Weight::Bold,
                        ..iced::Font::DEFAULT
                    })
                } else {
                    text(date.day())
                };
                let button = theme::button(day.size(12).width(Fill).center())
                    .width(Fill)
                    .padding([7, 0])
                    .on_press_maybe(enabled.then_some(msg(Action::Day(date))))
                    .style(move |theme, status| {
                        let mut style = theme::text_button(theme, status);
                        style.background = Some(background.into());
                        style.text_color = if enabled {
                            color
                        } else {
                            color.scale_alpha(0.45)
                        };
                        style.border = iced::border::rounded(theme::RADIUS_SMALL);
                        if selected == date || matches!(status, widget::button::Status::Hovered) {
                            style.border = style
                                .border
                                .width(if selected == date { 2. } else { 1. })
                                .color(if selected == date {
                                    theme::colors(theme).text
                                } else {
                                    color
                                });
                        }
                        style
                    });
                week = week.push(tip(
                    button,
                    format!(
                        "{} · {} {}",
                        date.format("%b %-d"),
                        metric.format(v),
                        metric.label().to_lowercase()
                    ),
                ));
            }
            date = date.succ_opt().unwrap();
        }
        grid = grid.push(week);
    }
    let mut scale = row![muted("Less")].spacing(4).align_y(Center);
    for level in 0..=4 {
        let color = heat(level as f32 / 4.);
        scale = scale.push(
            container(space())
                .width(11)
                .height(11)
                .style(move |_| container::background(color).border(iced::border::rounded(2))),
        );
    }
    scale = scale.push(muted("More"));
    let nav = row![
        text(selected.format("%A, %b %-d").to_string())
            .size(15)
            .width(Fill),
        arrow(
            Icon::ArrowLeft,
            (selected > earliest).then_some(selected - Days::new(1))
        ),
        arrow(
            Icon::ArrowRight,
            (selected < today).then_some(selected + Days::new(1))
        ),
    ]
    .align_y(Center)
    .spacing(6);
    let mut body = column![title, grid, scale, rule::horizontal(1), nav].spacing(12);
    let Some(day) = report.calendar.get(&selected) else {
        return body.push(muted("No activity on this day.")).into();
    };
    body = body.push(muted(format!(
        "{} prompts · {} turns · {} tokens",
        day.totals.prompts,
        day.totals.turns,
        compact_tokens(day.totals.tokens.total())
    )));
    if day.totals.prompts > 0 {
        body = body
            .push(heading("Prompts by hour", "Local time"))
            .push(charts::hourly(app, &day.hourly_prompts));
    }
    let mut sessions: Vec<_> = day.sessions.iter().collect();
    sessions.sort_by_key(|(_, usage)| usage.first_ms);
    if !sessions.is_empty() {
        body = body.push(heading("Sessions", metric.label()));
    }
    let mut list = column![].spacing(2);
    let shown = app.activity_panel.shown;
    let more_sessions = sessions.len() > shown;
    for (id, usage) in sessions.into_iter().take(shown) {
        let session = &report.sessions[id];
        let time = Local
            .timestamp_millis_opt(usage.first_ms)
            .unwrap()
            .format("%H:%M")
            .to_string();
        let (project, badge) = app.session_project_label(&session.project, 16.);
        let title = session.title.as_deref().unwrap_or("Deleted session");
        let line = row![
            muted(time),
            badge,
            session.child.as_ref().map(|_| Icon::Bot.view(14.)),
            ellipsized_text(title, 12., None),
            muted(metric.format(metric.value(&usage.totals))),
            session.title.as_ref().map(|_| Icon::ChevronRight.view(12.))
        ]
        .spacing(6)
        .align_y(Center);
        list = list.push(tip(
            theme::button(line)
                .style(|t, s| theme::menu_button(t, s, false))
                .on_press_maybe(session.title.as_ref().map(|_| Message::Select(id.clone())))
                .width(Fill)
                .padding([6, 1]),
            format!("{project} · {title}"),
        ));
    }
    if more_sessions {
        list = list.push(more());
    }
    if day.unattributed.responses > 0 {
        list = list.push(muted(format!(
            "{} tokens without session data",
            compact_tokens(day.unattributed.tokens.total())
        )));
    }
    body.push(list).into()
}
