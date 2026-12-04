//! A panel keeps its laid-out width as it slides out from behind the rail.
//! Only the revealed strip participates in the surrounding row's layout.
use super::Message;
use iced::{
    Element, Event, Fill, Length, Rectangle, Size, Vector,
    advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget, layout, overlay, renderer,
        widget::{Operation, Tree, tree},
    },
    mouse, touch,
};

struct State {
    mount: u64,
    left_down: bool,
}

pub(super) struct Slide<'a> {
    pub mount: u64,
    pub content: Element<'a, Message>,
    pub full: f32,
    pub visible: f32,
    pub open: bool,
}

impl Widget<Message, iced::Theme, iced::Renderer> for Slide<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(State {
            mount: self.mount,
            left_down: false,
        })
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }
    fn diff(&self, tree: &mut Tree) {
        if tree.state.downcast_ref::<State>().mount == self.mount {
            tree.diff_children(std::slice::from_ref(&self.content));
        } else {
            // A close/reopen before the exit settles must not revive focus or an open dropdown.
            tree.state = self.state();
            tree.children = self.children();
        }
    }
    fn size(&self) -> Size<Length> {
        Size::new(self.visible.into(), Fill)
    }
    fn size_hint(&self) -> Size<Length> {
        // Row elides Fixed(0) children. Keep the newly opened panel mounted so
        // its editor can receive the opening focus operation before frame one.
        Size::new(Length::Shrink, Fill)
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let size = limits.resolve(self.visible, Fill, Size::ZERO);
        let full = Size::new(self.full.min(limits.max().width), size.height);
        let child = self.content.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            &layout::Limits::new(full, full),
        );
        layout::Node::with_children(size, vec![child])
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        if let Some(clip) = layout.bounds().intersection(viewport) {
            let cursor = if self.open && cursor.is_over(clip) {
                cursor
            } else {
                mouse::Cursor::Unavailable
            };
            let draw = |r: &mut iced::Renderer| {
                self.content.as_widget().draw(
                    &tree.children[0],
                    r,
                    theme,
                    style,
                    layout.children().next().unwrap(),
                    cursor,
                    &clip,
                )
            };
            if layout.bounds().width < self.full {
                renderer.with_layer(clip, draw);
            } else {
                draw(renderer);
            }
        }
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        op: &mut dyn Operation,
    ) {
        if self.open {
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                layout.children().next().unwrap(),
                renderer,
                op,
            );
        }
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if !self.open {
            return;
        }
        let clip = layout.bounds().intersection(viewport).unwrap_or_default();
        // A batch shares its latest cursor. Hit-test a tap at its own position,
        // without reviving a cursor masked by a higher layer.
        let cursor = match (event, cursor) {
            (
                Event::Touch(
                    touch::Event::FingerPressed { position, .. }
                    | touch::Event::FingerLifted { position, .. },
                ),
                mouse::Cursor::Available(_),
            ) => mouse::Cursor::Available(*position),
            _ => cursor,
        };
        let over = cursor.is_over(clip);
        let state = tree.state.downcast_mut::<State>();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                state.left_down = over
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Window(iced::window::Event::Unfocused) => state.left_down = false,
            _ => {}
        }
        // Text editors need ordinary motion coordinates for an ongoing selection.
        // New hits and releases behind the rail must still be masked.
        let selecting =
            state.left_down && matches!(event, Event::Mouse(mouse::Event::CursorMoved { .. }));
        let cursor = if layout.bounds().width < self.full && !over && !selecting {
            cursor.levitate()
        } else {
            cursor
        };
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout.children().next().unwrap(),
            cursor,
            renderer,
            clipboard,
            shell,
            &clip,
        );
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if self.open
            && let Some(clip) = layout.bounds().intersection(viewport)
            && cursor.is_over(clip)
        {
            self.content.as_widget().mouse_interaction(
                &tree.children[0],
                layout.children().next().unwrap(),
                cursor,
                &clip,
                renderer,
            )
        } else {
            mouse::Interaction::None
        }
    }
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        if !self.open || self.visible < self.full {
            return None;
        }
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout.children().next().unwrap(),
            renderer,
            viewport,
            translation,
        )
    }
}
