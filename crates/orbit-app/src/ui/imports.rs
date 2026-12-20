use super::*;
use crate::attachments::{Input, Prepared, Source};
use crate::image_view::PendingAttachment;
use crate::pastes::LINE_LIMIT;
use iced::advanced::graphics::text::cosmic_text::LineIter;
use std::collections::VecDeque;

enum Step {
    Prepare(Source),
    Publish(Input),
    SaveSession,
}

#[derive(PartialEq)]
enum Tile {
    Hidden,
    Visible,
    PublishingOffscreen,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Owner {
    Composer(DraftKey),
    Answer(String, usize),
}

struct Import {
    tile: Tile,
    owner: Owner,
    clipboard: bool,
    can_insert_text: bool,
    paste_epoch: Option<u64>,
    left_composer: bool,
    next: Option<Step>,
}

#[derive(Default)]
pub(super) struct Imports {
    queue: VecDeque<Import>,
    pub(super) retry_on_save: bool,
    pub(super) selection_epoch: u64,
    pub(super) last_paste: Option<text_editor::Position>,
}

impl Imports {
    pub(super) fn tiles(
        &self,
        owner: Option<Owner>,
    ) -> impl Iterator<Item = PendingAttachment> + '_ {
        self.queue
            .iter()
            .enumerate()
            .filter(move |(_, p)| Some(&p.owner) == owner.as_ref() && p.tile == Tile::Visible)
            .map(|(i, _)| {
                if i == 0 {
                    PendingAttachment::Adding
                } else {
                    PendingAttachment::Queued
                }
            })
    }
    pub(super) fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }
    pub(super) fn left_composer(&mut self) {
        for p in &mut self.queue {
            p.left_composer = true;
        }
    }
    pub(super) fn text_paste_pending(&self) -> bool {
        self.queue
            .iter()
            .any(|p| p.can_insert_text && matches!(p.owner, Owner::Composer(_)) && !p.left_composer)
    }
}

fn append(
    input: Input,
    text: &mut String,
    pastes: &mut Vec<std::ops::Range<usize>>,
    attachments: &mut Vec<orbit_core::chat_attachment::ChatAttachment>,
) {
    match input {
        Input::Text(s) => {
            if LineIter::new(&s).count() > LINE_LIMIT {
                pastes.push(text.len()..text.len() + s.len());
            }
            text.push_str(&s);
        }
        Input::Attachment(m) => attachments.push(m),
        Input::Empty => {}
    }
}

impl App {
    pub(super) fn draft_key(&self) -> Option<DraftKey> {
        if self.draft_session.is_some() {
            Some(DraftKey::New)
        } else {
            self.selected.clone().map(DraftKey::Session)
        }
    }
    pub(super) fn composer_importing(&self) -> bool {
        !self.imports.is_empty()
            && self.draft_key().is_some_and(|owner| {
                let owner = Owner::Composer(owner);
                self.imports.queue.iter().any(|p| p.owner == owner)
            })
    }

    pub(super) fn cancel_import_send(&mut self, reason: &'static str) {
        if self.send_after_import.take().is_some() {
            self.notice = Some((reason.into(), std::time::Instant::now()));
        }
    }

    pub(super) fn import(&mut self, path: Option<PathBuf>) {
        if !self.composer_available() {
            return;
        }
        self.cancel_import_send("Pending send cancelled because another import was requested.");
        self.queue_import(
            path,
            Owner::Composer(self.draft_key().expect("composer owner")),
            true,
        );
    }

    pub(super) fn answer_import(&mut self, path: Option<PathBuf>, editor: bool) {
        let Some(id) = &self.active_questionnaire else {
            return;
        };
        let draft = &self.questionnaires[id];
        if !self.editor_available() || draft.collapsed {
            return;
        }
        self.queue_import(path, Owner::Answer(id.clone(), draft.current), editor);
    }

    fn queue_import(&mut self, path: Option<PathBuf>, owner: Owner, allow_text: bool) {
        let clipboard = path.is_none();
        let (source, tile, can_insert_text) = match path {
            Some(path) => (Source::File(path), Tile::Visible, false),
            None => {
                if self.imports.queue.iter().filter(|p| p.clipboard).count() >= 2 {
                    self.error = Some("Paste in progress. Try again shortly.".into());
                    return;
                }
                let clipboard = match crate::attachments::Clipboard::capture(
                    Some(
                        self.harness
                            .as_ref()
                            .expect("active harness")
                            .store
                            .root()
                            .join("attachments"),
                    ),
                    allow_text,
                ) {
                    Ok(clipboard) => clipboard,
                    Err(e) => {
                        self.error = Some(format!("Could not paste: {e}"));
                        return;
                    }
                };
                if !clipboard.attachment && !allow_text {
                    return;
                }
                let tile = if clipboard.attachment {
                    Tile::Visible
                } else {
                    Tile::Hidden
                };
                let can_insert_text = clipboard.can_insert_text;
                (Source::Clipboard(clipboard), tile, can_insert_text)
            }
        };
        if let Owner::Answer(id, question) = &owner {
            let draft = self
                .questionnaires
                .get_mut(id)
                .expect("questionnaire draft");
            draft.importing += 1;
            if can_insert_text {
                draft.start_text_paste(*question);
            }
        }
        let paste_epoch = (can_insert_text && matches!(owner, Owner::Composer(_)))
            .then_some(self.imports.selection_epoch);
        self.imports.queue.push_back(Import {
            tile,
            owner,
            clipboard,
            can_insert_text,
            paste_epoch,
            left_composer: false,
            next: Some(Step::Prepare(source)),
        });
    }

