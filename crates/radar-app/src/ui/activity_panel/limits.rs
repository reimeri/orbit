use super::*;
use LimitWindow::{FiveHour, Weekly};
use iced::{
    Point, Rectangle, Renderer,
    widget::{canvas, column},
};
use radar_core::store::activity::{
    LimitEvent, LimitEventKind as Kind, LimitHistory, LimitPoint, LimitSeries,
};

fn label(window: LimitWindow) -> &'static str {
    match window {
        FiveHour => "5-hour",
        Weekly => "Weekly",
    }
}

fn marker(kind: Kind, c: &theme::Colors) -> (&'static str, &'static str, Color) {
    match kind {
        Kind::Automatic => ("●", "Automatic reset", c.success),
        Kind::Manual => ("◆", "Manual reset", c.accent),
        Kind::LikelyManual => ("◇", "Likely manual reset", c.accent),
        Kind::Exhausted => ("▲", "Exhausted", c.danger),
        Kind::Restored => ("■", "Restored", c.success),
        Kind::PlanChanged => ("┊", "Plan changed", c.muted),
    }
}

pub(super) fn view<'a>(
    app: &App,
    history: &'a LimitHistory,
    filter: &Filter,
) -> Option<Element<'a, Message>> {
    let c = &app.preset().colors;
    let (window, controls): (_, Element<_>) = match (
        history.five_hour.points.is_empty(),
        history.weekly.points.is_empty(),
    ) {
        (true, true) => return None,
        (true, false) => (Weekly, muted(label(Weekly)).into()),
        (false, true) => (FiveHour, muted(label(FiveHour)).into()),
        (false, false) => {
            let selected = app.activity_panel.limit_window;
            let button = |w| {
                theme::button(text(label(w)).size(12))
                    .style(if selected == w {
                        theme::primary
                    } else {
                        theme::panel_secondary
                    })
                    .padding([4, 8])
                    .on_press(msg(Action::LimitWindow(w)))
            };
            (
                selected,
                row![button(FiveHour), button(Weekly)].spacing(2).into(),
            )
        }
    };
    let (series, color) = match window {
        FiveHour => (&history.five_hour, c.accent),
        Weekly => (&history.weekly, c.warning),
    };
    let filtered =
        filter.project.is_some() || filter.agents != Agents::All || filter.model.is_some();
    let title = column![
        theme::primary_label("Usage limits").size(14),
        filtered.then(|| muted("Account-wide").size(11))
    ]
    .width(Fill);
    let date = |day: &NaiveDate| {
        day.format(if app.activity_panel.period == 365 {
            "%b %-d, %Y"
        } else {
            "%b %-d"
        })
        .to_string()
    };
    let mut body = column![
        row![title, controls].align_y(Center),
        widget::canvas(Plot {
            history,
            series,
            window,
            color
        })
        .width(Fill)
        .height(126),
        charts::axis(
            date(filter.dates.start()),
            String::new(),
            date(filter.dates.end())
        )
    ]
    .spacing(6);
    if !series.events.is_empty() {
        let mut legend = row![].spacing(12);
        for kind in [
            Kind::Automatic,
            Kind::Manual,
            Kind::LikelyManual,
            Kind::Exhausted,
            Kind::Restored,
            Kind::PlanChanged,
        ] {
            if series.events.iter().any(|e| e.kind == kind) {
                let (symbol, name, color) = marker(kind, c);
                legend = legend.push(
                    row![text(symbol).size(12).color(color), muted(name).size(11)]
                        .align_y(Center)
                        .spacing(4),
                );
            }
        }
        body = body.push(legend.wrap().vertical_spacing(4));
    }
    Some(body.into())
}

struct Plot<'a> {
    history: &'a LimitHistory,
    series: &'a LimitSeries,
    window: LimitWindow,
    color: Color,
}

fn time(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap()
        .with_timezone(&Local)
        .format("%b %-d, %H:%M")
        .to_string()
}

