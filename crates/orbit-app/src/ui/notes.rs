pub(super) mod images;
use super::*;
use crate::editor_history::History;
use iced::widget::column;
use orbit_core::store::NoteImage;
use std::time::Instant;

#[derive(Clone, Debug)]
pub enum Input {
    Editor(text_editor::Action),
    History(Direction),
    DeletePreviousWord,
    Paste,
}

#[derive(Clone, Debug)]
pub enum Action {
    Toggle,
    Autosave(Instant),
    Edit(PathBuf, Input),
    Loaded(PathBuf, u64, Result<String, String>),
    Images(PathBuf, images::Action),
    Saved(PathBuf, u64, Result<(), String>),
    Retry(PathBuf),
}

enum Status {
    Loading,
    LoadFailed(String),
    Clean,
    Dirty(Instant),
    SaveFailed(String),
}

struct Note {
    generation: u64,
    content: text_editor::Content,
    history: History,
    images: images::Strip,
    status: Status,
    saving: bool,
}

impl Note {
    fn edit(&mut self, action: Input) {
        let changed = match action {
            Input::Editor(action) => {
                let changed = matches!(action, text_editor::Action::Edit(_));
                self.history.perform(&mut self.content, action);
                changed
            }
            Input::DeletePreviousWord => {
                self.history
                    .transaction(&mut self.content, questionnaire::delete_previous_word);
                true
            }
            Input::Paste => unreachable!("handled as a clipboard request"),
            Input::History(dir) => self.history.replay(&mut self.content, dir),
        };
        if changed {
            self.status = Status::Dirty(Instant::now() + Duration::from_millis(500));
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    active: Option<PathBuf>,
    generation: u64,
    paste_id: u64,
    pub(super) copied_images: HashMap<NoteImage, Instant>,
    // Keep inactive editors only until outstanding I/O completes or a failed save is retried.
    notes: HashMap<PathBuf, Note>,
}

impl State {
    pub(super) fn forget(&mut self, project: &Path) {
        self.notes.remove(project);
        if self.active.as_deref() == Some(project) {
            self.active = None;
        }
    }

    pub(super) fn image_io_pending(&self) -> bool {
        self.notes.values().any(|n| n.images.writing())
    }

    pub(super) fn reading_clipboard(&self) -> bool {
        self.notes.values().any(|note| note.images.reading())
    }

    pub(super) fn cancel_reads(&mut self, project: Option<&Path>) {
        for (path, note) in &mut self.notes {
            if project.is_none_or(|p| p == path) {
                note.images.cancel_reads();
            }
        }
    }

    pub(super) fn cancel_image_confirmation(&mut self) -> bool {
        self.active
            .as_ref()
            .and_then(|p| self.notes.get_mut(p))
            .and_then(|note| note.images.confirm.take())
            .is_some()
    }

    pub(super) fn needs_autosave(&self) -> bool {
        self.notes
            .values()
            .any(|n| !n.saving && matches!(n.status, Status::Dirty(_)))
    }

    pub(super) fn unsaved(&self) -> Vec<(PathBuf, String)> {
        self.notes
            .iter()
            .filter(|(_, n)| {
                n.saving || matches!(n.status, Status::Dirty(_) | Status::SaveFailed(_))
            })
            .map(|(p, n)| (p.clone(), n.content.text()))
            .collect()
    }
}

impl App {
    pub(super) fn sync_notes(&mut self) {
        let project = self
            .current()
            .filter(|_| self.right_panel == Some(RightPanel::Notes))
            .map(|s| self.catalog.project_origin(&s.project));
        if self.notes.active.as_deref() == project {
            return;
        }
        let next = project.map(Path::to_owned);
        if let Some(old) = std::mem::replace(&mut self.notes.active, next.clone()) {
            self.notes
                .notes
                .get_mut(&old)
                .expect("mounted note")
                .images
                .confirm = None;
            if let Some(closing) = self.closing_panel_mut()
                && closing.panel == RightPanel::Notes
            {
                closing.note = Some(old.clone());
            }
            self.finish_inactive_note(&old);
        }
        if let Some(path) = next
            && !self.notes.notes.contains_key(&path)
        {
            self.load_note(path);
        }
    }

    fn load_note(&mut self, path: PathBuf) {
        let store = self
            .harness
            .as_ref()
            .expect("selected project")
            .store
            .clone();
        self.notes.generation += 1;
        let generation = self.notes.generation;
        self.notes.notes.insert(
            path.clone(),
            Note {
                generation,
                content: text_editor::Content::new(),
                history: History::default(),
                images: Default::default(),
                status: Status::Loading,
                saving: false,
            },
        );
        let gallery = self.load_note_images(path.clone(), generation);
        self.tasks.push(gallery);
        self.tasks.push(self.io.run_in([Lane::Notes], move || {
            let text = store
                .load_project_note(&path)
                .map_err(|e| format!("Could not load notes: {e:#}"));
            Message::Notes(Action::Loaded(path, generation, text))
        }));
    }

    pub(super) fn release_closed_note(&mut self, path: &Path) {
        if self.notes.active.as_deref() != Some(path)
            && self.notes.notes.get(path).is_some_and(|note| {
                !note.saving
                    && !note.images.busy()
                    && matches!(
                        note.status,
                        Status::Loading | Status::Clean | Status::LoadFailed(_)
                    )
            })
        {
            self.notes.notes.remove(path);
        }
    }

    fn finish_inactive_note(&mut self, path: &Path) {
        let note = &self.notes.notes[path];
        if !note.saving && matches!(note.status, Status::Dirty(_)) {
            self.save_note(path);
        } else if self.closing_panel().and_then(|p| p.note.as_deref()) != Some(path) {
            self.release_closed_note(path);
        }
    }

    fn save_note(&mut self, path: &Path) {
        // Project deletion owns the next storage barrier. Don't enqueue writes behind it.
        if self.catalog_save_after_delete.is_some() || self.closing || self.close_requested {
            return;
        }
        let note = self.notes.notes.get_mut(path).expect("note to save");
        let store = self
            .harness
            .as_ref()
            .expect("selected project")
            .store
            .clone();
        let value = note.content.text();
        let generation = note.generation;
        let path = path.to_owned();
        note.saving = true;
        note.status = Status::Clean;
        self.tasks.push(self.io.run_in([Lane::Notes], move || {
            let result = store.save_project_note(&path, &value)
                .map_err(|e| format!("Could not save notes for {}: {e:#}. Your edits are still in Orbit; fix storage and retry in Notes.", path.display()));
            Message::Notes(Action::Saved(path, generation, result))
        }));
    }

    fn notes_editable(&self) -> bool {
        self.modal.is_none()
            && self.context_menu.is_none()
            && !self.close_requested
            && !self.closing
            && self.catalog_save_after_delete.is_none()
    }

    pub(super) fn note_action(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::Toggle => {
                self.toggle_right_panel(RightPanel::Notes);
                if self.right_panel == Some(RightPanel::Notes) {
                    self.file_completion.dismiss();
                    self.chat_selection.borrow_mut().clear();
                    return widget::operation::focus("project-note");
                }
            }
            Action::Autosave(now) => {
                let due: Vec<_> = self
                    .notes
                    .notes
                    .iter()
                    .filter(|(_, n)| {
                        !n.saving && matches!(n.status, Status::Dirty(deadline) if now >= deadline)
                    })
                    .map(|(p, _)| p.clone())
                    .collect();
                for path in due {
                    self.save_note(&path);
                }
            }
            Action::Edit(path, Input::Paste) => {
                return self.note_image_action(path, images::Action::Paste);
            }
            Action::Images(path, action) => return self.note_image_action(path, action),
            Action::Edit(path, action) => {
                if self.notes.active.as_ref() == Some(&path) && self.notes_editable() {
                    let note = self.notes.notes.get_mut(&path).expect("mounted note");
                    if !matches!(note.status, Status::Loading | Status::LoadFailed(_)) {
                        note.images.confirm = None;
                        note.edit(action);
                    }
                }
            }
            Action::Loaded(path, generation, text) => {
                if let Some(note) = self.notes.notes.get_mut(&path)
                    && note.generation == generation
                {
                    match text {
                        Ok(value) => {
                            note.content = text_editor::Content::with_text(&value);
                            note.status = Status::Clean;
                        }
                        Err(error) => note.status = Status::LoadFailed(error),
                    }
                }
            }
            Action::Saved(path, generation, result) => {
                if let Some(note) = self.notes.notes.get_mut(&path)
                    && note.generation == generation
                {
                    note.saving = false;
                    if let Err(error) = result {
                        if self.notes.active.as_ref() != Some(&path) {
                            self.error = Some(error.clone());
                        }
                        note.status = Status::SaveFailed(error);
                    }
                    if self.notes.active.as_ref() != Some(&path) {
                        self.finish_inactive_note(&path);
                    }
                }
            }
            Action::Retry(path) => {
                if self.notes.active.as_ref() == Some(&path) {
                    match self.notes.notes[&path].status {
                        Status::LoadFailed(_) => self.load_note(path),
                        Status::SaveFailed(_) => self.save_note(&path),
                        _ => {}
                    }
                }
            }
        }
        Task::none()
    }

    pub(super) fn notes_panel(&self) -> Element<'_, Message> {
        let path = self
            .notes
            .active
            .as_ref()
            .or_else(|| self.closing_panel()?.note.as_ref());
        let Some((path, note)) = path.and_then(|path| Some((path, self.notes.notes.get(path)?)))
        else {
            return self
                .panel_container(column![text("Select a project to write notes.").size(13)]);
        };
        let mut editor = text_editor(&note.content)
            .id("project-note")
            .padding(10)
            .style(|t, status| text_editor::Style {
                placeholder: theme::colors(t).muted,
                ..theme::transparent_editor(t, status)
            })
            .placeholder("Write project notes…")
            .size(self.catalog.settings.font_size)
            .height(Fill);
        if !matches!(note.status, Status::Loading | Status::LoadFailed(_)) && self.notes_editable()
        {
            editor = editor.on_action(Input::Editor).key_binding(|event| {
                if super::paste_key(&event) {
                    Some(text_editor::Binding::Custom(Input::Paste))
                } else if questionnaire::word_delete(&event) {
                    Some(text_editor::Binding::Custom(Input::DeletePreviousWord))
                } else if let Some(dir) = Direction::from_key_press(&event) {
                    Some(text_editor::Binding::Custom(Input::History(dir)))
                } else {
                    text_editor::Binding::from_key_press(event)
                }
            });
        }
        let editor: Element<'_, Input> = editor.into();
        let mut body = column![editor.map(move |a| Message::Notes(Action::Edit(path.clone(), a)))];
        if !matches!(note.status, Status::Loading | Status::LoadFailed(_)) {
            if let Some(strip) = note.images.view(path, &self.notes.copied_images) {
                body = body.push(strip);
            }
            if !note.images.gallery.errors.is_empty() {
                body = body.push(
                    column![
                        text(note.images.gallery.errors.join("\n")).size(13),
                        theme::button("Retry images")
                            .on_press_maybe((!note.images.busy()).then(|| Message::Notes(
                                Action::Images(path.clone(), images::Action::Reload)
                            )))
                            .style(theme::panel_secondary)
                    ]
                    .padding(RIGHT_PANEL_PADDING),
                );
            }
        }
        match &note.status {
            Status::LoadFailed(e) | Status::SaveFailed(e) => {
                body = body.push(
                    column![
                        text(e).size(13),
                        theme::button("Retry")
                            .on_press(Message::Notes(Action::Retry(path.clone())))
                            .style(secondary)
                    ]
                    .spacing(12)
                    .padding(RIGHT_PANEL_PADDING),
                );
            }
            Status::Loading => {
                body = body.push(
                    container(text("Loading notes…").style(theme::muted).size(12))
                        .padding(RIGHT_PANEL_PADDING),
                );
            }
            _ => {}
        }
        container(body)
            .width(self.panel_width())
            .height(Fill)
            .into()
    }
}
