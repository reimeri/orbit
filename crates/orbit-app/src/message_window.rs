//! Window long messages inside the existing transcript scrollable.
//! Top-level code fences also window their unwrapped lines inside one horizontal scrollable.
use crate::{
    chat_selection::{self, Viewer},
    conversation_find::Paint,
    icons::Icon,
    keyed_column::keyed_column,
    ui::Message,
    virtual_list::List,
};
use iced::{
    Element, Length, Padding,
    widget::{
        container,
        markdown::{self, Item},
        responsive, row, space, text, tooltip,
    },
};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    ops::Range,
    rc::Rc,
};

const MIN_ITEMS: usize = 64;
const OVERSCAN: f32 = 160.;

// Walk in the same order as markdown::item: table headers first, then cells
// in row-major order. Never build offscreen widgets to find URLs or ordinals.
pub fn visit_leaves(items: &[Item], f: &mut impl FnMut(&Item)) {
    for item in items {
        match item {
            Item::Quote(items) => visit_leaves(items, f),
            Item::List { bullets, .. } => {
                for bullet in bullets {
                    let (markdown::Bullet::Point { items } | markdown::Bullet::Task { items, .. }) =
                        bullet;
                    visit_leaves(items, f);
                }
            }
            Item::Table { columns, rows } => {
                for c in columns {
                    visit_leaves(&c.header, f);
                }
                for r in rows {
                    for cell in r.cells().iter().take(columns.len()) {
                        visit_leaves(cell, f);
                    }
                }
            }
            _ => f(item),
        }
    }
}

/// For printable monospaced text, only the longest line at each leading-tab
/// indent can determine width. Other tabs and fallback glyphs need real layout.
/// If that would pin many extra lines, or a logical line can itself contain a
/// paragraph break, keep the ordinary Markdown renderer rather than guessing.
fn fence_width_lines(code: &str, count: usize) -> Option<Vec<usize>> {
    let mut widths = Vec::new();
    let mut widest = BTreeMap::<usize, (usize, usize)>::new();
    let mut n = 0;
    for (i, line) in code.lines().enumerate() {
        n += 1;
        let body = line.trim_start_matches('\t');
        if body.bytes().all(|b| (b' '..=b'~').contains(&b)) {
            let at = widest.entry(line.len() - body.len()).or_insert((0, i));
            if body.len() > at.0 {
                *at = (body.len(), i);
            }
        } else {
            if line
                .chars()
                .any(|c| (c.is_control() && c != '\t') || matches!(c, '\u{2028}' | '\u{2029}'))
            {
                return None;
            }
            widths.push(i);
        }
        if widest.len() + widths.len() > MIN_ITEMS {
            return None;
        }
    }
    // The parser builds styled lines per Markdown event; only use source line
    // ordinals when they correspond to the same rendered lines.
    if n != count {
        return None;
    }
    widths.extend(widest.into_values().map(|(_, i)| i));
    Some(widths)
}

pub type Heights = HashMap<usize, f32>;
pub struct Window {
    list: List,
    // Logical starts: Markdown block ordinals or literal prompt byte offsets.
    starts: Vec<usize>,
    pub known: Heights,
    // Keep width-defining lines mounted so vertical scrolling never moves the
    // horizontal scrollbar. Keys here and in the height index are item ordinals.
    fences: BTreeMap<usize, Vec<usize>>,
    // The inner and outer probes sample the SAME redraw, inside-out. Publish
    // their measurements together, so only one layer corrects the scroll.
    pending: Cell<Option<Geometry>>,
}

#[derive(Clone, Debug)]
pub struct Geometry {
    offset: f32,
    viewport: f32,
    measured: Vec<(usize, f32)>,
}

impl Geometry {
    pub fn save_heights(self, known: &mut Heights) {
        known.extend(self.measured);
    }
}

