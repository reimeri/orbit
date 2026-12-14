//! A display-only projection. Source entries, parent links and full text stay intact.
use orbit_core::{
    history::History,
    shell::CommandStatus,
    store::{Entry, EntryKind},
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ops::Range,
};

pub const ENTRY_SPACING: f32 = 8.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    Entry,
    Activity,
    Execution,
    Thinking,
    Working,
}

/// One machine word per key in the transcript's order and position indexes.
/// Source indices address actual entries; three low bits distinguish their rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Row(usize);
impl Role {
    pub fn at(self, source: usize) -> Row {
        Row((source << 3) | self as usize)
    }
}
impl Row {
    pub fn source(self) -> usize {
        self.0 >> 3
    }
    pub fn role(self) -> Role {
        use Role::*;
        [Entry, Activity, Execution, Thinking, Working][self.0 & 7]
    }
    pub fn entry(self) -> Option<usize> {
        (self.role() == Role::Entry).then(|| self.source())
    }
    pub fn spacing(self, entries: &History<Entry>) -> f32 {
        match self.role() {
            Role::Entry if !is_activity(&entries[self.source()]) => ENTRY_SPACING,
            Role::Activity | Role::Working => 6.,
            _ => 2.,
        }
    }
    pub fn estimate(
        self,
        entries: &History<Entry>,
        font_size: f32,
        width: f32,
        expanded_prompt: bool,
    ) -> f32 {
        match self.role() {
            Role::Entry if !is_activity(&entries[self.source()]) => {
                let text = &entries[self.source()].text;
                // Coarse wrapping and hard breaks are enough to avoid mounting
                // screens of unrelated prose. Bound work even for a growing reply.
                let columns = (width / (font_size * 0.5)).max(1.);
                let (sample, rest) = text.as_bytes().split_at(text.len().min(4096));
                let lines = sample
                    .split(|&b| b == b'\n')
                    .map(|line| (line.len() as f32 / columns).ceil().max(1.))
                    .sum::<f32>()
                    + rest.len() as f32 / columns;
                let lines = if !expanded_prompt
                    && matches!(entries[self.source()].kind, EntryKind::User { .. })
                {
                    lines.min(crate::message_window::PROMPT_PREVIEW_LINES as f32 + 1.)
                } else {
                    lines
                };
                let line = iced::widget::text::LineHeight::default()
                    .to_absolute(font_size.into())
                    .0;
                (line * lines).max(120.)
            }
            _ => 30.,
        }
    }
}

#[derive(Default, Debug)]
pub struct Summary {
    pub tools: usize,
    pub completed: usize,
    pub running: usize,
    pub failed: usize,
    pub reviews: usize,
    pub explores: usize,
    pub current: String,
    pub thinking: String,
}
impl Summary {
    pub fn show_failures(&self) -> bool {
        self.tools > 10 && self.failed > self.tools / 2
    }

    pub fn progress(&self) -> String {
        match (self.completed, self.running) {
            (0, running) => format!("{running} running"),
            (completed, 0) => format!("{completed} completed"),
            (completed, running) => format!("{completed} completed · {running} running"),
        }
    }

