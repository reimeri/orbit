//! Response activity on the project picker. Never query storage from layout or hover.
use super::*;
use iced::widget::column;
use orbit_core::store::activity::{DAYS, Summary};

pub(super) const WIDTH: f32 = 280.;
pub(super) const INSET: f32 = 14.;

pub(super) fn fits(width: f32) -> bool {
    width >= 2. * INSET + WIDTH + crate::scrollbar::GUTTER
}

pub(super) fn toggle(collapsed: bool) -> Element<'static, Message> {
    let chevron = if collapsed {
        Icon::ChevronUp
    } else {
        Icon::ChevronDown
    };
    theme::button(
        row![
            Icon::Activity.view(14.),
            text("Activity").size(12),
            chevron.view(12.)
        ]
        .spacing(6)
        .align_y(iced::Center),
    )
    .padding([6, 8])
    .style(theme::text_button)
    .on_press(Message::ToggleUsagePanel)
    .into()
}

impl App {
    pub(super) fn usage_collapsed(&self) -> bool {
        self.catalog.usage_collapsed.unwrap_or(true)
    }

    pub(super) fn usage_subscription(&self) -> Subscription<Message> {
        // Waiting for the first activity looks folded, but still needs updates.
        if let Some(harness) = &self.harness
            && self.account.is_some()
            && self.current().is_none()
            && self.catalog.usage_collapsed != Some(true)
        {
            Subscription::run_with((Updates(harness.clone()), self.focus.clone()), summaries)
        } else {
            Subscription::none()
        }
    }
}

fn summaries(data: &(Updates, WindowFocus)) -> iced::futures::stream::BoxStream<'static, Message> {
    let (Updates(harness), focus) = data;
    let focus = focus.clone();
    let store = harness.store.clone();
    let mut changes = store.subscribe_activity();
    Box::pin(iced::stream::channel(1, async move |mut output| {
        loop {
            changes.borrow_and_update();
            let reader = store.clone();
            let result = tokio::task::spawn_blocking(move || reader.activity_summary())
                .await
                .map_err(orbit_core::Error::from)
                .and_then(|s| s)
                .map(Arc::new)
                .map_err(|e| format!("Could not read activity: {e:#}. Will retry automatically."));
            if output.send(Message::UsageSummary(result)).await.is_err() {
                break;
            }
            // Re-bucket visible activity even if there are no new responses.
            tokio::select! {
                result = changes.changed() => if result.is_err() { break },
                _ = focus.wait(Duration::from_secs(300), Duration::from_secs(900)) => {}
            }
        }
    }))
}

fn label(value: impl Into<String>) -> widget::Text<'static> {
    text(value.into()).size(12)
}

fn pair(left: impl Into<String>, right: impl Into<String>) -> widget::Row<'static, Message> {
    row![label(left).style(theme::muted).width(Fill), label(right)].spacing(8)
}

fn tip<'a>(
    target: impl Into<Element<'a, Message>>,
    width: f32,
    heading: String,
    lines: widget::Column<'a, Message>,
) -> Element<'a, Message> {
    tooltip(
        target,
        column![label(heading), lines.spacing(4)]
            .spacing(10)
            .width(width),
        tooltip::Position::Top,
    )
    .gap(5)
    .padding(10)
    .style(footer_surface)
    .into()
}

fn bar(width: f32, height: f32) -> widget::Container<'static, Message> {
    container(space())
        .width(width)
        .height(height)
        .style(|theme: &Theme| container::background(theme::colors(theme).accent))
}