impl Window {
    pub fn sync(window: &mut Option<Self>, items: &[Item], from: usize, size: f32) {
        if items.len() < MIN_ITEMS
            && !items.iter().any(
                |item| matches!(item, Item::CodeBlock { lines, .. } if lines.len() >= MIN_ITEMS),
            )
        {
            *window = None;
            return;
        }
        let window = window.get_or_insert_with(|| Self {
            list: List::with_overscan(OVERSCAN),
            starts: vec![0],
            known: Heights::new(),
            fences: BTreeMap::new(),
            pending: Cell::new(None),
        });
        let from = from.min(window.list.order.len());
        window.fences.split_off(&from);
        window.starts.truncate(from + 1);
        let mut next = window.starts[from];
        if items.len() < window.list.order.len() {
            window.known.retain(|&i, _| i < items.len());
        }
        window.list.replace_tail(
            from,
            items[from..].iter().enumerate().map(|(j, item)| {
                if let Item::CodeBlock { code, lines, .. } = item
                    && lines.len() >= MIN_ITEMS
                    && let Some(widths) = fence_width_lines(code, lines.len())
                {
                    window.fences.insert(from + j, widths);
                }
                let start = next;
                visit_leaves(std::slice::from_ref(item), &mut |leaf| {
                    next += match leaf {
                        Item::Rule => 0,
                        Item::CodeBlock { lines, .. } => lines.len(),
                        _ => 1,
                    };
                });
                window.starts.push(next);
                let lines = match item {
                    Item::Table { rows, .. } => 1 + rows.len(),
                    _ => (next - start).max(1),
                };
                // About one line of spacing per top-level item. Measurements
                // replace these estimates at the actual font size and width.
                let line = iced::widget::text::LineHeight::default()
                    .to_absolute(size.into())
                    .0;
                (from + j, line * lines as f32 + size)
            }),
        );
    }

    pub fn restore<Id: Copy + Eq + std::hash::Hash>(
        &mut self,
        known: Heights,
        outer: &List<Id>,
        position: usize,
        follow_end: bool,
    ) {
        self.list.offset = 0.;
        for (&i, &h) in &known {
            self.list.measure(i, h);
        }
        self.known = known;
        self.list.viewport = outer.viewport;
        self.list.offset = if follow_end {
            // Markdown source (URLs in particular) can be far taller or shorter
            // by our outer estimate than the rendered items. Anchor the bottom
            // with the inner index, accounting for any transcript rows below it.
            let below = outer.total() - outer.prefix(position + 1);
            (self.list.total() + below - outer.viewport_height()).max(0.)
        } else {
            outer.offset - outer.prefix(position)
        };
    }

    pub fn visible(&self) -> std::ops::Range<usize> {
        self.list.visible()
    }

