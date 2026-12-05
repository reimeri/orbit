//! A display-only label with shrink-to-fit rotated bounds. Nonzero angles use
//! iced's canvas glyph outlines; complex combining marks can differ from native text.
use iced::{
    Color, Degrees, Element, Length, Pixels, Point, Radians, Rectangle, Size,
    advanced::{
        Layout, Renderer as _, Widget,
        graphics::geometry::Renderer as _,
        layout, renderer,
        text::{self as advanced_text, Renderer as _, paragraph},
        widget::{Operation, Tree, tree},
    },
    mouse,
    widget::{canvas, text},
};
use std::cell::Cell;

pub fn rotated_label<'a, Message: 'a>(
    value: &'a str,
    size: f32,
    angle: Degrees,
) -> Element<'a, Message> {
    Element::new(Label {
        value,
        size: size.into(),
        angle: angle.into(),
    })
}

struct Label<'a> {
    value: &'a str,
    size: Pixels,
    angle: Radians,
}

#[derive(Default)]
struct State {
    line: paragraph::Plain<<iced::Renderer as advanced_text::Renderer>::Paragraph>,
    geometry: canvas::Cache,
    paint: Cell<Option<(Radians, Color)>>,
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Label<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        if state.line.update(iced::advanced::Text {
            content: self.value,
            bounds: Size::INFINITE,
            size: self.size,
            font: renderer.default_font(),
            line_height: text::LineHeight::default(),
            align_x: Default::default(),
            align_y: iced::alignment::Vertical::Top,
            shaping: text::Shaping::default(),
            wrapping: text::Wrapping::None,
        }) {
            state.geometry.clear();
        }
        layout::Node::new(limits.resolve(
            Length::Shrink,
            Length::Shrink,
            state.line.min_bounds().rotate(self.angle),
        ))
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds();
        let line = state.line.min_bounds();
        let natural = line.rotate(self.angle);
        // Like ordinary text, glyphs (e.g. J) may overhang their advances.
        // Clip to the allocation only if the parent actually constrained it.
        let clip = if bounds.width < natural.width || bounds.height < natural.height {
            let Some(clip) = bounds.intersection(viewport) else {
                return;
            };
            clip
        } else {
            *viewport
        };
        let origin = bounds.center() - Point::ORIGIN;
        let paint = Some((self.angle, style.text_color));
        if state.paint.replace(paint) != paint {
            state.geometry.clear();
        }
        // Keep the cached glyph bounds translation-invariant so scrolling does
        // not re-tessellate outlines, while clipping to `clip` on the outside.
        let pad = self.size.0;
        let local_bounds = Rectangle::new(
            Point::new(-natural.width / 2. - pad, -natural.height / 2. - pad),
            Size::new(natural.width + 2. * pad, natural.height + 2. * pad),
        );
        let glyphs = state
            .geometry
            .draw_with_bounds(renderer, local_bounds, |frame| {
                frame.rotate(self.angle);
                frame.fill_text(canvas::Text {
                    content: self.value.into(),
                    position: Point::new(-line.width / 2., -line.height / 2.),
                    size: self.size,
                    line_height: text::LineHeight::default(),
                    font: renderer.default_font(),
                    color: style.text_color,
                    ..Default::default()
                });
            });
        renderer.with_layer(clip, |r| {
            r.with_translation(origin, |r| r.draw_geometry(glyphs));
        });
    }

    fn operate(
        &mut self,
        _: &mut Tree,
        layout: Layout<'_>,
        _: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.text(None, layout.bounds(), self.value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotated_label_lays_out_and_paints_in_the_requested_direction() {
        let mut renderer = crate::test_renderer::new(16.);
        let viewport = Rectangle::with_size(Size::new(200., 200.));
        // Dense ink at the start, a single visible mark at the other end.
        const VALUE: &str = "JMMMM     ·";
        let mut tree = Tree::empty();
        let mut render = |mut label: Element<'_, ()>| {
            tree.diff(&label);
            let node = label
                .as_widget_mut()
                .layout(
                    &mut tree,
                    &renderer,
                    &layout::Limits::new(Size::ZERO, viewport.size()),
                )
                .move_to(Point::new(10., 15.));
            renderer.reset(viewport);
            label.as_widget().draw(
                &tree,
                &mut renderer,
                &crate::theme::app(),
                &renderer::Style {
                    text_color: Color::WHITE,
                },
                Layout::new(&node),
                mouse::Cursor::Unavailable,
                &viewport,
            );
            let pixels = crate::test_renderer::screenshot(
                &mut renderer,
                Size::new(200, 200),
                1.,
                Color::BLACK,
            );
            let ink: Vec<_> = pixels
                .as_chunks::<4>()
                .0
                .iter()
                .enumerate()
                .filter(|(_, p)| p[0] > 100)
                .map(|(i, _)| Point::new((i % 200) as f32 + 0.5, (i / 200) as f32 + 0.5))
                .collect();
            assert!(!ink.is_empty());
            (node.bounds(), ink)
        };
        let (normal, normal_ink) = render(text(VALUE).size(20).into());
        let (flat, flat_ink) = render(rotated_label(VALUE, 20., Degrees(0.)));
        assert_eq!(flat.size(), normal.size());
        // Preserve the initial J's overhang to the same extent as ordinary text.
        let left = |ink: &[Point]| ink.iter().map(|p| p.x).reduce(f32::min).unwrap();
        assert!((left(&flat_ink) - left(&normal_ink)).abs() <= 1.);
        let (upright, vertical) = render(rotated_label(VALUE, 20., Degrees(-90.)));
        assert!(
            (flat.width - upright.height).abs() < 0.01
                && (flat.height - upright.width).abs() < 0.01
        );
        // At -90° the M's should be below the mark, not above it.
        assert!(vertical.iter().filter(|p| p.y > upright.center_y()).count() > vertical.len() / 2);
        let (tilted, diagonal) = render(rotated_label(VALUE, 20., Degrees(35.)));
        assert!(tilted.height > flat.height && tilted.height < upright.height);
        // Positive rotation puts ink in opposite corners along a descending baseline.
        assert!(
            diagonal
                .iter()
                .any(|p| p.x < tilted.center_x() && p.y < tilted.center_y())
        );
        assert!(
            diagonal
                .iter()
                .any(|p| p.x > tilted.x + tilted.width * 0.75 && p.y > tilted.center_y())
        );
    }
}
