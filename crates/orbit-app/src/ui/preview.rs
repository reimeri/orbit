//! Transient, read-only local file previews. The chat transcript owns no preview data.
mod file;
mod highlight;
mod pdf;

#[cfg(test)]
mod tests;
use super::*;

use file::{Content, View};
use iced::widget::{column, image, table};

const HEADER_HEIGHT: f32 = 32.;

#[derive(Clone, Debug)]
pub enum Action {
    Loaded(u64, Result<Arc<file::File>, String>),
    ShowImage(String),
    HideImage(String),
    Thumbnail(u64, String, Result<image::Handle, String>),
    Follow(String),
    Editor(text_editor::Action),
    Page(u32),
    PageRendered(u64, u64, Result<image::Handle, String>),
    CopyPath,
    Menu,
    ToggleSource,
    Reload,
    External,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Page(u32),
    Rendered,
    Source,
    Line(usize),
}

pub(super) struct State {
    pub owner: Option<String>,
    pub(super) copied_until: Option<std::time::Instant>,
    path: PathBuf,
    name: Option<OsString>,
    mode: Mode,
    loaded: Option<Result<Arc<file::File>, String>>,
    editor: text_editor::Content,
    visible_lines: usize,
    page_image: Option<Result<image::Handle, String>>,
    page_request: u64,
    markdown: markdown::Content,
    inline: HashMap<String, InlineImage>,
    snapshot: bool,
    task: iced::task::Handle,
}

struct InlineImage {
    result: Option<Result<image::Handle, String>>,
    task: iced::task::Handle,
}

fn msg(action: Action) -> Message {
    Message::Preview(action)
}

impl App {
    pub(super) fn follow_link(
        &mut self,
        destination: Result<LinkDestination, String>,
    ) -> Task<Message> {
        match destination {
            Ok(LinkDestination::File(path, mode)) => return self.open_preview(path, None, mode),
            Ok(LinkDestination::Web(url)) => self.modal = Some(Modal::Link(url)),
            Err(error) => self.error = Some(error),
        }
        Task::none()
    }

    pub(super) fn open_preview(
        &mut self,
        path: PathBuf,
        name: Option<OsString>,
        mode: Mode,
    ) -> Task<Message> {
        self.set_right_panel(Some(RightPanel::Preview));
        let generation = self.panel_mount;
        let input = path.clone();
        let filename = name.clone();
        let background = self.preset().theme.palette().background;
        let theme = if background.relative_contrast(Color::WHITE)
            > background.relative_contrast(Color::BLACK)
        {
            iced_highlighter::Theme::Base16Ocean
        } else {
            iced_highlighter::Theme::InspiredGitHub
        };
        let (task, handle) = Task::perform(
            async move {
                file::load(input, filename, theme)
                    .await
                    .map(Arc::new)
                    .map_err(|e| format!("{e:#}"))
            },
            move |result| msg(Action::Loaded(generation, result)),
        )
        .abortable();
        let snapshot = name.is_some()
            || self.harness.as_ref().is_some_and(|h| {
                let root = h.store.root();
                path.starts_with(root.join("attachments")) || path.starts_with(root.join("media"))
            });
        self.preview = Some(State {
            path,
            name,
            mode,
            owner: self.selected.clone(),
            copied_until: None,
            loaded: None,
            editor: text_editor::Content::new(),
            visible_lines: 0,
            page_image: None,
            page_request: 0,
            markdown: markdown::Content::new(),
            inline: HashMap::new(),
            snapshot,
            task: handle.abort_on_drop(),
        });
        task
    }

