use iced::{
    Color, Event, Length, Rectangle, Size,
    advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget, layout, renderer,
        widget::{Tree, tree},
    },
    mouse,
    time::{Duration, Instant},
    window,
};
use orbit_core::recording::Microphone;

pub(super) struct Wave<'a> {
    pub mic: Option<&'a Microphone>,
    pub height: f32,
}

const MAX_BARS: usize = 200;

struct History {
    levels: [f32; MAX_BARS],
    next_sample: Instant,
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Wave<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<History>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(History {
            levels: [0.; MAX_BARS],
            next_sample: Instant::now(),
        })
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, self.height.into())
    }

    fn layout(
        &mut self,
        _: &mut Tree,
        _: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.resolve(Length::Fill, self.height, Size::ZERO))
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &iced::Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if let Event::Window(window::Event::RedrawRequested(now)) = event
            && let Some(mic) = self.mic
            && layout.bounds().intersects(viewport)
        {
            let history = tree.state.downcast_mut::<History>();
            if *now >= history.next_sample {
                history.levels.rotate_left(1);
                history.levels[MAX_BARS - 1] = ((mic.level() - 0.04) * 2.).clamp(0., 1.);
                while history.next_sample <= *now {
                    history.next_sample += Duration::from_millis(50);
                }
            }
            shell.request_redraw_at(history.next_sample);
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        let history = tree.state.downcast_ref::<History>();
        let colors = crate::theme::colors(theme);
        let tint = if theme.extended_palette().is_dark {
            iced::theme::palette::mix(colors.accent, Color::WHITE, 0.17)
        } else {
            colors.accent
        };
        let bounds = layout.bounds();
        let count = ((bounds.width / 8.).round() as usize).clamp(64, MAX_BARS);
        let step = bounds.width / count as f32;
        let width = step * 0.5;
        for (i, &level) in history.levels[MAX_BARS - count..].iter().enumerate() {
            let edge = i.min(count - 1 - i);
            let fade = ((edge as f32 + 0.5) / 8.).min(1.);
            let height = width + (bounds.height * 0.7 - width) * level;
            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle {
                        x: bounds.x + (i as f32 + 0.25) * step,
                        y: bounds.center_y() - height * 0.5,
                        width,
                        height,
                    },
                    border: iced::border::rounded(width * 0.5),
                    snap: false,
                    ..Default::default()
                },
                tint.scale_alpha((0.46 + 0.54 * level) * fade),
            );
        }
    }
}
