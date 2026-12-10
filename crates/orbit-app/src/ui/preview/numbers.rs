//! Draw line numbers from the same shaped rows as the source, without editing it.
use iced::{
    Font, Point, Rectangle, Renderer, Theme,
    advanced::graphics::text::cosmic_text::{Buffer, LayoutRun},
    mouse,
    widget::{canvas, text, text_editor},
};

pub(super) struct Gutter<'a> {
    pub content: &'a text_editor::Content,
    pub count: usize,
}

pub(super) fn numbered_rows(
    buffer: &Buffer,
    count: usize,
) -> impl Iterator<Item = (usize, LayoutRun<'_>)> {
    buffer
        .layout_runs()
        .take_while(move |r| r.line_i < count)
        .filter_map(|r| {
            // The first *visible* run can itself be a continuation after scrolling.
            let first = &buffer.lines[r.line_i]
                .layout_opt()
                .expect("visible row is laid out")[0];
            std::ptr::eq(r.glyphs, first.glyphs.as_slice()).then_some((r.line_i + 1, r))
        })
}

impl<Message> canvas::Program<Message> for Gutter<'_> {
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
        let color = crate::theme::colors(theme).muted;
        self.content.with_editor(|editor| {
            let buffer = editor.buffer();
            for (number, run) in numbered_rows(buffer, self.count) {
                frame.fill_text(canvas::Text {
                    content: number.to_string(),
                    position: Point::new(bounds.width, run.line_top),
                    align_x: text::Alignment::Right,
                    size: buffer.metrics().font_size.into(),
                    line_height: text::LineHeight::Absolute(run.line_height.into()),
                    font: Font::MONOSPACE,
                    color,
                    ..Default::default()
                });
            }
        });
        vec![frame.into_geometry()]
    }
}
