use super::*;
use iced::widget::column;
use iced::{Point, Rectangle, Renderer, widget::canvas};
use orbit_core::store::activity::{Outcome, Span, SpanKind, Turn};

pub(super) fn block(color: Color, height: f32) -> Element<'static, Message> {
    container(space())
        .width(Fill)
        .height(height)
        .style(move |_| container::background(color))
        .into()
}

pub(super) fn legend(label: String, color: Color) -> Element<'static, Message> {
    row![container(block(color, 8.)).width(8), muted(label)]
        .spacing(6)
        .align_y(Center)
        .into()
}

pub(super) fn stat(value: String, label: &'static str) -> Element<'static, Message> {
    column![text(value).size(19), muted(label)]
        .spacing(2)
        .width(Fill)
        .into()
}

pub(super) fn axis(left: String, middle: String, right: String) -> Element<'static, Message> {
    row![
        muted(left).width(Fill),
        muted(middle).center().width(Fill),
        muted(right).width(Fill).align_x(Right)
    ]
    .into()
}

pub(super) fn hourly(app: &App, hours: &[u64; 24]) -> Element<'static, Message> {
    let c = &app.preset().colors;
    let peak = *hours.iter().max().unwrap();
    let mut bars = row![].spacing(2);
    for (hour, &count) in hours.iter().enumerate() {
        let bar = if count == 0 {
            block(c.border, 2.)
        } else {
            block(c.accent, 48. * count as f32 / peak as f32)
        };
        bars = bars.push(tip(
            container(bar).align_bottom(48.).width(Fill),
            format!("{hour:02}:00 – {:02}:00 · {count} prompts", hour + 1),
        ));
    }
    column![
        bars,
        row![
            muted("00"),
            space().width(Fill),
            muted("06"),
            space().width(Fill),
            muted("12"),
            space().width(Fill),
            muted("18"),
            space().width(Fill),
            muted("24")
        ]
    ]
    .spacing(6)
    .into()
}

#[derive(Debug)]
pub struct Timeline {
    spans: Vec<Span>,
    pub(super) calls: usize,
    pub(super) tokens: u64,
    last_ms: i64,
}

impl Timeline {
    pub(super) fn new(spans: Vec<Span>) -> Self {
        let mut tokens = 0;
        let mut calls = 0;
        let mut last_ms = 0;
        for span in &spans {
            match &span.kind {
                SpanKind::Response { tokens: t, .. } => tokens += t.total(),
                SpanKind::Tool { .. } => calls += 1,
                SpanKind::Subagent { .. } => {}
            }
            last_ms =
                last_ms.max(span.started_ms + span.duration.map_or(0, |d| d.as_millis() as i64));
        }
        Self {
            spans,
            tokens,
            calls,
            last_ms,
        }
    }
}

pub(super) fn timeline<'a>(turn: &Turn, timeline: &'a Timeline) -> Element<'a, Message> {
    let spans = &timeline.spans;
    if spans.is_empty() {
        return muted("No timing samples for this turn.").into();
    }
    let scale = turn
        .duration
        .map_or_else(
            || {
                let end = if turn.outcome == Outcome::Running {
                    Local::now().timestamp_millis()
                } else {
                    timeline.last_ms
                };
                (end - turn.started_ms) as f32 / 1000.
            },
            |d| d.as_secs_f32(),
        )
        .max(0.001);
    row![
        column![muted("Model"), muted("Tools"), muted("Subagents")].spacing(8),
        widget::canvas(Tracks {
            start: turn.started_ms,
            scale,
            spans
        })
        .width(Fill)
        .height(63)
    ]
    .spacing(8)
    .align_y(Center)
    .into()
}

struct Tracks<'a> {
    start: i64,
    scale: f32,
    spans: &'a [Span],
}

impl canvas::Program<Message> for Tracks<'_> {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let c = theme::colors(theme);
        for y in [4., 28., 52.] {
            frame.fill_rectangle(Point::new(0., y), Size::new(bounds.width, 7.), c.border);
        }
        let x = |s: f32| bounds.width * (s / self.scale).clamp(0., 1.);
        for span in self.spans {
            let (y, color) = match &span.kind {
                SpanKind::Response { .. } => (4., c.accent),
                SpanKind::Tool { name, .. } if matches!(name.as_str(), "exec" | "wait") => {
                    (28., c.warning.scale_alpha(0.6))
                }
                SpanKind::Tool { .. } => (28., c.warning),
                SpanKind::Subagent { .. } => (52., c.success),
            };
            let start = (span.started_ms - self.start) as f32 / 1000.;
            let end = match span.duration {
                Some(d) => start + d.as_secs_f32(),
                None if matches!(
                    span.kind,
                    SpanKind::Tool {
                        outcome: Outcome::Interrupted,
                        ..
                    }
                ) =>
                {
                    start
                }
                None => self.scale,
            };
            if end < 0. || start > self.scale {
                continue;
            }
            frame.fill_rectangle(
                Point::new(x(start).min(bounds.width - 1.), y),
                Size::new((x(end) - x(start)).max(1.), 7.),
                color,
            );
        }
        vec![frame.into_geometry()]
    }
}
