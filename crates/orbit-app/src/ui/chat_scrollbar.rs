//! The track spans the window; its thumb represents the smaller transcript viewport.
use super::Message;
use crate::{scrollbar, theme, transcript_viewport::Geometry};
use iced::{
    Element, Event, Length, Point, Rectangle, Size, Theme,
    advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget, layout, renderer,
        widget::{Tree, tree},
    },
    keyboard, mouse, touch, widget, window,
};

#[derive(Clone, Debug)]
pub enum Action {
    Seek(f32),
    ScrollBy(f32),
}

impl Action {
    pub(super) fn apply(self) -> iced::Task<Message> {
        use widget::operation::{AbsoluteOffset, scroll_by, scroll_to};
        match self {
            Self::Seek(y) => scroll_to("chat", AbsoluteOffset { x: 0., y }),
            Self::ScrollBy(y) => scroll_by("chat", AbsoluteOffset { x: 0., y }),
        }
    }
}

pub(super) fn rail(epoch: u64, view: Geometry, right_inset: f32) -> Element<'static, Message> {
    Element::new(Rail {
        epoch,
        view,
        right_inset,
    })
}

struct Rail {
    epoch: u64,
    view: Geometry,
    right_inset: f32,
}

impl Rail {
    fn thumb(&self, track: Rectangle) -> Rectangle {
        let height = (track.height * self.view.height / self.view.content_height)
            .max(2.)
            .min(track.height);
        let fraction = self.view.offset / (self.view.content_height - self.view.height);
        Rectangle {
            x: track.center_x() - theme::SCROLLBAR_THUMB_WIDTH / 2.,
            y: track.y + (track.height - height) * fraction.clamp(0., 1.),
            width: theme::SCROLLBAR_THUMB_WIDTH,
            height,
        }
    }
}

#[derive(Default)]
struct State {
    // Mouse (None) or owning finger, and fraction down the thumb.
    grab: Option<(Option<touch::Finger>, f32)>,
    shift: bool,
    hovered: bool,
}

impl Widget<Message, Theme, iced::Renderer> for Rail {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _: &mut Tree,
        _: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let pane = limits.max();
        let inset = theme::CHAT_SCROLLBAR_VERTICAL_INSET;
        let height = (pane.height - 2. * inset).max(0.);
        layout::Node::new(Size::new(theme::SCROLLBAR_WIDTH, height)).move_to(Point::new(
            pane.width - theme::SCROLLBAR_WIDTH - self.right_inset,
            inset,
        ))
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &iced::Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let track = layout.bounds();
        let thumb = self.thumb(track);
        let hovered = cursor.is_over(track);
        if state.hovered != hovered {
            state.hovered = hovered;
            shell.request_redraw();
        }
        enum Motion {
            Press(Point),
            Move(f32),
            Release,
        }
        let (pointer, motion) = match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) if hovered => {
                (None, Motion::Press(cursor.position().unwrap()))
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                (None, Motion::Move(position.y))
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                (None, Motion::Release)
            }
            Event::Touch(touch::Event::FingerPressed { id, position })
                if track.contains(*position) && !cursor.is_levitating() =>
            {
                (Some(*id), Motion::Press(*position))
            }
            Event::Touch(touch::Event::FingerMoved { id, position }) => {
                (Some(*id), Motion::Move(position.y))
            }
            Event::Touch(
                touch::Event::FingerLifted { id, .. } | touch::Event::FingerLost { id, .. },
            ) => (Some(*id), Motion::Release),
            Event::Window(window::Event::Unfocused) => {
                state.grab = None;
                state.shift = false;
                return;
            }
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.shift = modifiers.shift();
                return;
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta })
                if cursor.position_over(track).is_some_and(|p| {
                    !(self.view.top..self.view.top + self.view.height).contains(&p.y)
                }) =>
            {
                // Let iced handle the wheel over the transcript. In the extension,
                // match its line speed and Shift-axis handling; pixels are unscaled.
                let dy = match delta {
                    mouse::ScrollDelta::Lines { x, y } => -60. * if state.shift { x } else { y },
                    mouse::ScrollDelta::Pixels { y, .. } => -y,
                };
                shell.publish(Message::ChatRail(self.epoch, Action::ScrollBy(dy)));
                shell.capture_event();
                return;
            }
            _ => return,
        };
        let (y, grab) = match (motion, state.grab) {
            (Motion::Press(point), None) => {
                let grab = if (thumb.y..=thumb.y + thumb.height).contains(&point.y) {
                    (point.y - thumb.y) / thumb.height
                } else {
                    0.5
                };
                state.grab = Some((pointer, grab));
                (point.y, grab)
            }
            (Motion::Move(y), Some((owner, grab))) if owner == pointer => (y, grab),
            (Motion::Release, Some((owner, _))) if owner == pointer => {
                state.grab = None;
                shell.capture_event();
                shell.request_redraw();
                return;
            }
            _ => return,
        };
        let travel = track.height - thumb.height;
        if travel > 0. {
            let fraction = ((y - track.y - grab * thumb.height) / travel).clamp(0., 1.);
            shell.publish(Message::ChatRail(
                self.epoch,
                Action::Seek(fraction * (self.view.content_height - self.view.height)),
            ));
        }
        shell.capture_event();
        shell.request_redraw();
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Rectangle,
    ) {
        let track = layout.bounds();
        let active = tree.state.downcast_ref::<State>().grab.is_some() || cursor.is_over(track);
        let style = scrollbar::thumb(theme, active);
        renderer.fill_quad(
            renderer::Quad {
                bounds: self.thumb(track),
                border: style.border,
                ..Default::default()
            },
            style.background,
        );
    }
}
