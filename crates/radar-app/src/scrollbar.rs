use crate::theme;
use iced::{
    Element, Padding, Rectangle, Task, Theme, Vector,
    advanced::widget::{Id, Operation},
    border,
    widget::{Scrollable, container, scrollable},
};

pub const GUTTER: f32 = theme::SCROLLBAR_WIDTH + theme::SCROLLBAR_GAP;

pub fn reveal<Message: Send + 'static>(
    scroll: impl Into<Id>,
    target: impl Into<Id>,
) -> Task<Message> {
    iced::advanced::widget::operate(Reveal {
        scroll: scroll.into(),
        target: target.into(),
        viewport: None,
        offset: None,
    })
}

struct Reveal {
    scroll: Id,
    target: Id,
    viewport: Option<(Rectangle, Vector)>,
    offset: Option<f32>,
}
impl<Message: 'static> Operation<Message> for Reveal {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<Message>)) {
        operate(self);
    }
    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _: Rectangle,
        translation: Vector,
        _: &mut dyn iced::advanced::widget::operation::Scrollable,
    ) {
        if id == Some(&self.scroll) {
            self.viewport = Some((bounds, translation));
        }
    }
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&self.target)
            && let Some((viewport, translation)) = self.viewport
        {
            let top = bounds.y - translation.y;
            self.offset = if top < viewport.y || bounds.height > viewport.height {
                Some(bounds.y - viewport.y)
            } else if top + bounds.height > viewport.y + viewport.height {
                Some(bounds.y + bounds.height - viewport.y - viewport.height)
            } else {
                None
            };
        }
    }
    fn finish(&self) -> iced::advanced::widget::operation::Outcome<Message> {
        use iced::advanced::widget::operation::{Outcome, scrollable};
        match self.offset {
            Some(y) => Outcome::Chain(Box::new(scrollable::scroll_to(
                self.scroll.clone(),
                scrollable::AbsoluteOffset {
                    x: None,
                    y: Some(y),
                },
            ))),
            None => Outcome::None,
        }
    }
}

pub fn scroll<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
) -> Scrollable<'a, Message> {
    scrollable(container(content).padding(Padding::ZERO.right(GUTTER)))
        .direction(scrollable::Direction::Vertical(rail()))
        .style(style)
}

pub fn horizontal<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
) -> Scrollable<'a, Message> {
    scrollable(content)
        .direction(scrollable::Direction::Horizontal(rail()))
        .style(style)
}

pub fn rail() -> scrollable::Scrollbar {
    scrollable::Scrollbar::new()
        .width(theme::SCROLLBAR_WIDTH)
        .scroller_width(theme::SCROLLBAR_THUMB_WIDTH)
}

pub fn thumb(theme: &Theme, active: bool) -> scrollable::Scroller {
    scrollable::Scroller {
        background: theme
            .palette()
            .text
            .scale_alpha(if active {
                theme::SCROLLBAR_ACTIVE_ALPHA
            } else {
                theme::SCROLLBAR_ALPHA
            })
            .into(),
        border: border::rounded(theme::SCROLLBAR_THUMB_WIDTH / 2.),
    }
}

