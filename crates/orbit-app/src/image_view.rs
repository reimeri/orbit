//! Images decode off the UI thread. Chat uses static thumbnails; only the modal animates.
use crate::icons::{Icon, tip as icon_tip};
use crate::{recent_previews::RecentPreviews, theme};
use iced::{
    Element, Rectangle, Size, Subscription, Task,
    advanced::image as image_primitive,
    widget::{column, container, hover, image, mouse_area, row, text},
};
use orbit_core::{
    chat_attachment::ChatAttachment,
    media::{Frame, Media},
    recording::Recording,
};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Debug)]
pub enum Message {
    Thumbnail(PathBuf, Option<Result<image::Handle, String>>),
    Loaded(u64, PathBuf, Result<Arc<Vec<DisplayFrame>>, String>),
    Toggle,
    Tick(Instant),
}
#[derive(Clone, Debug)]
pub struct DisplayFrame {
    handle: image::Handle,
    delay: Duration,
    // Pin the first frame while the viewer owns it: CPU decode alone does not
    // guarantee a large image can be drawn by WGPU in the next frame.
    allocation: Option<image_primitive::Allocation>,
}
#[derive(Default)]
pub struct Viewer {
    thumbnails: HashMap<PathBuf, Result<image::Handle, String>>,
    pending: HashSet<PathBuf>,
    current: Option<PathBuf>,
    frames: Option<Result<Arc<Vec<DisplayFrame>>, String>>,
    index: usize,
    playing: bool,
    deadline: Option<Instant>,
    wanted: Arc<Mutex<HashSet<PathBuf>>>,
    generation: u64,
    cancel: Arc<AtomicBool>,
    transition: Option<Transition>,
}
pub(crate) static DECODERS: LazyLock<Arc<tokio::sync::Semaphore>> =
    LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(2)));
fn handles(frames: Vec<Frame>) -> Arc<Vec<DisplayFrame>> {
    Arc::new(
        frames
            .into_iter()
            .map(|f| DisplayFrame {
                handle: image::Handle::from_rgba(f.width, f.height, f.rgba),
                delay: f.delay,
                allocation: None,
            })
            .collect(),
    )
}
const ZOOM_DURATION: Duration = Duration::from_millis(250);
const GIF_CONTROLS_HEIGHT: f32 = 40.;

struct Motion {
    started: Instant,
    from: f32,
    to: f32,
}
struct Transition {
    source: crate::image_transition::Source,
    natural: Size,
    controls: f32,
    controls_motion: Option<Motion>,
    return_to_source: bool,
    close_from: f32,
    amount: f32,
    motion: Option<Motion>,
    closing: bool,
}
impl Transition {
    fn advance(&mut self, now: Instant) {
        for (value, motion) in [
            (&mut self.amount, &mut self.motion),
            (&mut self.controls, &mut self.controls_motion),
        ] {
            if let Some(current) = motion {
                let duration = ZOOM_DURATION.as_secs_f32() * (current.to - current.from).abs();
                let t = (now.saturating_duration_since(current.started).as_secs_f32() / duration)
                    .min(1.);
                let eased = 1. - (1. - t).powi(3);
                *value = current.from + (current.to - current.from) * eased;
                if t >= 1. {
                    *motion = None;
                }
            }
        }
    }
    fn animating(&self) -> bool {
        self.motion.is_some() || self.controls_motion.is_some()
    }
}

fn modal_bounds(natural: Size, window: Size, controls: f32) -> Rectangle {
    let scale = ((window.width - 2. * MODAL_MARGIN).max(1.) / natural.width)
        .min((window.height - 2. * MODAL_MARGIN - controls).max(1.) / natural.height)
        .min(1.);
    let size = natural * scale;
    Rectangle::new(
        iced::Point::new(
            (window.width - size.width) / 2.,
            (window.height - size.height - controls) / 2.,
        ),
        size,
    )
}

const MODAL_MARGIN: f32 = 24.;
const INFO_PADDING: f32 = 8.;
const INFO_TITLE_SIZE: f32 = 14.;
const INFO_DETAIL_SIZE: f32 = 12.;
const INFO_LINE_SPACING: f32 = 2.;
pub(crate) const ATTACHMENT_SIDE: f32 = 72.;

