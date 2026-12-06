//! Color mounted Markdown code without ever running a syntax grammar on the UI thread.
use crate::message_window::{Window, visit_leaves};
use iced::{
    Color, Pixels, Task,
    advanced::text::{Highlighter as _, Span},
    widget::markdown,
};
use iced_highlighter::{Highlighter, Settings, Theme};
use lru::LruCache;
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    num::NonZeroUsize,
    ops::Range,
    rc::Rc,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use tokio::time::Instant;

type Line = Arc<[Span<'static, String>]>;
type Page = Arc<OnceLock<Vec<Line>>>;
const PAGE_LINES: usize = 64;

#[derive(PartialEq)]
enum Code<'a> {
    Block(Cow<'a, str>),
    ParserLines(Vec<String>),
}

struct Source {
    language: String,
    surface: Color,
    code: Code<'static>,
    count: usize,
    offsets: OnceLock<Vec<Range<usize>>>,
    // Accessed only by the blocking worker. Iced keeps parser checkpoints so
    // jumping backwards doesn't require reparsing the entire prefix.
    parser: Mutex<Option<Highlighter>>,
    not_before: Option<Instant>,
}

impl Source {
    fn line(&self, i: usize) -> &str {
        match &self.code {
            Code::ParserLines(lines) => &lines[i],
            Code::Block(code) => {
                let offsets = self.offsets.get_or_init(|| {
                    code.lines()
                        .map(|line| {
                            let start = line.as_ptr() as usize - code.as_ptr() as usize;
                            start..start + line.len()
                        })
                        .collect()
                });
                &code[offsets[i].clone()]
            }
        }
    }

    fn highlight(&self, page: usize, output: &Page, cancelled: &AtomicBool) {
        let start = page * PAGE_LINES;
        let mut parser = self.parser.lock().expect("highlight worker");
        let parser = parser.get_or_insert_with(|| {
            Highlighter::new(&Settings {
                token: self.language.clone(),
                theme: if self.surface.relative_contrast(Color::WHITE)
                    > self.surface.relative_contrast(Color::BLACK)
                {
                    Theme::Base16Ocean
                } else {
                    Theme::InspiredGitHub
                },
            })
        });
        if start < parser.current_line() {
            parser.change_line(start);
        }
        let mut lines = Vec::new();
        let mut colors = HashMap::new();
        for i in parser.current_line()..(start + PAGE_LINES).min(self.count) {
            if cancelled.load(Ordering::Relaxed) {
                return;
            }
            let line = self.line(i);
            let tokens = parser.highlight_line(line);
            if i < start {
                // Carry multiline grammar state up to the viewport, without
                // allocating any presentation spans for the skipped prefix.
                tokens.for_each(drop);
                continue;
            }
            let mut spans: Vec<Span<'static, String>> = Vec::new();
            for (range, highlight) in tokens {
                let color = highlight.color().map(|ink| {
                    *colors
                        .entry(ink.into_rgba8())
                        .or_insert_with(|| crate::theme::contrasting_ink(ink, self.surface))
                });
                let font = highlight.font();
                if let Some(last) = spans.last_mut()
                    && (last.color, last.font) == (color, font)
                {
                    last.text.to_mut().push_str(&line[range]);
                } else {
                    spans.push(
                        Span::new(line[range].to_owned())
                            .color_maybe(color)
                            .font_maybe(font),
                    );
                }
            }
            lines.push(spans.into());
        }
        output.set(lines).expect("one worker per page");
    }
}

struct Pages {
    wanted: Range<usize>,
    // Keep a few recently visited pages as well as the viewport. Jumping
    // back to a colored page need not rewind the grammar checkpoints.
    entries: LruCache<usize, Page>,
}

impl Default for Pages {
    fn default() -> Self {
        Self {
            wanted: 0..0,
            entries: LruCache::new(NonZeroUsize::MIN),
        }
    }
}

impl Pages {
    fn show(&mut self, wanted: Range<usize>) {
        if self.wanted != wanted {
            self.entries.resize((wanted.len() + 4).try_into().unwrap());
            for p in wanted.clone() {
                self.entries.get_or_insert(p, Page::default);
            }
            self.wanted = wanted;
        }
    }

    fn wanted(&self) -> impl Iterator<Item = (usize, &Page)> {
        self.wanted
            .clone()
            .map(|p| (p, self.entries.peek(&p).expect("mounted page")))
    }
}

struct Fence {
    source: Arc<Source>,
    pages: RefCell<Pages>,
}

#[derive(Default)]
pub struct Fences {
    // Absolute copy ordinals include untagged and empty fences as well.
    mounted: BTreeMap<usize, (usize, Rc<Fence>)>,
    indexed: Option<(Range<usize>, Color)>,
}

impl Fences {
    pub fn invalidate(&mut self, from: usize) {
        if self.indexed.as_ref().is_some_and(|(r, _)| from < r.end) {
            self.indexed = None;
        }
    }

    pub fn line(&self, ordinal: usize, line: usize) -> Option<Line> {
        Some(
            self.mounted
                .get(&ordinal)?
                .1
                .pages
                .borrow()
                .entries
                .peek(&(line / PAGE_LINES))?
                .get()?[line % PAGE_LINES]
                .clone(),
        )
    }

    pub fn prepare(
        &mut self,
        cache: &mut Cache,
        entry: &str,
        items: &[markdown::Item],
        view: View<'_>,
    ) {
        let View {
            window,
            reveal,
            size,
            surface,
        } = view;
        let range = window.map_or(0..items.len(), |w| w.range(reveal));
        if self.indexed.as_ref() != Some(&(range.clone(), surface)) {
            let old = std::mem::take(&mut self.mounted);
            let mut ordinal = window.map_or(0, |w| w.first_code(range.start));
            for i in range.clone() {
                visit_leaves(std::slice::from_ref(&items[i]), &mut |leaf| {
                    let markdown::Item::CodeBlock {
                        language,
                        code,
                        lines,
                    } = leaf
                    else {
                        return;
                    };
                    let at = ordinal;
                    ordinal += 1;
                    let Some(tag) = language.as_ref().filter(|_| !lines.is_empty()) else {
                        return;
                    };
                    let language = tag
                        .split(|c: char| c == ',' || c.is_whitespace())
                        .next()
                        .expect("first tag");
                    let key = (entry.to_owned(), at);
                    let previous = old.get(&at).map(|(_, f)| f);
                    let cached = previous.or_else(|| cache.recent.get(&key));
                    // Use the parser's actual logical lines if a Markdown event
                    // boundary split a source line (e.g. nested Markdown).
                    let input = if window.is_some_and(|w| w.is_windowed_fence(i))
                        || code.lines().count() == lines.len()
                    {
                        Code::Block(Cow::Borrowed(code))
                    } else {
                        let style = markdown::Style::from_palette(iced::Theme::Dark.palette());
                        let text: Vec<String> = lines
                            .iter()
                            .map(|l| l.spans(style).iter().map(|s| s.text.as_ref()).collect())
                            .collect();
                        Code::ParserLines(text)
                    };
                    let fence = bind(cached, language, surface, lines.len(), input);
                    if code.len() <= 16 * 1024 {
                        cache.recent.put(key, fence.clone());
                    }
                    self.mounted.insert(at, (i, fence));
                });
            }
            self.indexed = Some((range, surface));
        }
        for (i, f) in self.mounted.values() {
            let count = f.source.count;
            let lines = window
                .filter(|w| w.is_windowed_fence(*i))
                .map_or(0..count, |w| w.fence_lines(*i, count, size, reveal).0);
            let pages = lines.start / PAGE_LINES..lines.end.div_ceil(PAGE_LINES);
            f.pages.borrow_mut().show(pages);
        }
    }
}

pub struct View<'a> {
    pub window: Option<&'a Window>,
    pub reveal: Option<usize>,
    pub size: Pixels,
    pub surface: Color,
}