fn style(theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let (horizontal, vertical) = match status {
        scrollable::Status::Active { .. } => (false, false),
        scrollable::Status::Hovered {
            is_horizontal_scrollbar_hovered,
            is_vertical_scrollbar_hovered,
            ..
        } => (
            is_horizontal_scrollbar_hovered,
            is_vertical_scrollbar_hovered,
        ),
        scrollable::Status::Dragged {
            is_horizontal_scrollbar_dragged,
            is_vertical_scrollbar_dragged,
            ..
        } => (
            is_horizontal_scrollbar_dragged,
            is_vertical_scrollbar_dragged,
        ),
    };
    let rail = |active| scrollable::Rail {
        background: None,
        border: border::Border::default(),
        scroller: thumb(theme, active),
    };
    scrollable::Style {
        vertical_rail: rail(vertical),
        horizontal_rail: rail(horizontal),
        ..scrollable::default(theme, status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{
        Event,
        Length::Fill,
        Point, Rectangle, Size,
        advanced::{
            clipboard,
            widget::{Id, Operation},
        },
        mouse,
        widget::{button, column, space},
    };
    use iced_runtime::{UserInterface, user_interface};

    #[derive(Default)]
    struct ContentBounds(Option<Rectangle>);

    impl Operation for ContentBounds {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
            visit(self);
        }
        fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
            if id == Some(&Id::new("content")) {
                self.0 = Some(bounds);
            }
        }
    }

    #[test]
    fn vertical_gutter_is_stable_and_does_not_activate_content() {
        let mut renderer = crate::test_renderer::new(16.);
        let mut cache = user_interface::Cache::new();
        for width in [240., 137.] {
            let mut widths = Vec::new();
            for height in [30., 400., 30.] {
                let content = container(column![
                    button("Session").width(Fill).height(30).on_press(()),
                    space().height(height - 30.),
                ])
                .id("content")
                .width(Fill);
                let mut ui = UserInterface::build(
                    scroll(content).height(100),
                    Size::new(width, 100.),
                    cache,
                    &mut renderer,
                );
                let mut bounds = ContentBounds::default();
                ui.operate(&renderer, &mut bounds);
                let content = bounds.0.unwrap();
                assert_eq!(content.x, 0.);
                assert!(content.width > 0. && content.width < width);
                widths.push(content.width);

                let content_right = content.x + content.width;
                for (x, expected) in [
                    (content_right + theme::SCROLLBAR_GAP / 2., 0),
                    (width - theme::SCROLLBAR_WIDTH / 2., 0),
                    (content_right - 1., 1),
                ] {
                    let mut messages = Vec::new();
                    ui.update(
                        &[
                            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                        ],
                        mouse::Cursor::Available(Point::new(x, 15.)),
                        &mut renderer,
                        &mut clipboard::Null,
                        &mut messages,
                    );
                    assert_eq!(messages.len(), expected);
                }
                cache = ui.into_cache();
            }
            assert!(
                (widths[0] - widths[1]).abs() < 0.5 && (widths[1] - widths[2]).abs() < 0.5,
                "content width must stay stable across fit -> overflow -> fit: {widths:?}"
            );
        }
    }

    #[test]
    fn builtin_pick_list_menus_reserve_a_gutter_even_when_they_fit() {
        let mut renderer = crate::test_renderer::new(16.);
        let mut edges = Vec::new();
        for count in [2, 40] {
            let mut ui = UserInterface::build(
                container(
                    theme::dropdown((0..count).collect::<Vec<_>>(), Some(0), |_| ()).width(180),
                )
                .id("content"),
                Size::new(240., 200.),
                user_interface::Cache::new(),
                &mut renderer,
            );
            ui.update(
                &[
                    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                ],
                mouse::Cursor::Available(Point::new(30., 15.)),
                &mut renderer,
                &mut clipboard::Null,
                &mut Vec::new(),
            );
            let mut bounds = ContentBounds::default();
            ui.operate(&renderer, &mut bounds);
            let control = bounds.0.unwrap();
            let y = control.y + control.height + 10.;
            let right = (control.x.floor() as i32..(control.x + control.width).ceil() as i32)
                .rev()
                .find(|&x| {
                    let point = Point::new(x as f32 + 0.5, y);
                    matches!(
                        ui.update(
                            &[Event::Mouse(mouse::Event::CursorMoved { position: point })],
                            mouse::Cursor::Available(point),
                            &mut renderer,
                            &mut clipboard::Null,
                            &mut Vec::new(),
                        )
                        .0,
                        user_interface::State::Updated {
                            mouse_interaction: mouse::Interaction::Pointer,
                            ..
                        }
                    )
                })
                .expect("menu must expose interactive option rows") as f32
                + 1.;
            assert!(
                right < control.x + control.width - 1.,
                "menu must reserve a scrollbar gutter even with {count} items"
            );
            edges.push(right);
        }
        assert!(
            (edges[0] - edges[1]).abs() <= 1.,
            "fitting and overflowing menus must give items the same width: {edges:?}"
        );
    }
}
