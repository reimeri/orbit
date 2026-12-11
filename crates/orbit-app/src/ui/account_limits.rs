//! The outer Settings ring is the five-hour window; the inner ring is the week.
use super::*;
use iced::widget::{column, progress_bar, svg};
use orbit_core::auth::limits::Window;
use std::fmt::Write;
use std::sync::Mutex;

#[derive(PartialEq)]
struct RingsKey {
    five_hour: Option<u8>,
    weekly: Option<u8>,
    border: [u8; 4],
    accent: [u8; 4],
    warning: [u8; 4],
}

fn color_key(c: Color) -> [u8; 4] {
    c.into_rgba8()
}

fn rings_handle(
    five_hour: Option<Window>,
    weekly: Option<Window>,
    colors: &theme::Colors,
) -> svg::Handle {
    static CACHE: Mutex<Option<(RingsKey, svg::Handle)>> = Mutex::new(None);
    let key = RingsKey {
        five_hour: five_hour.map(|w| w.remaining),
        weekly: weekly.map(|w| w.remaining),
        border: color_key(colors.border),
        accent: color_key(colors.accent),
        warning: color_key(colors.warning),
    };
    let mut cache = CACHE.lock().expect("rings cache");
    if let Some((cached_key, handle)) = cache.as_ref()
        && *cached_key == key
    {
        return handle.clone();
    }
    let mut rings = String::from(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 34 34"><g fill="none" stroke-width="1.7" transform="rotate(-90 17 17)">"#,
    );
    for (radius, window, color) in [
        (16., five_hour, colors.accent),
        (12.6, weekly, colors.warning),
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
                write!(
                    rings,
                    r#"<circle cx="17" cy="17" r="{radius}" stroke="{color}" stroke-dasharray="{filled} {length}"/>"#
                )
                .unwrap();
            }
        }
    }
    rings.push_str("</g></svg>");
    let handle = svg::Handle::from_memory(rings.into_bytes());
    *cache = Some((key, handle.clone()));
    handle
}

#[derive(Clone, Copy, Hash)]
pub(super) enum Query {
    Limits,
    Resets,
}

#[derive(Default)]
pub(super) struct Resets {
    pub list: Option<Result<Vec<ResetCredit>, String>>,
    pub pending: Option<String>,
    pub feedback: Option<String>,
    // An ambiguous network failure may already have spent this specific credit.
    request_ids: HashMap<String, String>,
}

pub(super) fn poll(
    data: &(Updates, u64, Query, WindowFocus),
) -> iced::futures::stream::BoxStream<'static, Message> {
    let (Updates(harness), generation, query, focus) = data;
    let focus = focus.clone();
    let query = *query;
    let auth = harness.auth.clone();
    let generation = *generation;
    Box::pin(iced::stream::channel(1, async move |mut output| {
        loop {
            let message = match query {
                Query::Limits => Message::AccountLimits(
                    generation,
                    auth.account_limits().await.map_err(|e| format!("{e:#}")),
                ),
                Query::Resets => Message::ResetCredits(
                    generation,
                    auth.reset_credits().await.map_err(|e| format!("{e:#}")),
                ),
            };
            if output.send(message).await.is_err() {
                break;
            }
            focus
                .wait(Duration::from_secs(60), Duration::from_secs(300))
                .await;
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
    pub(super) fn use_reset(&mut self, id: String) -> Task<Message> {
        self.modal = None;
        let available = self
            .resets
            .list
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .is_some_and(|credits| {
                credits
                    .iter()
                    .any(|c| c.id == id && c.available_at(chrono::Utc::now()))
            });
        if !available {
            self.resets.feedback = Some("This reset is no longer available.".into());
            return Task::none();
        }
        if self.resets.pending.is_some() {
            return Task::none();
        }
        let auth = self
            .harness
            .as_ref()
            .expect("authenticated account")
            .auth
            .clone();
        let generation = self.account_generation;
        let request_id = self
            .resets
            .request_ids
            .entry(id.clone())
            .or_insert_with(orbit_core::store::id)
            .clone();
        self.resets.pending = Some(id.clone());
        self.resets.feedback = None;
        Task::perform(
            async move {
                auth.use_reset(&id, &request_id)
                    .await
                    .map_err(|e| format!("{e:#}"))
            },
            move |result| Message::ResetUsed(generation, result),
        )
    }

    pub(super) fn reset_used(&mut self, result: Result<ResetOutcome, String>) {
        let id = self.resets.pending.take().expect("pending reset");
        if result.is_ok() {
            self.resets.request_ids.remove(&id);
        }
        self.resets.feedback = match result {
            Ok(ResetOutcome::Reset | ResetOutcome::AlreadyRedeemed) => None,
            Ok(ResetOutcome::NoCredit) => Some("This reset is no longer available.".into()),
            Ok(ResetOutcome::NothingToReset) => {
                Some("No usage limit is eligible for a reset right now.".into())
            }
            Err(error) => Some(format!(
                "Could not confirm the reset: {error}. Check the refreshed list before retrying."
            )),
        };
        // Restart both polls. Responses started before redemption must not restore a spent credit.
        self.account_generation += 1;
        self.resets.list = None;
    }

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
            icon = stack![
                svg(rings_handle(limits.five_hour, limits.weekly, colors))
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
