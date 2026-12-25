use iced::{
    advanced::graphics::text::cosmic_text::{Change, LineIter},
    widget::text_editor::{Content, Position},
};
use std::{ops::Range, sync::Arc};

pub const MARKER: char = '\u{fffc}';
pub const LINE_LIMIT: usize = 10;

#[derive(Clone, PartialEq)]
pub struct Paste {
    pub at: Position,
    pub text: Arc<String>,
    pub lines: usize,
}

#[derive(Clone, Default, PartialEq)]
pub struct Pastes(pub Vec<Paste>);

impl Pastes {
    pub fn get(&self, at: Position) -> Option<&Paste> {
        self.0
            .binary_search_by_key(&(at.line, at.column), |p| (p.at.line, p.at.column))
            .ok()
            .map(|i| &self.0[i])
    }

    pub fn restore(text: &str, ranges: &[Range<usize>]) -> (Content, Self) {
        if ranges.is_empty() {
            return (Content::with_text(text), Self::default());
        }
        let mut compact = String::new();
        let mut end = 0;
        let mut offsets = Vec::new();
        for range in ranges {
            compact.push_str(&text[end..range.start]);
            offsets.push((compact.len(), &text[range.clone()]));
            compact.push(MARKER);
            end = range.end;
        }
        compact.push_str(&text[end..]);
        let mut offsets = offsets.into_iter().peekable();
        let mut pastes = Vec::new();
        for (line, (bytes, _)) in LineIter::new(&compact).enumerate() {
            while let Some((offset, value)) = offsets.next_if(|(i, _)| *i < bytes.end) {
                pastes.push(Paste {
                    at: Position {
                        line,
                        column: offset - bytes.start,
                    },
                    text: Arc::new(value.to_owned()),
                    lines: LineIter::new(value).count(),
                });
            }
        }
        (Content::with_text(&compact), Self(pastes))
    }

    pub fn expanded(&self, content: &Content) -> (String, Vec<Range<usize>>) {
        if self.0.is_empty() {
            return (content.text(), Vec::new());
        }
        let mut text = String::new();
        let mut ranges = Vec::new();
        let mut pastes = self.0.iter().peekable();
        for (i, line) in content.lines().enumerate() {
            let mut start = 0;
            while let Some(paste) = pastes.next_if(|p| p.at.line == i) {
                text.push_str(&line.text[start..paste.at.column]);
                ranges.push(text.len()..text.len() + paste.text.len());
                text.push_str(&paste.text);
                start = paste.at.column + MARKER.len_utf8();
            }
            text.push_str(&line.text[start..]);
            if i + 1 < content.line_count() {
                text.push_str(line.ending.as_str());
            }
        }
        (text, ranges)
    }

    pub fn visible(&self, content: &Content) -> Vec<(&Paste, iced::Rectangle)> {
        content.with_editor(|editor| {
            let mut tags = Vec::new();
            for run in editor.buffer().layout_runs() {
                for glyph in run.glyphs {
                    if run.text[glyph.start..].starts_with(MARKER)
                        && let Some(paste) = self.get(Position {
                            line: run.line_i,
                            column: glyph.start,
                        })
                    {
                        tags.push((
                            paste,
                            iced::Rectangle {
                                x: glyph.x,
                                y: run.line_top,
                                width: glyph.w,
                                height: run.line_height,
                            },
                        ));
                    }
                }
            }
            tags
        })
    }

    pub fn install(&self, content: &mut Content) {
        if !self.0.is_empty() {
            let objects = self
                .0
                .iter()
                .map(|p| {
                    let width = 11.2 + p.lines.ilog10() as f32 * 0.52;
                    (p.at, width, p.text.clone())
                })
                .collect();
            content.with_editor_mut(|e| e.set_inline_objects(objects));
        }
    }

    pub fn detach(&self, content: &mut Content) {
        if !self.0.is_empty() {
            content.with_editor_mut(|e| e.set_inline_objects(Vec::new()));
        }
    }

    pub fn apply(&mut self, change: &Change) -> usize {
        let mut removed = 0;
        for edit in &change.items {
            let start = (edit.start.line, edit.start.index);
            let end = (edit.end.line, edit.end.index);
            let (from, to) = if edit.insert {
                (start, end)
            } else {
                (end, start)
            };
            self.0.retain_mut(|paste| {
                let at = &mut paste.at;
                if (at.line, at.column) < start {
                    return true;
                }
                if (at.line, at.column) < from {
                    removed += paste.text.len();
                    return false;
                }
                if at.line == from.0 {
                    at.column = at.column - from.1 + to.1;
                }
                at.line = at.line - from.0 + to.0;
                true
            });
        }
        removed
    }
}