fn bind(
    cached: Option<&Rc<Fence>>,
    language: &str,
    surface: Color,
    count: usize,
    code: Code<'_>,
) -> Rc<Fence> {
    if let Some(f) = cached
        && f.source.surface == surface
        && f.source.language == language
        && f.source.code == code
    {
        return f.clone();
    }
    // A growing fence can change on every provider delta. Wait for a quiet
    // interval before spending CPU on an intermediate revision, not on opens.
    let not_before = cached
        .filter(|f| f.source.surface == surface)
        .map(|_| Instant::now() + Duration::from_millis(150));
    Rc::new(Fence {
        source: Arc::new(Source {
            language: language.to_owned(),
            surface,
            code: match code {
                Code::Block(text) => Code::Block(Cow::Owned(text.into_owned())),
                Code::ParserLines(lines) => Code::ParserLines(lines),
            },
            count,
            offsets: OnceLock::new(),
            parser: Mutex::new(None),
            not_before,
        }),
        pages: RefCell::default(),
    })
}

#[derive(Clone, Debug)]
pub enum Event {
    Colored,
    Wake(Instant),
}

pub struct Cache {
    wake: Option<Instant>,
    recent: LruCache<(String, usize), Rc<Fence>>,
    active: Option<(Page, Arc<AtomicBool>)>,
}

