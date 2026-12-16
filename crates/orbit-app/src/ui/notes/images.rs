//! Clipboard reads belong to the originating project. Only completed image transfers
//! enter the ordered storage lane.
use super::*;
use crate::attachments::{Clipboard, Input as Pasted};
use iced::widget::column;
use std::collections::VecDeque;

#[derive(Clone, Debug)]
pub enum Action {
    Paste,
    Read(u64, Result<Pasted<Arc<Vec<u8>>>, String>),
    Added(u64, Result<(Tile, Option<String>), String>),
    Open(NoteImage),
    Copy(NoteImage),
    Delete(NoteImage),
    Deleted(u64, NoteImage, Result<(), String>),
    Reload,
    Reloaded(u64, Gallery),
}

#[derive(Clone, Debug)]
pub struct Tile(NoteImage, widget::image::Handle);

impl Tile {
    fn load(image: NoteImage) -> anyhow::Result<Self> {
        image.original()?; // A preview without its original is not a usable tile.
        let path = image.thumbnail();
        let bytes = orbit_core::media::read(&path)?;
        let (preview, _) = orbit_core::media::decode_image(&bytes)
            .with_context(|| format!("Read thumbnail {}", path.display()))?;
        let rgba = preview.into_rgba8();
        Ok(Self::new(image, rgba))
    }

    fn new(image: NoteImage, rgba: ::image::RgbaImage) -> Self {
        Self(
            image,
            widget::image::Handle::from_rgba(rgba.width(), rgba.height(), rgba.into_raw()),
        )
    }
}

#[derive(Clone, Debug, Default)]
pub struct Gallery {
    tiles: Vec<Tile>,
    pub(super) errors: Vec<String>,
}

impl Gallery {
    pub(super) fn load(store: &Store, path: &Path) -> Self {
        let mut gallery = Self::default();
        match store.note_images(path) {
            Ok(images) => {
                for image in images {
                    match Tile::load(image) {
                        Ok(tile) => gallery.tiles.push(tile),
                        Err(e) => gallery.errors.push(format!("{e:#}")),
                    }
                }
            }
            Err(e) => gallery
                .errors
                .push(format!("Load note images for {}: {e:#}", path.display())),
        }
        gallery
    }
}

struct Paste {
    id: u64,
    target: text_editor::Cursor,
    image: bool,
    clipboard: Option<Clipboard>,
}

#[derive(Default)]
pub(super) struct Strip {
    pub(super) gallery: Gallery,
    pub(super) confirm: Option<NoteImage>,
    reads: VecDeque<Paste>,
    reader: Option<iced::task::Handle>,
    adding: usize,
    deleting: bool,
    reloading: bool,
}

impl Strip {
    pub(super) fn reading(&self) -> bool {
        !self.reads.is_empty()
    }

    pub(super) fn text_paste_pending(&self) -> bool {
        self.reads.iter().any(|paste| !paste.image)
    }

    pub(super) fn busy(&self) -> bool {
        self.reading() || self.writing() || self.reloading
    }

    pub(super) fn writing(&self) -> bool {
        self.adding > 0 || self.deleting
    }

    pub(super) fn cancel_reads(&mut self) {
        self.reader = None;
        self.reads.clear();
    }

