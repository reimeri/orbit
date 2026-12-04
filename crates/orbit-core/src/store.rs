//! Durable Orbit state. Provider context and the complete visible transcript are separate.
pub mod activity;
mod forks;
mod note_images;
mod reasoning_drops;
use crate::{
    agent::subagents::Profile,
    history::{History, Record},
    models::{DEFAULT_MODEL, MODELS, model},
    priority_mutex::{Priority, PriorityMutex},
};
use anyhow::{Context, Result, bail};
pub use forks::ForkOrigin;
pub(crate) use note_images::remove_note_image_dir;
pub use note_images::{NoteImage, PublishedImage};
pub use reasoning_drops::ReasoningDrop;
use reasoning_drops::ReportedDrops;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::{
        ffi::OsStrExt,
        fs::{OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock before epoch")
        .as_secs()
}
pub fn id() -> String {
    Uuid::new_v4().to_string()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Project {
    pub path: PathBuf,
    pub favorite: bool,
    pub display_name: Option<String>,
    pub stashed: bool,
}
impl Project {
    pub fn name(&self) -> String {
        if let Some(name) = &self.display_name {
            return name.clone();
        }
        self.path
            .file_name()
            .unwrap_or(self.path.as_os_str())
            .to_string_lossy()
            .into_owned()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelDefaults {
    pub effort: String,
    pub fast: bool,
}
impl ModelDefaults {
    fn for_model(model: &crate::models::Model) -> Self {
        Self {
            effort: model.preferred_effort("medium").into(),
            fast: false,
        }
    }
}
fn model_defaults() -> BTreeMap<String, ModelDefaults> {
    MODELS
        .iter()
        .map(|m| (m.id.into(), ModelDefaults::for_model(m)))
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentSettings {
    pub model: String,
    pub effort: String,
    pub fast: bool,
}

fn subagent_defaults() -> BTreeMap<Profile, SubagentSettings> {
    Profile::ALL
        .into_iter()
        .map(|p| (p, p.defaults()))
        .collect()
}

pub const DEFAULT_THEME: &str = "Moonfly";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpellcheckSettings {
    pub enabled: bool,
    pub language: String,
}

impl Default for SpellcheckSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            language: "en_US".into(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    pub theme: String,
    pub images: crate::image_tools::Settings,
    pub spellcheck: SpellcheckSettings,
    pub model: String,
    pub models: BTreeMap<String, ModelDefaults>,
    pub subagents: BTreeMap<Profile, SubagentSettings>,
    pub context_limit: u64,
    pub compact_percent: u8,
    pub sidebar_width: f32,
    pub settings_width: f32,
    pub font_size: f32,
    pub chat_width: f32,
    pub resume_last: bool,
    pub hide_working_sessions: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: DEFAULT_THEME.to_owned(),
            images: crate::image_tools::Settings::default(),
            spellcheck: SpellcheckSettings::default(),
            model: DEFAULT_MODEL.into(),
            models: model_defaults(),
            subagents: subagent_defaults(),
            context_limit: 272_000,
            compact_percent: 80,
            sidebar_width: 240.,
            settings_width: 320.,
            font_size: 15.,
            chat_width: 900.,
            resume_last: true,
            hide_working_sessions: false,
        }
    }
}
impl Settings {
    /// Catalog updates retire old IDs without retaining compatibility aliases.
    fn refresh_models(&mut self) {
        self.models.retain(|id, _| model(id).is_some());
        for m in MODELS {
            let defaults = self
                .models
                .entry(m.id.into())
                .or_insert_with(|| ModelDefaults::for_model(m));
            if !m.efforts.contains(&defaults.effort.as_str()) {
                defaults.effort = ModelDefaults::for_model(m).effort;
            }
        }
        for profile in Profile::ALL {
            let config = self
                .subagents
                .entry(profile)
                .or_insert_with(|| profile.defaults());
            if let Some(m) = model(&config.model) {
                if !m.efforts.contains(&config.effort.as_str()) {
                    config.effort = self.models[m.id].effort.clone();
                }
            } else {
                *config = profile.defaults();
            }
        }
        if model(&self.model).is_none() {
            self.model = DEFAULT_MODEL.into();
        }
    }
    pub fn validate(&self) -> Result<()> {
        self.images.validate()?;
        if model(&self.model).is_none() {
            bail!("Choose a default model from the Models tab.");
        }
        if self.models.len() != MODELS.len() {
            bail!("Model preferences must match the app catalog.");
        }
        for m in MODELS {
            let defaults = self
                .models
                .get(m.id)
                .with_context(|| format!("Missing defaults for {}", m.name))?;
            if !m.efforts.contains(&defaults.effort.as_str()) {
                bail!("Choose a supported reasoning effort for {}.", m.name);
            }
        }
        for profile in Profile::ALL {
            let config = self
                .subagents
                .get(&profile)
                .with_context(|| format!("Missing configuration for {}.", profile.label()))?;
            let selected = model(&config.model)
                .with_context(|| format!("Choose a supported model for {}.", profile.label()))?;
            if !selected.efforts.contains(&config.effort.as_str()) {
                bail!(
                    "Choose a supported reasoning effort for {}.",
                    profile.label()
                );
            }
        }
        if !(8_000..=2_000_000).contains(&self.context_limit)
            || !(30..=95).contains(&self.compact_percent)
        {
            bail!("Context limit must be 8,000–2,000,000; compaction threshold must be 30–95%.");
        }
        if !(160.0..=600.0).contains(&self.sidebar_width)
            || !(260.0..=f32::MAX).contains(&self.settings_width)
            || !(12.0..=24.0).contains(&self.font_size)
            || !(480.0..=1600.0).contains(&self.chat_width)
        {
            bail!("Invalid presentation settings.");
        }
        Ok(())
    }
}
/// Stable identifiers for the user's pinned right-sidebar shortcuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelShortcut {
    Browser,
    Notes,
    Changes,
    Worktrees,
    Agents,
    Forks,
    Settings,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Catalog {
    pub projects: Vec<Project>,
    /// Display identity for Orbit-created checkouts, independent of their working directory.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub worktree_origins: BTreeMap<PathBuf, PathBuf>,
    pub selected: Option<String>,
    #[serde(default)]
    pub usage_collapsed: bool,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub pinned_panels: BTreeSet<PanelShortcut>,
    pub settings: Settings,
}
impl Catalog {
    /// An explicitly registered project owns its own sessions and notes.
    pub fn project_origin<'a>(&'a self, checkout: &'a Path) -> &'a Path {
        self.worktree_origins
            .get(checkout)
            .filter(|_| !self.projects.iter().any(|p| p.path == checkout))
            .map_or(checkout, PathBuf::as_path)
    }
}

/// A composer draft or accepted user submission. Media bytes stay out of SQLite.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UserMessage {
    pub text: String,
    pub attachments: Vec<crate::chat_attachment::ChatAttachment>,
    pub tagged_files: Vec<crate::file_tags::Attachment>,
    /// Explicit skill bodies captured at submission, never developer instructions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
}
impl UserMessage {
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.attachments.is_empty()
    }
    pub fn content(&self) -> Value {
        if self.attachments.is_empty() && self.tagged_files.is_empty() && self.skills.is_empty() {
            return serde_json::json!(self.text);
        }
        let mut parts = Vec::new();
        if !self.text.is_empty() {
            parts.push(serde_json::json!({"type":"input_text","text":self.text}));
        }
        Self::append_attachments(&mut parts, &self.attachments);
        for skill in &self.skills {
            parts.push(serde_json::json!({"type":"orbit_skill", "text":skill}));
        }
        for file in &self.tagged_files {
            if file.image.is_some() {
                parts.push(serde_json::json!({"type":"input_text", "text":format!("Attached workspace image {} ({} bytes)", file.name, file.bytes)}));
            }
            parts.push(file.content());
        }
        serde_json::json!(parts)
    }
    pub(crate) fn append_attachments(
        parts: &mut Vec<Value>,
        attachments: &[crate::chat_attachment::ChatAttachment],
    ) {
        for attachment in attachments {
            let media = match attachment {
                crate::chat_attachment::ChatAttachment::Image(media) => media,
                crate::chat_attachment::ChatAttachment::File(file) => {
                    let mime = file
                        .mime
                        .as_ref()
                        .map(|m| format!("; MIME: {m}"))
                        .unwrap_or_default();
                    parts.push(serde_json::json!({"type":"input_text", "text":format!("Attached file {} ({} bytes{mime}). Complete local snapshot: {}", file.name, file.bytes, file.snapshot.display())}));
                    continue;
                }
            };
            let suffix = if media.mime == "image/gif" {
                " (model sees the first frame; animation is preserved in the saved file)"
            } else {
                ""
            };
            parts.push(serde_json::json!({"type":"input_text","text":format!("Attached image: {}{suffix}", media.description())}));
            parts.push(serde_json::json!({"type":"orbit_media","media":media}));
        }
    }
}
impl From<String> for UserMessage {
    fn from(text: String) -> Self {
        Self {
            text,
            attachments: vec![],
            skills: vec![],
            tagged_files: vec![],
        }
    }
}
impl From<&str> for UserMessage {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}
/// Unsent first message, shared across projects and separate from session history.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NewSessionDraft {
    pub project: Option<PathBuf>,
    pub message: String,
    pub attachments: Vec<crate::chat_attachment::ChatAttachment>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum EntryKind {
    User {
        #[serde(skip_serializing_if = "Option::is_none")]
        questionnaire: Option<crate::questionnaire::Reply>,
        /// Unix time in seconds when this submission was accepted.
        sent_at: u64,
        attachments: Vec<crate::chat_attachment::ChatAttachment>,
        tagged_files: Vec<crate::file_tags::Attachment>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        skills: Vec<String>,
        /// Submitted during an active turn and not yet consumed at a model boundary.
        steering: bool,
    },
    Reply {
        /// Set on the last answer when a response completes without needing more work.
        final_at: Option<u64>,
    },
    Reasoning,
    Notice,
    ReasoningDrops {
        items: Vec<ReasoningDrop>,
    },
    Tool {
        name: String,
        input: String,
        output: String,
        complete: bool,
        /// Actual cell/process lifetime, independent of the invocation result.
        #[serde(skip_serializing_if = "Option::is_none")]
        command_status: Option<crate::shell::CommandStatus>,
        failed: bool,
        cell_id: Option<String>,
        parent: Option<String>,
        media: Vec<crate::media::Media>,
        #[serde(skip_serializing_if = "Option::is_none")]
        web: Option<crate::web_search::Metadata>,
    },
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub text: String,
    pub kind: EntryKind,
}
impl Record for Entry {
    fn id(&self) -> Option<&str> {
        Some(&self.id)
    }
}
impl Entry {
    pub(crate) fn user_input(&self) -> Value {
        let EntryKind::User {
            attachments,
            tagged_files,
            skills,
            questionnaire,
            ..
        } = &self.kind
        else {
            unreachable!("user message")
        };
        let content = match questionnaire {
            Some(reply) => reply.content(&self.text, attachments),
            None => UserMessage {
                text: self.text.clone(),
                attachments: attachments.clone(),
                tagged_files: tagged_files.clone(),
                skills: skills.clone(),
            }
            .content(),
        };
        serde_json::json!({"type":"message","role":"user","content":content})
    }
    pub fn new(kind: EntryKind, text: impl Into<String>) -> Self {
        Self {
            id: id(),
            kind,
            text: text.into(),
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cached: u64,
    pub total_input: u64,
    pub total_cached: u64,
    pub total_output: u64,
}
impl Usage {
    pub(crate) fn record_response(&mut self, response: Self) {
        let total_input = self.total_input + response.input;
        let total_output = self.total_output + response.output;
        let total_cached = self.total_cached + response.cached;
        *self = response;
        self.total_input = total_input;
        self.total_output = total_output;
        self.total_cached = total_cached;
    }
}
/// A response may execute tools before its final output arrives. Keep the raw
/// completed items and results durable until they can be committed in model order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InProgressResponse {
    pub(crate) text_rows: im::HashMap<String, String>,
    pub items: im::OrdMap<usize, Value>,
    pub results: im::OrdMap<usize, Value>,
}

/// Request-level effort for this model's context. Later changes live in ordered input.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct EffortBaseline {
    model: String,
    pub(crate) effort: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilingKind {
    Deferred,
    Settled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Filing {
    pub kind: FilingKind,
    pub at: u64,
}

fn serialize_question_ids<S: serde::Serializer>(
    questions: &[crate::questionnaire::Pending],
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    serializer.collect_seq(questions.iter().map(|q| &q.id))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub origin: Option<ForkOrigin>,
    #[serde(skip)]
    pub(crate) points: forks::Points,
    pub draft_tagged_files: Vec<crate::file_tags::Attachment>,
    pub id: String,
    pub child: Option<crate::agent::subagents::Child>,
    pub subagent_notices: Vec<String>,
    pub project: PathBuf,
    pub title: String,
    /// Explicit renames win even if the chosen text equals the automatic fallback.
    pub title_manually_set: bool,
    /// Sidebar age/order: last accepted message, answer, or successful completion.
    pub updated: u64,
    pub model: String,
    pub effort: String,
    pub(crate) effort_baseline: Option<EffortBaseline>,
    pub fast: bool,
    #[serde(skip)]
    pub entries: History<Entry>,
    #[serde(skip)]
    pub input: History<Value>,
    pub summary: String,
    pub summarized_entries: usize,
    pub usage: Usage,
    pub draft: String,
    pub draft_attachments: Vec<crate::chat_attachment::ChatAttachment>,
    pub pending_submissions: Vec<String>,
    /// Already in provider input, but not yet handled by a model response.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) unanswered_submissions: Vec<String>,
    /// Hydrated from the original nested tool inputs after the transcript is loaded.
    #[serde(
        rename = "async_question_ids",
        serialize_with = "serialize_question_ids",
        skip_deserializing,
        skip_serializing_if = "Vec::is_empty"
    )]
    pub async_questions: Vec<crate::questionnaire::Pending>,
    pub pending_tool_outputs: Vec<Value>,
    pub in_progress_response: Option<InProgressResponse>,
    pub interrupted: bool,
    pub needs_attention: bool,
    /// A successful main turn completed since the session was last opened.
    pub unchecked_completion: bool,
    /// Sidebar category and filing time; absent for active sessions.
    pub filing: Option<Filing>,
    pub context_account: Option<String>,
    #[serde(default)]
    pub(crate) reported_drops: ReportedDrops,
}
pub(crate) fn title_excerpt(text: &str, limit: usize) -> Option<String> {
    text.lines()
        .find(|line| !line.trim().is_empty())
        .map(|line| line.chars().take(limit).collect())
}

impl Session {
    pub(crate) fn has_pending_input(&self) -> bool {
        !self.pending_submissions.is_empty()
            || !self.pending_tool_outputs.is_empty()
            || !self.subagent_notices.is_empty()
    }

    pub fn new(project: PathBuf, settings: &Settings) -> Self {
        Self {
            id: id(),
            origin: None,
            points: Default::default(),
            draft_tagged_files: vec![],
            child: None,
            subagent_notices: vec![],
            project,
            title: "New session".into(),
            title_manually_set: false,
            updated: now(),
            model: settings.model.clone(),
            effort: settings.models[&settings.model].effort.clone(),
            effort_baseline: None,
            fast: settings.models[&settings.model].fast,
            entries: History::default(),
            input: History::default(),
            summary: String::new(),
            summarized_entries: 0,
            usage: Usage::default(),
            draft: String::new(),
            draft_attachments: vec![],
            pending_submissions: vec![],
            unanswered_submissions: vec![],
            async_questions: vec![],
            pending_tool_outputs: vec![],
            in_progress_response: None,
            interrupted: false,
            needs_attention: false,
            unchecked_completion: false,
            filing: None,
            context_account: None,
            reported_drops: Default::default(),
        }
    }
    pub(crate) fn latest_effort_update(&self) -> Option<&Value> {
        self.input
            .iter()
            .rev()
            .find(|item| item["type"] == "configuration_update")
    }

    /// Run at the turn boundary, before appending project guidance or the user's message.
    pub(crate) fn prepare_effort(&mut self) {
        let Some(base) = self
            .effort_baseline
            .as_ref()
            .filter(|base| base.model == self.model)
        else {
            // Switching models already starts a full request. Don't replay settings from a
            // different model (e.g. Luna's "none"); leave all conversational items in order.
            if self.latest_effort_update().is_some() {
                self.input = self
                    .input
                    .iter()
                    .filter(|item| item["type"] != "configuration_update")
                    .cloned()
                    .collect();
            }
            self.effort_baseline = Some(EffortBaseline {
                model: self.model.clone(),
                effort: self.effort.clone(),
            });
            return;
        };
        let effective = self
            .latest_effort_update()
            .map(|item| item["reasoning"]["effort"].as_str().expect("effort update"))
            .unwrap_or(&base.effort);
        if effective != self.effort {
            self.input.push(serde_json::json!({"type":"configuration_update","reasoning":{"effort":self.effort}}));
        }
    }

    pub fn select_model(&mut self, id: &str, settings: &Settings) {
        let defaults = &settings.models[id];
        self.model = id.into();
        self.effort = defaults.effort.clone();
        self.fast = defaults.fast;
    }
    /// Returns whether the session was switched to the configured default.
    pub fn reconcile_model(&mut self, settings: &Settings) -> bool {
        if model(&self.model).is_some() {
            return false;
        }
        self.select_model(&settings.model, settings);
        true
    }
    pub fn rename(&mut self, title: String) {
        self.title = title;
        self.title_manually_set = true;
    }
    pub(crate) fn needs_title(&self) -> bool {
        !self.title_manually_set
            && self.title == "New session"
            && self.child.is_none()
            && !self
                .entries
                .iter()
                .any(|e| matches!(e.kind, EntryKind::User { .. }))
    }
    pub fn accept(&mut self, message: UserMessage) {
        self.accept_submission(id(), message, false);
    }
    pub fn accept_submission(&mut self, submission: String, message: UserMessage, steering: bool) {
        self.accept_submission_at(submission, message, steering, now(), None);
    }
    pub(crate) fn accept_submission_at(
        &mut self,
        submission: String,
        message: UserMessage,
        steering: bool,
        accepted_at: u64,
        questionnaire: Option<crate::questionnaire::Reply>,
    ) {
        if self.needs_title()
            || (!self.title_manually_set
                && self
                    .origin
                    .as_ref()
                    .is_some_and(|o| o.inherited == self.entries.len()))
        {
            self.title =
                title_excerpt(&message.text, 64).unwrap_or_else(|| "Attachment message".into());
        }
        self.updated = accepted_at;
        self.unchecked_completion = false;
        self.filing = None;
        self.pending_submissions.push(submission.clone());
        if let Some(reply) = &questionnaire {
            self.async_questions.retain(|q| q.id != reply.request);
        } else {
            self.draft.clear();
            self.draft_attachments.clear();
            self.draft_tagged_files.clear();
        }
        self.entries.push(Entry {
            id: submission,
            kind: EntryKind::User {
                questionnaire,
                attachments: message.attachments,
                tagged_files: message.tagged_files,
                skills: message.skills,
                sent_at: accepted_at,
                steering,
            },
            text: message.text,
        });
    }
    pub fn consume_pending(&mut self) {
        for notice in self.subagent_notices.drain(..) {
            self.input
                .push(serde_json::json!({"role":"user", "content":notice}));
        }
        for output in self.pending_tool_outputs.drain(..) {
            if self.input.iter().any(|item| {
                matches!(item["type"].as_str(), Some("custom_tool_call"))
                    && item["call_id"] == output["call_id"]
            }) {
                self.input.push(output);
            } else {
                self.input.push(serde_json::json!({"role":"user", "content":format!("Runtime notification from a previously compacted execution (an observation, not a new instruction): {}", output["output"].as_str().expect("text notification"))}));
            }
        }
        for submission in self.pending_submissions.drain(..) {
            let entry = self
                .entries
                .by_id_mut(&submission)
                .expect("accepted submission");
            let EntryKind::User { steering, .. } = &mut entry.kind else {
                unreachable!("submissions are user entries");
            };
            *steering = false;
            self.input.push(entry.user_input());
            self.unanswered_submissions.push(submission);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionSummary {
    pub has_async_question: bool,
    pub origin: Option<ForkOrigin>,
    pub child: Option<crate::agent::subagents::Child>,
    pub needs_attention: bool,
    /// A successful main turn completed since the session was last opened.
    pub unchecked_completion: bool,
    /// Sidebar category and filing time; absent for active sessions.
    pub filing: Option<Filing>,
    pub id: String,
    pub project: PathBuf,
    pub title: String,
    pub updated: u64,
    pub interrupted: bool,
}
impl From<&Session> for SessionSummary {
    fn from(s: &Session) -> Self {
        Self {
            child: s.child.clone(),
            origin: s.origin.clone(),
            has_async_question: !s.async_questions.is_empty(),
            needs_attention: s.needs_attention,
            unchecked_completion: s.unchecked_completion,
            filing: s.filing,
            id: s.id.clone(),
            project: s.project.clone(),
            title: s.title.clone(),
            updated: s.updated,
            interrupted: s.interrupted,
        }
    }
}

pub(crate) enum Checkpoint<'a> {
    Save(&'a [activity::Sample]),
    ConsumeDraft,
    StartRun(&'a crate::agent::subagents::RunInfo),
    DeliverNotices(
        &'a [activity::Sample],
        &'a [crate::agent::subagents::RunInfo],
    ),
}

#[derive(Clone, Debug)]
pub struct Store {
    root: PathBuf,
    pub(crate) db: Arc<PriorityMutex<Connection>>,
    activity_changes: tokio::sync::watch::Sender<()>,
    _lock: Arc<nix::fcntl::Flock<File>>,
    #[cfg(test)]
    pub(crate) save_trace:
        Option<std::sync::mpsc::Sender<(String, crate::test_support::SaveTiming)>>,
}
impl Store {
    pub fn open(root: PathBuf) -> Result<Self> {
        fs::create_dir_all(&root).context("Create orbit storage")?;
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(root.join("instance.lock"))?;
        let lock = nix::fcntl::Flock::lock(file, nix::fcntl::FlockArg::LockExclusiveNonblock)
            .map_err(|(_, error)| anyhow::anyhow!("Another Orbit instance is using {} ({error}). Close it before starting another instance.", root.display()))?;
        crate::chat_attachment::AttachedFile::initialize(&root.join("attachments"))
            .context("Initialize the attachment store")?;
        let path = root.join("sessions.sqlite3");
        let db = Connection::open(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA wal_autocheckpoint=4000; PRAGMA journal_size_limit=67108864; PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS project_notes (project BLOB PRIMARY KEY NOT NULL, note TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS new_session_draft (singleton INTEGER PRIMARY KEY CHECK(singleton=1), data TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS sessions (id TEXT PRIMARY KEY, updated INTEGER NOT NULL, summary TEXT NOT NULL, metadata TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS browser_policy (session TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE, isolated INTEGER NOT NULL, user_control INTEGER NOT NULL);
            CREATE INDEX IF NOT EXISTS session_order ON sessions(updated DESC, id);
            CREATE TABLE IF NOT EXISTS entries (session TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE, position INTEGER NOT NULL, data TEXT NOT NULL, PRIMARY KEY(session,position));
            CREATE TABLE IF NOT EXISTS subagent_runs (id TEXT PRIMARY KEY, parent TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE, session TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE, request TEXT NOT NULL, metadata TEXT NOT NULL, result TEXT, error TEXT, UNIQUE(parent,request));
            CREATE INDEX IF NOT EXISTS subagent_parent ON subagent_runs(parent);
            CREATE TABLE IF NOT EXISTS fork_media (session TEXT REFERENCES sessions(id) ON DELETE CASCADE, owner TEXT NOT NULL, PRIMARY KEY(session,owner));
            CREATE INDEX IF NOT EXISTS fork_media_owner ON fork_media(owner);
            CREATE TABLE IF NOT EXISTS fork_points (session TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE, position INTEGER NOT NULL, state TEXT NOT NULL, entries TEXT NOT NULL, input TEXT NOT NULL, PRIMARY KEY(session,position));
            CREATE TABLE IF NOT EXISTS context (session TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE, position INTEGER NOT NULL, data TEXT NOT NULL, PRIMARY KEY(session,position));")?;
        activity::initialize(&db)?;
        use crate::agent::subagents::{ORDINAL, PENDING, UNACKNOWLEDGED};
        db.execute_batch(&format!("
            CREATE INDEX IF NOT EXISTS subagent_child_assignment ON subagent_runs(session, {ORDINAL} DESC);
            CREATE INDEX IF NOT EXISTS subagent_pending ON subagent_runs(session) WHERE {PENDING};
            CREATE INDEX IF NOT EXISTS subagent_attention ON subagent_runs(session, {ORDINAL}) WHERE {UNACKNOWLEDGED};
        "))?;
        Ok(Self {
            root,
            db: Arc::new(PriorityMutex::new(db)),
            activity_changes: tokio::sync::watch::channel(()).0,
            _lock: Arc::new(lock),
            #[cfg(test)]
            save_trace: None,
        })
    }
    pub fn from_env() -> Result<Self> {
        let xdg = std::env::var_os("XDG_CONFIG_HOME");
        let home = std::env::var_os("HOME");
        Self::open(
            crate::config_dir(
                xdg.as_deref().map(Path::new),
                home.as_deref().map(Path::new),
            )
            .context("Set HOME or an absolute XDG_CONFIG_HOME")?,
        )
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub(crate) fn load_catalog(&self) -> Result<Catalog> {
        let mut catalog: Catalog = self.read_optional("settings.json")?.unwrap_or_default();
        catalog.settings.refresh_models();
        catalog.settings.validate()?;
        Ok(catalog)
    }
    pub fn load(&self) -> Result<(Catalog, Vec<SessionSummary>, Vec<String>)> {
        let catalog = self.load_catalog()?;
        let db = self.db.foreground();
        let mut query = db.prepare("SELECT id,summary FROM sessions ORDER BY updated DESC,id")?;
        let rows = query.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut summaries = vec![];
        let mut warnings = vec![];
        for row in rows {
            let (id, json) = row?;
            let parsed = (|| {
                let summary: SessionSummary = serde_json::from_str(&json)?;
                Uuid::parse_str(&id)?;
                if summary.id != id {
                    bail!("Session identity mismatch");
                }
                Ok::<_, anyhow::Error>(summary)
            })();
            match parsed {Ok(summary)=>summaries.push(summary),Err(error)=>warnings.push(format!("Could not load session {id}: {error:#}. Database row preserved; restore it from a backup or repair it before retrying."))}
        }
        Ok((catalog, summaries, warnings))
    }
    /// Independent WAL reader: statistics and historical lookups neither take
    /// the writer mutex nor serialize unrelated transcript hydration.
    pub(crate) fn read_connection(&self) -> Result<Connection> {
        Ok(Connection::open_with_flags(
            self.root.join("sessions.sqlite3"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?)
    }
    pub(crate) fn contains_session(&self, id: &str) -> Result<bool> {
        crate::send_trace::phase("session existence query");
        Ok(self.read_connection()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?1)",
            [id],
            |row| row.get(0),
        )?)
    }
    pub fn load_session(&self, id: &str) -> Result<Session> {
        // Read one committed WAL snapshot without serializing with turn saves.
        let mut reader = self.read_connection()?;
        // Let SQLite read large, committed payloads from mapped pages. WAL pages
        // and databases beyond the mapping still use the ordinary reader.
        reader.pragma_update(None, "mmap_size", 512 * 1024 * 1024)?;
        let db = reader.transaction()?;
        let (metadata, ids): (String, String) = db.query_row(
            "SELECT metadata, coalesce(json_extract(metadata, '$.async_question_ids'), '[]') FROM sessions WHERE id=?1",
            [id], |r| Ok((r.get(0)?, r.get(1)?)),
        ).optional()?.context("Session no longer exists")?;
        let mut session: Session = serde_json::from_str(&metadata).with_context(|| {
            format!("Cannot read stored session {id}; its database record is unchanged")
        })?;
        if session.id != id {
            bail!("Session metadata identity mismatch; database preserved");
        }
        session.entries = read_history(&db, "entries", id)?;
        for request in serde_json::from_str::<Vec<String>>(&ids)? {
            let entry = session
                .entries
                .by_id(&request)
                .context("Missing async questionnaire tool entry")?;
            let EntryKind::Tool {
                name,
                input,
                complete: true,
                failed: false,
                ..
            } = &entry.kind
            else {
                bail!("Invalid async questionnaire tool entry: {request}")
            };
            anyhow::ensure!(
                name == "ask_user_async",
                "Unexpected tool for async questionnaire: {request}"
            );
            session.async_questions.push(crate::questionnaire::Pending {
                id: request,
                request: Arc::new(crate::questionnaire::Request::parse(input)?),
            });
        }
        session.input = read_history(&db, "context", id)?;
        forks::load(&db, &mut session)?;
        db.commit()?;
        Ok(session)
    }
    pub fn read_optional<T: serde::de::DeserializeOwned>(&self, name: &str) -> Result<Option<T>> {
        match fs::read(self.root.join(name)) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes).with_context(|| {
                format!("Invalid {name}; repair or move the file before restarting")
            })?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    pub fn save_catalog(&self, catalog: &Catalog) -> Result<()> {
        catalog.settings.validate()?;
        self.write("settings.json", catalog)
    }
    /// Private UI notes are keyed by project, independent of conversation history.
    pub fn load_project_note(&self, project: &Path) -> Result<String> {
        let db = self.read_connection()?;
        let note = db
            .query_row(
                "SELECT note FROM project_notes WHERE project=?1",
                [project.as_os_str().as_bytes()],
                |row| row.get(0),
            )
            .optional()?;
        Ok(note.unwrap_or_default())
    }

    pub fn save_project_note(&self, project: &Path, note: &str) -> Result<()> {
        let db = self.db.background();
        let key = project.as_os_str().as_bytes();
        if note.is_empty() {
            db.execute("DELETE FROM project_notes WHERE project=?1", [key])?;
        } else {
            db.execute(
                "INSERT INTO project_notes VALUES (?1,?2) ON CONFLICT(project) DO UPDATE SET note=excluded.note",
                params![key, note],
            )?;
        }
        Ok(())
    }

    pub fn load_new_draft(&self) -> Result<NewSessionDraft> {
        let db = self.read_connection()?;
        let json: Option<String> = db
            .query_row(
                "SELECT data FROM new_session_draft WHERE singleton=1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        match json {
            Some(json) => serde_json::from_str(&json)
                .context("Cannot read the stored new-session draft; the draft is unchanged"),
            None => Ok(NewSessionDraft::default()),
        }
    }
    pub fn save_new_draft(&self, draft: &NewSessionDraft) -> Result<()> {
        self.save_new_draft_with_priority(draft, Priority::Foreground)
    }
    pub fn save_new_draft_background(&self, draft: &NewSessionDraft) -> Result<()> {
        self.save_new_draft_with_priority(draft, Priority::Background)
    }
    fn save_new_draft_with_priority(
        &self,
        draft: &NewSessionDraft,
        priority: Priority,
    ) -> Result<()> {
        let json = serde_json::to_string(draft)?;
        self.db.lock(priority).execute(
            "INSERT INTO new_session_draft VALUES (1,?1) ON CONFLICT(singleton) DO UPDATE SET data=excluded.data",
            [json],
        )?;
        Ok(())
    }
    /// Passively fold WAL frames into the main database outside interactive writes.
    pub fn checkpoint_wal(&self) -> Result<()> {
        self.db
            .background()
            .execute_batch("PRAGMA wal_checkpoint(PASSIVE);")?;
        Ok(())
    }
    /// Commit the first message and consume its shared draft in one transaction.
    pub fn commit_new_session(&self, session: &Session) -> Result<()> {
        self.save_session_transaction(
            None,
            session,
            Checkpoint::ConsumeDraft,
            Priority::Foreground,
        )
    }
    pub fn save_session(&self, session: &Session) -> Result<()> {
        self.save_changes(None, session)
    }
    pub fn save_changes(&self, before: Option<&Session>, session: &Session) -> Result<()> {
        self.save_session_transaction(before, session, Checkpoint::Save(&[]), Priority::Foreground)
    }
    pub(crate) fn save_session_transaction(
        &self,
        before: Option<&Session>,
        session: &Session,
        checkpoint: Checkpoint<'_>,
        priority: Priority,
    ) -> Result<()> {
        Uuid::parse_str(&session.id)?;
        // Serialize all JSON and compute tree/fork diffs before claiming the single writer.
        let summary_json = serde_json::to_string(&SessionSummary::from(session))?;
        let metadata_json = serde_json::to_string(session)?;
        let entries = prepare_history(before.map(|s| &s.entries), &session.entries)?;
        let context = prepare_history(before.map(|s| &s.input), &session.input)?;
        let forks = forks::prepare(before, session)?;
        let start_run = match checkpoint {
            Checkpoint::StartRun(run) => Some((run, serde_json::to_string(run)?)),
            _ => None,
        };
        let delivered_runs: Vec<(&str, String)> = match checkpoint {
            Checkpoint::DeliverNotices(_, runs) => runs
                .iter()
                .map(|run| Ok((run.run_id.as_str(), serde_json::to_string(run)?)))
                .collect::<Result<_>>()?,
            _ => Vec::new(),
        };
        let samples = match checkpoint {
            Checkpoint::Save(samples) | Checkpoint::DeliverNotices(samples, _) => samples,
            Checkpoint::ConsumeDraft | Checkpoint::StartRun(_) => &[],
        };
        #[cfg(test)]
        let waiting = std::time::Instant::now();
        crate::send_trace::phase("database mutex");
        let mut db = self.db.lock(priority);
        #[cfg(test)]
        let acquired = std::time::Instant::now();
        crate::send_trace::phase("SQLite transaction body");
        let tx = db.transaction()?;
        tx.execute("INSERT INTO sessions VALUES (?1,?2,?3,?4) ON CONFLICT(id) DO UPDATE SET updated=excluded.updated,summary=excluded.summary,metadata=excluded.metadata",
            params![session.id,session.updated as i64,summary_json,metadata_json])?;
        write_prepared_history(&tx, "entries", &session.id, &entries)?;
        write_prepared_history(&tx, "context", &session.id, &context)?;
        forks::write(&tx, &session.id, &forks)?;
        if let Some((run, metadata)) = &start_run {
            tx.execute("INSERT INTO subagent_runs (id,parent,session,request,metadata) VALUES (?1,?2,?3,?4,?5)", params![run.run_id,run.parent_id,run.session_id,run.request_id,metadata])?;
        }
        for sample in samples {
            sample.insert(&tx)?;
        }
        if !delivered_runs.is_empty() {
            let mut update =
                tx.prepare_cached("UPDATE subagent_runs SET metadata=?2 WHERE id=?1")?;
            for (run_id, metadata) in &delivered_runs {
                update.execute(params![run_id, metadata])?;
            }
        }
        if matches!(checkpoint, Checkpoint::ConsumeDraft) {
            tx.execute("DELETE FROM new_session_draft", [])?;
        }
        #[cfg(test)]
        let committing = std::time::Instant::now();
        crate::send_trace::phase("SQLite commit");
        tx.commit()?;
        crate::send_trace::phase("after commit");
        if !samples.is_empty() {
            self.activity_changes.send_replace(());
        }
        #[cfg(test)]
        if let Some(trace) = &self.save_trace {
            let commit = committing.elapsed();
            drop(db);
            trace
                .send((
                    session.id.clone(),
                    crate::test_support::SaveTiming::Database {
                        wait: acquired - waiting,
                        body: committing - acquired,
                        commit,
                    },
                ))
                .expect("live benchmark receiver");
        }
        Ok(())
    }
    /// Media paths are embedded in immutable tool/context records (including
    /// compacted context). Keep ancestor directories until their last user goes.
    pub(crate) fn delete_sessions(
        &self,
        ids: &std::collections::HashSet<String>,
        deleted_project: Option<&Path>,
    ) -> Result<Vec<String>> {
        let mut db = self.db.foreground();
        let tx = db.transaction()?;
        let mut candidates = ids.clone();
        for id in ids {
            let mut stmt = tx.prepare_cached("SELECT owner FROM fork_media WHERE session=?1")?;
            for row in stmt.query_map([id], |r| r.get::<_, String>(0))? {
                candidates.insert(row?);
            }
            tx.execute("DELETE FROM sessions WHERE id=?1", [id])?;
        }
        if let Some(path) = deleted_project {
            tx.execute(
                "DELETE FROM project_notes WHERE project=?1",
                [path.as_os_str().as_bytes()],
            )?;
        }
        let mut unused = Vec::new();
        for owner in candidates {
            Uuid::parse_str(&owner)?;
            if !tx.query_row("SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?1 UNION ALL SELECT 1 FROM fork_media WHERE owner=?1)", [&owner], |r| r.get::<_,bool>(0))? {
                unused.push(owner);
            }
        }
        tx.commit()?;
        Ok(unused)
    }
    pub fn api_key(&self) -> Result<Option<String>> {
        self.read_optional::<String>("image-api-key.json")
            .map(|v| v.filter(|s| !s.is_empty()))
    }
    pub fn save_api_key(&self, key: &str) -> Result<()> {
        let key = key.trim();
        if key.chars().any(char::is_whitespace) {
            bail!("API key cannot contain whitespace");
        }
        self.write("image-api-key.json", &key)
    }
    pub fn write(&self, name: &str, value: &impl Serialize) -> Result<()> {
        atomic_write(&self.root.join(name), &serde_json::to_vec(value)?)
    }
}
fn read_history<T: Record + serde::de::DeserializeOwned + Send>(
    db: &Connection,
    table: &str,
    id: &str,
) -> Result<History<T>> {
    // Bound temporary JSON by one batch (plus its last row). Decode large batches
    // concurrently, then build the immutable row and ID indexes in source order.
    const BATCH: usize = 4 * 1024 * 1024;
    const BYTES_PER_WORKER: usize = 256 * 1024;
    const MAX_ROWS: usize = 4096;
    let mut query = db.prepare(&format!(
        "SELECT position,data FROM {table} WHERE session=?1 ORDER BY position"
    ))?;
    let mut rows = query.query([id])?;
    let mut history = History::default();
    let mut batch = Vec::new();
    loop {
        let mut bytes = 0;
        let mut at_end = false;
        while bytes < BATCH && batch.len() < MAX_ROWS {
            let Some(row) = rows.next()? else {
                at_end = true;
                break;
            };
            anyhow::ensure!(
                row.get::<_, i64>(0)? == (history.len() + batch.len()) as i64,
                "Invalid {table} position in session {id}; database preserved"
            );
            let json: String = row.get(1)?;
            bytes += json.len();
            batch.push(json);
        }
        let workers = if bytes > BYTES_PER_WORKER && batch.len() > 1 {
            std::thread::available_parallelism()
                .map_or(1, |n| n.get())
                .min(bytes.div_ceil(BYTES_PER_WORKER))
                .min(6)
        } else {
            1
        };
        if workers > 1 {
            std::thread::scope(|scope| -> Result<()> {
                let decode = |rows: &[String]| {
                    rows.iter()
                        .map(|row| serde_json::from_str(row))
                        .collect::<serde_json::Result<Vec<T>>>()
                };
                let (first, rest) = batch.split_at(batch.len().div_ceil(workers));
                let chunks = rest.chunks(first.len());
                let handles: Vec<_> = chunks
                    .clone()
                    .map(|chunk| {
                        std::thread::Builder::new().spawn_scoped(scope, move || decode(chunk))
                    })
                    .collect();
                for json in first {
                    history.push(serde_json::from_str(json)?);
                }
                for (chunk, handle) in chunks.zip(handles) {
                    let values = match handle {
                        Ok(worker) => worker.join().expect("history decoder"),
                        // Thread limits should not prevent opening a valid transcript.
                        Err(_) => decode(chunk),
                    };
                    history.extend(values?);
                }
                Ok(())
            })?;
        } else {
            for json in &batch {
                history.push(serde_json::from_str(json)?);
            }
        }
        if at_end {
            return Ok(history);
        }
        batch.clear();
    }
}

struct PreparedHistory {
    replace: bool,
    changes: Vec<(i64, Option<String>)>,
}

fn prepare_history<T: Record + Serialize>(
    before: Option<&History<T>>,
    next: &History<T>,
) -> Result<PreparedHistory> {
    let empty = History::default();
    let mut changes = Vec::new();
    for (index, value) in before.unwrap_or(&empty).changes(next) {
        let json = value.map(serde_json::to_string).transpose()?;
        changes.push((index as i64, json));
    }
    Ok(PreparedHistory {
        replace: before.is_none(),
        changes,
    })
}

fn write_prepared_history(
    db: &Connection,
    table: &str,
    id: &str,
    prepared: &PreparedHistory,
) -> Result<()> {
    if prepared.replace {
        db.execute(&format!("DELETE FROM {table} WHERE session=?1"), [id])?;
    }
    if prepared.changes.is_empty() {
        return Ok(());
    }
    let mut upsert = db.prepare_cached(&format!("INSERT INTO {table} VALUES (?1,?2,?3) ON CONFLICT(session,position) DO UPDATE SET data=excluded.data"))?;
    let mut delete = db.prepare_cached(&format!(
        "DELETE FROM {table} WHERE session=?1 AND position=?2"
    ))?;
    for (index, value) in &prepared.changes {
        if let Some(json) = value {
            upsert.execute(params![id, index, json])?;
        } else {
            delete.execute(params![id, index])?;
        }
    }
    Ok(())
}
/// The new file is visible to readers, but its rename may not survive a crash.
#[derive(Debug)]
pub struct PublishedButNotSynced;
impl std::fmt::Display for PublishedButNotSynced {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("File was replaced, but syncing its directory failed")
    }
}
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("Missing storage parent")?;
    let temporary = parent.join(format!(".{}.tmp", id()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        File::open(parent)
            .and_then(|dir| dir.sync_all())
            .context(PublishedButNotSynced)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incomplete_settings_are_reported_without_replacing_the_file() -> Result<()> {
        let root = tempfile::tempdir()?;
        let store = Store::open(root.path().into())?;
        let (fresh, _, _) = store.load()?;
        let mut catalog = serde_json::to_value(fresh)?;
        catalog["settings"]
            .as_object_mut()
            .unwrap()
            .remove("models");
        let saved = serde_json::to_vec(&catalog)?;
        let path = root.path().join("settings.json");
        fs::write(&path, &saved)?;

        let error = store.load().unwrap_err();
        assert!(format!("{error:#}").contains("missing field `models`"));
        assert_eq!(fs::read(path)?, saved);
        Ok(())
    }

    #[test]
    fn large_history_reopens_in_order_and_does_not_skip_a_malformed_row() -> Result<()> {
        let root = tempfile::tempdir()?;
        let store = Store::open(root.path().into())?;
        let mut session = Session::new(root.path().into(), &Settings::default());
        // Vary row sizes and cross multiple decode batches.
        for i in 1..=96 {
            session.entries.push(Entry::new(
                EntryKind::Notice,
                format!("row {i}: {}", "海".repeat(500 * i)),
            ));
        }
        session
            .input
            .extend((0..10_000).map(serde_json::Value::from));
        store.save_session(&session)?;
        let loaded = store.load_session(&session.id)?;
        assert_eq!(loaded.entries, session.entries);
        assert_eq!(loaded.input, session.input);
        let db = store.db.foreground();
        db.execute(
            "UPDATE entries SET data='{' WHERE session=?1 AND position=90",
            [&session.id],
        )?;
        drop(db);
        assert!(store.load_session(&session.id).is_err());
        Ok(())
    }

    #[test]
    fn cold_load_sees_committed_history_while_store_writer_is_busy() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path().into()).unwrap();
        let mut session = Session::new(root.path().into(), &Settings::default());
        session.accept("committed".into());
        store.save_session(&session).unwrap();
        store.save_project_note(root.path(), "saved note").unwrap();
        store
            .save_new_draft(&NewSessionDraft {
                project: Some(root.path().into()),
                message: "saved draft".into(),
                attachments: vec![],
            })
            .unwrap();

        std::thread::scope(|scope| {
            let mut db = store.db.foreground();
            let writer = db.transaction().unwrap();
            writer
                .execute("DELETE FROM entries WHERE session=?1", [&session.id])
                .unwrap();
            let (read, result) = std::sync::mpsc::channel();
            let (store, id, project) = (&store, &session.id, root.path());
            scope.spawn(move || {
                let snapshot = (|| -> Result<Session> {
                    assert!(store.contains_session(id)?);
                    assert_eq!(store.activity_summary()?.tokens[0].total(), 0);
                    assert_eq!(store.load_project_note(project)?, "saved note");
                    assert_eq!(store.load_new_draft()?.message, "saved draft");
                    store.load_session(id)
                })();
                let _ = read.send(snapshot);
            });
            // Release the writer on failure too: a regression should fail, not deadlock.
            let snapshot = result.recv();
            writer.rollback().unwrap();
            drop(db);
            assert_eq!(
                snapshot
                    .expect("read before writer release")
                    .unwrap()
                    .entries[0]
                    .text,
                "committed"
            );
        });
    }

    #[test]
    fn default_looking_titles_do_not_erase_manual_or_first_message_names() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().into()).unwrap();
        for manual in [false, true] {
            let mut session = Session::new(dir.path().into(), &Settings::default());
            if manual {
                session.rename("New session".into());
            } else {
                session.accept("New session".into());
            }
            store.save_session(&session).unwrap();
            let mut restored = store.load_session(&session.id).unwrap();
            assert!(!restored.needs_title());
            restored.accept("This must not rename the conversation".into());
            assert_eq!(restored.title, "New session");
        }
    }

    #[test]
    fn image_submissions_survive_reopen_and_project_only_at_provider_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(3, 2, image::Rgba([13, 170, 82, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let image = crate::media::MediaStore::new(dir.path().join("attachments"))
            .image(png.get_ref())
            .unwrap();
        let message = UserMessage {
            skills: vec![],
            tagged_files: vec![],
            text: String::new(),
            attachments: vec![crate::chat_attachment::ChatAttachment::Image(image.clone())],
        };
        assert!(!message.is_empty());
        let mut session = Session::new(dir.path().into(), &Settings::default());
        session.draft_attachments = message.attachments.clone();
        session.accept_submission_at(
            "image-only".into(),
            message.clone(),
            false,
            1_750_000_123,
            None,
        );
        assert_eq!(session.title, "Attachment message");
        assert!(session.draft_attachments.is_empty());
        session.accept_submission(
            "steering".into(),
            UserMessage {
                skills: vec![],
                tagged_files: vec![],
                text: "Compare this image".into(),
                attachments: vec![crate::chat_attachment::ChatAttachment::Image(image.clone())],
            },
            true,
        );
        let id = session.id.clone();
        {
            let store = Store::open(dir.path().join("state")).unwrap();
            store.save_session(&session).unwrap();
        }
        let store = Store::open(dir.path().join("state")).unwrap();
        let mut saved = store.load_session(&id).unwrap();
        assert_eq!(saved.pending_submissions, ["image-only", "steering"]);
        assert!(
            matches!(&saved.entries[0].kind, EntryKind::User { attachments, steering: false, sent_at: 1_750_000_123, .. } if attachments == &vec![crate::chat_attachment::ChatAttachment::Image(image.clone())])
        );
        assert!(matches!(
            saved.entries[1].kind,
            EntryKind::User { steering: true, .. }
        ));
        saved.consume_pending();
        assert!(saved.pending_submissions.is_empty());
        assert!(matches!(
            saved.entries[1].kind,
            EntryKind::User {
                steering: false,
                ..
            }
        ));
        store.save_changes(Some(&session), &saved).unwrap();
        assert!(matches!(
            store.load_session(&id).unwrap().entries[1].kind,
            EntryKind::User {
                steering: false,
                ..
            }
        ));
        assert_eq!(saved.input.len(), 2);
        assert_eq!(saved.input[1]["content"][0]["text"], "Compare this image");
        assert_eq!(
            crate::media::recent(saved.input.iter().cloned(), 1).unwrap(),
            vec![image]
        );
        let mut wire = serde_json::json!(saved.input.iter().collect::<Vec<_>>());
        assert!(!wire.to_string().contains("data:image/"));
        crate::media::project(&mut wire, false).unwrap();
        assert_eq!(wire[0]["content"][1]["type"], "input_image");
        assert!(
            wire[0]["content"][1]["image_url"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
        assert_eq!(saved.input[0]["content"][1]["type"], "orbit_media");
    }

    #[test]
    fn cumulative_usage_survives_reopen_without_replacing_current_context_usage() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = Session::new(dir.path().into(), &Settings::default());
        for (input, output, cached) in [(1201, 17, 1000), (2345, 43, 2200)] {
            session.usage.record_response(Usage {
                input,
                output,
                cached,
                ..Default::default()
            });
        }
        {
            let store = Store::open(dir.path().into()).unwrap();
            store.save_session(&session).unwrap();
        }
        let store = Store::open(dir.path().into()).unwrap();
        let mut restored = store.load_session(&session.id).unwrap();
        assert_eq!(restored.usage.total_input, 3546);
        assert_eq!(restored.usage.total_output, 60);
        assert_eq!(restored.usage.total_cached, 3200);
        assert_eq!(restored.usage.input, 2345);
        assert_eq!(restored.usage.cached, 2200);
        // Compaction resets the context estimate, not session-wide totals.
        restored.usage.input = 0;
        restored.usage.record_response(Usage {
            input: 100,
            output: 9,
            cached: 0,
            ..Default::default()
        });
        assert_eq!(restored.usage.total_input, 3646);
        assert_eq!(restored.usage.total_output, 69);
        assert_eq!(restored.usage.total_cached, 3200);
        assert_eq!(restored.usage.cached, 0);
    }

    #[test]
    fn model_capabilities_and_catalog_refresh_preserve_current_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().into()).unwrap();
        let mut catalog = Catalog::default();
        for (index, model) in MODELS.iter().enumerate() {
            let preferences = catalog.settings.models.get_mut(model.id).unwrap();
            preferences.effort = model.efforts.last().unwrap().to_string();
            preferences.fast = index % 2 == 0;
        }
        catalog.settings.validate().unwrap();
        let mut expected = catalog.settings.models.clone();
        for model in MODELS {
            let unsupported = MODELS
                .iter()
                .flat_map(|other| other.efforts.iter().copied())
                .filter(|effort| !model.efforts.contains(effort))
                .chain(std::iter::once("unsupported-fixture-effort"));
            for effort in unsupported {
                catalog.settings.models.get_mut(model.id).unwrap().effort = effort.into();
                assert!(
                    catalog.settings.validate().is_err(),
                    "{} accepted {effort}",
                    model.id
                );
            }
            catalog.settings.models.get_mut(model.id).unwrap().effort =
                expected[model.id].effort.clone();
        }
        // Reproduce the November 2026 refresh: both older families are retired,
        // while Luna's customized preferences must survive.
        for (retired, replacement) in [
            ("gpt-6-astra", crate::models::ASTRA.id),
            ("gpt-6.1-sol", crate::models::SOL.id),
        ] {
            catalog.settings.models.remove(replacement);
            expected.insert(
                replacement.into(),
                ModelDefaults::for_model(model(replacement).unwrap()),
            );
            catalog.settings.models.insert(
                retired.into(),
                ModelDefaults {
                    effort: "max".into(),
                    fast: true,
                },
            );
        }
        catalog
            .settings
            .models
            .get_mut(crate::models::TERRA.id)
            .unwrap()
            .effort = "retired-effort".into();
        let subagent = catalog
            .settings
            .subagents
            .get_mut(&Profile::ALL[0])
            .unwrap();
        subagent.effort = "retired-effort".into();
        expected.get_mut(crate::models::TERRA.id).unwrap().effort =
            ModelDefaults::for_model(&crate::models::TERRA).effort;
        catalog.settings.model = "gpt-6.1-sol".into();
        catalog.settings.context_limit = 128_000;
        catalog.settings.images.model = "gpt-image-2.5-sunburst".into();
        // Simulate settings saved by a previous catalog; normal writes reject retired IDs.
        store.write("settings.json", &catalog).unwrap();
        let (loaded, _, _) = store.load().unwrap();
        assert_eq!(loaded.settings.model, DEFAULT_MODEL);
        assert_eq!(loaded.settings.models, expected);
        assert_eq!(loaded.settings.context_limit, 128_000);
        assert_eq!(loaded.settings.images.model, "gpt-image-2.5-sunburst");
        loaded.settings.validate().unwrap();
    }

    #[test]
    fn shared_draft_survives_reopen_and_is_consumed_atomically_with_first_message() {
        let dir = tempfile::tempdir().unwrap();
        let draft = NewSessionDraft {
            attachments: vec![],
            project: Some(dir.path().join("second-project")),
            message: "First message λ\nWith another line".into(),
        };
        {
            let store = Store::open(dir.path().into()).unwrap();
            store.save_new_draft(&draft).unwrap();
            assert!(store.load().unwrap().1.is_empty());
        }
        let store = Store::open(dir.path().into()).unwrap();
        assert_eq!(store.load_new_draft().unwrap(), draft);
        let mut session = Session::new(draft.project.clone().unwrap(), &Settings::default());
        session.accept_submission(
            "first-submission".into(),
            draft.message.clone().into(),
            false,
        );
        // Failure consuming the draft must also roll back the new session.
        let db = Connection::open(dir.path().join("sessions.sqlite3")).unwrap();
        crate::test_support::sqlite::fail_writes(
            &db,
            "new_session_draft",
            "fixture consume failure",
        );
        assert!(store.commit_new_session(&session).is_err());
        assert!(store.load().unwrap().1.is_empty());
        assert_eq!(store.load_new_draft().unwrap(), draft);
        crate::test_support::sqlite::allow_writes(&db, "new_session_draft");
        store.commit_new_session(&session).unwrap();
        drop(db);
        drop(store);
        let store = Store::open(dir.path().into()).unwrap();
        assert_eq!(store.load_new_draft().unwrap(), NewSessionDraft::default());
        let saved = store.load_session(&session.id).unwrap();
        assert_eq!(saved.entries.len(), 1);
        assert_eq!(saved.entries[0].id, "first-submission");
        assert_eq!(saved.entries[0].text, draft.message);
    }

    #[test]
    fn incremental_save_only_changes_touched_rows_and_is_atomic() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().into()).unwrap();
        let mut session = Session::new(dir.path().into(), &Settings::default());
        for text in ["first", "middle", "last"] {
            session
                .entries
                .push(Entry::new(EntryKind::Reply { final_at: None }, text));
        }
        session.input = vec![serde_json::json!({"role":"user","content":"context"})].into();
        store.save_session(&session).unwrap();
        let before = session.clone();
        let db = Connection::open(store.root().join("sessions.sqlite3")).unwrap();
        for (operation, row) in [("INSERT", "NEW"), ("UPDATE", "OLD"), ("DELETE", "OLD")] {
            db.execute_batch(&format!("CREATE TRIGGER protect_history_{operation} BEFORE {operation} ON entries WHEN {row}.position != 1 BEGIN SELECT RAISE(FAIL,'unchanged entry rewritten'); END;")).unwrap();
        }
        crate::test_support::sqlite::fail_writes(&db, "context", "unchanged context rewritten");
        session.entries[1].text = "edited middle".into();
        session.draft = "draft only metadata".into();
        store.save_changes(Some(&before), &session).unwrap();
        assert_eq!(
            store.load_session(&session.id).unwrap().entries[1].text,
            "edited middle"
        );
        let before = session.clone();
        session.entries[0].text = "must roll back".into();
        session.title = "must also roll back".into();
        assert!(store.save_changes(Some(&before), &session).is_err());
        let restored = store.load_session(&session.id).unwrap();
        assert_eq!(restored.entries[0].text, "first");
        assert_eq!(restored.title, before.title);
        assert_eq!(
            before.entries[0].text, "first",
            "snapshots must remain immutable"
        );
    }
    #[test]
    fn late_notification_remains_valid_after_originating_call_is_compacted() {
        let mut session = Session::new(std::env::temp_dir(), &Settings::default());
        session.input =
            vec![serde_json::json!({"type":"compaction","encrypted_content":"opaque"})].into();
        session.pending_tool_outputs.push(serde_json::json!({"type":"custom_tool_call_output","call_id":"old-cell","output":"build finished"}));
        session.consume_pending();
        assert_eq!(session.input[1]["role"], "user");
        assert!(
            session.input[1]["content"]
                .as_str()
                .unwrap()
                .contains("build finished")
        );
        assert!(session.pending_tool_outputs.is_empty());
    }
    #[test]
    fn second_writer_is_rejected_until_the_first_store_closes() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().into()).unwrap();
        assert!(Store::open(dir.path().into()).is_err());
        let clone = store.clone();
        drop(store);
        assert!(Store::open(dir.path().into()).is_err());
        drop(clone);
        assert!(Store::open(dir.path().into()).is_ok());
    }
    #[test]
    fn roundtrip_compacted_context_and_preserved_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("orbit")).unwrap();
        let mut s = Session::new(dir.path().into(), &Settings::default());
        s.accept("Fix the odd-sized buffer".into());
        s.consume_pending();
        s.input =
            vec![serde_json::json!({"type":"compaction","encrypted_content":"opaque"})].into();
        store.save_session(&s).unwrap();
        store.save_catalog(&Catalog::default()).unwrap();
        let (_, restored, _) = store.load().unwrap();
        assert_eq!(
            store.load_session(&restored[0].id).unwrap().entries[0].text,
            "Fix the odd-sized buffer"
        );
        assert_eq!(
            store.load_session(&restored[0].id).unwrap().input[0]["encrypted_content"],
            "opaque"
        );
        assert_eq!(
            fs::metadata(store.root().join("settings.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}