    pub(super) fn import_paths(&mut self, paths: Vec<PathBuf>) {
        let request = self.imports.queue.pop_front().expect("clipboard import");
        if let Owner::Answer(id, question) = &request.owner {
            let Some(draft) = self.questionnaires.get_mut(id) else {
                return;
            };
            draft.importing += paths.len() - 1;
            if request.can_insert_text {
                draft.finish_text_paste(*question);
            }
        }
        for path in paths.into_iter().rev() {
            self.imports.queue.push_front(Import {
                tile: Tile::Visible,
                owner: request.owner.clone(),
                clipboard: false,
                can_insert_text: false,
                paste_epoch: None,
                left_composer: request.left_composer,
                next: Some(Step::Prepare(Source::File(path))),
            });
        }
    }

    pub(super) fn import_loaded(&mut self, result: Result<Input, String>) {
        let import = self.imports.queue.front().expect("preparation in flight");
        if let Owner::Answer(id, question) = &import.owner {
            if let Some(draft) = self.questionnaires.get_mut(id) {
                draft.importing -= 1;
                match result {
                    Ok(input) => draft.imported(*question, input),
                    Err(error) => {
                        self.close_requested = false;
                        let action = if import.clipboard {
                            "paste into"
                        } else {
                            "attach file to"
                        };
                        self.error = Some(format!(
                            "Could not {action} question {}: {error}",
                            question + 1
                        ));
                    }
                }
                if import.can_insert_text {
                    draft.finish_text_paste(*question);
                }
            }
            self.imports.queue.pop_front();
            self.prepare_visible();
            return;
        }
        if !matches!(result, Ok(Input::Text(_) | Input::Attachment(_)))
            && Some(&import.owner) == self.draft_key().map(Owner::Composer).as_ref()
        {
            self.cancel_import_send(
                "Not sent: an import did not complete. Review the draft and press Enter to send.",
            );
        }
        match result {
            Ok(Input::Empty) => {
                self.imports.queue.pop_front();
            }
            Ok(input) => {
                self.imports
                    .queue
                    .front_mut()
                    .expect("preparation in flight")
                    .next = Some(Step::Publish(input))
            }
            Err(error) => {
                let action = if self.imports.queue.front().expect("failed import").clipboard {
                    "paste"
                } else {
                    "attach file"
                };
                self.imports.queue.pop_front();
                self.close_requested = false;
                self.error = Some(format!("Could not {action}: {error}"));
            }
        }
    }

    pub(super) fn import_published(&mut self, released: Result<(), String>) {
        self.imports.queue.pop_front();
        self.fail(released);
    }

    pub(super) fn import_save_failed(&mut self, error: String, pending: Option<Input>) {
        self.cancel_import_send(
            "Not sent: an import could not be saved. Review the draft and retry.",
        );
        self.error = Some(error);
        self.close_requested = false;
        self.imports
            .queue
            .front_mut()
            .expect("publication in flight")
            .next = Some(pending.map_or(Step::SaveSession, Step::Publish));
        self.imports.retry_on_save = true;
    }

