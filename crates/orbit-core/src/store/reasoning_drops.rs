//! Diagnostics for reasoning that OpenAI removed from the request, not from local history.
use super::{Entry, EntryKind, Session};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReasoningDrop {
    pub id: Option<String>,
    pub reason: Option<String>,
}

/// Scoped to the provider context. Replaying full input may report old drops again.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct ReportedDrops {
    ids: im::OrdSet<String>,
    /// Without IDs we can only recognize increases in the count for a reason.
    /// The empty key represents an omitted reason.
    anonymous: im::OrdMap<String, usize>,
}

impl Session {
    pub(crate) fn record_reasoning_drops(&mut self, drops: &[ReasoningDrop]) {
        let mut anonymous_counts = HashMap::new();
        let items: Vec<_> = drops
            .iter()
            .filter(|item| {
                if let Some(id) = &item.id {
                    return self.reported_drops.ids.insert(id.clone()).is_none();
                }
                let reason = item.reason.as_deref().unwrap_or("");
                let count = anonymous_counts.entry(reason).or_insert(0);
                *count += 1;
                if *count
                    <= self
                        .reported_drops
                        .anonymous
                        .get(reason)
                        .copied()
                        .unwrap_or(0)
                {
                    return false;
                }
                self.reported_drops.anonymous.insert(reason.into(), *count);
                true
            })
            .cloned()
            .collect();
        if items.is_empty() {
            return;
        }

        let n = items.len();
        let mut text = format!(
            "OpenAI dropped {n} reasoning item{}",
            if n == 1 { "" } else { "s" }
        );
        let mut seen = HashSet::new();
        let reasons: Vec<_> = items
            .iter()
            .filter_map(|item| item.reason.as_deref())
            .filter(|reason| seen.insert(*reason))
            .collect();
        if !reasons.is_empty() {
            text.push_str(": ");
            text.push_str(&reasons.join(", "));
        }
        self.entries
            .push(Entry::new(EntryKind::ReasoningDrops { items }, text));
    }
}
