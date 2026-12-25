use super::{ImageTarget, Media, THUMBNAIL_MAX_HEIGHT, THUMBNAIL_MAX_WIDTH, Viewer};
use crate::{icons::Icon, image_transition, theme, ui::Message};
use iced::{
    Color, Element, Fill, Length,
    widget::{column, container, image, responsive, row, stack, text, tooltip},
};
use radar_core::store::{Entry, EntryKind};

const STRIP: usize = 5;
const GRID: usize = 3;
const GAP: f32 = 6.;

pub struct Gallery<'a> {
    id: &'a str,
    images: Vec<&'a Media>,
    image_only: bool,
    expanded: bool,
}

impl<'a> Gallery<'a> {
    pub fn new(entry: &'a Entry, expanded: bool) -> Option<Self> {
        let EntryKind::User {
            attachments,
            questionnaire: None,
            tagged_files,
            ..
        } = &entry.kind
        else {
            return None;
        };
        let images: Vec<_> = attachments.iter().filter_map(|a| a.image()).collect();
        if images.is_empty() {
            return None;
        }
        Some(Self {
            id: &entry.id,
            image_only: images.len() == attachments.len()
                && tagged_files.is_empty()
                && entry.text.trim().is_empty(),
            images,
            expanded,
        })
    }

    fn columns(&self, width: f32) -> usize {
        let fit = ((width + GAP) / (52. + GAP)).floor().max(1.) as usize;
        fit.min(if self.image_only { GRID } else { STRIP })
    }

    pub fn visible(&self, width: f32) -> &[&'a Media] {
        let columns = self.columns(width);
        let limit = if self.image_only {
            columns * 2
        } else {
            columns
        };
        if !self.expanded && self.images.len() > limit {
            &self.images[..limit]
        } else {
            &self.images
        }
    }