    pub(super) fn advance_imports(&mut self) {
        while !self.io_busy && !self.imports.retry_on_save {
            let Some(p) = self.imports.queue.front_mut() else {
                break;
            };
            let Some(step) = p.next.take() else { break };
            let h = self.harness.as_ref().expect("active harness");
            let current = match &p.owner {
                Owner::Answer(id, _) => {
                    if !self.questionnaires.contains_key(id) {
                        self.imports.queue.pop_front();
                        continue;
                    }
                    false
                }
                Owner::Composer(DraftKey::New) => self.draft_session.is_some(),
                Owner::Composer(DraftKey::Session(id)) => self.selected.as_ref() == Some(id),
            };
            if !current
                && let Owner::Composer(DraftKey::Session(id)) = &p.owner
                && !self.sessions.iter().any(|s| &s.id == id)
            {
                self.imports.queue.pop_front();
                continue;
            }
            match step {
                Step::Prepare(source) => {
                    let root = h.store.root().join("attachments");
                    self.tasks.push(Task::future(async move {
                        match source.prepare(root).await {
                            Ok(Prepared::Input(input)) => Message::AttachmentLoaded(Ok(input)),
                            Ok(Prepared::Paths(paths)) => Message::AttachmentPaths(paths),
                            Err(e) => Message::AttachmentLoaded(Err(format!("{e:#}"))),
                        }
                    }));
                    break;
                }
                Step::Publish(input) if current => {
                    let append_text = p.left_composer;
                    let original_selection = p.paste_epoch == Some(self.imports.selection_epoch);
                    self.apply_composer_input(input, append_text, original_selection);
                }
                Step::Publish(input) if p.owner == Owner::Composer(DraftKey::New) => {
                    append(
                        input,
                        &mut self.new_draft.message,
                        &mut self.new_draft.collapsed_pastes,
                        &mut self.new_draft.attachments,
                    );
                    self.new_draft_dirty = true;
                }
                Step::Publish(_) | Step::SaveSession => {
                    let Owner::Composer(DraftKey::Session(id)) = &p.owner else {
                        unreachable!("session write")
                    };
                    let mut pending = if let Step::Publish(input) = step {
                        Some(input)
                    } else {
                        None
                    };
                    p.tile = Tile::PublishingOffscreen;
                    let id = id.clone();
                    let h = h.clone();
                    self.tasks.push(self.io.run_in([Lane::Family(h.family_id(&id))], move || {
                        let saved = h.edit_background(&id, |s| {
                            if let Some(input) = pending.take() {
                                let draft = Arc::make_mut(&mut s.draft);
                                append(input, &mut draft.text, &mut draft.collapsed_pastes, &mut draft.attachments);
                            }
                        });
                        match saved {
                            Ok(()) if current => Message::AttachmentPublished(Ok(())),
                            Ok(()) => Message::AttachmentPublished(h.evict_idle(&id)
                                .map_err(|e| format!("Could not release inactive session: {e:#}"))),
                            Err(e) => Message::AttachmentSaveFailed(
                                format!("Could not save imported input to session {id}: {e:#}. Keep Orbit open and fix storage to retry."), pending,
                            ),
                        }
                    }));
                    break;
                }
            }
            self.imports.queue.pop_front();
        }
    }
    pub(super) fn apply_composer_input(
        &mut self,
        input: Input,
        append_text: bool,
        original_selection: bool,
    ) {
        match input {
            Input::Attachment(media) => {
                self.attachments.push(media);
                self.attachment_changed();
            }
            Input::Text(text) => {
                if append_text {
                    self.editor
                        .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
                } else if !original_selection && self.editor.cursor().selection.is_some() {
                    self.editor
                        .perform(text_editor::Action::Move(text_editor::Motion::Right));
                }
                let lines = LineIter::new(&text).count();
                if lines <= LINE_LIMIT {
                    self.insert_text(text);
                } else if !append_text
                    && let Some(at) = self.imports.last_paste
                    && self
                        .histories
                        .active
                        .pastes
                        .get(at)
                        .is_some_and(|p| *p.text == text)
                {
                    self.expand_paste(at);
                } else {
                    let at = self
                        .histories
                        .active
                        .paste_tag(&mut self.editor, text, lines);
                    self.file_completion.edited(&self.editor);
                    self.update_composer_draft(spellcheck::Recheck::default());
                    self.imports.last_paste = (!append_text && original_selection).then_some(at);
                }
            }
            Input::Empty => {}
        }
    }

    pub(super) fn expand_paste(&mut self, at: text_editor::Position) {
        self.histories.active.expand(&mut self.editor, at);
        self.file_completion.edited(&self.editor);
        self.composer_edited(spellcheck::Recheck::default());
    }

    pub(super) fn insert_text(&mut self, text: String) {
        if let Some(change) = self.histories.active.perform(
            &mut self.editor,
            text_editor::Action::Edit(text_editor::Edit::Paste(Arc::new(text))),
        ) {
            self.file_completion.edited(&self.editor);
            self.update_composer_draft(change);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests::{app, dispatch};

    #[tokio::test]
    async fn a_queued_image_advances_after_a_text_paste() {
        let mut app = app();
        let root = app.smoke_dir.clone().unwrap();
        dispatch(&mut app, Message::Create(root)).await;

        let _ = app.update(Message::Paste);
        let tiles = |app: &App| {
            app.imports
                .tiles(app.draft_key().map(Owner::Composer))
                .collect::<Vec<_>>()
        };
        assert!(tiles(&app).is_empty());
        app.import(Some(PathBuf::from("image.png")));
        assert!(matches!(
            tiles(&app).as_slice(),
            [PendingAttachment::Queued]
        ));
        let _ = app.update(Message::AttachmentLoaded(Ok(Input::Text("hello".into()))));
        assert_eq!(app.editor.text(), "hello");
        assert!(matches!(
            tiles(&app).as_slice(),
            [PendingAttachment::Adding]
        ));
        dispatch(
            &mut app,
            Message::AttachmentLoaded(Err("transfer failed".into())),
        )
        .await;

        assert!(tiles(&app).is_empty());
    }
}