    pub fn view<'a>(
        &'a self,
        items: &'a [Item],
        settings: markdown::Settings,
        viewer: &Viewer<'a>,
    ) -> Element<'a, Message> {
        let reveal = viewer
            .find
            .reveal
            .and(viewer.find.active)
            .map(|hit| hit.block);
        let range = self.range(reveal);
        let has_fence = self.fences.range(range.clone()).next().is_some();
        viewer.start_block(self.starts[range.start]);
        self.rows(range, has_fence, |i| {
            let item = if let Item::CodeBlock { lines, .. } = &items[i]
                && let Some(widths) = self.fences.get(&i)
            {
                let pitch = iced::widget::text::LineHeight::default()
                    .to_absolute(settings.code_size)
                    .0;
                let top = self.list.prefix(i) + settings.code_size.0 * 1.25;
                let height = self.list.viewport_height();
                let mut offset = self.list.offset - top;
                if let Some(line) = reveal.and_then(|block| block.checked_sub(self.starts[i]))
                    && line < lines.len()
                    && !(offset..offset + height).contains(&(line as f32 * pitch))
                {
                    offset = line as f32 * pitch - height / 2.;
                }
                let span = ((height + 2. * OVERSCAN) / pitch).ceil() as usize + 1;
                let first =
                    (((offset - OVERSCAN) / pitch) as usize).min(lines.len().saturating_sub(span));
                viewer.windowed_code(
                    settings,
                    lines,
                    first..(first + span).min(lines.len()),
                    widths,
                    pitch,
                )
            } else {
                markdown::item(viewer, settings, &items[i], i)
            };
            let gap = if i + 1 == items.len() {
                0.
            } else {
                settings.spacing.0
            };
            container(item)
                .padding(Padding::default().bottom(gap))
                .into()
        })
    }

    fn range(&self, reveal: Option<usize>) -> Range<usize> {
        let range = self.visible();
        if let Some(at) = reveal {
            let item = self.starts.partition_point(|&start| start <= at) - 1;
            if !range.contains(&item) {
                return self
                    .list
                    .visible_at(self.list.prefix(item), self.list.viewport_height());
            }
        }
        range
    }

    fn rows<'a>(
        &'a self,
        range: Range<usize>,
        track_inside_row: bool,
        row: impl Fn(usize) -> Element<'a, Message>,
    ) -> Element<'a, Message> {
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        enum RowKey {
            Top,
            Item(usize),
            Bottom,
        }
        let mut rows = vec![(
            RowKey::Top,
            space().height(self.list.prefix(range.start)).into(),
        )];
        rows.extend(range.clone().map(|i| (RowKey::Item(i), row(i))));
        rows.push((
            RowKey::Bottom,
            space()
                .height((self.list.total() - self.list.prefix(range.end)).max(0.))
                .into(),
        ));
        crate::transcript_viewport::observe_layout(keyed_column(rows), move |layout, viewport| {
            let offset = viewport.y - layout.bounds().y;
            let measured: Vec<_> = range
                .clone()
                .zip(layout.children().skip(1))
                .map(|(i, child)| (i, child.bounds().height.max(1.)))
                .filter(|(i, height)| (self.list.height(*i) - height).abs() >= 0.5)
                .collect();
            self.pending.set(
                (self.list.visible_at(offset, viewport.height) != range
                    || !measured.is_empty()
                    || track_inside_row
                        && ((self.list.offset - offset).abs() >= 1.
                            || self.list.viewport != viewport.height))
                    .then_some(Geometry {
                        offset,
                        viewport: viewport.height,
                        measured,
                    }),
            );
            None
        })
    }

    pub fn observe_row<'a>(
        &'a self,
        row: Element<'a, Message>,
        expected: f32,
        report: impl Fn(f32, Option<Geometry>) -> Message + 'a,
    ) -> Element<'a, Message> {
        crate::transcript_viewport::observe_layout(row, move |layout, _| {
            let height = layout.bounds().height;
            let geometry = self.pending.take();
            (geometry.is_some() || (height - expected).abs() >= 0.5)
                .then(|| report(height, geometry))
        })
    }

    pub fn update(&mut self, geometry: Geometry) -> f32 {
        self.list.viewport = geometry.viewport;
        self.list.offset = geometry.offset;
        for (i, height) in geometry.measured {
            self.known.insert(i, height);
            self.list.measure(i, height);
        }
        self.list.offset - geometry.offset
    }
}

/// Index whole hard lines, never artificial line breaks: each line can be
/// independently wrapped and shaped without changing the literal source.
pub struct Prompt {
    pub window: Window,
    text: Rc<chat_selection::PromptText>,
    attachment_rows: BTreeMap<usize, usize>,
    // The source is immutable: keep only the last fit per question, not its text.
    question_previews: RefCell<HashMap<usize, QuestionPreview>>,
    // First hard line of each questionnaire cell, mapped to its role and byte end.
    cells: BTreeMap<usize, (CellRole, usize)>,
}

#[derive(Clone, Copy)]
struct QuestionPreview {
    width: f32,
    size: f32,
    len: usize,
    ellipsis: bool,
}

#[derive(Clone, Copy)]
enum CellRole {
    Question,
    Answer,
}

impl CellRole {
    fn top_padding(self, row: usize) -> f32 {
        match self {
            Self::Question if row == 0 => 0.,
            Self::Question => 12.,
            Self::Answer => 4.,
        }
    }
}

const ICON_GAP: f32 = 8.;

