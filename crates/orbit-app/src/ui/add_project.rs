//! Add-project path palette. Only changing directories does filesystem work.
use super::*;
use iced::keyboard::key::Named;
use iced::widget::column;

const ROW: f32 = 42.;
const VISIBLE: usize = 5;
const LIST: &str = "project-folders";

#[derive(Clone, Debug)]
pub enum Action {
    Listed(u64, Result<Arc<[Folder]>, String>),
    Scroll(f32),
    Choose(String),
}

#[derive(Debug)]
pub struct Folder {
    name: String,
    folded: String,
    icon: Icon,
}

#[derive(Default)]
pub(super) struct Picker {
    home: Option<PathBuf>,
    directory: PathBuf,
    pending: Option<u64>,
    pub(super) after_load: Vec<Named>,
    query: String,
    candidates: Vec<usize>,
    folders: Arc<[Folder]>,
    matches: Vec<usize>,
    selected: Option<usize>,
    offset: f32,
    error: Option<String>,
}

fn parts(input: &str) -> (&str, &str) {
    if input == "~" {
        return ("~/", "");
    }
    input.split_at(input.rfind('/').map_or(0, |i| i + 1))
}

fn list(directory: &Path, home: bool) -> std::io::Result<Arc<[Folder]>> {
    let mut folders = Vec::new();
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if !kind.is_dir() && !(kind.is_symlink() && entry.path().is_dir()) {
            continue;
        }
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let folded = name.to_lowercase();
        let icon = match (home, folded.as_str()) {
            (true, "desktop") => Icon::Monitor,
            (true, "documents") => Icon::FileText,
            (true, "downloads") => Icon::Download,
            (true, "pictures") => Icon::Image,
            (true, "music") => Icon::Music,
            (true, "videos") => Icon::Clapperboard,
            (true, "work") => Icon::Briefcase,
            (true, "projects" | "code" | "dev") => Icon::FileCode,
            _ => Icon::Folder,
        };
        folders.push(Folder { name, folded, icon });
    }
    folders.sort_unstable_by(|a, b| a.folded.cmp(&b.folded).then_with(|| a.name.cmp(&b.name)));
    Ok(folders.into())
}

impl Picker {
    fn expand(&self, input: &str) -> PathBuf {
        if let Some(home) = &self.home
            && let Ok(relative) = Path::new(input).strip_prefix("~")
        {
            return home.join(relative);
        }
        PathBuf::from(input)
    }

    fn filter(&mut self, leaf: &str) -> Task<Message> {
        let query = leaf.to_lowercase();
        // A longer query can only narrow the previous candidates. Keep these
        // alphabetical, independent of how we rank them for display.
        if self.query.is_empty() || !query.starts_with(&self.query) {
            let hidden = query.starts_with('.');
            self.candidates.clear();
            self.candidates.extend(
                (0..self.folders.len())
                    .filter(|&i| hidden || !self.folders[i].name.starts_with('.')),
            );
        }
        let folders = &self.folders;
        self.matches.clear();
        if query.is_empty() {
            self.matches.extend_from_slice(&self.candidates);
        } else {
            self.candidates
                .retain(|&i| folders[i].folded.contains(&query));
            for prefix in [true, false] {
                self.matches.extend(
                    self.candidates
                        .iter()
                        .copied()
                        .filter(|&i| folders[i].folded.starts_with(&query) == prefix),
                );
            }
            if let Some(exact) = self
                .matches
                .iter()
                .take_while(|&&i| folders[i].folded == query)
                .position(|&i| folders[i].name == leaf)
            {
                self.matches[..=exact].rotate_right(1);
            }
        }
        self.query = query;
        self.selected = (!self.matches.is_empty() && !matches!(leaf, "" | "." | "..")).then_some(0);
        self.scroll_to(0.)
    }

    fn scroll_to(&mut self, offset: f32) -> Task<Message> {
        if self.offset == offset {
            return Task::none();
        }
        self.offset = offset;
        widget::operation::scroll_to(LIST, scrollable::AbsoluteOffset { x: 0., y: offset })
    }