/// File drops have a basename; a raw clipboard attachment may only identify its MIME type.
fn file_icon(name: &str, mime: Option<&str>) -> Icon {
    let mime = mime
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap()
        .trim()
        .to_ascii_lowercase();
    let kind = mime.split('/').next().unwrap();
    match kind {
        "video" => return Icon::Clapperboard,
        "audio" => return Icon::Music,
        "image" => return Icon::Image,
        _ => {}
    }
    let ext = Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match crate::attachments::file_extension(&mime).unwrap_or(&ext) {
        "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "mpeg" | "mpg" | "ogv" => {
            Icon::Clapperboard
        }
        "mp3" | "m4a" | "wav" | "flac" | "aac" | "ogg" | "opus" | "aiff" => Icon::Music,
        "pdf" | "txt" | "md" | "rtf" | "doc" | "docx" | "odt" | "epub" => Icon::FileText,
        "csv" | "tsv" | "xls" | "xlsx" | "ods" => Icon::Sheet,
        "ppt" | "pptx" | "odp" => Icon::Presentation,
        "zip" | "tar" | "gz" | "bz2" | "xz" | "7z" | "rar" => Icon::Archive,
        "rs" | "py" | "js" | "jsx" | "ts" | "tsx" | "c" | "cpp" | "h" | "java" | "go" | "sh"
        | "css" | "html" | "json" | "xml" | "yaml" | "yml" | "toml" => Icon::FileCode,
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "heic" | "avif" | "bmp" | "tif"
        | "tiff" | "ico" => Icon::Image,
        _ if kind == "text" => Icon::FileText,
        _ => Icon::File,
    }
}

fn recording_caption(mut caption: String, recording: Option<&Recording>) -> String {
    match recording {
        Some(Recording::Audio { .. }) => caption.push_str(" · Native audio on Astra"),
        Some(Recording::LocalOnly { reason }) => {
            caption.push_str(" · File only: ");
            caption.push_str(reason);
        }
        None => {}
    }
    caption
}

pub fn file_row(
    name: &str,
    mime: Option<&str>,
    recording: Option<&Recording>,
    caption: String,
    muted: iced::Color,
) -> Element<'static, crate::ui::Message> {
    row![
        file_icon(name, mime).colored(14., muted),
        text(recording_caption(caption, recording))
            .size(11)
            .color(muted)
    ]
    .spacing(5)
    .align_y(iced::Center)
    .into()
}

pub enum PendingAttachment {
    Adding,
    Queued,
}
impl PendingAttachment {
    pub fn view<'a>(self) -> Element<'a, crate::ui::Message> {
        let content = match self {
            Self::Adding => Icon::LoaderCircle.spinning(18., true),
            Self::Queued => column![Icon::Clock.view(18.), text("Queued").size(10)]
                .spacing(4)
                .align_x(iced::Center)
                .into(),
        };
        container(content)
            .center_x(ATTACHMENT_SIDE)
            .center_y(ATTACHMENT_SIDE)
            .style(theme::card)
            .into()
    }
}

const THUMBNAIL_MAX_WIDTH: f32 = 320.;
pub(crate) const THUMBNAIL_MAX_HEIGHT: f32 = 220.;