pub(super) fn view(data: Option<&Result<Arc<Summary>, String>>) -> Element<'_, Message> {
    let heading = column![
        theme::primary_label("ACTIVITY")
            .size(12)
            .style(theme::muted),
        label("All projects · Includes subagents").style(theme::muted)
    ]
    .spacing(6);
    let mut panel = column![heading].width(WIDTH).spacing(20);
    let data = match data {
        None => {
            return panel
                .push(label("Loading activity…").style(theme::muted))
                .into();
        }
        Some(Err(e)) => return panel.push(text(e).size(12).style(theme::muted)).into(),
        Some(Ok(data)) => data,
    };
    if data.is_empty() {
        return panel
            .push(label("Activity will appear after your next response.").style(theme::muted))
            .into();
    }

    let mut tokens = column![theme::primary_label("Tokens").size(12)].spacing(8);
    for ((name, period), count) in [
        ("1d", "Last 24 hours"),
        ("7d", "Last 7 days"),
        ("30d", "Last 30 days"),
    ]
    .into_iter()
    .zip(&data.tokens)
    {
        let cache = if count.input == 0 {
            "—".into()
        } else {
            format!("{:.1}%", 100. * count.cached as f64 / count.input as f64)
        };
        tokens = tokens.push(tip(
            pair(name, compact_tokens(count.total())),
            140.,
            period.into(),
            column![
                pair("Input", compact_tokens(count.input)),
                pair("Output", compact_tokens(count.output)),
                pair("Cache hit rate", cache)
            ],
        ));
    }
    let peak = data
        .days
        .iter()
        .map(|day| day.total)
        .max()
        .expect("30 buckets")
        .max(1);
    let mut bars = row![];
    const HEIGHT: f32 = 48.;
    let slot = WIDTH / DAYS as f32;
    for day in &data.days {
        let mark = if day.total == 0 {
            container(space())
                .width(slot - 3.)
                .height(1.)
                .style(|theme: &Theme| container::background(theme::colors(theme).border))
        } else {
            bar(slot - 3., (HEIGHT * day.total as f32 / peak as f32).max(2.))
        };
        let mut lines = column![pair("Tokens", compact_tokens(day.total))];
        for (model, total) in &day.models {
            lines = lines.push(pair(model, compact_tokens(*total)));
        }
        bars = bars.push(tip(
            container(mark).center_x(slot).align_bottom(HEIGHT),
            160.,
            day.date.format("%a, %b %-d").to_string(),
            lines,
        ));
    }
    panel = panel
        .push(tokens)
        .push(column![bars, pair("Daily usage", "Last 30 days")].spacing(4));

    let mut generation = column![row![
        theme::primary_label("Generation").size(12).width(Fill),
        label("7d median").style(theme::muted)
    ]]
    .spacing(8);
    let fastest = data
        .generation
        .iter()
        .filter_map(|g| g.tokens_per_second)
        .fold(0., f64::max);
    let mut previous = None;
    for g in &data.generation {
        if previous != Some(&g.model) {
            generation = generation.push(label(&g.model).style(theme::muted));
            previous = Some(&g.model);
        }
        let speed = g.tokens_per_second.map(|v| format!("{v:.0} tok/s"));
        let latency = g.latency_seconds.map(|v| format!("{v:.1} s"));
        let tier = if g.fast { "Fast" } else { "Standard" };
        let mut tier_label = row![label(tier)].spacing(4).align_y(iced::Center).width(74);
        if g.fast {
            tier_label = tier_label.push(Icon::Zap.view(11.));
        }
        let mut track = row![tier_label].align_y(iced::Center);
        if let Some(rate) = g.tokens_per_second {
            track = track.push(bar((110. * rate / fastest) as f32, 6.));
        }
        track = track
            .push(space().width(Fill))
            .push(label(speed.as_deref().unwrap_or("—")));
        let mut lines = column![pair("Generated tokens", compact_tokens(g.generated_tokens))];
        if let Some(speed) = speed {
            lines = lines.push(pair("Request throughput", speed));
        }
        if let Some(latency) = latency {
            lines = lines.push(pair("Initial response latency", latency));
        }
        generation = generation.push(tip(track, 200., g.model.clone(), lines));
    }
    if data.generation.is_empty() {
        generation = generation.push(label("No responses in the last 7 days.").style(theme::muted));
    }
    panel.push(generation).into()
}