    fn selected(&self) -> Option<&Folder> {
        self.selected.map(|i| &self.folders[self.matches[i]])
    }
}

impl App {
    pub(super) fn open_add_project(&mut self, home: Option<PathBuf>) -> Task<Message> {
        self.modal = Some(Modal::AddProject);
        self.add_project = Picker {
            home,
            ..Default::default()
        };
        let path = if self.add_project.home.is_some() {
            "~/"
        } else {
            "/"
        };
        self.set_project_path(path.to_owned())
    }

    fn set_project_path(&mut self, path: String) -> Task<Message> {
        Task::batch([
            self.update_inner(Message::ModalInput(path)),
            widget::operation::focus("modal-input"),
        ])
    }

    pub(super) fn choose_project_folder(&mut self, path: PathBuf) -> Task<Message> {
        let path = match self
            .add_project
            .home
            .as_ref()
            .and_then(|h| path.strip_prefix(h).ok())
        {
            Some(relative) => Path::new("~").join(relative),
            None => path,
        };
        self.set_project_path(format!(
            "{}/",
            path.display().to_string().trim_end_matches('/')
        ))
    }

    pub(super) fn update_project_folders(&mut self) -> Task<Message> {
        let picker = &mut self.add_project;
        let (prefix, leaf) = parts(&self.modal_input);
        let directory = picker.expand(if prefix.is_empty() { "." } else { prefix });
        picker.after_load.clear();
        if directory == picker.directory {
            return if picker.pending.is_none() {
                picker.filter(leaf)
            } else {
                Task::none()
            };
        }

        // Keep the previous rows mounted but inert until the replacement arrives.
        // An in-flight scan also serves subsequent edits of its final component.
        let request = self.project_request;
        let home = picker.home.as_ref() == Some(&directory);
        picker.directory = directory.clone();
        picker.pending = Some(request);
        picker.selected = None;
        picker.error = None;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || list(&directory, home))
                    .await
                    .expect("project directory scan")
                    .map_err(|e| e.to_string())
            },
            move |result| Message::ProjectPicker(Action::Listed(request, result)),
        )
    }

    pub(super) fn project_picker_action(&mut self, action: Action) -> Task<Message> {
        if !matches!(self.modal, Some(Modal::AddProject)) {
            return Task::none();
        }
        let picker = &mut self.add_project;
        match action {
            Action::Listed(request, result) if picker.pending == Some(request) => {
                picker.pending = None;
                picker.query.clear();
                match result {
                    Ok(folders) => picker.folders = folders,
                    Err(error) => {
                        picker.folders = Arc::default();
                        picker.error = Some(error);
                    }
                }
                let mut task = picker.filter(parts(&self.modal_input).1);
                for key in std::mem::take(&mut picker.after_load) {
                    if key == Named::Enter {
                        task = task.chain(self.update_inner(Message::Confirm));
                    } else if self.add_project.error.is_none() {
                        task = task.chain(self.project_picker_key(key));
                    }
                }
                task
            }
            Action::Listed(..) => Task::none(),
            Action::Scroll(offset) => {
                picker.offset = offset;
                Task::none()
            }
            Action::Choose(name) => {
                let (prefix, _) = parts(&self.modal_input);
                self.set_project_path(format!("{prefix}{name}/"))
            }
        }
    }

    pub(super) fn project_picker_key(&mut self, key: Named) -> Task<Message> {
        let picker = &mut self.add_project;
        if picker.pending.is_some() {
            picker.after_load.push(key);
            return Task::none();
        }
        if key == Named::Tab && picker.error.is_some() {
            picker.directory.clear();
            return self.set_project_path(self.modal_input.clone());
        }
        let n = picker.matches.len();
        if n == 0 {
            return Task::none();
        }
        if key == Named::Tab {
            let name = picker.folders[picker.matches[picker.selected.unwrap_or(0)]]
                .name
                .clone();
            return self.project_picker_action(Action::Choose(name));
        }
        let index = if key == Named::ArrowDown {
            picker.selected.map_or(0, |i| (i + 1) % n)
        } else {
            picker.selected.map_or(n - 1, |i| (i + n - 1) % n)
        };
        picker.selected = Some(index);
        let top = index as f32 * ROW;
        let bottom = top + ROW - VISIBLE as f32 * ROW;
        picker.scroll_to(picker.offset.clamp(bottom, top))
    }

    pub(super) fn project_to_add(&mut self) -> Option<PathBuf> {
        let picker = &mut self.add_project;
        let (prefix, leaf) = parts(&self.modal_input);
        if picker.pending.is_some() && (!leaf.is_empty() || !picker.after_load.is_empty()) {
            picker.after_load.push(Named::Enter);
            return None;
        }
        Some(match picker.selected() {
            Some(folder) => picker.expand(prefix).join(&folder.name),
            None => picker.expand(&self.modal_input),
        })
    }
}

