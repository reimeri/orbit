//! The read-only editor replays highlighting computed by the file loader.
//! No syntax grammar runs in layout or keyboard event handling.
use iced::{
    Font,
    advanced::text::{Highlighter, highlighter::Format},
};
use std::{ops::Range, sync::Arc};

type Token = (Range<usize>, Format<Font>);
#[derive(Clone, Debug)]
pub struct Lines(Arc<Vec<Vec<Token>>>);
impl PartialEq for Lines {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

pub fn prepare(source: &str, token: &str, theme: iced_highlighter::Theme) -> Lines {
    let mut parser = iced_highlighter::Highlighter::new(&iced_highlighter::Settings {
        token: token.to_owned(),
        theme,
    });
    Lines(Arc::new(
        source
            .lines()
            .map(|line| {
                parser
                    .highlight_line(line)
                    .map(|(range, highlight)| (range, highlight.to_format()))
                    .collect()
            })
            .collect(),
    ))
}

pub struct Prepared {
    lines: Lines,
    next: usize,
}
impl Highlighter for Prepared {
    type Settings = Lines;
    type Highlight = Format<Font>;
    type Iterator<'a> = std::iter::Cloned<std::slice::Iter<'a, Token>>;
    fn new(lines: &Lines) -> Self {
        Self {
            lines: lines.clone(),
            next: 0,
        }
    }
    fn update(&mut self, lines: &Lines) {
        *self = Self::new(lines);
    }
    fn change_line(&mut self, line: usize) {
        self.next = line;
    }
    fn current_line(&self) -> usize {
        self.next
    }
    fn highlight_line(&mut self, _: &str) -> Self::Iterator<'_> {
        let line = self.next;
        self.next += 1;
        self.lines
            .0
            .get(line)
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .cloned()
    }
}
