//! Short-lived clipboard feedback, keyed by location rather than copied text.
use super::*;
use std::time::Instant;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Part {
    Message,
    Code(usize),
    Equation(usize),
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
            match part {
                Part::Message => "Copy message",
                Part::Code(_) => "Copy code",
                Part::Equation(_) => "Copy LaTeX",
            }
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