    pub(super) fn preview_action(&mut self, action: Action) -> Task<Message> {
        if self.right_panel != Some(RightPanel::Preview) {
            return Task::none();
        }
        let preview = self.preview.as_mut().expect("mounted preview");
        match action {
            Action::Loaded(id, result) if id == self.panel_mount => {
                if let Ok(file) = &result
                    && let Content::Document {
                        source,
                        view,
                        partial,
                    } = &file.content
                {
                    preview.editor = text_editor::Content::with_text(source);
                    // A trailing newline gives the editor an empty row. In a prefix, the
                    // file bytes of that next line have not actually been displayed.
                    preview.visible_lines = preview.editor.line_count()
                        - usize::from(*partial && source.ends_with(['\n', '\r']));
                    if let Mode::Line(line) = preview.mode {
                        preview.go_to_line(line);
                    }
                    if matches!(view, View::Markdown) {
                        preview.markdown = markdown::Content::parse(source);
                    }
                }
                preview.loaded = Some(result);
                if let Some(Ok(file)) = &preview.loaded
                    && let Content::Pdf { pages } = file.content
                {
                    let page = match preview.mode {
                        Mode::Page(n) => n.min(pages),
                        _ => 1,
                    };
                    return preview.render_page(id, page);
                }
                if matches!(preview.loaded, Some(Ok(_))) && matches!(preview.mode, Mode::Page(_)) {
                    preview.mode = Mode::Rendered;
                }
            }
            Action::Page(page) => {
                if let Some(Ok(file)) = &preview.loaded
                    && let Content::Pdf { pages } = file.content
                    && (1..=pages).contains(&page)
                {
                    return preview.render_page(self.panel_mount, page);
                }
            }
            Action::PageRendered(id, request, result)
                if id == self.panel_mount && request == preview.page_request =>
            {
                preview.page_image = Some(result);
            }
            Action::ShowImage(url) => {
                let destination = link_destination(&url, preview.path.parent());
                let Ok(LinkDestination::File(path, _)) = destination else {
                    return self.follow_link(destination);
                };
                let id = self.panel_mount;
                let key = url.clone();
                let (task, handle) = Task::perform(
                    async move { file::thumbnail(path).await.map_err(|e| format!("{e:#}")) },
                    move |result| msg(Action::Thumbnail(id, key, result)),
                )
                .abortable();
                preview.inline.insert(
                    url,
                    InlineImage {
                        result: None,
                        task: handle.abort_on_drop(),
                    },
                );
                return task;
            }
            Action::HideImage(url) => {
                preview.inline.remove(&url);
            }
            Action::Thumbnail(id, url, result) if id == self.panel_mount => {
                if let Some(inline) = preview.inline.get_mut(&url) {
                    inline.result = Some(result);
                }
            }
            Action::Follow(url) => {
                if let Some(fragment) = url.strip_prefix('#') {
                    if let Some(line) = line_anchor(fragment) {
                        preview.go_to_line(line);
                    } else {
                        self.notice = Some((
                            "Heading navigation isn't available in this preview.".into(),
                            std::time::Instant::now(),
                        ));
                    }
                    return Task::none();
                }
                let dest = link_destination(&url, preview.path.parent());
                return self.follow_link(dest);
            }
            Action::Editor(action) if !action.is_edit() => preview.editor.perform(action),
            Action::Menu => {
                self.file_completion.dismiss();
                self.context_menu = Some(ContextMenu::Preview);
            }
            Action::CopyPath => {
                let (until, timeout) = copy_feedback_timer();
                preview.copied_until = Some(until);
                return Task::batch([
                    iced::clipboard::write(preview.display_path().into_owned()),
                    timeout,
                ]);
            }
            Action::ToggleSource => {
                self.context_menu = None;
                preview.mode = if preview.mode == Mode::Rendered {
                    Mode::Source
                } else {
                    Mode::Rendered
                };
            }
            Action::Reload => {
                // Anchors apply when following a link, not each time its file is reread.
                let mode = match preview.mode {
                    Mode::Line(_) => Mode::Source,
                    mode => mode,
                };
                let (path, name) = (preview.path.clone(), preview.name.clone());
                return self.open_preview(path, name, mode);
            }
            Action::External if preview.snapshot => {
                let path = preview.path.clone();
                let name = preview
                    .name
                    .clone()
                    .unwrap_or_else(|| path.file_name().expect("snapshot filename").to_owned());
                return Task::perform(
                    async move {
                        let copy = tokio::task::spawn_blocking(move || file::external_copy(&path, &name, Path::new("/tmp")))
                        .await.map_err(|e| e.to_string())?.map_err(|e| format!("Could not make a temporary copy: {e:#}. The chat snapshot is unchanged; retry or copy it manually."))?;
                        open_external(copy.into_os_string()).await
                    },
                    Message::External,
                );
            }
            Action::External => return external(preview.path.clone()),
            _ => {}
        }
        Task::none()
    }