    fn read_next(&mut self, path: PathBuf) -> Task<Message> {
        let Some(paste) = self.reads.front_mut() else {
            return Task::none();
        };
        let clipboard = paste.clipboard.take().expect("next queued paste");
        let id = paste.id;
        let (task, reader) = Task::future(async move {
            let result = clipboard
                .read_image_text()
                .await
                .map_err(|e| format!("Could not read clipboard for {}: {e:#}", path.display()));
            Message::Notes(super::Action::Images(path, Action::Read(id, result)))
        })
        .abortable();
        self.reader = Some(reader.abort_on_drop());
        task
    }
    pub(super) fn view<'a>(
        &'a self,
        path: &'a Path,
        copied: &HashMap<NoteImage, Instant>,
    ) -> Option<Element<'a, Message>> {
        const WIDTH: f32 = 96.;
        const PREVIEW_HEIGHT: f32 = 68.;
        const ACTION_HEIGHT: f32 = 26.;
        const GAP: f32 = 4.;
        let adding = self.adding > 0 || self.reads.iter().any(|p| p.image);
        if self.gallery.tiles.is_empty() && !adding {
            return None;
        }
        let msg = |a| Message::Notes(super::Action::Images(path.into(), a));
        let mut tiles = row![].spacing(8);
        for Tile(image, handle) in &self.gallery.tiles {
            let confirm = self.confirm.as_ref() == Some(image);
            let preview = theme::button(
                widget::image(handle.clone())
                    .width(WIDTH)
                    .height(PREVIEW_HEIGHT)
                    .content_fit(iced::ContentFit::Contain),
            )
            .padding(0)
            .style(theme::text_button)
            .on_press(msg(Action::Open(image.clone())));
            let (icon, tooltip) = if copied.contains_key(image) {
                (Icon::Check, "Copied")
            } else {
                (Icon::Copy, "Copy image")
            };
            let buttons = row![
                panel_tip(
                    theme::button(icon.view(16.))
                        .height(ACTION_HEIGHT)
                        .style(secondary)
                        .on_press(msg(Action::Copy(image.clone()))),
                    tooltip,
                    widget::tooltip::Position::Top
                ),
                panel_tip(
                    theme::button(Icon::Trash2.view(16.))
                        .height(ACTION_HEIGHT)
                        .style(if confirm {
                            theme::danger
                        } else {
                            theme::panel_secondary
                        })
                        .on_press_maybe(
                            (!self.busy() && self.gallery.errors.is_empty())
                                .then(|| msg(Action::Delete(image.clone())))
                        ),
                    if confirm { "Confirm" } else { "Delete image" },
                    widget::tooltip::Position::Top
                ),
            ]
            .spacing(4);
            tiles = tiles.push(column![preview, buttons].spacing(GAP).align_x(iced::Center));
        }
        if adding {
            // Reserve both the preview and the action row so completing the paste
            // doesn't resize the editor or move the earlier tiles.
            tiles = tiles.push(
                column![
                    container(Icon::LoaderCircle.spinning(18., true))
                        .center_x(WIDTH)
                        .center_y(PREVIEW_HEIGHT)
                        .style(theme::panel_card),
                    space().height(ACTION_HEIGHT),
                ]
                .spacing(GAP),
            );
        }
        Some(
            container(crate::scrollbar::horizontal(
                tiles.padding(iced::Padding::ZERO.bottom(crate::scrollbar::GUTTER)),
            ))
            .padding(6)
            .into(),
        )
    }
}

impl App {
    pub(super) fn load_note_images(&mut self, path: PathBuf, generation: u64) -> Task<Message> {
        self.notes
            .notes
            .get_mut(&path)
            .expect("note to load")
            .images
            .reloading = true;
        let store = self
            .harness
            .as_ref()
            .expect("selected project")
            .store
            .clone();
        self.io.run_in([Lane::NoteImages(path.clone())], move || {
            let gallery = Gallery::load(&store, &path);
            Message::Notes(super::Action::Images(
                path,
                Action::Reloaded(generation, gallery),
            ))
        })
    }

