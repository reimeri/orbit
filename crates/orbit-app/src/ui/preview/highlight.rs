//! One forward grammar pass, off the UI thread. Publish the visible prefix
//! (plus lookahead) first; keep the parser state for multiline constructs.
use iced::{
    Font, Task,
    advanced::text::{Highlighter, highlighter::Format},
    futures::SinkExt,
};
use std::{
    cell::Cell,
    ops::Range,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

type Token = (Range<usize>, Format<Font>);
const LOOKAHEAD: usize = 16;

#[derive(Debug)]
struct Store {
    lines: Vec<OnceLock<Vec<Token>>>,
    viewport_start: AtomicUsize,
    viewport_end: AtomicUsize,
}

#[derive(Clone, Debug)]
pub struct Lines {
    store: Arc<Store>,
    pub ready: usize,
}

impl PartialEq for Lines {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.store, &other.store) && self.ready == other.ready
    }
}

impl Lines {
    pub fn start(
        source: Arc<str>,
        settings: iced_highlighter::Settings,
        visible: Range<usize>,
    ) -> (Self, Task<usize>) {
        let store = Arc::new(Store {
            lines: (0..source.lines().count())
                .map(|_| OnceLock::new())
                .collect(),
            viewport_start: AtomicUsize::new(visible.start),
            viewport_end: AtomicUsize::new(visible.end),
        });
        let lines = Self {
            store: store.clone(),
            ready: 0,
        };
        let task = Task::stream(iced::stream::channel(1, async move |mut tx| {
            tokio::task::spawn_blocking(move || {
                let mut parser = iced_highlighter::Highlighter::new(&settings);
                let mut published = 0;
                for (i, line) in source.lines().enumerate() {
                    if tx.is_closed() {
                        return;
                    }
                    let tokens = parser
                        .highlight_line(line)
                        .map(|(range, highlight)| (range, highlight.to_format()))
                        .collect();
                    store.lines[i].set(tokens).expect("one writer per line");
                    let ready = i + 1;
                    let visible = store.viewport_end.load(Ordering::Relaxed);
                    if (published < visible && ready >= visible + LOOKAHEAD)
                        || ready == store.lines.len()
                    {
                        if tokio::runtime::Handle::current()
                            .block_on(tx.send(ready))
                            .is_err()
                        {
                            return;
                        }
                        published = ready;
                    }
                }
            })
            .await
            .expect("preview highlight worker");
        }));
        (lines, task)
    }

    pub fn show(&self, visible: Range<usize>) {
        self.store
            .viewport_start
            .store(visible.start, Ordering::Relaxed);
        self.store
            .viewport_end
            .store(visible.end, Ordering::Relaxed);
    }
}

pub struct Prepared {
    lines: Option<Lines>,
    // Contiguous rows replayed in the editor. On a jump, start at the actual
    // top of the viewport, not at line zero or the last offscreen row.
    painted: Cell<(usize, usize)>,
}
impl Highlighter for Prepared {
    type Settings = Option<Lines>;
    type Highlight = Format<Font>;
    type Iterator<'a> = std::iter::Cloned<std::slice::Iter<'a, Token>>;
    fn new(lines: &Self::Settings) -> Self {
        Self {
            lines: lines.clone(),
            painted: Cell::new((0, 0)),
        }
    }
    fn update(&mut self, lines: &Self::Settings) {
        let (start, end) = self.painted.get();
        let ready = self.lines.as_ref().map_or(0, |l| l.ready);
        self.painted.set((start, end.min(ready).max(start)));
        self.lines = lines.clone();
    }
    fn change_line(&mut self, line: usize) {
        self.painted.set((line, line));
    }
    fn current_line(&self) -> usize {
        let Some(lines) = &self.lines else {
            return usize::MAX;
        };
        let first = lines.store.viewport_start.load(Ordering::Relaxed);
        let (start, mut next) = self.painted.get();
        if first < start || first > next {
            next = first;
            self.painted.set((first, next));
        }
        if next < lines.ready { next } else { usize::MAX }
    }
    fn highlight_line(&mut self, _: &str) -> Self::Iterator<'_> {
        let (start, i) = self.painted.get();
        self.painted.set((start, i + 1));
        self.lines
            .as_ref()
            .filter(|l| i < l.ready)
            .map(|l| l.store.lines[i].get().expect("published line").as_slice())
            .unwrap_or(&[])
            .iter()
            .cloned()
    }
}