impl Default for Cache {
    fn default() -> Self {
        Self {
            wake: None,
            recent: LruCache::new(NonZeroUsize::new(32).unwrap()),
            active: None,
        }
    }
}

impl Cache {
    pub fn update(&mut self, event: Event) {
        match event {
            Event::Colored => self.active = None,
            Event::Wake(at) if self.wake == Some(at) => self.wake = None,
            Event::Wake(_) => {}
        }
    }

    /// Just one job; choose from the latest viewport when it finishes rather
    /// than queuing pages that the reader may already have scrolled past.
    pub fn schedule<'a>(&mut self, visible: impl Iterator<Item = &'a Fences>) -> Task<Event> {
        let mut visible = visible.flat_map(|v| v.mounted.values().map(|(_, f)| f));
        if let Some((active, cancelled)) = &self.active {
            if !visible.any(|f| {
                f.pages
                    .borrow()
                    .wanted()
                    .any(|(_, p)| Arc::ptr_eq(p, active))
            }) {
                cancelled.store(true, Ordering::Relaxed);
            }
            return Task::none();
        }
        let now = Instant::now();
        let mut earliest = None;
        for f in visible {
            let pages = f.pages.borrow();
            let Some((idx, page)) = pages.wanted().find(|(_, p)| p.get().is_none()) else {
                continue;
            };
            if let Some(t) = f.source.not_before.filter(|t| *t > now) {
                earliest = Some(earliest.map_or(t, |old: Instant| old.min(t)));
                continue;
            }
            let source = f.source.clone();
            let page = page.clone();
            let cancelled = Arc::new(AtomicBool::new(false));
            self.active = Some((page.clone(), cancelled.clone()));
            return Task::future(async move {
                tokio::task::spawn_blocking(move || source.highlight(idx, &page, &cancelled))
                    .await
                    .expect("syntax highlighter");
                Event::Colored
            });
        }
        // A debounce wake is not a worker job: newly visible stable code can
        // start immediately, and continued streaming coalesces onto one timer.
        if let Some(t) = earliest
            && self.wake.is_none_or(|old| t < old)
        {
            self.wake = Some(t);
            return Task::future(async move {
                tokio::time::sleep_until(t).await;
                Event::Wake(t)
            });
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::futures::StreamExt;

    async fn finish(task: Task<Event>, cache: &mut Cache) {
        let mut stream = iced_runtime::task::into_stream(task).unwrap();
        let Some(iced_runtime::Action::Output(event)) = stream.next().await else {
            panic!("expected highlight event")
        };
        cache.update(event);
    }

    #[tokio::test(start_paused = true)]
    async fn streamed_revision_ignores_late_colors_and_reuses_completed_fence_on_remount() {
        let mut cache = Cache::default();
        let mut fences = Fences::default();
        let view = || View {
            window: None,
            reveal: None,
            size: Pixels(12.),
            surface: Color::BLACK,
        };
        let mut md = markdown::Content::parse("```\nliteral\n```\n\n> ```rust\n> let old");
        fences.prepare(&mut cache, "entry", md.items(), view());
        let pending = cache.schedule([&fences].into_iter());
        fences.invalidate(md.push_str(" = \"界\";\n> ```"));
        fences.prepare(&mut cache, "entry", md.items(), view());
        finish(pending, &mut cache).await;
        assert!(fences.line(1, 0).is_none());
        let wake = cache.schedule([&fences].into_iter());
        // A debounce wake is pending for the edited fence. Scrolling another
        // reply into view must be able to color it without awaiting that wake.
        let other_md = markdown::Content::parse("```js title=demo\nconst x = 1;\n```");
        let mut other = Fences::default();
        other.prepare(&mut cache, "other", other_md.items(), view());
        let next = cache.schedule([&fences, &other].into_iter());
        finish(next, &mut cache).await;
        assert!(other.line(0, 0).unwrap().iter().any(|s| s.color.is_some()));
        finish(wake, &mut cache).await;
        let next = cache.schedule([&fences].into_iter());
        finish(next, &mut cache).await;
        drop(fences);
        let mut revisited = Fences::default();
        revisited.prepare(&mut cache, "entry", md.items(), view());
        assert!(revisited.line(0, 0).is_none());
        let line = revisited.line(1, 0).unwrap();
        assert!(line.iter().any(|span| span.color.is_some()));
        assert_eq!(
            line.iter().map(|s| s.text.as_ref()).collect::<String>(),
            "let old = \"界\";"
        );
    }
}