    pub(super) fn note_image_action(&mut self, path: PathBuf, action: Action) -> Task<Message> {
        let interactive = self.notes.active.as_ref() == Some(&path) && self.notes_editable();
        let pending = self
            .notes
            .notes
            .values()
            .map(|n| n.images.reads.len() + n.images.adding)
            .sum::<usize>();
        let Some(note) = self.notes.notes.get_mut(&path) else {
            return Task::none();
        };
        let generation = note.generation;
        let strip = &mut note.images;
        match action {
            Action::Read(id, result) => {
                if strip.reads.front().is_none_or(|paste| paste.id != id) {
                    return Task::none();
                }
                let target = strip.reads.pop_front().unwrap().target;
                strip.reader = None;
                self.tasks.push(strip.read_next(path.clone()));
                match result {
                    Ok(Pasted::Text(text)) => {
                        let cursor = note.content.cursor();
                        if cursor.selection.is_some() && cursor != target {
                            // Never replace a *new* selection made during a stalled transfer.
                            note.content
                                .perform(text_editor::Action::Move(text_editor::Motion::Right));
                        }
                        self.edit_note(
                            &path,
                            Input::Editor(text_editor::Action::Edit(text_editor::Edit::Paste(
                                Arc::new(text),
                            ))),
                        );
                    }
                    Ok(Pasted::Attachment(bytes)) => {
                        strip.adding += 1;
                        let store = self.harness.as_ref().unwrap().store.clone();
                        return self.io.run_in([Lane::NoteImages(path.clone())], move || {
                            let result = store.paste_note_image(&path, &bytes).map(|published| {
                                let warning = published.synced.err().map(|e| format!("Note image added, but directory sync failed: {e}. It may not survive a crash."));
                                (Tile::new(published.image, published.preview), warning)
                            }).map_err(|e| format!("Could not add the note image: {e:#}"));
                            Message::Notes(super::Action::Images(path, Action::Added(generation, result)))
                        });
                    }
                    Ok(Pasted::Empty) => {}
                    Err(error) => self.error = Some(error),
                }
            }
            Action::Added(owner, result) if owner == generation => {
                strip.adding -= 1;
                match result {
                    Ok((tile, warning)) => {
                        strip.gallery.tiles.push(tile);
                        if let Some(warning) = warning {
                            self.error = Some(warning);
                            self.close_requested = false;
                        }
                    }
                    Err(e) => {
                        self.error = Some(e);
                        self.close_requested = false;
                    }
                }
            }
            Action::Deleted(owner, image, result) if owner == generation => {
                strip.deleting = false;
                match result {
                    Ok(()) => strip.gallery.tiles.retain(|Tile(i, _)| i != &image),
                    Err(e) => {
                        strip.gallery.errors.push(e.clone());
                        self.error = Some(e);
                        self.close_requested = false;
                    }
                }
            }
            Action::Reloaded(owner, gallery) if owner == generation => {
                strip.reloading = false;
                strip.gallery = gallery;
            }
            Action::Added(..) | Action::Deleted(..) | Action::Reloaded(..) => return Task::none(),
            _ if !interactive || matches!(note.status, Status::Loading | Status::LoadFailed(_)) => {
                return Task::none();
            }
            Action::Paste => {
                if pending >= 2 {
                    self.notice = Some((
                        "Paste in progress. Try again shortly.".into(),
                        Instant::now(),
                    ));
                    return Task::none();
                }
                let clipboard = match Clipboard::capture(None, true) {
                    Ok(value) => value,
                    Err(e) => {
                        self.error = Some(format!("Could not paste: {e}"));
                        return Task::none();
                    }
                };
                let image = clipboard.attachment;
                if image && strip.reloading {
                    self.notice = Some((
                        "Loading note images; paste again when ready.".into(),
                        Instant::now(),
                    ));
                    return Task::none();
                }
                if image && !strip.gallery.errors.is_empty() {
                    self.error =
                        Some("Retry loading note images before adding another image.".into());
                    return Task::none();
                }
                strip.confirm = None;
                self.notes.paste_id += 1;
                strip.reads.push_back(Paste {
                    id: self.notes.paste_id,
                    target: note.content.cursor(),
                    image,
                    clipboard: Some(clipboard),
                });
                if strip.reads.len() == 1 {
                    return strip.read_next(path);
                }
            }
            Action::Open(image) => {
                strip.confirm = None;
                let original = image.original_path();
                self.modal = Some(Modal::NoteImage(original.clone()));
                return self.image_view.open(original).map(Message::Image);
            }
            Action::Copy(image) => {
                strip.confirm = None;
                match image.original().and_then(|(mime, file)| {
                    Ok(winit::platform::wayland::copy_clipboard_file(mime, file)?)
                }) {
                    Ok(()) => {
                        let (until, timeout) = copy_feedback_timer();
                        self.notes.copied_images.insert(image, until);
                        return timeout;
                    }
                    Err(e) => self.error = Some(format!("Could not copy note image: {e:#}")),
                }
            }
            Action::Delete(image) => {
                if strip.busy() || !strip.gallery.errors.is_empty() {
                    return Task::none();
                }
                if strip.confirm.as_ref() != Some(&image) {
                    strip.confirm = Some(image);
                    return Task::none();
                }
                strip.confirm = None;
                strip.deleting = true;
                return self.io.run_in([Lane::NoteImages(path.clone())], move || {
                    let result = image
                        .delete()
                        .map_err(|e| format!("Could not finish deleting the note image: {e:#}"));
                    Message::Notes(super::Action::Images(
                        path,
                        Action::Deleted(generation, image, result),
                    ))
                });
            }
            Action::Reload => {
                if strip.busy() {
                    return Task::none();
                }
                return self.load_note_images(path, generation);
            }
        }
        if self.notes.active.as_ref() != Some(&path) {
            self.finish_inactive_note(&path);
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::super::Action as Notes;
    use super::*;
    use crate::ui::tests::{app, dispatch, footer_key};

    #[tokio::test]
    async fn stalled_pastes_leave_editing_and_other_projects_responsive() {
        let mut app = app();
        let path = app.smoke_dir.clone().unwrap();
        let other = path.join("other");
        let store = app.harness.as_ref().unwrap().store.clone();
        store.save_project_note(&path, "suffix").unwrap();
        store.save_project_note(&other, "separate").unwrap();
        app.spellcheck = spellcheck::tests::pair(&path, "fixture", "1\nseparate\n");
        app.catalog.settings.spellcheck.enabled = true;
        app.catalog.settings.spellcheck.language = "fixture".into();
        dispatch(&mut app, Message::Create(path.clone())).await;
        dispatch(&mut app, Message::Notes(Notes::Toggle)).await;
        crate::ui::tests::redraw_editors(&mut app, None).await;
        let img = |action| Message::Notes(Notes::Images(path.clone(), action));
        // Withhold the native replies while typing, saving and switching projects.
        let _first = app.update(img(Action::Paste));
        let first = app.notes.paste_id;
        // Correcting a different word must not redirect the pending insertion.
        let target = spellcheck::Target {
            revision: app.spellcheck.notes.revision(),
            mark: app.spellcheck.notes.marks[0].clone(),
        };
        dispatch(&mut app, Message::SpellingMenu(target, iced::Point::ORIGIN)).await;
        assert!(app.context_menu.is_none());
        let _second = app.update(img(Action::Paste));
        let second = app.notes.paste_id;
        dispatch(
            &mut app,
            Message::Notes(Notes::Edit(
                path.clone(),
                Input::Editor(text_editor::Action::Edit(text_editor::Edit::Insert('!'))),
            )),
        )
        .await;
        assert_eq!(app.notes.notes[&path].content.text(), "!suffix");
        dispatch(
            &mut app,
            Message::Notes(Notes::Edit(
                path.clone(),
                Input::Editor(text_editor::Action::SelectAll),
            )),
        )
        .await;
        dispatch(&mut app, Message::Create(other.clone())).await;
        assert_eq!(store.load_project_note(&path).unwrap(), "!suffix");
        assert_eq!(app.notes.notes[&other].content.text(), "separate");
        // Release in FIFO order, without polling the stand-in for the second native pipe.
        let next = app.update(img(Action::Read(first, Ok(Pasted::Text("one".into())))));
        dispatch(
            &mut app,
            img(Action::Read(second, Ok(Pasted::Text("two".into())))),
        )
        .await;
        // Deliver the first background save's acknowledgement after the second edit.
        crate::ui::tests::drain(&mut app, next).await;
        assert_eq!(store.load_project_note(&path).unwrap(), "!suffixonetwo");
        assert_eq!(app.notes.notes[&other].content.text(), "separate");
        assert!(app.spellcheck.notes.marks.is_empty());
    }

    #[tokio::test]
    async fn image_publication_preserves_placeholder_size_and_reports_copy_errors_immediately() {
        use iced::advanced::{layout, widget::Tree};
        let mut app = app();
        let path = app.smoke_dir.clone().unwrap();
        dispatch(&mut app, Message::Create(path.clone())).await;
        dispatch(&mut app, Message::Notes(Notes::Toggle)).await;
        let action = |a| Message::Notes(Notes::Images(path.clone(), a));
        let renderer = crate::test_renderer::new(16.);
        let size = |app: &App| {
            let mut strip = app.notes.notes[&path]
                .images
                .view(&path, &app.notes.copied_images)?;
            let mut tree = Tree::new(strip.as_widget());
            Some(
                strip
                    .as_widget_mut()
                    .layout(
                        &mut tree,
                        &renderer,
                        &layout::Limits::new(Size::ZERO, Size::new(300., 600.)),
                    )
                    .size(),
            )
        };
        let _native = app.update(action(Action::Paste));
        assert!(
            size(&app).is_none(),
            "no image tile for an empty/text offer"
        );
        let bytes = include_bytes!("../../fixtures/media.png").to_vec();
        let write = app.update(action(Action::Read(
            app.notes.paste_id,
            Ok(Pasted::Attachment(Arc::new(bytes))),
        )));
        let placeholder = size(&app).expect("image being published");
        crate::ui::tests::drain(&mut app, write).await;
        assert_eq!(size(&app), Some(placeholder));
        let image = app.notes.notes[&path].images.gallery.tiles[0].0.clone();
        dispatch(&mut app, action(Action::Delete(image.clone()))).await;
        assert_eq!(
            size(&app),
            Some(placeholder),
            "confirmation must not move the editor"
        );
        std::fs::remove_file(image.original_path()).unwrap();
        let _ = app.update(action(Action::Copy(image.clone())));
        assert!(!app.notes.copied_images.contains_key(&image));
        assert!(app.error.is_some(), "copy must not wait for a storage job");
    }

    #[tokio::test]
    async fn retrying_a_damaged_strip_preserves_text_edits_and_healthy_tiles() {
        let mut app = app();
        let path = app.smoke_dir.clone().unwrap();
        let store = app.harness.as_ref().unwrap().store.clone();
        let orbit_core::store::PublishedImage {
            image: good,
            synced,
            ..
        } = store
            .paste_note_image(&path, include_bytes!("../../fixtures/media.png"))
            .unwrap();
        synced.unwrap();
        let orbit_core::store::PublishedImage {
            image: damaged,
            synced,
            ..
        } = store
            .paste_note_image(&path, include_bytes!("../../fixtures/media.png"))
            .unwrap();
        synced.unwrap();
        std::fs::remove_file(damaged.original_path()).unwrap();
        dispatch(&mut app, Message::Create(path.clone())).await;
        dispatch(&mut app, Message::Notes(Notes::Toggle)).await;
        assert!(!app.notes.notes[&path].images.gallery.errors.is_empty());
        assert_eq!(app.notes.notes[&path].images.gallery.tiles[0].0, good);
        assert_eq!(app.notes.notes[&path].images.gallery.tiles.len(), 1);
        dispatch(
            &mut app,
            Message::Notes(Notes::Edit(
                path.clone(),
                Input::Editor(text_editor::Action::Edit(text_editor::Edit::Insert('x'))),
            )),
        )
        .await;
        std::fs::copy(good.original_path(), damaged.original_path()).unwrap();
        dispatch(
            &mut app,
            Message::Notes(Notes::Images(path.clone(), Action::Reload)),
        )
        .await;
        assert!(app.notes.notes[&path].images.gallery.errors.is_empty());
        assert_eq!(app.notes.notes[&path].content.text(), "x");
        assert_eq!(app.notes.notes[&path].images.gallery.tiles.len(), 2);
    }
    #[tokio::test]
    async fn deleting_a_note_image_requires_confirmation() {
        let mut app = app();
        let path = app.smoke_dir.clone().unwrap();
        let store = app.harness.as_ref().unwrap().store.clone();
        let orbit_core::store::PublishedImage { image, synced, .. } = store
            .paste_note_image(&path, include_bytes!("../../fixtures/media.png"))
            .unwrap();
        synced.unwrap();
        dispatch(&mut app, Message::Create(path.clone())).await;
        dispatch(&mut app, Message::Notes(super::super::Action::Toggle)).await;
        let action = |a| Message::Notes(super::super::Action::Images(path.clone(), a));
        dispatch(&mut app, action(Action::Delete(image.clone()))).await;
        assert!(image.thumbnail().exists());
        dispatch(&mut app, footer_key(keyboard::key::Named::Escape)).await;
        assert!(app.right_panel == Some(RightPanel::Notes));
        dispatch(&mut app, action(Action::Delete(image.clone()))).await;
        assert!(
            image.thumbnail().exists(),
            "Escape disarmed the first click"
        );
        dispatch(&mut app, action(Action::Open(image.clone()))).await;
        assert!(
            matches!(&app.modal, Some(Modal::NoteImage(path)) if *path == image.original_path())
        );
        dispatch(&mut app, Message::Dismiss).await;
        assert!(image.thumbnail().exists());
        dispatch(&mut app, action(Action::Delete(image.clone()))).await;
        assert!(image.thumbnail().exists());
        dispatch(&mut app, action(Action::Delete(image.clone()))).await;
        assert!(!image.thumbnail().exists());
        assert!(store.note_images(&path).unwrap().is_empty());
    }
}