fn event_tip(event: &LimitEvent, c: &theme::Colors) -> String {
    let mut value = format!("{}\n{}", time(event.at_ms), marker(event.kind, c).1);
    if event.kind == Kind::Automatic {
        value.push_str(" (inferred)");
    } else if event.after.is_none() {
        value.push_str("\nAccount action only");
    }
    if let (Some(before), Some(after)) = (&event.before, &event.after) {
        if event.kind == Kind::PlanChanged {
            if let (Some(a), Some(b)) = (&before.plan_type, &after.plan_type) {
                value.push_str(&format!("\n{a} → {b}"));
            }
        } else {
            for w in [FiveHour, Weekly] {
                if let (Some(a), Some(b)) = (w.get(before), w.get(after)) {
                    value.push_str(&format!(
                        "\n{}  {}% → {}%",
                        label(w),
                        a.remaining,
                        b.remaining
                    ));
                }
            }
        }
    }
    value
}

impl canvas::Program<Message> for Plot<'_> {
    type State = bool;

    fn update(
        &self,
        hovered: &mut bool,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        if matches!(
            event,
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft)
        ) {
            let was = *hovered;
            *hovered = cursor.is_over(bounds);
            if was || *hovered {
                return Some(canvas::Action::request_redraw());
            }
        }
        None
    }

    fn draw(
        &self,
        _: &bool,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let c = theme::colors(theme);
        let width = (bounds.width - 44.).max(0.);
        let height = bounds.height - 18.;
        let x = |ms| {
            38. + width * (ms - self.history.start_ms) as f32
                / (self.history.end_ms - self.history.start_ms) as f32
        };
        let y = |v: u8| 9. + height * (1. - f32::from(v) / 100.);
        for n in [0, 25, 50, 75, 100] {
            frame.fill_rectangle(Point::new(38., y(n)), Size::new(width, 1.), c.border);
            frame.fill_text(canvas::Text {
                content: format!("{n}%"),
                position: Point::new(32., y(n)),
                align_x: text::Alignment::Right,
                align_y: iced::alignment::Vertical::Center,
                size: 11.into(),
                color: c.muted,
                ..Default::default()
            });
        }
        self.trace(&mut frame, x, y);
        let cursor = cursor.position_in(bounds);
        let mut closest = None;
        let mut distance = 9.;
        for event in &self.series.events {
            let x = x(event.at_ms);
            let y = event
                .after
                .as_ref()
                .and_then(|v| self.window.get(v))
                .map_or(9., |v| y(v.remaining));
            let pos = Point::new(x, y);
            draw_marker(&mut frame, event.kind, pos, height, c);
            if let Some(cursor) = cursor {
                let d = if event.kind == Kind::PlanChanged {
                    (cursor.x - x).abs() + 4.
                } else {
                    cursor.distance(pos)
                };
                if d < distance {
                    closest = Some((pos, event));
                    distance = d;
                }
            }
        }
        if let Some(cursor) = cursor {
            let selected = if let Some((pos, event)) = closest {
                Some((pos, event_tip(event, c)))
            } else {
                self.reading(cursor, x, y)
            };
            if let Some((pos, value)) = selected {
                draw_tip(&mut frame, bounds, pos, value, c);
            }
        }
        vec![frame.into_geometry()]
    }
}

