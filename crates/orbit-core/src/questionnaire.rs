//! Questionnaire schema and conversation replies.
use crate::{chat_attachment::ChatAttachment, store::UserMessage};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{ops::Range, sync::Arc};

pub const MAX_REQUEST_BYTES: usize = 1024 * 1024;
pub const INSTRUCTIONS: &str = "\nWhen a decision needs user input, ask with `tools.ask_user_async`. Never assume an answer or implement anything that depends on it before the user replies. Continue only independent work; if none remains, end the turn and let the user's reply resume it.\n";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    questions: Vec<RawQuestion>,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawQuestion {
    id: String,
    question: String,
    kind: Kind,
    // Ignored for text, including values that are not arrays.
    options: Option<serde_json::Value>,
}
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Select,
    Text,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuestionKind {
    Select(Vec<String>),
    Text,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub id: String,
    pub question: String,
    pub kind: QuestionKind,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    questions: Vec<Question>,
}
impl Request {
    pub fn parse(input: &str) -> Result<Self> {
        ensure!(
            input.len() <= MAX_REQUEST_BYTES,
            "Questionnaire request exceeds 1 MiB; ask fewer or shorter questions"
        );
        let input: Input =
            serde_json::from_str(input).context("Invalid questionnaire arguments")?;
        ensure!(
            (1..=24).contains(&input.questions.len()),
            "Provide 1–24 questions"
        );
        let mut ids = std::collections::HashSet::new();
        let mut questions = Vec::with_capacity(input.questions.len());
        for q in input.questions {
            ensure!(
                !q.id.trim().is_empty() && q.id.len() <= 128,
                "Question IDs must be nonblank and at most 128 UTF-8 bytes"
            );
            ensure!(ids.insert(q.id.clone()), "Duplicate question ID: {}", q.id);
            ensure!(
                !q.question.trim().is_empty(),
                "Question {} needs nonblank question text",
                q.id
            );
            let kind = match q.kind {
                Kind::Text => QuestionKind::Text,
                Kind::Select => {
                    let options: Vec<String> = serde_json::from_value(
                        q.options.context("Select questions require options")?,
                    )
                    .context("Options must be an array of strings")?;
                    ensure!(
                        (1..=20).contains(&options.len())
                            && options.iter().all(|s| !s.trim().is_empty()),
                        "Select questions require 1–20 nonblank options"
                    );
                    QuestionKind::Select(options)
                }
            };
            questions.push(Question {
                id: q.id,
                question: q.question,
                kind,
            });
        }
        Ok(Self { questions })
    }
    pub fn questions(&self) -> &[Question] {
        &self.questions
    }
    fn validate_answers(&self, answers: &[Answer]) -> Result<()> {
        ensure!(
            answers.len() == self.questions.len(),
            "Answer every question before submitting"
        );
        ensure!(
            answers.iter().all(|s| !s.text.trim().is_empty()),
            "Answers must not be blank"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub text: String,
    pub attachments: Vec<ChatAttachment>,
}
#[cfg(test)]
impl From<&str> for Answer {
    fn from(text: &str) -> Self {
        Self {
            text: text.into(),
            attachments: vec![],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub id: String,
    pub request: Arc<Request>,
}
impl Pending {
    pub(crate) const ACCEPTED: &str = r#"{"accepted":true}"#;

    pub(crate) fn reply(&self, answers: Vec<Answer>) -> Result<(UserMessage, Reply)> {
        self.request.validate_answers(&answers)?;
        let mut message = UserMessage::default();
        let text = &mut message.text;
        let mut pairs = Vec::with_capacity(answers.len());
        for (q, answer) in self.request.questions().iter().zip(answers) {
            if !pairs.is_empty() {
                text.push_str("\n\n");
            }
            let start = text.len();
            text.push_str(&q.question);
            let question = start..text.len();
            text.push('\n');
            let start = text.len();
            text.push_str(&answer.text);
            let attachment_start = message.attachments.len();
            message.attachments.extend(answer.attachments);
            pairs.push(AnswerPair {
                id: q.id.clone(),
                attachments: attachment_start..message.attachments.len(),
                question,
                answer: start..text.len(),
            });
        }
        Ok((
            message,
            Reply {
                request: self.id.clone(),
                pairs,
            },
        ))
    }
}

/// Byte ranges in the literal transcript text. Keeping the boundaries at submission
/// avoids parsing arbitrary multiline answers or storing another copy of their contents.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnswerPair {
    id: String,
    /// Indices in the user entry’s flat list of chat attachments.
    pub attachments: Range<usize>,
    pub question: Range<usize>,
    pub answer: Range<usize>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    pub(crate) request: String,
    pub pairs: Vec<AnswerPair>,
}
impl Reply {
    pub(crate) fn content(
        &self,
        display: &str,
        attachments: &[ChatAttachment],
    ) -> serde_json::Value {
        use std::fmt::Write;
        let mut text = format!("Answers to questionnaire {}:", self.request);
        let mut parts = Vec::new();
        for pair in &self.pairs {
            write!(
                text,
                "\n\n[{}] {}\n{}",
                pair.id,
                &display[pair.question.clone()],
                &display[pair.answer.clone()]
            )
            .expect("write to string");
            if !pair.attachments.is_empty() {
                parts.push(
                    serde_json::json!({"type":"input_text", "text":std::mem::take(&mut text)}),
                );
                UserMessage::append_attachments(&mut parts, &attachments[pair.attachments.clone()]);
            }
        }
        if parts.is_empty() {
            return text.into();
        }
        if !text.is_empty() {
            parts.push(serde_json::json!({"type":"input_text", "text":text}));
        }
        parts.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_boundaries_and_keeps_complete_ordered_answers() {
        let valid = json!({"questions":[
            {"id":"choice","question":"Platform?","kind":"select","options":["Linux", "Other"]},
            {"id":"notes","question":"Constraints?","kind":"text","options":false}
        ]});
        let request = Request::parse(&valid.to_string()).unwrap();
        let long = "λ界\n".repeat(30_000);
        let pending = Pending {
            id: "request".into(),
            request: Arc::new(request),
        };
        let (display, reply) = pending
            .reply(vec!["Custom platform".into(), long.as_str().into()])
            .unwrap();
        assert_eq!(
            reply.content(&display.text, &display.attachments),
            format!(
                "Answers to questionnaire request:\n\n[choice] Platform?\nCustom platform\n\n[notes] Constraints?\n{long}"
            )
        );
        assert!(pending.reply(vec!["Linux".into()]).is_err());
        assert!(
            pending
                .reply(vec!["Linux".into(), "\u{2003}\n".into()])
                .is_err()
        );
        for invalid in [
            json!({"questions":[]}),
            json!({"questions":[{"id":"q","question":"?","kind":"multi"}]}),
            json!({"questions":[{"id":"q","question":"?","kind":"select","options":[]}]}),
            json!({"questions":[{"id":"q","question":"?","kind":"select","options":[" "]}]}),
            json!({"questions":[{"id":"q","question":"?","kind":"select","options":[false]}]}),
            json!({"questions":[{"id":"q","question":"?","kind":"select"}]}),
            json!({"questions":[{"id":" ","question":"?","kind":"text"}]}),
            json!({"questions":[{"id":"q","question":"\n","kind":"text"}]}),
            json!({"questions":[{"id":"q","question":"?","kind":"text","extra":true}]}),
        ] {
            assert!(Request::parse(&invalid.to_string()).is_err(), "{invalid}");
        }
        let mut duplicate = valid.clone();
        duplicate["questions"][1]["id"] = json!("choice");
        assert!(Request::parse(&duplicate.to_string()).is_err());
        let mut unicode_id = valid.clone();
        unicode_id["questions"][0]["id"] = json!("界".repeat(42));
        assert!(Request::parse(&unicode_id.to_string()).is_ok());
        unicode_id["questions"][0]["id"] = json!("界".repeat(43));
        assert!(Request::parse(&unicode_id.to_string()).is_err());
        let mut limits = json!({"questions":(0..24).map(|i| json!({"id":i.to_string(),"question":"?","kind":"select","options":vec!["x";20]})).collect::<Vec<_>>()});
        assert!(Request::parse(&limits.to_string()).is_ok());
        limits["questions"][0]["options"] = json!(vec!["x"; 21]);
        assert!(Request::parse(&limits.to_string()).is_err());
        let mut request = valid.to_string();
        request.extend(std::iter::repeat_n(' ', MAX_REQUEST_BYTES - request.len()));
        assert!(Request::parse(&request).is_ok());
        request.push(' ');
        assert!(Request::parse(&request).is_err());
    }
}
