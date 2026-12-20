use super::*;
use std::time::Instant;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Part {
    Message,
    Code(usize),
    Equation(usize),
}

impl Part {
    pub fn label(self) -> &'static str {
        match self {
            Self::Message => "Copy message",
            Self::Code(_) => "Copy code",
            Self::Equation(_) => "Copy LaTeX",
        }
    }
}

impl App {
    pub(super) fn chat_text(&self) -> Option<String> {
        let session = self.current()?;
        let (start, end) = self.chat_selection.borrow().range()?;
        let settings = markdown::Settings::with_text_size(
            self.catalog.settings.font_size,
            theme::markdown_style(&self.preset().theme),
        );
        let order = &self.transcript.order;
        let lo = order.partition_point(|&row| row.source() < start.entry);
        let hi = order.partition_point(|&row| row.source() <= end.entry);
        let entries = order[lo..hi]
            .iter()
            .filter_map(|row| row.entry())
            .map(|index| {
                let entry = &session.entries[index];
                let blocks = match &entry.kind {
                    EntryKind::Tool {
                        name,
                        input,
                        output,
                        parent,
                        ..
                    } if self.details.expanded.contains(&entry.id) => {
                        let raw = self.details.raw_tool_inputs.contains(&entry.id);
                        let mut blocks = vec![chat_selection::Block {
                            text: tool_output::display(name, input, output, raw),
                            separator: "\n\n",
                        }];
                        if raw {
                            blocks.push(chat_selection::Block {
                                text: tool_reference(&entry.id, parent.as_deref()),
                                separator: "\n\n",
                            });
                        }
                        blocks
                    }
                    EntryKind::Tool { .. } => vec![],
                    EntryKind::Notice
                        if activity::subagent_notice(entry).is_some()
                            && !self.details.expanded.contains(&entry.id) =>
                    {
                        vec![]
                    }
                    EntryKind::ReasoningDrops { items }
                        if self.details.expanded.contains(&entry.id) =>
                    {
                        vec![
                            chat_selection::Block {
                                text: entry.text.clone(),
                                separator: "\n\n",
                            },
                            chat_selection::Block {
                                text: transcript::reasoning_drop_details(items),
                                separator: "\n\n",
                            },
                        ]
                    }
                    EntryKind::User { .. }
                    | EntryKind::Notice
                    | EntryKind::ProviderError { .. }
                    | EntryKind::ReasoningDrops { .. } => {
                        vec![chat_selection::Block {
                            text: entry.text.clone(),
                            separator: "\n\n",
                        }]
                    }
                    _ => {
                        let parsed;
                        let content = if let Some(md) = self.markdown.get(&entry.id) {
                            &md.content
                        } else {
                            parsed = markdown::Content::parse(&entry.text);
                            &parsed
                        };
                        let viewer =
                            chat_selection::Viewer::new(self.chat_selection.clone(), index)
                                .with_blocks();
                        let _ = markdown::view_with(content.items(), settings, &viewer);
                        viewer.blocks.into_inner()
                    }
                };
                (index, blocks)
            });
        Some(chat_selection::copy_blocks(
            &self.chat_selection.borrow(),
            entries,
        ))
    }
}

#[derive(Default)]
pub(crate) struct Feedback(HashMap<String, HashMap<Part, Instant>>);

impl Feedback {
    pub fn entry<'a>(&'a self, id: &'a str) -> EntryCopy<'a> {
        EntryCopy {
            id,
            copied: self.0.get(id),
        }
    }

    pub fn mark(&mut self, id: String, part: Part, until: Instant) {
        self.0.entry(id).or_default().insert(part, until);
    }

    pub fn expire(&mut self, until: Instant) {
        self.0.retain(|_, parts| {
            parts.retain(|_, expiry| *expiry > until);
            !parts.is_empty()
        });
    }
}

#[derive(Clone, Copy)]
pub struct EntryCopy<'a> {
    id: &'a str,
    copied: Option<&'a HashMap<Part, Instant>>,
}

impl<'a> EntryCopy<'a> {
    fn is_copied(self, part: Part) -> bool {
        self.copied.is_some_and(|parts| parts.contains_key(&part))
    }

    pub fn label(self, part: Part) -> &'static str {
        if self.is_copied(part) {
            "Copied"
        } else {
            part.label()
        }
    }

    pub fn message(self, part: Part, source: &str) -> Message {
        Message::CopyTranscript {
            entry_id: self.id.to_owned(),
            part,
            source: source.to_owned(),
        }
    }

    pub fn button(
        self,
        part: Part,
        source: &'a str,
        button: impl FnOnce(Icon) -> widget::Button<'a, Message>,
    ) -> Element<'a, Message> {
        let icon = if self.is_copied(part) {
            Icon::Check
        } else {
            Icon::Copy
        };
        icon_tip(
            button(icon).on_press_with(move || self.message(part, source)),
            self.label(part),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_copy_renews_only_the_clicked_control() {
        let mut feedback = Feedback::default();
        let first = Instant::now();
        let second = first + Duration::from_secs(1);
        let code = Part::Code(0);
        feedback.mark("a".into(), code, first);
        feedback.mark("a".into(), Part::Message, first);
        feedback.mark("b".into(), code, first);
        feedback.mark("a".into(), code, second);

        assert!(!feedback.entry("a").is_copied(Part::Code(1)));
        assert!(feedback.entry("a").is_copied(Part::Message));
        feedback.expire(first);
        assert!(feedback.entry("a").is_copied(code));
        assert!(!feedback.entry("a").is_copied(Part::Message));
        assert!(!feedback.entry("b").is_copied(code));
        feedback.expire(second);
        assert!(!feedback.entry("a").is_copied(code));
    }
}