    pub(super) fn preview_panel(&self) -> Element<'_, Message> {
        let p = self.preview.as_ref().expect("mounted preview");
        let name = p
            .name
            .as_deref()
            .or_else(|| p.path.file_name())
            .unwrap_or(p.path.as_os_str())
            .to_string_lossy();
        let tip = if p.copied_until.is_some() {
            column![text("Path copied").size(12)]
        } else {
            let mut metadata = column![
                text(p.display_path())
                    .size(12)
                    .wrapping(text::Wrapping::WordOrGlyph)
            ]
            .spacing(3);
            if let Some(Ok(file)) = &p.loaded {
                metadata = metadata.push(text(format!("{} bytes", file.bytes)).size(12));
            }
            metadata
        };
        let title = tooltip(
            theme::button(crate::ellipsized_text::shrinking_ellipsized_text(
                &name, 20., None,
            ))
            .padding([4, 2])
            .style(theme::text_button)
            .on_press(msg(Action::CopyPath)),
            container(tip).max_width(480),
            tooltip::Position::Bottom,
        )
        .style(theme::footer_surface);
        let mut header = widget::row![container(title).width(Fill)]
            .spacing(4)
            .align_y(iced::Center);
        let body: Element<'_, Message> = match &p.loaded {
            None => text("Loading…").size(13).style(theme::muted).into(),
            Some(Err(e)) => text(format!("Could not preview this file: {e}"))
                .size(13)
                .into(),
            Some(Ok(file)) => match &file.content {
                Content::Pdf { pages } => {
                    let Mode::Page(page) = p.mode else {
                        unreachable!("PDF page selected on load")
                    };
                    let nav = |icon: Icon, label: &'static str, target: Option<u32>| {
                        icon_tip(
                            theme::button(container(icon.view(16.)).center(HEADER_HEIGHT))
                                .padding(0)
                                .style(theme::text_button)
                                .on_press_maybe(target.map(|n| msg(Action::Page(n)))),
                            label,
                        )
                    };
                    header = header
                        .push(nav(
                            Icon::ArrowLeft,
                            "Previous page",
                            (page > 1).then(|| page - 1),
                        ))
                        .push(text(format!("{page} / {pages}")).size(12))
                        .push(nav(
                            Icon::ArrowRight,
                            "Next page",
                            (page < *pages).then(|| page + 1),
                        ));
                    match &p.page_image {
                        Some(Ok(handle)) => picture(handle),
                        Some(Err(error)) => text(format!("Could not render page {page}: {error}. Reload the PDF or open it in its default app.")).size(13).into(),
                        None => text(format!("Loading page {page}…")).size(13).style(theme::muted).into(),
                    }
                }
                Content::Picture(handle) => picture(handle),
                Content::Unsupported => text("No built-in preview for this file.")
                    .size(13)
                    .style(theme::muted)
                    .into(),
                Content::Document { view, partial, .. } => {
                    let source = p.mode != Mode::Rendered || matches!(view, View::Text(_));
                    let missing_line = match p.mode {
                        Mode::Line(line) if line > p.visible_lines => Some(line),
                        _ => None,
                    };
                    let sample = if source || matches!(view, View::Markdown) {
                        *partial
                    } else {
                        matches!(view, View::Table { partial: true, .. })
                    };
                    if sample || missing_line.is_some() {
                        let mut info = column![].spacing(3);
                        if let Some(line) = missing_line {
                            info = info.push(
                                text(format!("Line {line} is outside this preview.")).size(12),
                            );
                        }
                        if sample {
                            info =
                                info.push(text("Open externally for the complete file.").size(12));
                        }
                        header = header.push(
                            tooltip(
                                text(if sample { "Sample" } else { "Line unavailable" })
                                    .size(12)
                                    .style(theme::muted),
                                info,
                                tooltip::Position::Bottom,
                            )
                            .style(theme::footer_surface),
                        );
                    }
                    if source {
                        use text_editor::Binding;
                        let editor = text_editor(&p.editor)
                            .font(iced::Font::MONOSPACE)
                            .size(self.catalog.settings.font_size)
                            .height(Fill)
                            .style(theme::transparent_editor)
                            .key_binding(|event| {
                                Binding::from_key_press(event).filter(|binding| {
                                    matches!(
                                        binding,
                                        Binding::Copy
                                            | Binding::Move(_)
                                            | Binding::Select(_)
                                            | Binding::SelectAll
                                            | Binding::Unfocus
                                    )
                                })
                            })
                            .on_action(|a| msg(Action::Editor(a)));
                        if let View::Text(Some(lines)) = view {
                            editor
                                .highlight_with::<highlight::Prepared>(
                                    lines.clone(),
                                    |format, theme| {
                                        let mut style = *format;
                                        style.color = style.color.map(|ink| {
                                            theme::contrasting_ink(ink, theme::colors(theme).panel)
                                        });
                                        style
                                    },
                                )
                                .into()
                        } else {
                            editor.into()
                        }
                    } else {
                        match view {
                            View::Markdown => scroll(markdown::view_with(
                                p.markdown.items(),
                                markdown::Settings::with_text_size(
                                    self.catalog.settings.font_size,
                                    theme::markdown_style(&self.preset().theme),
                                ),
                                &DocumentViewer(&p.inline),
                            ))
                            .height(Fill)
                            .into(),
                            View::Svg(Ok((handle, size))) => container(container(picture(handle)).max_width(size.width).max_height(size.height)).center(Fill).into(),
                            View::Svg(Err(error)) => text(format!("Could not render SVG: {error}. Choose ⋯ → Show source to inspect it.")).size(13).into(),
                            View::Table { rows, .. } => csv_table(rows),
                            View::Text(_) => unreachable!("text always uses source view"),
                        }
                    }
                }
            },
        };
        let control = |icon: Icon, label: &'static str, action| {
            icon_tip(
                theme::button(container(icon.view(18.)).center(HEADER_HEIGHT))
                    .padding(0)
                    .style(theme::text_button)
                    .on_press(msg(action)),
                label,
            )
        };
        let header = header
            .push(control(
                Icon::ArrowUpRight,
                if p.snapshot {
                    "Open a copy in default app"
                } else {
                    "Open in default app"
                },
                Action::External,
            ))
            .push(control(Icon::Ellipsis, "File options", Action::Menu))
            .height(HEADER_HEIGHT);
        self.panel_container(column![header, body].spacing(8))
    }

    pub(super) fn preview_popup(&self) -> Element<'_, Message> {
        let p = self.preview.as_ref().expect("mounted preview");
        let choice = |icon: Icon, label: &'static str, action| {
            theme::button(icon.label(label, 13.))
                .width(Fill)
                .padding([6, 9])
                .style(theme::text_button)
                .on_press(msg(action))
        };
        let mut choices = column![choice(Icon::RefreshCw, "Reload", Action::Reload)];
        if let Some(Ok(file)) = &p.loaded
            && matches!(
                &file.content,
                Content::Document {
                    view: View::Markdown | View::Svg(_) | View::Table { .. },
                    ..
                }
            )
        {
            let (icon, label) = if p.mode == Mode::Rendered {
                (Icon::FileCode, "Show source")
            } else {
                (Icon::BookOpen, "Show preview")
            };
            choices = choices.push(choice(icon, label, Action::ToggleSource));
        }
        container(opaque(
            container(choices.spacing(2))
                .padding(5)
                .width(160)
                .style(card),
        ))
        .align_right(Fill)
        .padding(
            iced::Padding::ZERO
                .top(RIGHT_PANEL_PADDING + HEADER_HEIGHT + 4.)
                .right(RAIL_WIDTH + theme::SCROLLBAR_EDGE_INSET),
        )
        .into()
    }
}

