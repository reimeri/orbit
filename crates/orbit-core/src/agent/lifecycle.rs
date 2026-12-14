//! Family admission, cancellation, and atomic deletion from the session library.
use super::*;

/// The database deletion succeeded; only private file cleanup remains to retry.
#[derive(Debug)]
pub struct DeletionCommitted(String);
impl std::fmt::Display for DeletionCommitted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for DeletionCommitted {}

enum Deletion<'a> {
    Session(&'a str),
    Project(&'a std::path::Path, &'a crate::store::Catalog),
}

impl Harness {
    pub fn stop(&self, session: &str) {
        let (_library, family) = self.admit(session);
        let mut coordinator = family.lock().expect("family lifecycle");
        if self.family_id(session) == session {
            coordinator.parent_stopped = true;
        }
        if let Some(c) = self.get(session) {
            c.cancel();
        }
        let children: Vec<_> = self.run_index().child_ids(session).cloned().collect();
        for child in children {
            if let Some(c) = self.get(&child) {
                if c.is_running() {
                    c.cancel();
                } else {
                    c.code.stop_all();
                }
            }
        }
        self.catalog_revision.fetch_add(1, Ordering::Release);
        self.changes.send_replace(());
    }
    pub fn remove(&self, session: &str) -> Result<()> {
        self.remove_sessions(Deletion::Session(session))
    }

    /// Delete every conversation in a project as one database transaction.
    /// The library barrier excludes creation of new families during discovery.
    pub fn remove_project(
        &self,
        project: &std::path::Path,
        catalog: &crate::store::Catalog,
    ) -> Result<()> {
        self.remove_sessions(Deletion::Project(project, catalog))
    }

    fn remove_sessions(&self, target: Deletion<'_>) -> Result<()> {
        // A project spans an open-ended set of families; close admission while
        // discovering and deleting it. A single-family deletion is local.
        let deleted_project = match target {
            Deletion::Project(path, _) => Some(path),
            Deletion::Session(_) => None,
        };
        let project_deletion = deleted_project.is_some();
        let global = project_deletion.then(|| self.library.write().expect("library lock"));
        let local = (!project_deletion).then(|| self.library.read().expect("library lock"));
        let parents: HashSet<String> = match target {
            Deletion::Session(session) => {
                if !self.contains_session(session) {
                    return Err(anyhow::anyhow!("Session not found: {session}")
                        .context(RecoveryHint("This session is no longer available.")));
                }
                if self.family_id(session) != session {
                    bail!(RecoveryHint(
                        "Delete subagent chats with their parent session."
                    ));
                }
                [session.to_owned()].into()
            }
            Deletion::Project(project, catalog) => self
                .summaries()
                .into_iter()
                .filter(|s| s.child.is_none() && catalog.project_origin(&s.project) == project)
                .map(|s| s.id.clone())
                .collect(),
        };
        let mut ordered_parents: Vec<_> = parents.iter().collect();
        ordered_parents.sort_unstable();
        let gates: Vec<_> = ordered_parents
            .into_iter()
            .map(|id| self.family(id))
            .collect();
        let mut reservations: Vec<_> = gates
            .iter()
            .map(|f| f.lock().expect("family lifecycle"))
            .collect();
        let mut ids = parents.clone();
        let index = self.run_index();
        ids.extend(parents.iter().flat_map(|id| index.child_ids(id).cloned()));
        drop(index);
        // A child's only assignment may have been skipped during startup recovery.
        ids.extend(
            self.summaries
                .lock()
                .expect("summary lock")
                .values()
                .filter(|s| {
                    s.child
                        .as_ref()
                        .is_some_and(|child| parents.contains(&child.parent_id))
                })
                .map(|s| s.id.clone()),
        );
        if parents.iter().any(|id| self.active_children(id) > 0)
            || ids.iter().any(|id| {
                self.get(id).is_some_and(|c| {
                    if project_deletion {
                        c.is_executing()
                    } else {
                        c.is_turn_active()
                    }
                })
            })
        {
            bail!(RecoveryHint(
                "Stop running sessions and subagents before deleting."
            ));
        }
        let mut order: Vec<_> = ids.iter().collect();
        order.sort_unstable();
        let bodies: Vec<_> = order.iter().map(|id| self.load_gate(id)).collect();
        let loading: Vec<_> = bodies
            .iter()
            .map(|gate| gate.lock().expect("loading lock"))
            .collect();
        let family: Vec<_> = order.into_iter().filter_map(|id| self.get(id)).collect();
        // Exclude late native callbacks: none can recreate a just-deleted row.
        let _saved: Vec<_> = family.iter().map(|c| c.persisted.foreground()).collect();
        // Serialize publication with logical deletion, not merely directory cleanup.
        let mut media_leases: Vec<_> = family
            .iter()
            .filter_map(|c| c.code.media_lifecycle())
            .collect();
        // Delete the whole family atomically before evicting runtime state.
        let unused_media = self.store.delete_sessions(&ids, deleted_project)?;
        for lease in &mut media_leases {
            **lease = false;
        }
        drop(media_leases);
        for id in &ids {
            if let Some(c) = self.get(id) {
                c.deleted.store(true, Ordering::Release);
                c.naming_cancel.cancel();
                c.cancel();
            }
            self.provider.discard_continuation(id);
            self.browser.forget(id);
            self.notifications.clear(id);
            self.conversations
                .lock()
                .expect("conversations lock")
                .remove(id);
            self.summaries.lock().expect("summary lock").swap_remove(id);
        }
        for parent in &parents {
            self.run_index().forget_family(parent);
        }
        self.run_changes.send_replace(());
        drop(_saved);
        drop(loading);
        for state in &mut reservations {
            **state = subagents::Coordinator::new(true);
        }
        drop(reservations);
        drop(gates);
        // Never replace a family gate underneath an already-admitted waiter.
        let mut registry = self.families.lock().expect("family registry");
        for parent in parents {
            if registry
                .gates
                .get(&parent)
                .is_some_and(|gate| Arc::strong_count(gate) == 1)
            {
                registry.gates.remove(&parent);
            }
        }
        drop(registry);
        drop(local);
        drop(global);
        let mut cleanup_errors = Vec::new();
        if let Some(path) = deleted_project {
            let dir = self.store.note_image_dir(path);
            if let Err(e) = crate::store::remove_note_image_dir(&dir) {
                cleanup_errors.push(format!("{}: {e:#}", dir.display()));
            }
        }
        for owner in unused_media {
            if let Err(e) = crate::media::remove(&self.store.root().join("media").join(&owner)) {
                cleanup_errors.push(format!("{owner}: {e:#}"));
            }
        }
        self.catalog_revision.fetch_add(1, Ordering::Release);
        self.changes.send_replace(());
        if !cleanup_errors.is_empty() {
            return Err(DeletionCommitted(format!(
                "{} was deleted, but private media cleanup needs attention under {}: {}",
                if project_deletion {
                    "Project library data"
                } else {
                    "Session family"
                },
                self.store.root().display(),
                cleanup_errors.join("; ")
            ))
            .into());
        }
        Ok(())
    }
}
