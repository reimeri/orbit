//! A low-contrast row background. Widget-local motion advances on existing app redraws.
use std::{
    cell::{Cell, RefCell},
    time::Duration,
};

use iced::{
    Color, Element, Event, Length, Rectangle, Size,
    advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget,
        graphics::{
            color,
            mesh::{self, Renderer as _},
        },
        layout, renderer,
        widget::{Tree, tree},
    },
    mouse,
    time::Instant,
    widget::Stack,
    window,
};

const PERIOD: f32 = 12.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Working,
    Question,
    Error,
    Unchecked,
    Idle,
}

impl Status {
    pub fn section(self) -> usize {
        match self {
            Self::Question | Self::Error => 0,
            Self::Working => 1,
            Self::Unchecked | Self::Idle => 2,
        }
    }
}

pub fn wave<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    status: Status,
    colors: &crate::theme::Colors,
    phase_offset: f32,
) -> Element<'a, Message> {
    let color = match status {
        Status::Working => colors.accent,
        Status::Question => colors.warning,
        Status::Error => colors.danger,
        Status::Unchecked | Status::Idle => return content.into(),
    };
    // Only the foreground determines the row size and handles input.
    Stack::with_capacity(2)
        .push(content)
        .push_under(Element::new(Wave {
            color,
            working: status == Status::Working,
            phase_offset,
        }))
        .clip(true)
        .into()
}

struct Wave {
    color: Color,
    working: bool,
    phase_offset: f32,
}

struct Frozen {
    bounds: Rectangle,
    color: Color,
    phase: f32,
    mesh: mesh::Cache,
}

#[derive(Default)]
struct Motion {
    frozen: RefCell<Option<Frozen>>,
    working: bool,
    last_frame: Option<Instant>,
    elapsed: Duration,
    displayed: Cell<Duration>,
}

impl Motion {
    fn set_working(&mut self, working: bool) {
        if self.working != working {
            self.working = working;
            self.elapsed = self.displayed.get();
            self.last_frame = None;
            self.frozen.get_mut().take();
        }
    }

    fn frame(&mut self, now: Instant, visible: bool) {
        if !self.working || !visible {
            self.last_frame = None;
            return;
        }
        if let Some(last) = self.last_frame.replace(now) {
            self.elapsed += now - last;
        }
    }

    // Only painted time counts when the row freezes or resumes.
    fn present(&self) -> Duration {
        self.displayed.set(self.elapsed);
        self.elapsed
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Wave {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Motion>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(Motion {
            working: self.working,
            ..Motion::default()
        })
    }
    fn diff(&self, tree: &mut Tree) {
        tree.state
            .downcast_mut::<Motion>()
            .set_working(self.working);
    }
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }
    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.max())
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        _shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        // Reuse existing activity redraws, never drive the window at display rate.
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            tree.state
                .downcast_mut::<Motion>()
                .frame(*now, layout.bounds().intersects(viewport));
        }
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let motion = tree.state.downcast_ref::<Motion>();
        let elapsed = motion.present().as_secs_f64() % f64::from(PERIOD);
        let phase = elapsed as f32 + self.phase_offset * PERIOD;
        let color = self.color;
        renderer.with_layer(*viewport, |renderer| {
            if self.working {
                renderer.draw_mesh(wave_mesh(bounds, color, phase));
            } else {
                let mut frozen = motion.frozen.borrow_mut();
                if frozen
                    .as_ref()
                    .is_none_or(|f| (f.bounds, f.color, f.phase) != (bounds, color, phase))
                {
                    *frozen = Some(Frozen {
                        bounds,
                        color,
                        phase,
                        mesh: mesh::Cache::new([wave_mesh(bounds, color, phase)].into()),
                    });
                }
                renderer.draw_mesh_cache(frozen.as_ref().unwrap().mesh.clone());
            }
        });
    }
}