fn picture(handle: &image::Handle) -> Element<'_, Message> {
    image(handle.clone())
        .width(Fill)
        .height(Fill)
        .content_fit(iced::ContentFit::Contain)
        .into()
}

impl State {
    fn render_page(&mut self, mount: u64, page: u32) -> Task<Message> {
        self.mode = Mode::Page(page);
        self.page_request += 1;
        let request = self.page_request;
        self.page_image = None;
        let path = self.path.clone();
        let (task, handle) = Task::perform(
            async move { pdf::render(&path, page).await.map_err(|e| format!("{e:#}")) },
            move |result| msg(Action::PageRendered(mount, request, result)),
        )
        .abortable();
        self.task = handle.abort_on_drop();
        task
    }

    pub(super) fn stop_loading(&self) {
        self.task.abort();
        for image in self.inline.values() {
            image.task.abort();
        }
    }

    fn display_path(&self) -> std::borrow::Cow<'_, str> {
        self.path
            .to_str()
            .map(std::borrow::Cow::Borrowed)
            .unwrap_or_else(|| {
                // The text clipboard cannot represent arbitrary Unix filename bytes.
                url::Url::from_file_path(&self.path)
                    .expect("absolute preview path")
                    .to_string()
                    .into()
            })
    }

    fn go_to_line(&mut self, line: usize) {
        self.mode = Mode::Line(line);
        if line <= self.visible_lines {
            self.editor.move_to(text_editor::Cursor {
                position: text_editor::Position {
                    line: line - 1,
                    column: 0,
                },
                selection: None,
            });
            self.editor
                .with_editor_mut(|editor| editor.scroll_to(line - 1, 0.));
        }
    }
}