    pub fn label(&self, active: bool) -> String {
        let mut parts = Vec::new();
        if self.running > 0 || active {
            parts.push(if !self.current.is_empty() {
                self.current.clone()
            } else if !self.thinking.is_empty() {
                self.thinking.clone()
            } else {
                "Working".into()
            });
        } else if self.tools > 0 {
            parts.push(format!(
                "{} tool call{}",
                self.tools,
                if self.tools == 1 { "" } else { "s" }
            ));
        } else if !self.thinking.is_empty() {
            parts.push(self.thinking.clone());
        } else {
            parts.push("Activity".into());
        }
        if self.reviews > 0 {
            parts.push(format!("{} review", self.reviews));
        }
        if self.explores > 0 {
            parts.push(format!("{} explore", self.explores));
        }
        parts.join(" · ")
    }
}
pub struct Block {
    pub range: Range<usize>,
    pub summary: Option<Summary>,
    pub folded: HashSet<usize>,
    pub thinking: BTreeMap<usize, (Range<usize>, String)>,
}
#[derive(Default)]
pub struct Projection {
    source: History<Entry>,
    /// Chronological prompt ordinals map directly to stable source rows.
    pub prompts: Vec<usize>,
    pub blocks: BTreeMap<usize, Block>,
    children: HashMap<String, usize>,
    cells: HashMap<String, String>,
}
/// Command state wins over invocation completion: a yielded tool can still be running.
pub fn tool_status(complete: bool, failed: bool, command: Option<CommandStatus>) -> CommandStatus {
    command.unwrap_or(if failed {
        CommandStatus::Failed
    } else if complete {
        CommandStatus::Succeeded
    } else {
        CommandStatus::Running
    })
}
pub fn is_activity(entry: &Entry) -> bool {
    matches!(entry.kind, EntryKind::Tool { .. } | EntryKind::Reasoning)
        || subagent_notice(entry).is_some()
}
pub fn subagent_notice(entry: &Entry) -> Option<&str> {
    matches!(entry.kind, EntryKind::Notice)
        .then(|| entry.id.strip_prefix("subagent-"))
        .flatten()
}
fn wrapper(entry: &Entry) -> bool {
    matches!(&entry.kind, EntryKind::Tool { name, parent: None, .. } if matches!(name.as_str(), "exec" | "wait"))
}
impl Projection {
    /// Re-project only the changed tail, including an earlier parent if its first
    /// nested call arrives after a yield.
    pub fn sync(&mut self, entries: &History<Entry>) -> Option<usize> {
        let mut first = None;
        for (i, next) in self.source.changes(entries) {
            if i < self.source.len()
                && let EntryKind::Tool {
                    name,
                    cell_id: Some(cell),
                    ..
                } = &self.source[i].kind
                && name == "exec"
            {
                self.cells.remove(cell);
            }
            if let Some(Entry {
                id,
                kind:
                    EntryKind::Tool {
                        name,
                        cell_id: Some(cell),
                        ..
                    },
                ..
            }) = next
                && name == "exec"
            {
                self.cells.insert(cell.clone(), id.clone());
            }
            first = Some(first.map_or(i, |start: usize| start.min(i)));
            let parent = |e: &Entry| match &e.kind {
                EntryKind::Tool { parent, .. } => parent.clone(),
                _ => None,
            };
            let old_parent = (i < self.source.len())
                .then(|| parent(&self.source[i]))
                .flatten();
            let new_parent = next.and_then(parent);
            if old_parent != new_parent {
                for (p, add) in [(old_parent, false), (new_parent, true)] {
                    if let Some(p) = p {
                        let count = self.children.entry(p.clone()).or_default();
                        if add {
                            *count += 1;
                        } else {
                            *count -= 1;
                        }
                        if let Some(index) = entries.index_of(&p) {
                            first = Some(first.unwrap().min(index));
                        }
                    }
                }
            }
        }
        let first = first?;
        let start = self
            .blocks
            .range(..=first)
            .next_back()
            .map_or(first, |(&i, b)| {
                if first < b.range.end || b.summary.is_some() && first == b.range.end {
                    i
                } else {
                    first
                }
            });
        self.blocks.split_off(&start);
        self.prompts
            .truncate(self.prompts.partition_point(|&i| i < start));
        let mut index = start;
        while index < entries.len() {
            let begin = index;
            let entry = &entries[index];
            if matches!(entry.kind, EntryKind::User { .. }) {
                self.prompts.push(index);
            }
            let activity = is_activity(entry);
            index += 1;
            if activity {
                while index < entries.len() && is_activity(&entries[index]) {
                    index += 1;
                }
            }
            let mut block = Block {
                range: begin..index,
                summary: activity.then(Summary::default),
                folded: HashSet::new(),
                thinking: BTreeMap::new(),
            };
            if let Some(summary) = &mut block.summary {
                let mut i = begin;
                while i < index {
                    let entry = &entries[i];
                    match &entry.kind {
                        EntryKind::Reasoning => {
                            let head = i;
                            let mut group_preview = String::new();
                            while i < index && matches!(entries[i].kind, EntryKind::Reasoning) {
                                let preview = reasoning_preview(&entries[i].text);
                                if !preview.is_empty() {
                                    group_preview = preview.clone();
                                    summary.thinking = preview;
                                }
                                i += 1;
                            }
                            if group_preview.is_empty() {
                                group_preview = "Thinking".into();
                            }
                            block.thinking.insert(head, (head..i, group_preview));
                            continue;
                        }
                        EntryKind::Tool {
                            name,
                            input,
                            complete,
                            failed,
                            command_status,
                            ..
                        } => {
                            let status = tool_status(*complete, *failed, *command_status);
                            let nested = self.wrapper_has_children(entry);
                            if nested {
                                if !*failed && status == CommandStatus::Succeeded {
                                    block.folded.insert(i);
                                }
                            } else {
                                summary.tools += 1;
                                if status != CommandStatus::Running {
                                    summary.completed += 1;
                                } else {
                                    summary.running += 1;
                                }
                                if matches!(
                                    status,
                                    CommandStatus::Failed | CommandStatus::Interrupted
                                ) {
                                    summary.failed += 1;
                                }
                                if name == "spawn_subagent"
                                    && let Ok(input) =
                                        serde_json::from_str::<serde_json::Value>(input)
                                {
                                    match input["type"].as_str() {
                                        Some("review") => summary.reviews += 1,
                                        Some("explore") => summary.explores += 1,
                                        _ => {}
                                    }
                                }
                            }
                            if status == CommandStatus::Running
                                && (!nested || summary.current.is_empty())
                            {
                                summary.current = if wrapper(entry) {
                                    tool_name(name).into()
                                } else {
                                    let preview = tool_preview(name, input);
                                    if preview.is_empty() {
                                        tool_name(name).into()
                                    } else if name == "exec_command" {
                                        preview
                                    } else {
                                        format!("{} · {preview}", tool_name(name))
                                    }
                                };
                            }
                        }
                        EntryKind::Notice if summary.thinking.is_empty() => {
                            summary.thinking = "Subagent update".into();
                        }
                        _ => {}
                    }
                    i += 1;
                }
            }
            self.blocks.insert(begin, block);
        }
        self.source = entries.clone();
        Some(start)
    }
    fn wrapper_has_children(&self, entry: &Entry) -> bool {
        if !wrapper(entry) {
            return false;
        }
        let EntryKind::Tool { name, input, .. } = &entry.kind else {
            unreachable!()
        };
        let execution = if name == "wait" {
            let Ok(input) = serde_json::from_str::<serde_json::Value>(input) else {
                return false;
            };
            let Some(parent) = input["cell_id"]
                .as_str()
                .and_then(|cell| self.cells.get(cell))
            else {
                return false;
            };
            parent
        } else {
            &entry.id
        };
        self.children.get(execution).copied().unwrap_or(0) > 0
    }
    pub fn block(&self, source: usize) -> &Block {
        self.blocks
            .range(..=source)
            .next_back()
            .expect("projected source")
            .1
    }
    pub fn rows(
        &self,
        start: usize,
        groups: &HashSet<String>,
        execution: &HashSet<String>,
        expanded: &HashSet<String>,
    ) -> Vec<Row> {
        let mut rows = Vec::new();
        for (&head, block) in self.blocks.range(start..) {
            if block.summary.is_none() {
                rows.push(Role::Entry.at(head));
                continue;
            }
            rows.push(Role::Activity.at(head));
            let id = &self.source[head].id;
            if !groups.contains(id) {
                continue;
            }
            if !block.folded.is_empty() {
                rows.push(Role::Execution.at(head));
            }
            let mut i = head;
            while i < block.range.end {
                let entry = &self.source[i];
                if let Some((range, _)) = block.thinking.get(&i) {
                    rows.push(Role::Thinking.at(i));
                    if expanded.contains(&entry.id) {
                        for index in range.clone() {
                            rows.push(Role::Entry.at(index));
                        }
                    }
                    i = range.end;
                    continue;
                }
                if !block.folded.contains(&i) || execution.contains(id) {
                    rows.push(Role::Entry.at(i));
                }
                i += 1;
            }
        }
        rows
    }
}

