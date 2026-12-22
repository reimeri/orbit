use super::*;
use charts::{axis, block, legend, stat};
use iced::theme::palette::mix;
use iced::widget::column;

pub(super) fn view(app: &App, report: &Report, filter: &Filter) -> Element<'static, Message> {
    let c = &app.preset().colors;
    let state = &app.activity_panel;
    let metric = state.overview;
    let totals = &report.totals;
    let total = metric.value(totals);
    let previous = metric.value(&report.previous);
    let comparison = if state.period == 365 || previous == 0 {
        metric.label().to_owned()
    } else {
        format!(
            "{:+.0}% vs prior {} days",
            100. * (total as f64 / previous as f64 - 1.),
            state.period
        )
    };
    let title = row![
        text(metric.format(total)).size(26).width(Fill),
        muted(comparison)
    ]
    .align_y(Center);
    let mut body = column![
        title,
        trend(app, report, filter),
        rule::horizontal(1),
        row![
            stat(report.sessions.len().to_string(), "Sessions"),
            stat(compact_tokens(totals.prompts), "Prompts"),
            stat(
                format!("{}/{}", report.calendar.len(), state.period),
                "Active days"
            )
        ]
        .spacing(6),
    ]
    .spacing(15);
    if report.calendar.is_empty() {
        return body.push(muted("No activity for these filters.")).into();
    }
    let mut projects: Vec<_> = report
        .projects
        .iter()
        .map(|(path, t)| (path, metric.value(t)))
        .filter(|(_, count)| *count > 0)
        .collect();
    projects.sort_by_key(|(_, value)| std::cmp::Reverse(*value));
    if let Some(&(_, peak)) = projects.first() {
        let mut list = column![heading("Projects", metric.label())].spacing(6);
        for &(path, value) in projects.iter().take(state.shown) {
            let (name, badge) = app.session_project_label(path, 16.);
            let portion = (1000. * value as f32 / peak as f32)
                .round()
                .clamp(1., 1000.) as u16;
            let bar = row![
                container(block(c.accent, 6.)).width(iced::Length::FillPortion(portion)),
                (portion < 1000).then(|| space().width(iced::Length::FillPortion(1000 - portion)))
            ]
            .width(Fill);
            let line = row![
                badge,
                ellipsized_text(&name, 13., None),
                bar,
                text(metric.format(value)).size(12).align_x(Right).width(66)
            ]
            .spacing(7)
            .align_y(Center);
            list = list.push(tip(
                theme::button(line)
                    .style(|t, s| theme::menu_button(t, s, false))
                    .width(Fill)
                    .padding([4, 2])
                    .on_press(msg(Action::Project(Some(path.clone())))),
                path.display().to_string(),
            ));
        }
        if projects.len() > state.shown {
            list = list.push(more());
        }
        body = body.push(rule::horizontal(1)).push(list);
    }
    if !report.generation.is_empty() {
        let mut generation = column![
            heading("Generation", "Median"),
            row![
                muted("Model").width(Fill),
                muted("First token").align_x(Right).width(66),
                muted("Speed").align_x(Right).width(75)
            ]
        ]
        .spacing(10);
        for g in &report.generation {
            let name = model(&g.model).map_or(g.model.as_str(), |m| m.name);
            let line = row![
                ellipsized_text(
                    &format!("{name}{}", if g.fast { " · Fast" } else { "" }),
                    13.,
                    None
                ),
                text(
                    g.latency_seconds
                        .map_or_else(|| "—".into(), |s| format!("{s:.1}s"))
                )
                .width(66)
                .align_x(Right)
                .size(12),
                text(
                    g.tokens_per_second
                        .map_or_else(|| "—".into(), |s| format!("{s:.0} tok/s"))
                )
                .width(75)
                .align_x(Right)
                .size(12)
            ]
            .align_y(Center);
            generation = generation.push(tip(
                line,
                format!(
                    "{} · {} generated tokens",
                    g.model,
                    compact_tokens(g.generated_tokens)
                ),
            ));
        }
        body = body.push(rule::horizontal(1)).push(generation);
    }
    let pair = |label: &'static str, value: String| {
        row![muted(label).width(Fill), text(value).size(13)].align_y(Center)
    };
    let t = totals.tokens;
    let mut tokens = column![
        heading("Tokens", compact_tokens(t.total())),
        pair("Input", compact_tokens(t.input)),
        pair("Cached input", compact_tokens(t.cached)),
        pair("Output", compact_tokens(t.output)),
    ]
    .spacing(7);
    if t.input > 0 {
        tokens = tokens.push(pair(
            "Cache hit rate",
            format!("{:.1}%", 100. * t.cached as f64 / t.input as f64),
        ));
    }
    if let Some(reasoning) = t.reasoning {
        tokens = tokens.push(pair("Reported reasoning", compact_tokens(reasoning)));
    }
    if totals.compactions.total() > 0 {
        tokens = tokens.push(pair(
            "Used for compaction",
            compact_tokens(totals.compactions.total()),
        ));
    }
    body.push(rule::horizontal(1))
        .push(tokens)
        .push(rule::horizontal(1))
        .push(
            column![
                heading("Interactions", ""),
                pair("Steering messages", totals.steering.to_string()),
                pair("Questionnaire replies", totals.answers.to_string()),
                pair("Attachments", totals.attachments.to_string()),
                pair("Model responses", totals.responses.to_string()),
                pair("Tool calls", totals.tools.to_string()),
                pair("Total agent time", elapsed(totals.working_time)),
            ]
            .spacing(7),
        )
        .into()
}