struct DocumentViewer<'a>(&'a HashMap<String, InlineImage>);
impl<'a> markdown::Viewer<'a, Message> for DocumentViewer<'a> {
    fn on_link_click(url: String) -> Message {
        msg(Action::Follow(url))
    }
    fn image(
        &self,
        settings: markdown::Settings,
        url: &'a String,
        _: &'a str,
        alt: &markdown::Text,
    ) -> Element<'a, Message> {
        let active = self.0.get(url);
        let action = msg(Action::ShowImage(url.clone()));
        let body: Element<'_, Message> = match active.map(|i| &i.result) {
            Some(Some(Ok(handle))) => {
                let picture = theme::button(
                    container(image(handle.clone()).content_fit(iced::ContentFit::ScaleDown))
                        .max_height(360),
                )
                .padding(0)
                .style(theme::text_button)
                .on_press(Self::on_link_click(url.clone()));
                let hide = theme::button(text("Hide image").size(12))
                    .style(theme::text_button)
                    .on_press(msg(Action::HideImage(url.clone())));
                return column![picture, hide].spacing(3).into();
            }
            Some(Some(Err(e))) => text(format!("Could not show image: {e} · Retry")).into(),
            Some(None) => return text("Loading image…").into(),
            None => {
                let label: String = alt
                    .spans(settings.style)
                    .iter()
                    .map(|s| s.text.as_ref())
                    .collect();
                text(format!(
                    "Show image: {}",
                    if label.is_empty() { url } else { &label }
                ))
                .into()
            }
        };
        theme::button(body)
            .style(theme::text_button)
            .on_press(action)
            .into()
    }
}

fn csv_table(rows: &[Vec<String>]) -> Element<'_, Message> {
    let Some((header, data)) = rows.split_first() else {
        return text("No complete rows to display.").into();
    };
    let width = rows.iter().map(Vec::len).max().expect("header row");
    let columns = (0..width).map(|i| {
        table::column(
            text(header.get(i).map_or("", String::as_str)).size(13),
            move |row: &Vec<String>| text(row.get(i).map_or("", String::as_str)).size(13),
        )
        .width(150)
    });
    let table = table::table(columns, data.iter())
        .width(iced::Length::Shrink)
        .padding(5);
    scroll(table)
        .direction(scrollable::Direction::Both {
            horizontal: crate::scrollbar::rail(),
            vertical: crate::scrollbar::rail(),
        })
        .width(Fill)
        .height(Fill)
        .into()
}