pub fn tool_name(name: &str) -> &str {
    match name {
        "exec" => "Code execution",
        "wait" => "Wait for code",
        _ => name,
    }
}
pub fn reasoning_preview(text: &str) -> String {
    // A provider can stream multiple summary sections into one reasoning item.
    // Prefer its latest complete heading, not a generated paraphrase.
    let mut heading = None;
    let mut fence: Option<(u8, usize)> = None;
    for line in text.lines().map(str::trim) {
        if let Some(&first) = line.as_bytes().first()
            && (first == b'`' || first == b'~')
        {
            let run = line.bytes().take_while(|&b| b == first).count();
            if run >= 3 {
                match fence {
                    None => {
                        // CommonMark info strings on backtick fences cannot contain backticks.
                        if first == b'~' || !line[run..].contains('`') {
                            fence = Some((first, run));
                            continue;
                        }
                    }
                    Some((ch, len))
                        if ch == first && run >= len && line[run..].trim().is_empty() =>
                    {
                        fence = None;
                        continue;
                    }
                    Some(_) => continue,
                }
            }
        }
        if fence.is_some() {
            continue;
        }
        let hashes = line.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes)
            && let Some(rest) = line[hashes..].strip_prefix(|c: char| c.is_whitespace())
        {
            let trimmed = rest.trim();
            // CommonMark strips closing '#' only when preceded by whitespace.
            let stripped = trimmed.trim_end_matches('#');
            let title = if stripped.len() < trimmed.len()
                && (stripped.is_empty() || stripped.ends_with(char::is_whitespace))
            {
                stripped.trim()
            } else {
                trimmed
            };
            if !title.is_empty() {
                heading = Some(title);
            }
        } else if let Some(title) = line.strip_prefix("**").and_then(|s| s.strip_suffix("**"))
            && !title.trim().is_empty()
            && !title.contains("**")
        {
            heading = Some(title.trim());
        }
    }
    heading
        .unwrap_or_else(|| {
            text.lines()
                .find(|line| !line.trim().is_empty())
                .unwrap_or("")
                .trim()
        })
        .chars()
        .take(240)
        .collect()
}
pub fn tool_preview(name: &str, input: &str) -> String {
    if name == "wait_subagent" {
        return String::new();
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(input) else {
        return input
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .chars()
            .take(500)
            .collect();
    };
    let string = |key: &str| value[key].as_str().unwrap_or("");
    let preview = match name {
        "exec_command" => string("cmd").to_owned(),
        "write_stdin" => {
            let session = &value["session_id"];
            if string("chars").is_empty() {
                format!("session {session} · poll output")
            } else {
                format!("session {session} · input {:?}", string("chars"))
            }
        }
        "spawn_subagent" => format!(
            "{} · {}",
            string("type"),
            value["title"].as_str().unwrap_or_else(|| string("task"))
        ),
        "view_image" => string("path").to_owned(),
        "image_gen__imagegen" => string("prompt").to_owned(),
        _ => value.to_string(),
    };
    preview.chars().take(500).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn entry(id: &str, kind: EntryKind, text: &str) -> Entry {
        Entry {
            id: id.into(),
            kind,
            text: text.into(),
        }
    }
    fn tool(id: &str, name: &str, parent: Option<&str>, complete: bool, failed: bool) -> Entry {
        entry(
            id,
            EntryKind::Tool {
                name: name.into(),
                input: r#"{"cmd":"cargo test -p core"}"#.into(),
                output: String::new(),
                complete,
                failed,
                command_status: None,
                cell_id: None,
                parent: parent.map(str::to_owned),
                media: vec![],
                web: None,
            },
            "",
        )
    }
    fn rows(p: &Projection, groups: &[&str], execution: &[&str], expanded: &[&str]) -> Vec<Row> {
        let set = |values: &[&str]| values.iter().map(|s| s.to_string()).collect();
        p.rows(0, &set(groups), &set(execution), &set(expanded))
    }
    #[test]
    fn flattening_preserves_boundaries_failures_reasoning_and_execution_details() {
        let source: History<_> = vec![
            entry(
                "user",
                EntryKind::User {
                    questionnaire: None,
                    skill_links: vec![],
                    skills: vec![],
                    tagged_files: vec![],
                    attachments: vec![],
                    sent_at: 1_750_000_123,
                    steering: false,
                },
                "Inspect it",
            ),
            entry(
                "r1",
                EntryKind::Reasoning,
                "**Inspecting configuration**\nFull first body",
            ),
            entry(
                "r2",
                EntryKind::Reasoning,
                "## Checking λ cancellation\nFull second body",
            ),
            tool("outer", "exec", None, true, false),
            tool("child", "exec_command", Some("outer"), true, false),
            tool("broken", "exec", None, true, true),
            tool("child2", "exec_command", Some("broken"), true, false),
            entry("subagent-run", EntryKind::Notice, "Full harness notice"),
            entry("notice", EntryKind::Notice, "Storage failed; retry saving"),
            tool("pure", "exec", None, true, false),
            entry("answer", EntryKind::Reply { final_at: None }, "Done"),
        ]
        .into();
        let mut p = Projection::default();
        p.sync(&source);
        assert_eq!(
            rows(&p, &[], &[], &[]),
            vec![
                Role::Entry.at(0),
                Role::Activity.at(1),
                Role::Entry.at(8),
                Role::Activity.at(9),
                Role::Entry.at(10)
            ]
        );
        assert_eq!(
            rows(&p, &["r1", "pure"], &[], &["r1"]),
            vec![
                Role::Entry.at(0),
                Role::Activity.at(1),
                Role::Execution.at(1),
                Role::Thinking.at(1),
                Role::Entry.at(1),
                Role::Entry.at(2),
                Role::Entry.at(4),
                Role::Entry.at(5),
                Role::Entry.at(6),
                Role::Entry.at(7),
                Role::Entry.at(8),
                Role::Activity.at(9),
                Role::Entry.at(9),
                Role::Entry.at(10)
            ]
        );
        let raw = rows(&p, &["r1"], &["r1"], &[]);
        assert!(raw.contains(&Role::Entry.at(3)));
        assert_eq!(
            raw.iter().filter(|r| **r == Role::Entry.at(5)).count(),
            1,
            "failed wrapper is not duplicated in execution details"
        );
        let summary = p.block(1).summary.as_ref().unwrap();
        assert_eq!(
            (summary.tools, summary.completed, summary.failed),
            (2, 2, 0)
        );
        assert!(!summary.show_failures());
        assert_eq!(summary.thinking, "Checking λ cancellation");
        assert_eq!(
            p.source[1].text,
            "**Inspecting configuration**\nFull first body"
        );
    }
    #[test]
    fn group_labels_count_subagents_by_explicit_profile() {
        let source: History<_> = ["explore", "review", "explore"]
            .into_iter()
            .enumerate()
            .map(|(i, profile)| {
                let mut entry = tool(&format!("spawn-{i}"), "spawn_subagent", None, true, false);
                if let EntryKind::Tool { input, .. } = &mut entry.kind {
                    *input = serde_json::json!({
                        "type": profile,
                        "title": "Inspect implementation",
                        "task": "Inspect the relevant code"
                    })
                    .to_string();
                }
                entry
            })
            .collect::<Vec<_>>()
            .into();
        let mut projection = Projection::default();
        projection.sync(&source);
        let summary = projection.block(0).summary.as_ref().unwrap();
        assert_eq!(
            (summary.tools, summary.reviews, summary.explores),
            (3, 1, 2)
        );
    }

    #[test]
    fn command_lifecycle_reprojects_completed_invocations() {
        let mut source: History<_> =
            vec![tool("command", "exec_command", Some("outer"), true, false)].into();
        let mut projection = Projection::default();
        for (status, counts) in [
            (CommandStatus::Running, (0, 1, 0)),
            (CommandStatus::Succeeded, (1, 0, 0)),
            (CommandStatus::Failed, (1, 0, 1)),
        ] {
            if let EntryKind::Tool { command_status, .. } = &mut source[0].kind {
                *command_status = Some(status);
            }
            assert_eq!(projection.sync(&source), Some(0));
            let summary = projection.block(0).summary.as_ref().unwrap();
            assert_eq!((summary.completed, summary.running, summary.failed), counts);
            if status == CommandStatus::Running {
                assert_eq!(summary.label(false), "cargo test -p core");
            }
        }
    }

    #[test]
    fn yielded_children_reproject_their_parent_without_changing_group_identity() {
        let mut source: History<_> = vec![
            tool("outer", "exec", None, false, false),
            entry(
                "prose",
                EntryKind::Reply { final_at: None },
                "I will check both",
            ),
            tool("a", "exec_command", Some("outer"), false, false),
            tool("b", "exec_command", Some("outer"), false, false),
        ]
        .into();
        let mut p = Projection::default();
        p.sync(&source);
        let summary = p.block(2).summary.as_ref().unwrap();
        assert_eq!(summary.running, 2);
        if let EntryKind::Tool {
            complete, failed, ..
        } = &mut source[2].kind
        {
            *complete = true;
            *failed = true;
        }
        assert_eq!(p.sync(&source), Some(2));
        let summary = p.block(2).summary.as_ref().unwrap();
        assert_eq!(
            (summary.completed, summary.running, summary.failed),
            (1, 1, 1)
        );
        assert!(p.sync(&source).is_none());
        source.push(entry("reason", EntryKind::Reasoning, "**Next step**"));
        assert_eq!(p.sync(&source), Some(2));
        assert_eq!(
            rows(&p, &[], &[], &[]),
            vec![
                Role::Activity.at(0),
                Role::Entry.at(1),
                Role::Activity.at(2)
            ]
        );
        assert_eq!(
            p.block(0).summary.as_ref().unwrap().tools,
            0,
            "children in another block still account for their wrapper"
        );
    }
    #[test]
    fn live_wrapper_stays_reachable_across_yield_and_recedes_only_on_success() {
        let mut source: History<_> = vec![
            tool("outer", "exec", None, false, false),
            tool("child", "exec_command", Some("outer"), true, false),
        ]
        .into();
        let mut p = Projection::default();
        for (yielded, status, visible) in [
            (false, CommandStatus::Running, true),
            (true, CommandStatus::Running, true),
            (true, CommandStatus::Interrupted, true),
            (true, CommandStatus::Succeeded, false),
        ] {
            let EntryKind::Tool {
                complete,
                command_status,
                ..
            } = &mut source[0].kind
            else {
                unreachable!()
            };
            *complete = yielded;
            *command_status = Some(status);
            p.sync(&source);
            let group = rows(&p, &["outer"], &[], &[]);
            assert_eq!(group.contains(&Role::Entry.at(0)), visible);
            assert_eq!(group.contains(&Role::Execution.at(0)), !visible);
            assert!(rows(&p, &["outer"], &["outer"], &[]).contains(&Role::Entry.at(0)));
        }
    }
    #[test]
    fn waits_follow_the_originating_execution_but_failures_and_pure_code_stay_visible() {
        let mut source: History<_> = vec![
            tool("outer", "exec", None, true, false),
            tool("child", "exec_command", Some("outer"), true, false),
            entry(
                "prose",
                EntryKind::Reply { final_at: None },
                "Waiting for more output",
            ),
            tool("wait1", "wait", None, true, false),
            tool("wait2", "wait", None, true, true),
            tool("pure", "exec", None, true, false),
            tool("pure-wait", "wait", None, true, false),
        ]
        .into();
        for (i, cell) in [(0, "nested-cell"), (5, "pure-cell")] {
            if let EntryKind::Tool { cell_id, .. } = &mut source[i].kind {
                *cell_id = Some(cell.into());
            }
        }
        for (i, cell) in [(3, "nested-cell"), (4, "nested-cell"), (6, "pure-cell")] {
            if let EntryKind::Tool { input, .. } = &mut source[i].kind {
                *input = serde_json::json!({"cell_id":cell}).to_string();
            }
        }
        let mut p = Projection::default();
        p.sync(&source);
        let primary = rows(&p, &["outer", "wait1"], &[], &[]);
        assert!(
            !primary.contains(&Role::Entry.at(3)),
            "successful wait is only execution detail"
        );
        assert!(
            primary.contains(&Role::Entry.at(4)),
            "failed wait remains visible"
        );
        assert!(
            primary.contains(&Role::Entry.at(5)) && primary.contains(&Role::Entry.at(6)),
            "pure JS and its observations remain inspectable"
        );
        assert!(rows(&p, &["wait1"], &["wait1"], &[]).contains(&Role::Entry.at(3)));
        assert_eq!(p.block(3).summary.as_ref().unwrap().tools, 2);
        assert_eq!(p.block(3).summary.as_ref().unwrap().failed, 0);
    }

    #[test]
    fn previews_use_inputs_not_javascript_wrappers_or_generated_paraphrases() {
        assert_eq!(
            tool_preview(
                "exec_command",
                r#"{"cmd":"printf 'λ'\ncargo test --locked","yield_time_ms":10}"#
            ),
            "printf 'λ'\ncargo test --locked"
        );
        assert_eq!(tool_preview("exec_command", "{bad input"), "{bad input");
        assert_eq!(
            reasoning_preview("\n**Checking λ**\nThe complete original body."),
            "Checking λ"
        );
        let mut streamed = "**First heading**\nBody\n\n## Latest heading\nSecond body".to_owned();
        assert_eq!(reasoning_preview(&streamed), "Latest heading");
        streamed.push_str("\n**Testing Uni");
        assert_eq!(reasoning_preview(&streamed), "Latest heading");
        streamed.push_str("code shaping**");
        assert_eq!(reasoning_preview(&streamed), "Testing Unicode shaping");
        streamed.push_str("\n\n**Appended heading**\n```sh\n# Not a title\n```\nBody");
        assert_eq!(reasoning_preview(&streamed), "Appended heading");
        assert_eq!(reasoning_preview("### C#\nBody"), "C#");
        assert_eq!(
            reasoning_preview("## Outer\n````md\n```\n# Inside fence\n````\n"),
            "Outer"
        );
        assert_eq!(reasoning_preview("## Keep\n**foo** and **bar**\n"), "Keep");
    }
}
