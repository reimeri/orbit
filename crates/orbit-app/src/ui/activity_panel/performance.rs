use super::*;
use charts::{block, stat};
use chrono::TimeZone;
use iced::widget::column;
use orbit_core::store::activity::{Outcome, TURN_BUCKETS_SECONDS, Turn};

fn duration(d: Option<Duration>) -> String {
    d.map_or_else(|| "—".into(), elapsed)
}

pub(super) fn view<'a>(app: &'a App, report: &Report) -> Element<'a, Message> {
    let state = &app.activity_panel;
    let perf = &report.performance;
    if perf.turns.is_empty() && perf.tools.is_empty() {
        return muted("No turn or tool data for these filters.").into();
    }
    let count = perf.histogram.iter().sum::<u64>();
    let mut body = column![
        heading("Turn duration", format!("{count} completed")),
        row![
            stat(duration(perf.median), "Median"),
            stat(duration(perf.p90), "90th percentile")
        ],
    ]
    .spacing(14);
    if count > 0 {
        let c = &app.preset().colors;
        let peak = *perf.histogram.iter().max().unwrap();
        let mut bars = row![].spacing(3);
        for (i, &n) in perf.histogram.iter().enumerate() {
            let time = |secs: u64| {
                if secs < 60 {
                    format!("{secs}s")
                } else {
                    format!("{}m", secs / 60)
                }
            };
            let label = match i {
                0 => format!("<{}", time(TURN_BUCKETS_SECONDS[0])),
                i if i == TURN_BUCKETS_SECONDS.len() => {
                    format!("{}+", time(TURN_BUCKETS_SECONDS[i - 1]))
                }
                _ => {
                    let end = TURN_BUCKETS_SECONDS[i];
                    let start = TURN_BUCKETS_SECONDS[i - 1];
                    if end <= 60 {
                        format!("{start}–{end}s")
                    } else {
                        format!("{}–{}m", start / 60, end / 60)
                    }
                }
            };
            let bar = if n == 0 {
                block(c.border, 1.)
            } else {
                block(
                    if n == peak {
                        c.accent
                    } else {
                        c.accent.scale_alpha(0.55)
                    },
                    (55. * n as f32 / peak as f32).max(2.),
                )
            };
            bars = bars.push(
                column![
                    container(
                        column![muted(compact_tokens(n)).size(11).center().width(Fill), bar]
                            .spacing(4)
                    )
                    .width(Fill)
                    .align_bottom(76.),
                    muted(label).size(10).center().width(Fill)
                ]
                .spacing(5)
                .width(Fill),
            );
        }
        body = body.push(bars);
    }
    if !perf.turns.is_empty() {
        let mut list = column![heading("Longest turns", "Duration")].spacing(5);
        for turn in perf.turns.iter().take(state.shown) {
            list = list.push(turn_row(app, report, turn));
        }
        if perf.turns.len() > state.shown {
            list = list.push(more());
        }
        body = body.push(rule::horizontal(1)).push(list);
    }
    if !perf.tools.is_empty() {
        let mut list = column![
            heading("Tool calls", format!("{} total", report.totals.tools)),
            row![
                muted("Tool").width(Fill),
                muted("Calls").align_x(Right).width(40),
                muted("Errors").align_x(Right).width(45),
                muted("Median").align_x(Right).width(58)
            ]
        ]
        .spacing(10);
        let mut tools: Vec<_> = perf.tools.iter().collect();
        tools.sort_by_key(|(_, stats)| std::cmp::Reverse(stats.calls));
        for (name, stats) in tools {
            let line = row![
                ellipsized_text(name, 12., None),
                text(compact_tokens(stats.calls))
                    .size(12)
                    .align_x(Right)
                    .width(40),
                text(stats.failed).size(12).align_x(Right).width(45),
                text(duration(stats.median))
                    .size(12)
                    .align_x(Right)
                    .width(58)
            ]
            .align_y(Center);
            list = list.push(tip(
                line,
                format!(
                    "{name} · {} total\n{} stopped · {} interrupted",
                    elapsed(stats.total_time),
                    stats.stopped,
                    stats.interrupted
                ),
            ));
        }
        body = body.push(rule::horizontal(1)).push(list);
    }
    body.into()
}

fn turn_row<'a>(app: &'a App, report: &Report, turn: &Turn) -> Element<'a, Message> {
    let session = &report.sessions[&turn.session];
    let detail = app
        .activity_panel
        .detail
        .as_ref()
        .filter(|(id, _)| id == &turn.id);
    let status = match turn.outcome {
        Outcome::Running => "Running",
        Outcome::Completed => "Completed",
        Outcome::Stopped => "Stopped",
        Outcome::Failed => "Failed",
        Outcome::Interrupted => "Interrupted",
    };
    let title = session.title.as_deref().unwrap_or("Deleted session");
    let time = Local
        .timestamp_millis_opt(turn.started_ms)
        .unwrap()
        .format("%b %-d, %H:%M");
    let button = theme::button(
        row![
            chevron_icon(detail.is_some()),
            session.child.as_ref().map(|_| Icon::Bot.view(14.)),
            ellipsized_text(title, 13., None),
            text(turn.duration.map_or_else(|| status.to_owned(), elapsed)).size(12)
        ]
        .spacing(6)
        .align_y(Center),
    )
    .width(Fill)
    .padding([7, 4])
    .on_press(msg(Action::Expand(turn.id.clone())))
    .style(|t, s| theme::menu_button(t, s, false));
    let Some((_, timeline)) = detail else {
        return tip(button, format!("{title}\n{time} · {status}"));
    };
    let name = app.project_name(&session.project);
    let config = format!(
        "{} · {}{}",
        turn.model,
        turn.effort,
        if turn.fast { " · Fast" } else { "" }
    );
    let mut inner = column![muted(format!("{name} · {time} · {status}")), muted(config)].spacing(7);
    match timeline {
        None => inner = inner.push(muted("Loading timeline…")),
        Some(Err(error)) => inner = inner.push(muted(error.as_str())),
        Some(Ok(timeline)) => {
            inner = inner
                .push(charts::timeline(turn, timeline))
                .push(muted(format!(
                    "{} tokens · {} tool calls",
                    compact_tokens(timeline.tokens),
                    timeline.calls
                )));
        }
    }
    if session.title.is_some() {
        let (label, open) = if let Some(anchor) = &turn.anchor {
            let jump = if app.selected.as_ref() == Some(&turn.session) {
                Message::JumpToPrompt(anchor.clone())
            } else {
                Message::ViewOriginal(turn.session.clone(), anchor.clone())
            };
            ("Open turn", jump)
        } else {
            ("Open session", Message::Select(turn.session.clone()))
        };
        inner = inner.push(
            theme::button(
                row![text(label).size(12), Icon::ArrowRight.view(14.)]
                    .spacing(6)
                    .align_y(Center),
            )
            .style(theme::text_button)
            .padding([3, 0])
            .on_press(open),
        );
    }
    container(column![button, container(inner).padding([6, 10])])
        .width(Fill)
        .style(theme::panel_card)
        .into()
}