fn wave_mesh(bounds: Rectangle, color: Color, elapsed: f32) -> mesh::Mesh {
    // V1's small untextured grid: each horizontal slice follows the rounded
    // outline; vertex alpha gives two broad, counter-moving Gaussian crests.
    const COLUMNS: usize = 24;
    const ROWS: usize = 16;
    static INDICES: std::sync::LazyLock<Vec<u32>> = std::sync::LazyLock::new(|| {
        let mut indices = Vec::with_capacity(ROWS * COLUMNS * 6);
        for row in 1..=ROWS {
            for col in 1..=COLUMNS {
                let d = (row * (COLUMNS + 1) + col) as u32;
                let a = d - (COLUMNS + 1) as u32 - 1;
                let b = a + 1;
                let c = d - 1;
                indices.extend_from_slice(&[a, b, d, a, d, c]);
            }
        }
        indices
    });
    let radius = crate::theme::RADIUS_CONTROL
        .min(bounds.width / 2.)
        .min(bounds.height / 2.);
    let slow = elapsed * std::f32::consts::TAU / PERIOD;
    // Interior rows share the same horizontal coordinates, so precompute their
    // column waves once instead of repeating trig for every row.
    let crests = |u: f32| {
        (
            0.45 + 0.38 * (u * 5.2 - slow).sin(),
            0.55 + 0.42 * (u * 4.0 + slow * 2.).sin(),
            0.65 + 0.35 * (u * 4.5 - slow * 2.).sin(),
        )
    };
    let interior: [_; COLUMNS + 1] = std::array::from_fn(|col| crests(col as f32 / COLUMNS as f32));
    let mut vertices = Vec::with_capacity((ROWS + 1) * (COLUMNS + 1));
    for row in 0..=ROWS {
        let y = bounds.height * row as f32 / ROWS as f32;
        let v = y / bounds.height;
        let corner_y = ((y - bounds.height / 2.).abs() - (bounds.height / 2. - radius)).max(0.);
        let inset = radius - (radius * radius - corner_y * corner_y).max(0.).sqrt();
        for (col, &centers) in interior.iter().enumerate() {
            let x = inset + (bounds.width - 2. * inset) * col as f32 / COLUMNS as f32;
            let (crest_a, crest_b, envelope) = if inset == 0. {
                centers
            } else {
                crests(x / bounds.width)
            };
            let a = (v - crest_a) / 0.38;
            let b = (v - crest_b) / 0.45;
            let alpha = crate::theme::SESSION_WAVE_ALPHA
                * (0.1 + 0.6 * (-a * a).exp() * envelope + 0.3 * (-b * b).exp());
            vertices.push(mesh::SolidVertex2D {
                position: [bounds.x + x, bounds.y + y],
                color: color::pack(Color { a: alpha, ..color }),
            });
        }
    }
    mesh::Mesh::Solid {
        buffers: mesh::Indexed {
            vertices,
            indices: INDICES.clone(),
        },
        transformation: iced::Transformation::IDENTITY,
        clip_bounds: bounds,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{advanced::clipboard, widget::space};

    #[test]
    fn wave_clock_excludes_unpainted_paused_and_offscreen_time() {
        let start = Instant::now();
        let at = |step| start + Duration::from_secs(step);
        let mut motion = Motion::default();
        motion.set_working(true);
        motion.frame(at(0), true);
        let first = motion.present();
        motion.frame(at(1), true);
        let moving = motion.present();
        assert!(moving > first);

        motion.frame(at(2), true); // Superseded before draw.
        motion.set_working(false);
        motion.frame(at(4), true);
        assert_eq!(motion.present(), moving);
        motion.set_working(true);
        motion.frame(at(5), true);
        assert_eq!(motion.present(), moving);
        motion.frame(at(6), true);
        let resumed = motion.present();
        assert!(resumed > moving);
        motion.frame(at(7), false);
        motion.frame(at(9), true);
        assert_eq!(motion.present(), resumed);
    }

    #[test]
    fn wave_status_changes_do_not_request_frames_or_relayout() {
        let renderer = crate::test_renderer::new(16.);
        let viewport = Rectangle::with_size(Size::new(320., 80.));
        let mut tree = Tree::empty();
        for status in [
            Status::Working,
            Status::Question,
            Status::Error,
            Status::Working,
        ] {
            let mut row = wave::<()>(
                space().width(270).height(48),
                status,
                crate::theme::default_colors(),
                0.,
            );
            tree.diff(&row);
            let node = row.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, viewport.size()),
            );
            let mut messages = Vec::new();
            let mut shell = Shell::new(&mut messages);
            row.as_widget_mut().update(
                &mut tree,
                &Event::Window(window::Event::RedrawRequested(Instant::now())),
                Layout::new(&node),
                mouse::Cursor::Unavailable,
                &renderer,
                &mut clipboard::Null,
                &mut shell,
                &viewport,
            );
            assert_eq!(shell.redraw_request(), window::RedrawRequest::Wait);
            assert!(!shell.is_layout_invalid());
            assert!(messages.is_empty());
        }
    }
}
