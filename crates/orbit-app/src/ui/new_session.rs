//! New-session project picker and signed-out welcome card.
use super::*;
use iced::widget::column;

const PICKER_ICON_MIN_WIDTH: f32 = 224.;
const PICKER_INSET: u16 = 4;
const ACTIVITY_LANE: f32 = usage_panel::INSET + usage_panel::WIDTH + 12.;

impl App {
    pub(super) fn new_session(&self) -> Element<'_, Message> {
        if self.account.is_none() {
            return self.welcome_card();
        }
        widget::responsive(|size| {
            const MAX_PICKER: f32 = 500.;
            let gutter = crate::scrollbar::GUTTER;
            let picker_width =
                (size.width - 2. * usage_panel::INSET - gutter).clamp(0., MAX_PICKER);
            let picker =
                container(scroll(self.project_picker(picker_width)).width(picker_width + gutter))
                    .center_y(Fill)
                    .padding([24, 0]);
            let activity = (usage_panel::fits(size.width) && !self.usage_collapsed()).then(|| {
                container(
                    scroll(usage_panel::view(self.usage_summary.as_ref()))
                        .width(usage_panel::WIDTH + gutter),
                )
                .padding(iced::Padding::new(usage_panel::INSET).right(0.))
            });
            // Keep the picker centered unless Activity needs some of its left margin.
            if size.width >= ACTIVITY_LANE + MAX_PICKER + gutter + usage_panel::INSET {
                let mut left = (size.width - picker_width) / 2.;
                if activity.is_some() {
                    left = left.max(ACTIVITY_LANE);
                }
                row![container(activity).width(left).align_bottom(Fill), picker].into()
            } else {
                // In a narrow window, leave both lists independently scrollable.
                column![
                    container(picker)
                        .center_x(Fill)
                        .padding(iced::Padding::ZERO.left(gutter)),
                    activity.map(|panel| panel.max_height(size.height / 2.)),
                ]
                .into()
            }
        })
        .into()
    }

    fn welcome_card(&self) -> Element<'_, Message> {
        // Fully expanded side panels can leave only enough room for icons.
        let width = self.center_dimensions().1;
        if width < 200. {
            return container(self.sign_in_controls(true)).center(Fill).into();
        }

        // 128 px rendition of assets/icon/orbit.png for high-DPI displays.
        static LOGO: std::sync::LazyLock<widget::image::Handle> = std::sync::LazyLock::new(|| {
            widget::image::Handle::from_bytes(include_bytes!("../icons/orbit.png").as_slice())
        });
        let intro = column![
            widget::image(LOGO.clone()).width(56).height(56),
            theme::primary_label("Welcome to Orbit").size(24).center(),
        ]
        .spacing(16)
        .align_x(iced::Center);
        let inset = if width < 320. { 8. } else { 16. };
        let welcome = container(
            column![intro, self.sign_in_controls(false)]
                .spacing(24)
                .align_x(iced::Center)
                .width(Fill),
        )
        .padding([32., 2. * inset])
        .max_width(392)
        .style(card);
        container(scroll(container(welcome).center_x(Fill)))
            .padding(iced::Padding::new(inset).left(inset + crate::scrollbar::GUTTER))
            .center(Fill)
            .into()
    }

    fn project_picker(&self, width: f32) -> Element<'_, Message> {
        let home = std::env::home_dir();
        let mut ordered: Vec<_> = self.catalog.projects.iter().collect();
        ordered.sort_by_key(|p| (p.stashed, !p.favorite));
        let (active, stashed) = ordered.split_at(ordered.partition_point(|p| !p.stashed));
        let divider = || container(widget::rule::horizontal(1)).padding([PICKER_INSET, 12]);
        let rows = |projects: &[&Project]| {
            let mut list = column![];
            for (i, project) in projects.iter().enumerate() {
                if i > 0 {
                    list = list.push(divider());
                }
                list = list.push(self.project_row(project, home.as_deref(), width));
            }
            list
        };
        let mut group = rows(active);
        if !active.is_empty() {
            group = group.push(divider());
        }
        let tight = width < PICKER_ICON_MIN_WIDTH;
        let add: Element<'_, Message> = if active.is_empty() && !tight {
            let icon =
                container(Icon::FolderPlus.view(22.))
                    .center(40)
                    .style(|t| container::Style {
                        background: Some(theme::colors(t).secondary.into()),
                        border: iced::border::rounded(theme::RADIUS_CONTROL),
                        ..Default::default()
                    });
            row![
                icon,
                column![
                    theme::primary_label("Add project").size(15),
                    text("Choose a folder on this computer").size(13),
                ]
                .width(Fill)
                .spacing(2),
                container(Icon::ArrowRight.view(19.)).center_x(26),
            ]
            .spacing(16)
            .align_y(iced::Center)
            .into()
        } else {
            row![
                (!tight).then(|| container(Icon::FolderPlus.view(19.)).center(26)),
                text("Add project").size(14).width(Fill),
                (!tight).then(|| container(Icon::ArrowRight.view(17.)).center_x(26)),
            ]
            .spacing(12)
            .align_y(iced::Center)
            .into()
        };
        let add_padding = if active.is_empty() || tight { 13 } else { 9 };
        group = group.push(
            theme::button(add)
                .on_press_maybe(self.harness.as_ref().map(|_| Message::AddProject))
                .padding([add_padding, if tight { 4 } else { 12 }])
                .width(Fill)
                .style(|t, s| theme::menu_button(t, s, false)),
        );
        let mut content = column![container(group).padding(PICKER_INSET).style(card)]
            .spacing(18)
            .width(Fill);
        if !stashed.is_empty() {
            content = content.push(
                theme::button(
                    row![
                        chevron_icon(self.stashed_open),
                        text("Stashed projects").size(13),
                        text(stashed.len()).size(12),
                    ]
                    .spacing(8)
                    .align_y(iced::Center),
                )
                .on_press(Message::ToggleStashed)
                .padding([6, 0])
                .style(theme::text_button),
            );
            if self.stashed_open {
                content = content.push(container(rows(stashed)).padding(PICKER_INSET).style(card));
            }
        }
        content.into()
    }

    fn project_row(
        &self,
        project: &Project,
        home: Option<&Path>,
        width: f32,
    ) -> Element<'_, Message> {
        let colors = &self.preset().colors;
        let tight = width < PICKER_ICON_MIN_WIDTH;
        let name = project.name();
        let label = ellipsized_text(&name, 14., Some(colors.text));
        let labels: Element<'_, Message> = if let Some(parent) = project.path.parent() {
            let path = match home.and_then(|home| parent.strip_prefix(home).ok()) {
                Some(relative) => Path::new("~").join(relative),
                None => parent.to_owned(),
            };
            let folder = ellipsized_text(&path.to_string_lossy(), 13., Some(colors.muted));
            if width < 360. {
                column![label, folder].spacing(2).into()
            } else {
                row![
                    container(label).width(iced::Length::FillPortion(4)),
                    container(folder).width(iced::Length::FillPortion(5)),
                ]
                .spacing(12)
                .align_y(iced::Center)
                .into()
            }
        } else {
            label
        };
        let badge = (!tight).then(|| project_badge_sized(&project.path, &name, 26.));
        let content = row![badge, labels].spacing(12).align_y(iced::Center);
        let content = container(content)
            .padding([0, if tight { 4 } else { 12 }])
            .width(Fill);
        let star = if project.favorite {
            Icon::StarFilled
        } else {
            Icon::Star
        };
        let star = container(star.view(16.))
            .center_y(44)
            .center_x(if tight { 32 } else { 52 });
        let favorite = theme::button(star)
            .on_press(Message::Favorite(project.path.clone()))
            .padding(0)
            .style(|t, status| {
                use widget::button::Status;
                let mut style = theme::text_button(t, status);
                if matches!(status, Status::Hovered | Status::Pressed) {
                    style.text_color = theme::colors(t).warning;
                }
                style
            });
        let open = theme::button(row![content, favorite].align_y(iced::Center))
            .on_press(Message::Create(project.path.clone()))
            .padding(0)
            .width(Fill)
            .style(|t, s| theme::menu_button(t, s, false));
        mouse_area(open)
            .on_right_press(Message::Press(Press::ProjectMenu(project.path.clone())))
            .into()
    }
}