impl Prompt {
    pub const MIN_BYTES: usize = 8 * 1024;

    pub fn new(source: std::sync::Arc<orbit_core::store::Entry>, width: f32, size: f32) -> Self {
        let mut list = List::with_overscan(OVERSCAN);
        let mut starts = Vec::new();
        let line_height = iced::widget::text::LineHeight::default()
            .to_absolute(size.into())
            .0;
        let mut attachment_rows = BTreeMap::new();
        let orbit_core::store::EntryKind::User {
            questionnaire,
            attachments,
            ..
        } = &source.kind
        else {
            unreachable!("user prompt")
        };
        let text_width = if questionnaire.is_some() {
            width - size - ICON_GAP
        } else {
            width
        };
        let columns = (text_width / (size * 0.5)).max(1.);
        let mut cells = BTreeMap::new();
        let mut heights = Vec::new();
        let mut add_cell = |bytes: Range<usize>, role: Option<CellRole>, indices: Range<usize>| {
            let first = starts.len();
            if let Some(role) = role {
                cells.insert(first, (role, bytes.end));
            }
            if matches!(role, Some(CellRole::Question)) {
                starts.push(bytes.start);
                heights.push(line_height + CellRole::Question.top_padding(first));
                return;
            }
            let text = &source.text[bytes.clone()];
            for line in chat_selection::hard_lines(text) {
                if role.is_none() && line.start == text.len() {
                    break;
                }
                let padding = if starts.len() == first {
                    role.map_or(0., |r| r.top_padding(first))
                } else {
                    0.
                };
                starts.push(bytes.start + line.start);
                heights.push((line.len() as f32 / columns).ceil().max(1.) * line_height + padding);
            }
            for index in indices {
                attachment_rows.insert(starts.len(), index);
                starts.push(bytes.end);
                heights.push(
                    attachments[index].image().map_or(line_height, |m| {
                        (m.height as f32).min(crate::image_view::THUMBNAIL_MAX_HEIGHT)
                    }) + 8.,
                );
            }
        };
        if let Some(reply) = questionnaire {
            for pair in &reply.pairs {
                add_cell(pair.question.clone(), Some(CellRole::Question), 0..0);
                add_cell(
                    pair.answer.clone(),
                    Some(CellRole::Answer),
                    pair.attachments.clone(),
                );
            }
        } else {
            add_cell(0..source.text.len(), None, 0..0);
        }
        list.reset(heights.into_iter().enumerate());
        starts.push(source.text.len());
        Self {
            cells,
            attachment_rows,
            question_previews: RefCell::default(),
            window: Window {
                list,
                starts,
                known: Heights::new(),
                fences: BTreeMap::new(),
                pending: Cell::new(None),
            },
            text: Rc::new(chat_selection::PromptText::new(source)),
        }
    }

    fn range(&self, find: &Paint) -> Range<usize> {
        self.window
            .range(find.reveal.and(find.active).map(|hit| hit.start))
    }