impl Folder {
    // Match in the folded form, but highlight and complete the original spelling.
    fn highlight(&self, query: &str) -> std::ops::Range<usize> {
        let start = self.folded.find(query).expect("filtered folder");
        if query.is_empty() || self.name.is_ascii() {
            return start..start + query.len();
        }
        let mut folded = 0;
        let mut original = 0;
        for (i, ch) in self.name.char_indices() {
            if folded <= start {
                original = i;
            }
            folded += ch.to_lowercase().map(char::len_utf8).sum::<usize>();
            if folded >= start + query.len() {
                return original..i + ch.len_utf8();
            }
        }
        unreachable!("match belongs to this folder")
    }
}

fn keycap(content: impl Into<Element<'static, Message>>) -> Element<'static, Message> {
    container(content)
        .padding([0, 5])
        .center_y(20)
        .style(theme::keycap)
        .into()
}

impl App {
    pub(super) fn add_project_view(&self) -> Element<'_, Message> {
        let c = &self.preset().colors;
        let picker = &self.add_project;
        let (prefix, leaf) = parts(&self.modal_input);
        let query = picker.query.as_str();
        let input = text_input("", &self.modal_input)
            .id("modal-input")
            .padding(0)
            .font(iced::Font::MONOSPACE)
            .size(22)
            .style(theme::palette_input)
            .on_input(Message::ModalInput);
        // Keep the preview out of the editable value, selection and clipboard.
        let mut path = stack![input].clip(true);
        if let Some(folder) = picker.selected()
            && folder.folded.starts_with(query)
        {
            let suffix = &folder.name[folder.highlight(query).end..];
            path = path.push(
                widget::rich_text::<(), _, _, _>(vec![
                    widget::span(self.modal_input.as_str()).color(Color::TRANSPARENT),
                    widget::span(format!("{suffix}/")).color(c.muted.scale_alpha(0.8)),
                ])
                .font(iced::Font::MONOSPACE)
                .size(22)
                .height(Fill)
                .align_y(iced::Center)
                .wrapping(text::Wrapping::None),
            );
        }
        let header = column![
            row![
                Icon::FolderPlus.colored(18., c.accent),
                theme::primary_label("Add project").size(15),
            ]
            .align_y(iced::Center)
            .spacing(9),
            row![Icon::ChevronRight.colored(20., c.accent), path]
                .align_y(iced::Center)
                .spacing(12)
        ]
        .spacing(19);

        let label = match prefix {
            "~/" => "Home folders".to_owned(),
            "" => "Current folder".to_owned(),
            "/" => "Folders in /".to_owned(),
            _ => format!("Folders in {}", prefix.trim_end_matches('/')),
        };
        let caption = row![
            ellipsized_text(&label, 13., Some(c.muted)),
            keycap(Icon::ArrowUp.view(12.)),
            keycap(Icon::ArrowDown.view(12.)),
            text("Navigate").size(12).style(theme::muted)
        ]
        .spacing(5)
        .align_y(iced::Center);

        // Only construct visible rows and a little overscan, even in huge directories.
        let n = picker.matches.len();
        let first = ((picker.offset / ROW) as usize)
            .saturating_sub(VISIBLE)
            .min(n);
        let end = (first + 3 * VISIBLE + 1).min(n);
        let mut rows = column![space().height(first as f32 * ROW)];
        for i in first..end {
            let folder = &picker.folders[picker.matches[i]];
            let active = picker.selected == Some(i);
            let name = &folder.name;
            let title = if !query.is_empty() && picker.pending.is_none() {
                let range = folder.highlight(query);
                container(
                    widget::rich_text::<(), _, _, _>(vec![
                        widget::span(&name[..range.start]),
                        widget::span(&name[range.clone()]).color(c.accent),
                        widget::span(&name[range.end..]),
                    ])
                    .size(15)
                    .width(Fill)
                    .color(c.text)
                    .wrapping(text::Wrapping::None),
                )
                .clip(true)
                .width(Fill)
                .into()
            } else {
                ellipsized_text(name, 15., Some(c.text))
            };
            let mut line = row![folder.icon.view(18.), title]
                .spacing(13)
                .align_y(iced::Center);
            if active {
                line = line.push(
                    row![keycap(text("Tab").size(12)), text("Complete").size(12)]
                        .spacing(7)
                        .align_y(iced::Center),
                );
            } else {
                line = line.push(Icon::ChevronRight.colored(15., c.muted));
            }
            rows = rows.push(
                theme::button(container(line).center_y(ROW))
                    .padding([0, 12])
                    .width(Fill)
                    .style(move |t, s| theme::palette_row(t, s, active))
                    .on_press_maybe(
                        picker
                            .pending
                            .is_none()
                            .then(|| Message::ProjectPicker(Action::Choose(name.clone()))),
                    ),
            );
        }
        rows = rows.push(space().height((n - end) as f32 * ROW));
        if n == 0 && picker.pending.is_none() {
            let hint = match &picker.error {
                Some(error) => format!("Cannot list folders: {error}. Press Tab to retry."),
                None if leaf.is_empty() => "No subfolders".to_owned(),
                None => "No matching folders".to_owned(),
            };
            rows = rows.push(container(text(hint).size(14).style(theme::muted)).padding(12));
        }
        let folders = scroll(rows.width(Fill))
            .id(LIST)
            .height(ROW * VISIBLE as f32)
            .on_scroll(|v| Message::ProjectPicker(Action::Scroll(v.absolute_offset().y)));

        let footer = row![
            theme::button(Icon::FolderOpen.label("Browse folders…", 14.))
                .style(theme::text_button)
                .on_press(Message::Browse),
            space().width(Fill),
            theme::button(
                row![text("Cancel").size(14), keycap(text("Esc").size(11))]
                    .align_y(iced::Center)
                    .spacing(8)
            )
            .padding([7, 11])
            .style(theme::text_button)
            .on_press(Message::Dismiss),
            theme::button(
                row![
                    theme::primary_label("Add project").size(14),
                    keycap(Icon::CornerDownLeft.view(13.))
                ]
                .align_y(iced::Center)
                .spacing(8)
            )
            .padding([7, 11])
            .style(theme::palette_action)
            .on_press(Message::Confirm),
        ]
        .spacing(5)
        .align_y(iced::Center);
        let mut content = column![
            container(header).padding([19, 22]),
            widget::rule::horizontal(1),
            container(caption).padding([12, 22]),
            container(folders).padding(
                iced::Padding::ZERO
                    .left(10)
                    .right(10. - crate::scrollbar::GUTTER)
                    .bottom(10)
            ),
        ];
        if let Some(error) = &self.error {
            content =
                content.push(container(text(error).size(13).color(c.danger)).padding([6, 22]));
        }
        container(
            content.push(widget::rule::horizontal(1)).push(
                container(footer)
                    .padding([13, 16])
                    .style(theme::palette_footer),
            ),
        )
        .width(622)
        .padding(1)
        .style(card)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expanding_lowercase_highlights_the_original_characters() {
        let folder = Folder {
            name: "İstanbul".into(),
            folded: "i\u{307}stanbul".into(),
            icon: Icon::Folder,
        };
        assert_eq!(&folder.name[folder.highlight("stan")], "stan");
        assert_eq!(&folder.name[folder.highlight("i")], "İ");
    }
}