impl Viewer {
    pub fn prepare(&mut self, recent: &mut RecentPreviews, media: &[Media]) -> Task<Message> {
        let wanted: HashSet<_> = media.iter().filter_map(|m| m.thumbnail.clone()).collect();
        for (path, result) in self.thumbnails.extract_if(|path, _| !wanted.contains(path)) {
            if let Ok(handle) = result {
                recent.store_saved(path, handle);
            }
        }
        *self.wanted.lock().expect("wanted previews") = wanted.clone();
        let mut jobs = Vec::new();
        for path in wanted {
            if self.thumbnails.contains_key(&path) {
                continue;
            }
            if let Some(handle) = recent.take_saved(&path) {
                self.thumbnails.insert(path, Ok(handle));
                continue;
            }
            if !self.pending.insert(path.clone()) {
                continue;
            }
            let wanted = self.wanted.clone();
            jobs.push(Task::perform(
                async move {
                    let input = path.clone();
                    let permit = DECODERS
                        .clone()
                        .acquire_owned()
                        .await
                        .expect("decoder semaphore");
                    let result = tokio::task::spawn_blocking(move || {
                        let _permit = permit;
                        if !wanted.lock().expect("wanted previews").contains(&input) {
                            return None;
                        }
                        Some((|| {
                            let mut frames =
                                orbit_core::media::frames(&input).map_err(|e| format!("{e:#}"))?;
                            let frame = frames.remove(0);
                            Ok(image::Handle::from_rgba(
                                frame.width,
                                frame.height,
                                frame.rgba,
                            ))
                        })())
                    })
                    .await
                    .unwrap_or_else(|e| Some(Err(e.to_string())));
                    (path, result)
                },
                |(p, r)| Message::Thumbnail(p, r),
            ));
        }
        if jobs.is_empty() {
            Task::none()
        } else {
            Task::batch(jobs)
        }
    }
    pub fn thumbnail(&self, media: &Media) -> Element<'_, crate::ui::Message> {
        match media
            .thumbnail
            .as_ref()
            .and_then(|p| self.thumbnails.get(p))
        {
            Some(Ok(handle)) => crate::image_transition::preview(
                theme::button(
                    container(image(handle.clone()).content_fit(iced::ContentFit::Contain))
                        .max_width(THUMBNAIL_MAX_WIDTH)
                        .max_height(THUMBNAIL_MAX_HEIGHT),
                )
                .on_press(crate::ui::Message::OpenImage(media.clone()))
                .style(theme::text_button),
                handle.clone(),
            ),
            Some(Err(error)) => text(format!("Preview unavailable: {error}"))
                .size(12)
                .into(),
            None => text("Loading image preview…").size(12).into(),
        }
    }
    pub fn chat_attachment(
        &self,
        attachment: &ChatAttachment,
        muted: iced::Color,
    ) -> Element<'_, crate::ui::Message> {
        match attachment {
            ChatAttachment::Image(image) => self.thumbnail(image),
            ChatAttachment::File(file) => theme::button(file_row(
                &file.name,
                file.mime.as_deref(),
                file.recording.as_ref(),
                format!("{} · {} bytes", file.name, file.bytes),
                muted,
            ))
            .padding(0)
            .style(theme::text_button)
            .on_press(crate::ui::Message::PreviewAttachment(
                file.snapshot.clone(),
                file.name.clone().into(),
            ))
            .into(),
        }
    }

    pub fn attachment(
        &self,
        attachment: &ChatAttachment,
        remove: crate::ui::Message,
    ) -> Element<'_, crate::ui::Message> {
        let base: Element<'_, crate::ui::Message> = match attachment {
            ChatAttachment::File(file) => {
                let icon = file_icon(&file.name, file.mime.as_deref());
                let label =
                    crate::ellipsized_text::shrinking_ellipsized_text(&file.name, 11., None);
                // Limit the filename tooltip to its label; the top-right remove
                // control must be able to show its own overlay independently.
                let label = iced::widget::tooltip(
                    label,
                    text(recording_caption(
                        match &file.mime {
                            Some(mime) => format!("{} · {mime}", file.name),
                            None => file.name.clone(),
                        },
                        file.recording.as_ref(),
                    ))
                    .size(12),
                    iced::widget::tooltip::Position::Top,
                )
                .style(theme::footer_surface);
                container(
                    column![icon.view(24.), label]
                        .spacing(4)
                        .align_x(iced::Center),
                )
                .padding([4, 5])
                .center(ATTACHMENT_SIDE)
                .style(theme::card)
                .into()
            }
            ChatAttachment::Image(media) => {
                let preview: Element<'_, crate::ui::Message> = match media
                    .thumbnail
                    .as_ref()
                    .and_then(|p| self.thumbnails.get(p))
                {
                    Some(Ok(handle)) => image(handle.clone())
                        .width(56)
                        .height(56)
                        .content_fit(iced::ContentFit::Contain)
                        .into(),
                    Some(Err(_)) => text("Preview unavailable").size(10).into(),
                    None => text("Loading…").size(10).into(),
                };
                let base = theme::button(container(preview).center_x(56).center_y(56))
                    .padding(8)
                    .width(ATTACHMENT_SIDE)
                    .height(ATTACHMENT_SIDE)
                    .style(theme::attachment_button)
                    .on_press(crate::ui::Message::OpenImage(media.clone()));
                match media
                    .thumbnail
                    .as_ref()
                    .and_then(|p| self.thumbnails.get(p))
                {
                    Some(Ok(handle)) => crate::image_transition::preview(base, handle.clone()),
                    _ => base.into(),
                }
            }
        };
        let remove = container(icon_tip(
            theme::button(container(Icon::X.view(14.)).center_y(20))
                .padding([0, 5])
                .style(theme::attachment_remove)
                .on_press(remove),
            "Remove attachment",
        ))
        .width(ATTACHMENT_SIDE)
        .height(ATTACHMENT_SIDE)
        .align_x(iced::Right)
        .padding(3);
        hover(base, remove)
    }
    pub fn open(&mut self, path: PathBuf) -> Task<Message> {
        self.open_source(path, None)
    }
    pub fn open_bytes(&mut self, title: &str, bytes: Arc<Vec<u8>>) -> Task<Message> {
        self.open_source(PathBuf::from(title), Some(bytes))
    }
    fn open_source(&mut self, path: PathBuf, bytes: Option<Arc<Vec<u8>>>) -> Task<Message> {
        self.close();
        self.current = Some(path.clone());
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.cancel.clone();
        let upload_cancel = cancel.clone();
        Task::perform(
            async move {
                let input = path.clone();
                let permit = DECODERS
                    .clone()
                    .acquire_owned()
                    .await
                    .expect("decoder semaphore");
                let result = tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    match bytes {
                        Some(bytes) => orbit_core::media::frames_from_bytes(&bytes, &cancel),
                        None => orbit_core::media::frames_cancellable(&input, &cancel),
                    }
                    .map(handles)
                    .map_err(|e| format!("{e:#}"))
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
                (path, result)
            },
            |decoded| decoded,
        )
        .then(move |(path, result)| {
            if upload_cancel.load(Ordering::Relaxed) {
                return Task::none();
            }
            match result {
                Ok(mut frames) => {
                    iced_runtime::image::allocate(frames[0].handle.clone()).map(move |result| {
                        let ready = result
                            .map(|allocation| {
                                Arc::make_mut(&mut frames)[0].allocation = Some(allocation);
                                frames.clone()
                            })
                            .map_err(|error| {
                                format!("Could not prepare image for display: {error}. Close and reopen the image to retry.")
                            });
                        Message::Loaded(generation, path.clone(), ready)
                    })
                }
                Err(error) => Task::done(Message::Loaded(generation, path, Err(error))),
            }
        })
    }
    pub fn animate_from(
        &mut self,
        source: crate::image_transition::Source,
        natural: Size,
        gif: bool,
    ) {
        source.hide(true);
        self.transition = Some(Transition {
            source,
            natural,
            controls: if gif { 1. } else { 0. },
            controls_motion: None,
            return_to_source: true,
            close_from: 1.,
            amount: 0.,
            motion: Some(Motion {
                started: Instant::now(),
                from: 0.,
                to: 1.,
            }),
            closing: false,
        });
    }
    pub fn request_close(&mut self, now: Instant) -> bool {
        let Some(transition) = &mut self.transition else {
            return false;
        };
        if !transition.closing {
            transition.closing = true;
            transition.close_from = transition.amount;
            transition.controls_motion = None;
            transition.motion = (transition.amount > 0.).then_some(Motion {
                started: now,
                from: transition.amount,
                to: 0.,
            });
            self.playing = false;
            self.cancel.store(true, Ordering::Relaxed);
        }
        // An immediate dismissal before the first animation frame needs no timer.
        transition.motion.is_some()
    }
    pub fn invalidate_return(&mut self) {
        if let Some(transition) = &mut self.transition
            && transition.return_to_source
        {
            if transition.closing {
                // A live transcript can move even during the return flight.
                // Freeze this frame, not the geometry from the start of closing.
                transition.close_from = transition.amount;
            }
            transition.return_to_source = false;
        }
    }
    pub fn finished_closing(&self) -> bool {
        self.transition
            .as_ref()
            .is_some_and(|t| t.closing && t.motion.is_none())
    }
    pub fn backdrop_opacity(&self) -> f32 {
        self.transition.as_ref().map_or(1., |t| t.amount)
    }
    pub fn close(&mut self) {
        if let Some(transition) = self.transition.take() {
            transition.source.hide(false);
        }
        self.cancel.store(true, Ordering::Relaxed);
        self.current = None;
        self.frames = None;
        self.playing = false;
        self.deadline = None;
        self.index = 0;
    }
    pub fn update(&mut self, message: Message) {
        if let Message::Tick(now) = message
            && let Some(transition) = &mut self.transition
        {
            transition.advance(now);
        }
        match message {
            Message::Thumbnail(path, result) => {
                self.pending.remove(&path);
                if let Some(result) = result
                    && self.wanted.lock().expect("wanted previews").contains(&path)
                {
                    self.thumbnails.insert(path, result);
                }
            }
            Message::Loaded(generation, path, result)
                if self.generation == generation
                    && self.current.as_ref() == Some(&path)
                    && !self.transition.as_ref().is_some_and(|t| t.closing) =>
            {
                self.playing = result.as_ref().is_ok_and(|f| f.len() > 1);
                if let Some(transition) = &mut self.transition {
                    let controls = if self.playing { 1. } else { 0. };
                    // GIF headers do not say whether there are multiple frames.
                    // Retarget continuously if decoding changes the control space.
                    if transition.controls != controls {
                        transition.controls_motion = Some(Motion {
                            started: Instant::now(),
                            from: transition.controls,
                            to: controls,
                        });
                    }
                }
                self.deadline = result.as_ref().ok().map(|f| Instant::now() + f[0].delay);
                if result.is_err()
                    && let Some(transition) = self.transition.take()
                {
                    transition.source.hide(false);
                }
                self.frames = Some(result);
            }
            Message::Toggle => {
                self.playing = !self.playing;
                if let Some(Ok(frames)) = &self.frames {
                    self.deadline = Some(Instant::now() + frames[self.index].delay);
                }
            }
            Message::Tick(now) if self.playing => {
                if let Some(Ok(frames)) = &self.frames
                    && self.deadline.is_some_and(|t| now >= t)
                {
                    let cycle: Duration = frames.iter().map(|f| f.delay).sum();
                    let mut deadline = self.deadline.expect("playing deadline");
                    // Skip complete cycles after suspension, then preserve sub-frame lateness.
                    let lag = now.saturating_duration_since(deadline);
                    if lag >= cycle {
                        deadline +=
                            cycle.mul_f64((lag.as_secs_f64() / cycle.as_secs_f64()).floor());
                    }
                    while deadline <= now {
                        self.index = (self.index + 1) % frames.len();
                        deadline += frames[self.index].delay;
                    }
                    self.deadline = Some(deadline);
                }
            }
            _ => {}
        }
    }
    pub fn subscription(&self) -> Subscription<Message> {
        if (self.playing && self.current.is_some())
            || self.transition.as_ref().is_some_and(Transition::animating)
        {
            iced::time::every(Duration::from_millis(16)).map(Message::Tick)
        } else {
            Subscription::none()
        }
    }
    pub fn view(
        &self,
        title: String,
        description: String,
        width: f32,
        height: f32,
    ) -> Element<'_, crate::ui::Message> {
        if let Some(transition) = &self.transition
            && (transition.animating() || self.frames.is_none() || transition.closing)
        {
            let handle = match &self.frames {
                Some(Ok(frames)) => frames[self.index].handle.clone(),
                _ => transition.source.handle.clone(),
            };
            let window = Size::new(width, height);
            let destination = modal_bounds(
                transition.natural,
                window,
                transition.controls * GIF_CONTROLS_HEIGHT,
            );
            // A resized/reflowed chat no longer has the captured source geometry.
            // Fade out in place rather than fly to an unrelated position.
            let fade = transition.closing && !transition.return_to_source;
            let position = if fade {
                transition.close_from
            } else {
                transition.amount
            };
            let bounds = crate::image_transition::interpolate(
                transition.source.bounds,
                destination,
                position,
            );
            let clip = crate::image_transition::interpolate(
                transition.source.clip,
                Rectangle::with_size(window),
                position,
            );
            return mouse_area(Element::new(crate::image_transition::Flight {
                handle,
                bounds,
                clip,
                opacity: if fade {
                    if transition.close_from > 0. {
                        (transition.amount / transition.close_from).clamp(0., 1.)
                    } else {
                        0.
                    }
                } else {
                    1.
                },
            }))
            .on_press(crate::ui::Message::Dismiss)
            .into();
        }
        let available_width = (width - 2. * MODAL_MARGIN).max(1.);
        let available_height = (height - 2. * MODAL_MARGIN).max(1.);
        let body: Element<'_, crate::ui::Message> = match &self.frames {
            None => text("Loading image…").into(),
            Some(Err(error)) => text(format!("Could not open image: {error}")).into(),
            Some(Ok(frames)) => {
                let animated = frames.len() > 1;
                // Shrink sizing preserves natural dimensions, with no empty hit area
                // around images that need to scale down to the available space.
                let picture = container(image(frames[self.index].handle.clone()))
                    .max_width(available_width)
                    .max_height(
                        (available_height - if animated { GIF_CONTROLS_HEIGHT } else { 0. })
                            .max(1.),
                    );
                let info = container(
                    column![
                        crate::ellipsized_text::shrinking_ellipsized_text(
                            &title,
                            INFO_TITLE_SIZE,
                            Some(theme::IMAGE_TEXT)
                        ),
                        text(description).size(INFO_DETAIL_SIZE),
                    ]
                    .spacing(INFO_LINE_SPACING),
                )
                .max_width(600)
                .padding(INFO_PADDING)
                .style(|_| container::Style {
                    background: Some(theme::SCRIM.into()),
                    text_color: Some(theme::IMAGE_TEXT),
                    ..Default::default()
                });
                let mut body = column![hover(picture, info)]
                    .spacing(8)
                    .align_x(iced::Center);
                if animated {
                    body = body.push(icon_tip(
                        theme::button(
                            container(
                                (if self.playing {
                                    Icon::Pause
                                } else {
                                    Icon::Play
                                })
                                .view(16.),
                            )
                            .center_x(20)
                            .center_y(20),
                        )
                        .padding(6)
                        .on_press(crate::ui::Message::Image(Message::Toggle)),
                        if self.playing { "Pause" } else { "Play" },
                    ));
                }
                body.into()
            }
        };
        // The play/pause button captures its own click; all other modal content
        // dismisses just like the surrounding dark overlay.
        mouse_area(body)
            .on_press(crate::ui::Message::Dismiss)
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{
        Color,
        advanced::{layout, renderer, widget::Tree},
        mouse,
    };

    #[tokio::test]
    async fn large_image_keeps_preview_until_gpu_ready_and_draws_on_first_handoff_frame() {
        use iced::{
            advanced::Renderer as _,
            futures::{FutureExt, StreamExt},
        };
        let bytes = Arc::new(include_bytes!("fixtures/large-transparent.png").to_vec());
        let dimensions = orbit_core::media::image_dimensions(&bytes).unwrap();
        let natural = Size::new(dimensions.0 as f32, dimensions.1 as f32);
        let preview = image::Handle::from_rgba(120, 80, [0, 0, 255, 255].repeat(120 * 80));
        let message = crate::image_transition::tests::activate(
            crate::image_transition::preview(
                theme::button(image(preview.clone()))
                    .padding(0)
                    .on_press(crate::ui::Message::OpenMarkdownImage("large.png".into())),
                preview,
            ),
            iced::Point::new(30., 20.),
        );
        let crate::ui::Message::OpenImageFrom(_, source) = message else {
            panic!("image activation")
        };
        let mut viewer = Viewer::default();
        let task = viewer.open_bytes("large.png", bytes);
        viewer.animate_from(source, natural, false);
        let mut stream = iced_runtime::task::into_stream(task).unwrap();
        let Some(iced_runtime::Action::Image(iced_runtime::image::Action::Allocate(
            handle,
            sender,
        ))) = stream.next().await
        else {
            panic!("decoded images must request a GPU allocation before presentation")
        };
        // Hold back the renderer completion past the entire zoom. No timer or
        // decode completion is a substitute for actual GPU readiness.
        viewer.update(Message::Tick(Instant::now() + ZOOM_DURATION));
        assert!(stream.next().now_or_never().is_none());
        assert!(viewer.frames.is_none());
        let (mut renderer, mut redraw) = crate::test_renderer::with_redraw(16.);
        let draw = |viewer: &Viewer, renderer: &mut iced::Renderer| {
            let window = Size::new(800., 600.);
            let mut ui = iced_runtime::UserInterface::build(
                container(viewer.view(String::new(), String::new(), window.width, window.height))
                    .center_x(iced::Fill)
                    .center_y(iced::Fill),
                window,
                iced_runtime::user_interface::Cache::new(),
                renderer,
            );
            renderer.reset(Rectangle::with_size(window));
            ui.draw(
                renderer,
                &theme::app(),
                &renderer::Style {
                    text_color: Color::WHITE,
                },
                mouse::Cursor::Unavailable,
            );
            crate::test_renderer::screenshot(renderer, Size::new(800, 600), 1., Color::BLACK)
        };
        let before = draw(&viewer, &mut renderer);
        let pixel = |pixels: &[u8], x: usize| -> [u8; 3] {
            pixels[(300 * 800 + x) * 4..][..3].try_into().unwrap()
        };
        assert_eq!(pixel(&before, 200), [0, 0, 255]);
        assert_eq!(pixel(&before, 600), [0, 0, 255]);
        // Use the same asynchronous allocation API as iced's window shell.
        renderer.allocate_image(&handle, move |result| sender.send(result).unwrap());
        let message = loop {
            tokio::select! {
                action = stream.next() => match action {
                    Some(iced_runtime::Action::Output(message)) => break message,
                    _ => panic!("expected GPU-ready completion"),
                },
                changed = redraw.changed() => {
                    changed.unwrap();
                    // Consume the worker result, just as a window redraw does.
                    let pending = draw(&viewer, &mut renderer);
                    assert_eq!(pixel(&pending, 200), [0, 0, 255]);
                    assert_eq!(pixel(&pending, 600), [0, 0, 255]);
                }
            }
        };
        viewer.update(message);
        assert!(stream.next().await.is_none());
        let after = draw(&viewer, &mut renderer);
        assert_eq!(
            pixel(&after, 200),
            [255, 0, 0],
            "full resolution must be visible in the very first handoff frame"
        );
        assert_eq!(
            pixel(&after, 600),
            [0, 0, 0],
            "transparent pixels must not expose a retained thumbnail underneath"
        );
        let pin = viewer.frames.as_ref().unwrap().as_ref().unwrap()[0]
            .allocation
            .as_ref()
            .unwrap()
            .downgrade();
        assert!(pin.upgrade().is_some());
        viewer.close();
        assert!(
            pin.upgrade().is_none(),
            "closing must release the GPU allocation"
        );
    }

    #[tokio::test]
    async fn gpu_upload_failure_is_actionable_and_late_success_cannot_reopen_viewer() {
        use iced::{advanced::image::Renderer as _, futures::StreamExt};
        for close_before_ready in [false, true] {
            let mut viewer = Viewer::default();
            let task = viewer.open_bytes(
                "fixture.png",
                Arc::new(include_bytes!("fixtures/media.png").to_vec()),
            );
            let mut stream = iced_runtime::task::into_stream(task).unwrap();
            let Some(iced_runtime::Action::Image(iced_runtime::image::Action::Allocate(
                handle,
                sender,
            ))) = stream.next().await
            else {
                panic!("allocation request")
            };
            let renderer = crate::test_renderer::new(16.);
            if close_before_ready {
                viewer.close();
                sender.send(renderer.load_image(&handle)).unwrap();
            } else {
                sender
                    .send(Err(image_primitive::Error::OutOfMemory))
                    .unwrap();
            }
            let Some(iced_runtime::Action::Output(message)) = stream.next().await else {
                panic!("allocation completion")
            };
            viewer.update(message);
            if close_before_ready {
                assert!(viewer.frames.is_none());
                assert!(viewer.current.is_none());
            } else {
                let error = viewer.frames.as_ref().unwrap().as_ref().unwrap_err();
                assert!(!error.is_empty());
            }
            assert!(
                iced_runtime::futures::subscription::into_recipes(viewer.subscription()).is_empty()
            );
        }
    }

    #[test]
    fn attachment_remove_is_hover_only_and_does_not_open_modal() {
        use iced::Point;
        let dir = tempfile::tempdir().unwrap();
        let media = orbit_core::media::MediaStore::new(dir.path().into())
            .image(include_bytes!("fixtures/media.png"))
            .unwrap();
        let mut viewer = Viewer::default();
        viewer.thumbnails.insert(
            media.thumbnail.clone().unwrap(),
            Ok(image::Handle::from_rgba(48, 16, vec![255; 48 * 16 * 4])),
        );
        let mut renderer = crate::test_renderer::new(16.);
        let media = ChatAttachment::Image(media);
        let mut view = viewer.attachment(&media, crate::ui::Message::RemoveAttachment(3, 17));
        let mut tree = Tree::new(view.as_widget());
        let size = view
            .as_widget_mut()
            .layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, Size::new(400., 400.)),
            )
            .size();
        let mut ui = iced_runtime::UserInterface::build(
            crate::pointer_input::pointer_input(
                viewer.attachment(&media, crate::ui::Message::RemoveAttachment(3, 17)),
                false,
                Default::default(),
            ),
            size,
            iced_runtime::user_interface::Cache::new(),
            &mut renderer,
        );
        let corner = Rectangle::new(
            Point::new(size.width * 2. / 3., 0.),
            Size::new(size.width / 3., size.height / 3.),
        );
        let remove = corner.center();
        let base = Point::new(size.width / 4., size.height * 0.75);
        for (point, remove) in [(remove, true), (base, false)] {
            let mut messages = vec![];
            ui.update(
                &[
                    iced::Event::Mouse(mouse::Event::CursorMoved { position: point }),
                    iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                    iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                ],
                mouse::Cursor::Available(point),
                &mut renderer,
                &mut iced::advanced::clipboard::Null,
                &mut messages,
            );
            if remove {
                assert!(matches!(
                    messages.as_slice(),
                    [crate::ui::Message::RemoveAttachment(3, 17)]
                ));
            } else {
                let [crate::ui::Message::OpenImageFrom(message, source)] = messages.as_slice()
                else {
                    panic!("{messages:?}")
                };
                assert!(
                    matches!(message.as_ref(), crate::ui::Message::OpenImage(m) if Some(m) == media.image())
                );
                assert!((source.bounds.width / source.bounds.height - 3.).abs() < 0.001);
                assert_eq!(
                    source.bounds.center(),
                    Point::new(size.width / 2., size.height / 2.)
                );
            }
        }
    }

    #[test]
    fn modal_keeps_natural_size_and_fits_both_window_axes() {
        let renderer = crate::test_renderer::new(16.);
        for (width, height, animated) in [
            (96, 64, false),
            (96, 64, true),
            (1600, 400, false),
            (400, 1600, false),
            (400, 1600, true),
        ] {
            let frames = (0..if animated { 2 } else { 1 })
                .map(|_| Frame {
                    width,
                    height,
                    rgba: vec![255; (width * height * 4) as usize],
                    delay: Duration::from_millis(100),
                })
                .collect();
            let viewer = Viewer {
                frames: Some(Ok(handles(frames))),
                ..Default::default()
            };
            let mut view = viewer.view(
                "/long/path/to/image.png".into(),
                "resolution · bytes".into(),
                800.,
                600.,
            );
            let mut tree = Tree::new(view.as_widget());
            let node = view.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, Size::new(800., 600.)),
            );
            let picture = node.children()[0].size();
            let controls_height = node.size().height - picture.height;
            assert_eq!(controls_height > 0., animated);
            assert!(picture.width > 0. && picture.height > 0.);
            assert!(picture.width <= width as f32 && picture.height <= height as f32);
            assert!(node.size().width <= 800. && node.size().height <= 600.);
            let destination = modal_bounds(
                Size::new(width as f32, height as f32),
                Size::new(800., 600.),
                if animated { GIF_CONTROLS_HEIGHT } else { 0. },
            );
            assert_eq!(destination.size(), picture);
            assert_eq!(destination.x, (800. - node.size().width) / 2.);
            assert_eq!(
                destination.y,
                (600. - node.size().height) / 2.,
                "animation must land exactly on the settled image, including GIF controls"
            );
        }
    }

    #[test]
    fn metadata_is_hover_only_and_playback_click_does_not_dismiss() {
        use iced::Point;
        let viewer = Viewer {
            frames: Some(Ok(handles(
                orbit_core::media::frames_from_bytes(
                    include_bytes!("fixtures/media.gif"),
                    &AtomicBool::new(false),
                )
                .unwrap(),
            ))),
            playing: true,
            ..Default::default()
        };
        let mut renderer = crate::test_renderer::new(16.);
        let mut view = viewer.view("image.gif".into(), "96 × 64 · 123 bytes".into(), 800., 600.);
        let mut tree = Tree::new(view.as_widget());
        let node = view.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, Size::new(800., 600.)),
        );
        let picture = node.children()[0].bounds();
        let playback = node.children()[1].bounds();
        let mut ui = iced_runtime::UserInterface::build(
            viewer.view("image.gif".into(), "96 × 64 · 123 bytes".into(), 800., 600.),
            Size::new(800., 600.),
            iced_runtime::user_interface::Cache::new(),
            &mut renderer,
        );
        for (point, toggle) in [
            (playback.center(), true),
            (Point::new(4., 4.), false), // Includes clicks over the metadata.
            (
                iced::Point::new(picture.center_x(), picture.y + picture.height - 1.),
                false,
            ),
        ] {
            let mut messages = Vec::new();
            ui.update(
                &[
                    iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                    iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                ],
                mouse::Cursor::Available(point),
                &mut renderer,
                &mut iced::advanced::clipboard::Null,
                &mut messages,
            );
            if toggle {
                assert!(matches!(
                    messages.as_slice(),
                    [crate::ui::Message::Image(Message::Toggle)]
                ));
            } else {
                assert!(matches!(messages.as_slice(), [crate::ui::Message::Dismiss]));
            }
        }
    }

    #[test]
    fn stale_decodes_do_not_restore_closed_images_or_invisible_thumbnails() {
        let dir = tempfile::tempdir().unwrap();
        let media = orbit_core::media::MediaStore::new(dir.path().into())
            .image(include_bytes!("fixtures/media.gif"))
            .unwrap();
        let frames = handles(orbit_core::media::frames(&media.path).unwrap());
        assert_eq!(frames.len(), 2);
        let mut viewer = Viewer::default();
        let mut recent = RecentPreviews::default();
        let _task = viewer.open(media.path.clone());
        let generation = viewer.generation;
        viewer.close();
        viewer.update(Message::Loaded(
            generation,
            media.path.clone(),
            Ok(frames.clone()),
        ));
        assert!(viewer.frames.is_none());
        assert!(!viewer.playing);
        let _task = viewer.open(media.path.clone());
        viewer.update(Message::Loaded(
            generation,
            media.path.clone(),
            Ok(frames.clone()),
        ));
        assert!(viewer.frames.is_none());
        viewer.update(Message::Loaded(
            viewer.generation,
            media.path.clone(),
            Ok(frames.clone()),
        ));
        assert!(viewer.playing);
        viewer.update(Message::Toggle);
        assert!(!viewer.playing);
        let _task = viewer.prepare(&mut recent, std::slice::from_ref(&media));
        let _task = viewer.prepare(&mut recent, &[]);
        viewer.update(Message::Thumbnail(
            media.thumbnail.unwrap(),
            Some(Ok(frames[0].handle.clone())),
        ));
        assert!(viewer.thumbnails.is_empty());
        // A skipped decode that arrives after reopening must not poison the cache.
        let dir = tempfile::tempdir().unwrap();
        let media = orbit_core::media::MediaStore::new(dir.path().into())
            .image(include_bytes!("fixtures/media.png"))
            .unwrap();
        let _task = viewer.prepare(&mut recent, std::slice::from_ref(&media));
        let _task = viewer.prepare(&mut recent, &[]);
        let _task = viewer.prepare(&mut recent, std::slice::from_ref(&media));
        let thumbnail = media.thumbnail.clone().unwrap();
        viewer.update(Message::Thumbnail(thumbnail.clone(), None));
        assert!(!viewer.thumbnails.contains_key(&thumbnail));
        assert!(!viewer.pending.contains(&thumbnail));
        let _retry = viewer.prepare(&mut recent, std::slice::from_ref(&media));
        assert!(viewer.pending.contains(&thumbnail));
        let handle = frames[0].handle.clone();
        viewer.update(Message::Thumbnail(
            thumbnail.clone(),
            Some(Ok(handle.clone())),
        ));
        let _ = viewer.prepare(&mut recent, &[]);
        let hit = viewer.prepare(&mut recent, &[media]);
        assert!(iced_runtime::task::into_stream(hit).is_none());
        assert_eq!(
            viewer.thumbnails[&thumbnail].as_ref().unwrap().id(),
            handle.id()
        );
    }
    #[test]
    fn playback_preserves_lateness_instead_of_slowing_each_frame() {
        let frames = handles(vec![
            Frame {
                width: 1,
                height: 1,
                rgba: vec![255; 4],
                delay: Duration::from_secs(1),
            },
            Frame {
                width: 1,
                height: 1,
                rgba: vec![0; 4],
                delay: Duration::from_secs(2),
            },
        ]);
        let now = Instant::now();
        let mut viewer = Viewer {
            frames: Some(Ok(frames)),
            playing: true,
            deadline: Some(now - Duration::from_millis(1500)),
            ..Default::default()
        };
        viewer.update(Message::Tick(now));
        assert_eq!(viewer.index, 1);
        viewer.update(Message::Tick(now + Duration::from_millis(499)));
        assert_eq!(viewer.index, 1);
        viewer.update(Message::Tick(now + Duration::from_millis(500)));
        assert_eq!(viewer.index, 0);
    }
}
