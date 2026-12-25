use super::*;
use charts::{block, stat};
use chrono::TimeZone;
use iced::widget::column;
use panels::{SECTION_INSET, caption, section_bar};
use radar_core::store::activity::{Outcome, TURN_BUCKETS_SECONDS, Turn};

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
            stat(duration(perf.p90), "90th percentile").align_x(Right)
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
        let mut list = column![heading(
            "Longest turns",
            format!("{} turns", perf.turns.len())
        )]
        .spacing(6);
        for (i, turn) in perf.turns.iter().take(state.shown).enumerate() {
            if i > 0 {
                list = list.push(rule::horizontal(1));
            }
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
            section_bar(row![
                caption("TOOL").width(Fill),
                caption("CALLS").align_x(Right).width(40),
                caption("ERRORS").align_x(Right).width(45),
                caption("MEDIAN").align_x(Right).width(58)
            ])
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
            .padding([0, SECTION_INSET])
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
    let c = &app.preset().colors;
    let (status, color) = match turn.outcome {
        Outcome::Running => ("Running", c.accent),
        Outcome::Completed => ("Completed", c.success),
        Outcome::Stopped => ("Stopped", c.muted),
        Outcome::Failed => ("Failed", c.danger),
        Outcome::Interrupted => ("Interrupted", c.warning),
    };
    let title = session.title.as_deref().unwrap_or("Deleted session");
    let time = Local
        .timestamp_millis_opt(turn.started_ms)
        .unwrap()
        .format("%b %-d, %H:%M");
    let (name, badge) = app.session_project_label(&session.project, 18.);
    let meta = row![
        ellipsized_text(&name, 11., Some(c.muted)),
        muted(time.to_string()).size(11)
    ]
    .align_y(Center)
    .spacing(6);
    let primary = row![
        session.child.as_ref().map(|_| Icon::Bot.view(14.)),
        ellipsized_text(title, 13., Some(c.text)),
        text(turn.duration.map_or_else(|| status.to_owned(), elapsed))
            .size(13)
            .color(if detail.is_some() { c.accent } else { c.text })
    ]
    .spacing(6)
    .align_y(Center);
    let button = theme::button(
        row![
            badge,
            column![primary, meta].spacing(4).width(Fill),
            chevron_icon(detail.is_some())
        ]
        .align_y(Center)
        .spacing(8),
    )
    .width(Fill)
    .padding([6, 3])
    .on_press(msg(Action::Expand(turn.id.clone())))
    .style(|t, s| theme::menu_button(t, s, false));
    let Some((_, timeline)) = detail else {
        return tip(button, format!("{title}\n{name} · {time} · {status}"));
    };
    let colors = theme::badge_colors(c.panel, color);
    let status = container(text(status).size(11))
        .padding([3, 7])
        .style(move |_| {
            container::background(colors.color)
                .color(colors.text)
                .border(iced::border::rounded(theme::RADIUS_SMALL))
        });
    let model = model(&turn.model);
    let model_name = model.map_or(turn.model.as_str(), |m| m.name);
    let config = row![
        model.map(|m| model_icon(m, c)),
        text(format!("{model_name} · {}", turn.effort)).size(12),
        turn.fast
            .then(|| row![Icon::Zap.colored(12., c.warning), muted("Fast")]
                .spacing(3)
                .align_y(Center))
    ]
    .spacing(6)
    .align_y(Center);
    let mut inner = column![
        row![status, tip(config, turn.model.clone())]
            .spacing(12)
            .align_y(Center)
            .wrap()
            .vertical_spacing(6)
    ]
    .spacing(12);
    let mut stats = row![].align_y(Center).spacing(14).width(Fill);
    match timeline {
        None => inner = inner.push(muted("Loading timeline…")),
        Some(Err(error)) => inner = inner.push(muted(error.as_str())),
        Some(Ok(timeline)) => {
            inner = inner.push(charts::timeline(turn, timeline));
            let value = |icon: Icon, color, number: String, label: &'static str| {
                row![
                    icon.colored(14., color),
                    text(number).size(13),
                    muted(label)
                ]
                .spacing(4)
                .align_y(Center)
            };
            stats = stats
                .push(value(
                    Icon::Activity,
                    c.accent,
                    compact_tokens(timeline.tokens),
                    if timeline.tokens == 1 {
                        "token"
                    } else {
                        "tokens"
                    },
                ))
                .push(value(
                    Icon::Wrench,
                    c.warning,
                    timeline.calls.to_string(),
                    if timeline.calls == 1 {
                        "tool call"
                    } else {
                        "tool calls"
                    },
                ));
        }
    }
    let mut footer = row![stats.wrap().vertical_spacing(6)]
        .align_y(Center)
        .spacing(8);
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
        footer = footer.push(
            theme::button(
                row![text(label).size(12), Icon::ArrowUpRight.view(14.)]
                    .spacing(5)
                    .align_y(Center),
            )
            .style(theme::text_button)
            .padding([5, 2])
            .on_press(open),
        );
    }
    inner = inner.push(footer);
    column![button, container(inner).padding([6, 3])]
        .width(Fill)
        .into()
}