impl Plot<'_> {
    fn trace(&self, frame: &mut canvas::Frame, x: impl Fn(i64) -> f32, y: impl Fn(u8) -> f32) {
        let points: Vec<_> = self
            .series
            .points
            .chunk_by(|a, b| b.connected && a.remaining == b.remaining)
            .map(|run| LimitPoint {
                end_ms: run.last().unwrap().end_ms,
                ..run[0]
            })
            .collect();
        let path = canvas::Path::new(|p| {
            let mut groups = points
                .chunk_by(|a, b| {
                    b.connected
                        && b.remaining <= a.remaining
                        && x(a.start_ms).floor() == x(b.start_ms).floor()
                })
                .peekable();
            while let Some(group) = groups.next() {
                let first = &group[0];
                let last = group.last().unwrap();
                let start = Point::new(x(first.start_ms), y(first.remaining));
                if first.connected {
                    p.line_to(start)
                } else {
                    p.move_to(start)
                }
                if group.len() > 1 {
                    p.line_to(Point::new(x(last.start_ms), y(last.remaining)));
                }
                let end = x(last.end_ms);
                let next = groups.peek().map(|g| &g[0]).filter(|n| n.connected);
                match next {
                    Some(n) if n.remaining > last.remaining => {
                        p.line_to(Point::new(x(n.start_ms), y(last.remaining)));
                    }
                    Some(_) if end - x(last.start_ms) < 4. => {}
                    _ => p.line_to(Point::new(end.max(start.x + 0.5), y(last.remaining))),
                }
            }
        });
        let stroke = canvas::Stroke::default()
            .with_line_join(canvas::LineJoin::Round)
            .with_line_cap(canvas::LineCap::Round);
        for (width, alpha) in [(2.4, 0.18), (1.8, 0.45), (1.2, 1.)] {
            frame.stroke(
                &path,
                stroke
                    .with_width(width)
                    .with_color(self.color.scale_alpha(alpha)),
            );
        }
    }

    fn reading(
        &self,
        cursor: Point,
        x: impl Fn(i64) -> f32,
        y: impl Fn(u8) -> f32,
    ) -> Option<(Point, String)> {
        let points = &self.series.points;
        let index = points.partition_point(|p| x(p.end_ms) < cursor.x);
        let distance =
            |p: &LimitPoint| (cursor.x - cursor.x.clamp(x(p.start_ms), x(p.end_ms))).abs();
        let point = points[index.saturating_sub(1)..(index + 1).min(points.len())]
            .iter()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))?;
        let left = x(point.start_ms);
        let right = x(point.end_ms);
        let at = cursor.x.clamp(left, right);
        if (at - cursor.x).abs() > 4. {
            return None;
        }
        let stamp = if right - left > 8. {
            format!("{} –\n{}", time(point.start_ms), time(point.end_ms))
        } else {
            time(if cursor.x - left < right - cursor.x {
                point.start_ms
            } else {
                point.end_ms
            })
        };
        Some((
            Point::new(at, y(point.remaining)),
            format!("{stamp}\n{}  {}%", label(self.window), point.remaining),
        ))
    }
}

fn draw_marker(frame: &mut canvas::Frame, kind: Kind, pos: Point, height: f32, c: &theme::Colors) {
    let Point { x, y } = pos;
    let color = marker(kind, c).2;
    match kind {
        Kind::PlanChanged => {
            for i in (0..height as i32).step_by(7) {
                frame.fill_rectangle(Point::new(x, 9. + i as f32), Size::new(1.5, 4.), color);
            }
        }
        Kind::Automatic => frame.fill(&canvas::Path::circle(pos, 3.5), color),
        Kind::Restored => {
            frame.fill_rectangle(Point::new(x - 3., y - 3.), Size::new(6., 6.), color)
        }
        Kind::Exhausted => frame.fill(
            &canvas::Path::new(|p| {
                p.move_to(Point::new(x, y - 5.));
                p.line_to(Point::new(x + 5., y + 3.));
                p.line_to(Point::new(x - 5., y + 3.));
                p.close();
            }),
            color,
        ),
        Kind::Manual | Kind::LikelyManual => {
            let diamond = canvas::Path::new(|p| {
                p.move_to(Point::new(x, y - 5.));
                p.line_to(Point::new(x + 5., y));
                p.line_to(Point::new(x, y + 5.));
                p.line_to(Point::new(x - 5., y));
                p.close();
            });
            frame.fill(&diamond, if kind == Kind::Manual { color } else { c.panel });
            frame.stroke(
                &diamond,
                canvas::Stroke::default().with_color(color).with_width(1.5),
            );
        }
    }
}

fn draw_tip(
    frame: &mut canvas::Frame,
    bounds: Rectangle,
    pos: Point,
    value: String,
    c: &theme::Colors,
) {
    let height = bounds.height - 18.;
    frame.fill_rectangle(Point::new(pos.x, 9.), Size::new(1., height), c.muted);
    frame.fill(&canvas::Path::circle(pos, 3.), c.text);
    let left = if pos.x > bounds.width / 2. {
        (pos.x - 172.).max(0.)
    } else {
        (pos.x + 10.).min(bounds.width - 162.)
    };
    let top = if pos.y > bounds.height / 2. {
        6.
    } else {
        bounds.height - 75.
    };
    frame.fill_rectangle(
        Point::new(left, top),
        Size::new(162., value.lines().count() as f32 * 15. + 10.),
        c.popover,
    );
    frame.fill_text(canvas::Text {
        content: value,
        position: Point::new(left + 6., top + 5.),
        size: 12.into(),
        line_height: text::LineHeight::Absolute(15.into()),
        color: c.text,
        ..Default::default()
    });
}
