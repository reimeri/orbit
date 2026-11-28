//! The outer Settings ring is the five-hour window; the inner ring is the week.
use super::*;
use iced::widget::{column, progress_bar, svg};
use orbit_core::auth::limits::Window;
use std::fmt::Write;

pub(super) fn poll(data: &(Updates, u64)) -> iced::futures::stream::BoxStream<'static, Message> {
    let (Updates(harness), generation) = data;
    let auth = harness.auth.clone();
    let generation = *generation;
    Box::pin(iced::stream::channel(1, async move |mut output| {
        loop {
            let limits = auth.account_limits().await.map_err(|e| format!("{e:#}"));
            if output
                .send(Message::AccountLimits(generation, limits))
                .await
                .is_err()
            {
                break;
            }
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    }))
}

fn reset_label(window: Window, now: u64) -> String {
    let Some(at) = window.resets_at else {
        return "Reset time not reported".into();
    };
    let mins = at.saturating_sub(now).div_ceil(60);
    match mins {
        0 => "Reset due · awaiting update".into(),
        1..60 => format!("Resets in {mins}m"),
        60..1440 => format!("Resets in {}h {}m", mins / 60, mins % 60),
        _ => format!("Resets in {}d {}h", mins / 1440, mins % 1440 / 60),
    }
}

impl App {
    pub(super) fn settings_control(&self) -> Element<'_, Message> {
        let open = self.right_panel == Some(RightPanel::Settings);
        if self.account.is_none() {
            return rail_button(
                Icon::Settings.view(24.),
                "Settings",
                open,
                Message::ToggleSettings,
            );
        }

        const SIZE: f32 = 42.;
        let colors = &self.preset().colors;
        let mut icon = Icon::Settings.view(24.);
        if let Some(Ok(limits)) = &self.account_limits
            && limits.has_windows()
        {
            let mut rings = String::from(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 34 34"><g fill="none" stroke-width="1.7" transform="rotate(-90 17 17)">"#,
            );
            for (radius, window, color) in [
                (16., limits.five_hour, colors.accent),
                (12.6, limits.weekly, colors.warning),
            ] {
                if let Some(window) = window {
                    write!(
                        rings,
                        r#"<circle cx="17" cy="17" r="{radius}" stroke="{}"/>"#,
                        colors.border
                    )
                    .unwrap();
                    if window.remaining > 0 {
                        let length = std::f32::consts::TAU * radius;
                        let filled = length * f32::from(window.remaining) / 100.;
                        write!(rings, r#"<circle cx="17" cy="17" r="{radius}" stroke="{color}" stroke-dasharray="{filled} {length}"/>"#).unwrap();
                    }
                }
            }
            rings.push_str("</g></svg>");
            icon = stack![
                svg(svg::Handle::from_memory(rings.into_bytes()))
                    .width(SIZE)
                    .height(SIZE),
                Icon::SettingsInRings.view(SIZE),
            ]
            .into();
        }

        let button = theme::button(container(icon).center(SIZE))
            .padding(0)
            .style(if open { secondary } else { theme::text_button })
            .on_press(Message::ToggleSettings);
        let details = column![
            row![
                theme::primary_label("Account limits").size(16).width(Fill),
                text("REMAINING")
                    .size(10)
                    .font(iced::Font::MONOSPACE)
                    .style(theme::muted)
            ]
            .align_y(iced::Center),
            self.limit_rows()
        ]
        .spacing(15)
        .width(234);
        tooltip(
            button,
            container(container(details).padding(16).style(card))
                .padding(iced::Padding::ZERO.bottom(10)),
            tooltip::Position::Left,
        )
        .gap(8)
        .padding(0)
        .style(container::transparent)
        .into()
    }

    pub(super) fn limit_rows(&self) -> widget::Column<'_, Message> {
        let mut details = column![].spacing(15);
        let limits = match &self.account_limits {
            None => return details.push(text("Checking limits…").size(13).style(theme::muted)),
            Some(Err(_)) => {
                return details.push(
                    text("Limits unavailable. Retrying automatically.")
                        .size(13)
                        .style(theme::muted),
                );
            }
            Some(Ok(limits)) => limits,
        };
        if !limits.has_windows() {
            return details.push(
                text("No 5-hour or weekly limits reported.")
                    .size(13)
                    .style(theme::muted),
            );
        }
        let colors = &self.preset().colors;
        let now = orbit_core::store::now();
        for (label, window, color) in [
            ("5-hour", limits.five_hour, colors.accent),
            ("Weekly", limits.weekly, colors.warning),
        ] {
            let Some(window) = window else { continue };
            let heading = row![
                text(label).size(13).width(Fill),
                text(format!("{}%", window.remaining)).size(14).color(color)
            ];
            let track = colors.border;
            let bar = progress_bar(0.0..=100., f32::from(window.remaining))
                .length(Fill)
                .girth(4)
                .style(move |_| progress_bar::Style {
                    background: track.into(),
                    bar: color.into(),
                    border: iced::border::rounded(2),
                });
            details = details.push(
                column![
                    heading,
                    bar,
                    text(reset_label(window, now)).size(12).style(theme::muted)
                ]
                .spacing(6),
            );
        }
        details
    }
}