fn trend(app: &App, report: &Report, filter: &Filter) -> Element<'static, Message> {
    let state = &app.activity_panel;
    let metric = state.overview;
    let c = &app.preset().colors;
    let sub = mix(c.panel, c.accent, 0.55);
    let start = *filter.dates.start();
    let end = *filter.dates.end();
    let mut bins = Vec::new();
    let mut from = start;
    while from <= end {
        let to = match state.period {
            365 => from.with_day(1).unwrap() + Months::new(1) - Days::new(1),
            90 => from + Days::new(6),
            _ => from,
        }
        .min(end);
        let (mut value, mut child, mut unknown) = (0, 0, 0);
        for (_, day) in report.calendar.range(from..=to) {
            value += metric.value(&day.totals);
            child += metric.value(&day.subagents);
            unknown += metric.value(&day.unattributed);
        }
        bins.push((from, to, value, child, unknown));
        from = to + Days::new(1);
    }
    let peak = bins.iter().map(|b| b.2).max().unwrap().max(1);
    let height = |n: u64| 78. * n as f32 / peak as f32;
    let mut bars = row![].spacing(2);
    for (from, to, value, child, unknown) in bins {
        let date = if from == to {
            from.format("%a, %b %-d").to_string()
        } else {
            format!("{} – {}", from.format("%b %-d"), to.format("%b %-d"))
        };
        let mut stack = column![].width(Fill);
        if value == 0 {
            stack = stack.push(block(c.border, 2.));
        }
        for (n, color) in [
            (unknown, c.muted),
            (child, sub),
            (value - child - unknown, c.accent),
        ] {
            if n > 0 {
                stack = stack.push(block(color, height(n).max(1.)));
            }
        }
        let bar = theme::button(container(stack).align_bottom(82).width(Fill))
            .width(Fill)
            .padding(0)
            .style(|t, s| theme::menu_button(t, s, false))
            .on_press(msg(Action::Day(to)));
        bars = bars.push(tip(
            bar,
            format!(
                "{date}\n{}: {}\nSubagents: {}",
                metric.label(),
                metric.format(value),
                metric.format(child)
            ),
        ));
    }
    let child = metric.value(&report.subagents);
    let unknown = metric.value(&report.unattributed);
    let main = metric.value(&report.totals) - child - unknown;
    let labels = row![
        legend(format!("Main  {}", metric.format(main)), c.accent),
        space().width(Fill),
        legend(format!("Subagents  {}", metric.format(child)), sub)
    ]
    .align_y(Center);
    column![
        bars,
        axis(
            start.format("%b %-d").to_string(),
            String::new(),
            end.format("%b %-d").to_string()
        ),
        labels,
        (unknown > 0).then(|| legend(format!("Unattributed  {}", metric.format(unknown)), c.muted))
    ]
    .spacing(7)
    .into()
}