    pub fn visible_attachments(&self, find: &Paint) -> impl Iterator<Item = usize> + '_ {
        self.attachment_rows
            .range(self.range(find))
            .map(|(_, index)| *index)
    }

    fn question_label(
        &self,
        bytes: Range<usize>,
        entry: usize,
        size: f32,
        muted: iced::Color,
        selection: chat_selection::Shared,
        paint: Paint,
    ) -> Element<'_, Message> {
        let line_height = iced::widget::text::LineHeight::default().to_absolute(size.into());
        let question = &self.text.as_str()[bytes.clone()];
        let start = bytes.start;
        // Find must still reveal and highlight matches in the hidden suffix.
        let label = if paint.active.is_some_and(|hit| bytes.contains(&hit.start)) {
            self.text
                .chunk(bytes, entry, size, Length::Fill, selection, paint)
        } else {
            responsive(move |available| {
                let width = available.width;
                let mut previews = self.question_previews.borrow_mut();
                let fit = previews
                    .get(&start)
                    .copied()
                    .filter(|fit| fit.width == width && fit.size == size)
                    .unwrap_or_else(|| {
                        let (prefix, ellipsis) =
                            crate::ellipsized_text::preview_prefix(question, width, size);
                        let fit = QuestionPreview {
                            width,
                            size,
                            len: prefix.len(),
                            ellipsis,
                        };
                        previews.insert(start, fit);
                        fit
                    });
                let preview = self.text.chunk(
                    start..start + fit.len,
                    entry,
                    size,
                    Length::Shrink,
                    selection.clone(),
                    paint.clone(),
                );
                if fit.len == question.len() {
                    return preview;
                }
                let preview = if fit.ellipsis {
                    row![preview, text("…").size(size)].into()
                } else {
                    preview
                };
                tooltip(
                    preview,
                    container(
                        text(question)
                            .size(12)
                            .wrapping(text::Wrapping::WordOrGlyph),
                    )
                    .max_width(600),
                    tooltip::Position::Top,
                )
                .style(crate::theme::card)
                .into()
            })
            .height(line_height)
            .into()
        };
        container(label)
            .style(move |_| container::Style::default().color(muted))
            .into()
    }

    pub fn view<'a>(
        &'a self,
        attachment_view: impl Fn(usize) -> Element<'a, Message>,
        entry: usize,
        size: f32,
        muted: iced::Color,
        selection: chat_selection::Shared,
        find: Paint,
    ) -> Element<'a, Message> {
        self.window.rows(self.range(&find), false, |i| {
            if let Some(index) = self.attachment_rows.get(&i) {
                let row = container(attachment_view(*index))
                    .padding(Padding::ZERO.top(8.).left(size + ICON_GAP))
                    .into();
                let Some(frame) = find.frame.clone() else {
                    return row;
                };
                let at = chat_selection::Position {
                    entry,
                    block: 0,
                    byte: self.window.starts[i],
                };
                return crate::transcript_viewport::observe_layout(row, move |layout, viewport| {
                    if layout.bounds().intersects(viewport) {
                        frame.include(at, at);
                    }
                    None
                });
            }
            let mut paint = find.clone();
            let start = self.window.starts[i];
            let end = self.window.starts[i + 1];
            let cell = self.cells.range(..=i).next_back();
            let bytes = start..cell.map_or(end, |(_, (_, limit))| end.min(*limit));
            if paint.active.is_none_or(|h| !bytes.contains(&h.start)) {
                paint.reveal = None;
            }
            let text = if matches!(cell, Some((_, (CellRole::Question, _)))) {
                self.question_label(bytes, entry, size, muted, selection.clone(), paint)
            } else {
                self.text
                    .chunk(bytes, entry, size, Length::Fill, selection.clone(), paint)
            };
            let Some((&first, &(role, _))) = cell else {
                return text;
            };
            if i != first {
                return container(text)
                    .padding(Padding::ZERO.left(size + ICON_GAP))
                    .into();
            }
            let icon = match role {
                CellRole::Question => Icon::MessageCircleQuestionMark.colored(size, muted),
                CellRole::Answer => Icon::MessageCircleCheck.view(size),
            };
            let line_height = iced::widget::text::LineHeight::default().to_absolute(size.into());
            row![container(icon).center_y(line_height), text]
                .spacing(ICON_GAP)
                .padding(Padding::ZERO.top(role.top_padding(first)))
                .into()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streamed_suffix_and_late_reference_report_the_first_reparsed_item() {
        let mut content = markdown::Content::parse("First\n\n[guide][later]\n\nThird\n\nTail");
        let tail = content.items().len() - 1;
        assert_eq!(content.push_str(" grows"), tail);
        assert_eq!(
            content.push_str("\n\n[later]: https://example.org/guide\n"),
            1
        );
        let Item::Paragraph(guide) = &content.items()[1] else {
            panic!("link paragraph")
        };
        assert!(
            guide
                .spans(markdown::Style::from(&iced::Theme::Dark))
                .iter()
                .any(|span| span.link.as_deref() == Some("https://example.org/guide"))
        );
    }
}