    pub fn view(self, viewer: &'a Viewer) -> Element<'a, Message> {
        responsive(move |size| {
            let width = size.width;
            let columns = self.columns(width);
            let images = self.visible(width);
            let ratio = |m: &Media| m.width as f32 / m.height as f32;
            let tile = |i: usize, w: f32, h: f32| {
                let more = (i + 1 == images.len() && images.len() < self.images.len()).then(|| {
                    (
                        self.images.len() - i,
                        Message::ToggleGallery(self.id.to_owned()),
                    )
                });
                viewer.gallery_tile(images[i], w, h, more)
            };
            if let [single] = &self.images[..] {
                let (w, h) = if self.image_only {
                    (THUMBNAIL_MAX_WIDTH, THUMBNAIL_MAX_HEIGHT)
                } else {
                    (220., 144.)
                };
                let w = width.min(w).min(h * ratio(single));
                return tile(0, w.max(48.).min(width), (w / ratio(single)).max(40.));
            }
            if self.image_only
                && columns > 1
                && let [first, second, third] = images
                && ratio(first) < 1.25
            {
                let left = ratio(first);
                let right = 1. / (1. / ratio(second) + 1. / ratio(third));
                let height = ((width - GAP) / (left + right)).clamp(96., THUMBNAIL_MAX_HEIGHT);
                let w = (width - GAP).max(0.).min(height * (left + right));
                let first_width = w * (left / (left + right)).clamp(0.3, 0.6);
                let top = (height - GAP) * (right / ratio(second)).clamp(0.35, 0.65);
                return row![
                    tile(0, first_width, height),
                    column![
                        tile(1, w - first_width, top),
                        tile(2, w - first_width, height - top - GAP)
                    ]
                    .spacing(GAP)
                ]
                .spacing(GAP)
                .into();
            }
            let mut rows = column![].spacing(GAP);
            if self.image_only && images.len() > columns {
                let columns = if images.len() == 4 {
                    columns.min(2)
                } else {
                    columns
                };
                let w = ((width - GAP * (columns - 1) as f32) / columns as f32).clamp(0., 200.);
                let h = (w / 1.65).max(56.);
                for r in (0..images.len()).step_by(columns) {
                    let end = (r + columns).min(images.len());
                    rows = rows.push(row((r..end).map(|i| tile(i, w, h))).spacing(GAP));
                }
            } else {
                let max_height = if self.image_only {
                    THUMBNAIL_MAX_HEIGHT
                } else {
                    88.
                };
                for (r, chunk) in images.chunks(columns).enumerate() {
                    let available = (width - GAP * (chunk.len() - 1) as f32).max(0.);
                    let weight = |m: &Media| {
                        if available < chunk.len() as f32 * 60. {
                            1.
                        } else if chunk.len() > 3 {
                            ratio(m).clamp(0.9, 1.9)
                        } else {
                            ratio(m).clamp(0.75, 3.5)
                        }
                    };
                    let total: f32 = chunk.iter().map(|m| weight(m)).sum();
                    let scale = (available / total).min(max_height);
                    let tiles = chunk
                        .iter()
                        .enumerate()
                        .map(|(i, m)| tile(r * columns + i, scale * weight(m), scale.max(48.)));
                    rows = rows.push(row(tiles).spacing(GAP));
                }
            }
            if self.expanded {
                rows = rows.push(
                    theme::button(Icon::ChevronUp.label("Show fewer", 13.))
                        .style(theme::prompt_disclosure)
                        .padding([3, 6])
                        .on_press(Message::ToggleGallery(self.id.to_owned())),
                );
            }
            rows.into()
        })
        .width(Length::Shrink)
        .height(Length::Shrink)
        .into()
    }
}

impl Viewer {
    fn gallery_tile(
        &self,
        media: &Media,
        width: f32,
        height: f32,
        more: Option<(usize, Message)>,
    ) -> Element<'_, Message> {
        let thumbnail = media
            .thumbnail
            .as_ref()
            .and_then(|p| self.thumbnails.get(p));
        let preview: Element<'_, Message> = match thumbnail {
            Some(Ok(handle)) => image(handle.clone())
                .width(Fill)
                .height(Fill)
                .content_fit(iced::ContentFit::Contain)
                .border_radius(theme::RADIUS_CONTROL - theme::BORDER_WIDTH)
                .into(),
            _ if more.is_some() => iced::widget::space().width(Fill).height(Fill).into(),
            Some(Err(_)) => container(Icon::CircleAlert.view(18.)).center(Fill).into(),
            None => container(Icon::Image.view(18.)).center(Fill).into(),
        };
        let button = |content: Element<'static, Message>| {
            theme::button(content)
                .width(width)
                .height(height)
                .padding(theme::BORDER_WIDTH)
                .style(|theme, status| {
                    let mut style = theme::attachment_button(theme, status);
                    style.border.radius = theme::RADIUS_CONTROL.into();
                    style.background = Some(theme::colors(theme).panel_inset.into());
                    style
                })
        };
        if let Some((count, toggle)) = more {
            let label = format!("+{count}");
            let font_size = ((width - 4.) / (label.len() as f32 * 0.65)).clamp(9., 16.);
            let label = container(
                text(label)
                    .font(iced::Font {
                        weight: iced::font::Weight::Bold,
                        ..Default::default()
                    })
                    .size(font_size)
                    .color(Color::WHITE),
            )
            .center(Fill)
            .style(|_| container::Style {
                background: Some(Color::BLACK.scale_alpha(0.82).into()),
                border: iced::border::rounded(theme::RADIUS_CONTROL - theme::BORDER_WIDTH),
                ..Default::default()
            });
            return button(stack![preview, label].into())
                .on_press(toggle)
                .into();
        }
        let base =
            button(preview).on_press(Message::OpenImage(ImageTarget::Saved(media.clone()), None));
        match thumbnail {
            Some(Ok(handle)) => image_transition::preview(base, handle.clone()),
            Some(Err(error)) => tooltip(
                base,
                text(format!("Preview unavailable: {error}")).size(12),
                tooltip::Position::Top,
            )
            .style(theme::footer_surface)
            .into(),
            None => base.into(),
        }
    }
}
