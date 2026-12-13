//! Layout lane geometry, new-session project picker, and bottom status footer.
use super::*;
use iced::widget::column;

const ACTIVITY_INSET: f32 = 14.;
const PICKER_ICON_MIN_WIDTH: f32 = 224.;
const PICKER_INSET: u16 = 4;
const ACTIVITY_LANE: f32 = ACTIVITY_INSET + usage_panel::WIDTH + 12.;

impl App {
    pub(super) fn sidebar_width(&self) -> f32 {
        self.catalog
            .settings
            .sidebar_width
            .min(self.window_width * 0.4)
    }

    pub(super) fn center_dimensions(&self) -> (f32, f32) {
        let left = self.sidebar_width() + DIVIDER_LINE_WIDTH;
        let right = RAIL_WIDTH + self.revealed_panel_width();
        (left, self.window_width - left - right)
    }

    pub(super) fn chat_inset(&self) -> f32 {
        if self.center_dimensions().1 < 240. {
            crate::scrollbar::GUTTER
        } else {
            24.
        }
    }

    pub(super) fn chat_lane<'a>(
        &self,
        content: impl Into<Element<'a, Message>>,
        reserved_right: f32,
    ) -> Element<'a, Message> {
        // The transcript's scroll wrapper has already supplied part of the right inset.
        let inset = self.chat_inset();
        container(
            container(content)
                .max_width(self.catalog.settings.chat_width)
                .width(Fill),
        )
        .center_x(Fill)
        .padding(
            iced::Padding::ZERO
                .left(inset)
                .right(inset - reserved_right),
        )
        .into()
    }

    pub(super) fn model_selector(&self, session: &Session, running: bool) -> Element<'_, Message> {
        let name = model(&session.model).expect("catalog model").name;
        let persistent = session.effort == PERSISTENT;
        let label = if persistent {
            name.to_owned()
        } else {
            format!("{name} {}", effort_name(&session.effort))
        };
        let gap = 4.;
        let mut width = text_width(&label, 12.).ceil() + 28.;
        let mut contents = row![ellipsized_text(&label, 12., None)]
            .spacing(gap)
            .height(Fill)
            .align_y(iced::Center);
        if persistent {
            let size = 16.;
            width += gap + text_width("∞", size).ceil();
            contents = contents.push(text("∞").size(size).line_height(1.));
        }
        if session.fast {
            width += gap + 12.;
            contents = contents.push(Icon::Zap.view(12.));
        }
        let max_width = self.center_dimensions().1
            - 2. * self.chat_inset()
            - 2. * TOOLBAR_INSET
            - TOOLBAR_BUTTON_HEIGHT;
        let chevron = if self.footer_menu_open {
            Icon::ChevronUp
        } else {
            Icon::ChevronDown
        };
        theme::button(contents.push(chevron.view(12.)))
            .width(width.min(max_width))
            .height(TOOLBAR_BUTTON_HEIGHT)
            .padding([4, 6])
            .style(|theme, status| {
                if self.footer_menu_open {
                    return secondary(theme, widget::button::Status::Pressed);
                }
                let mut style = secondary(theme, status);
                if status != widget::button::Status::Pressed {
                    style.background = None;
                }
                style
            })
            // The dismiss layer handles a second press; don't reopen on release.
            .on_press_maybe(
                (!self.footer_menu_open && !running).then_some(Message::ToggleFooterMenu),
            )
            .into()
    }

    pub(super) fn session_project_label(
        &self,
        checkout: &Path,
        size: f32,
    ) -> (String, Element<'static, Message>) {
        let path = self.catalog.project_origin(checkout);
        let name = self
            .catalog
            .projects
            .iter()
            .find(|p| p.path == path)
            .map(Project::name)
            .unwrap_or_else(|| {
                path.file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .into_owned()
            });
        let badge = project_badge_sized(path, &name, size);
        (name, badge)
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

    fn activity_fits(width: f32) -> bool {
        width >= 2. * ACTIVITY_INSET + usage_panel::WIDTH + crate::scrollbar::GUTTER
    }

    pub(super) fn new_session(&self) -> Element<'_, Message> {
        if self.account.is_none() {
            return self.welcome_card();
        }
        widget::responsive(|size| {
            const MAX_PICKER: f32 = 500.;
            let gutter = crate::scrollbar::GUTTER;
            let picker_width = (size.width - 2. * ACTIVITY_INSET - gutter).clamp(0., MAX_PICKER);
            let picker =
                container(scroll(self.project_picker(picker_width)).width(picker_width + gutter))
                    .center_y(Fill)
                    .padding([24, 0]);
            let activity =
                (Self::activity_fits(size.width) && !self.usage_collapsed()).then(|| {
                    container(
                        scroll(usage_panel::view(self.usage_summary.as_ref()))
                            .width(usage_panel::WIDTH + gutter),
                    )
                    .padding(iced::Padding::new(ACTIVITY_INSET).right(0.))
                });
            // Keep the picker centered unless Activity needs some of its left margin.
            if size.width >= ACTIVITY_LANE + MAX_PICKER + gutter + ACTIVITY_INSET {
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

    pub(super) fn footer(&self) -> Element<'_, Message> {
        let footer =
            widget::responsive(|size| self.footer_content(size.width)).height(FOOTER_HEIGHT);
        if self.current().is_some() {
            self.chat_lane(footer, 0.)
        } else {
            footer.into()
        }
    }

    pub(super) fn footer_content(&self, width: f32) -> Element<'_, Message> {
        let colors = &self.preset().colors;
        let Some(session) = self.current() else {
            let connected = self.account.is_some();
            let activity = (connected && Self::activity_fits(width))
                .then(|| usage_panel::toggle(self.usage_collapsed()));
            let status = if connected {
                "ChatGPT connected"
            } else {
                "Not signed in"
            };
            let footer = row![
                activity,
                space().width(Fill),
                text(status)
                    .size(11)
                    .style(theme::muted)
                    .wrapping(text::Wrapping::None),
            ]
            .align_y(iced::Center);
            return container(footer)
                .padding(
                    iced::Padding::ZERO
                        .left(ACTIVITY_INSET - 8.)
                        .right(ACTIVITY_INSET)
                        .bottom(4),
                )
                .center_y(FOOTER_HEIGHT)
                .into();
        };
        let conversation = self.harness.as_ref().and_then(|h| h.get(&session.id));
        let turn_usage = conversation
            .as_ref()
            .map_or(orbit_core::agent::TurnUsage::default(), |c| {
                *c.turn_usage.lock().expect("turn usage lock")
            });
        let seconds = turn_usage.request_time.as_secs_f64();
        let output = turn_usage.output;
        let rate = if seconds > 0. {
            output as f64 / seconds
        } else {
            0.
        };
        let used = session.usage.input;
        let tokens = format!(
            "{} / {} tokens",
            compact_tokens(used),
            compact_tokens(self.catalog.settings.context_limit)
        );
        let token_details = format!(
            "Input: {}\nOutput: {}",
            compact_tokens(session.usage.total_input),
            compact_tokens(session.usage.total_output),
        );
        let rate_details = format!(
            "Latest turn: {} output tokens\nModel request time: {seconds:.1}s",
            compact_tokens(output),
        );
        let cache_details = format!(
            "Session cached input: {}\nSession total input: {}",
            compact_tokens(session.usage.total_cached),
            compact_tokens(session.usage.total_input),
        );
        let (name, badge) = self.session_project_label(&session.project, 16.);
        let label_width = |label: &str| {
            let mut widths = self.footer_widths.borrow_mut();
            if let Some(width) = widths.get(label) {
                return *width;
            }
            let width = text_width(label, 11.).ceil();
            widths.put(label.to_owned(), width);
            width
        };
        let name_width = label_width(&name).min(160.);
        let rate_label = format!("TPS: {rate:.0}");
        let cache =
            session.usage.total_cached as f64 * 100. / session.usage.total_input.max(1) as f64;
        let cache_label = if cache > 99. {
            let tenths = (cache * 10.).round() as u64;
            format!("{}.{}% cache", tenths / 10, tenths % 10)
        } else {
            format!("{}% cache", cache.round())
        };
        let draft = self.draft_session.is_some();
        let branch_icon_size = 12.;
        let chevron_size = 10.;
        let icon_gap = 3.;
        let pill_inset = 6.;
        let git = self.git_info().map(|git| {
            let (label, counts) = match git {
                crate::git::Info::Changes {
                    branch,
                    added,
                    removed,
                    unreadable,
                } => (
                    branch,
                    (*added != 0 || *removed != 0 || *unreadable != 0).then(|| {
                        (
                            if *unreadable == 0 {
                                format!("+{added}")
                            } else {
                                format!("≥+{added}")
                            },
                            format!("−{removed}"),
                        )
                    }),
                ),
                crate::git::Info::Unavailable(message) => (message, None),
            };
            let measured_label = label_width(label).min(126.);
            let pill = matches!(git, crate::git::Info::Changes { .. });
            let mut width = measured_label;
            if pill {
                width += 2. * pill_inset + branch_icon_size + icon_gap;
                if draft {
                    width += chevron_size + icon_gap;
                }
            }
            if let Some((added, removed)) = &counts {
                width += 8. + 2. * pill_inset + label_width(added) + label_width(removed);
            }
            (width, measured_label, label, counts, pill, git)
        });

        // Reserve from most to least important. Once an item doesn't fit, no
        // lower-priority item may reappear in the remaining gap.
        let mut remaining = width;
        let mut reserve = |cost| {
            remaining -= cost;
            remaining >= 0.
        };
        let context = reserve(label_width(&tokens));
        let show_git = git.as_ref().is_none_or(|(width, ..)| reserve(10. + width));
        let project = reserve(10. + 16. + 4. + name_width);
        let cache = reserve(16. + label_width(&cache_label));
        let tps = reserve(16. + label_width(&rate_label));

        let mut info = row![].align_y(iced::Center);
        if project {
            let badge = row![
                badge,
                container(ellipsized_text(&name, 11., Some(colors.muted))).width(name_width),
            ]
            .spacing(4)
            .align_y(iced::Center);
            info = info
                .push(footer_tip(badge, session.project.display().to_string()))
                .push(space().width(10));
        }
        if show_git && let Some((width, label_width, label, counts, pill, git)) = git {
            let label = container(ellipsized_text(label, 11., (!pill).then_some(colors.muted)))
                .width(label_width);
            let control: Element<_> = if pill {
                let open = self.worktrees.popup.is_some();
                let icon = if open && self.worktrees.slow_popup_load {
                    Icon::LoaderCircle.spinning(branch_icon_size, true)
                } else {
                    Icon::GitFork.view(branch_icon_size)
                };
                let content = row![icon, label].spacing(icon_gap).align_y(iced::Center);
                if draft {
                    let offset = if project { 30. + name_width } else { 0. };
                    theme::button(content.push(Icon::ChevronDown.view(chevron_size)))
                        .padding([2., pill_inset])
                        .style(if open { secondary } else { theme::text_button })
                        .on_press_maybe(
                            (!self.io_busy && !open)
                                .then_some(Message::Worktree(worktrees::Action::Popup(offset))),
                        )
                        .into()
                } else {
                    footer_tip(
                        container(content)
                            .padding([2., pill_inset])
                            .style(move |_| container::Style::default().color(colors.muted)),
                        format!("This chat stays on its original worktree · {git}"),
                    )
                }
            } else {
                footer_tip(label, git.to_string())
            };
            let mut group = row![control].align_y(iced::Center).spacing(4.);
            if let Some((added, removed)) = counts {
                group = group.push(
                    theme::button(
                        row![
                            text(added).size(11).color(colors.success),
                            text(removed).size(11).color(colors.danger)
                        ]
                        .spacing(4.),
                    )
                    .padding([2., pill_inset])
                    .style(if self.right_panel == Some(RightPanel::Changes) {
                        secondary
                    } else {
                        theme::text_button
                    })
                    .on_press(Message::Changes(changes::Action::Toggle)),
                );
            }
            info = info.push(group.width(width)).push(space().width(10));
        }
        info = info.push(space().width(Fill));
        if context {
            info = info.push(footer_tip(
                text(tokens).size(11).style(theme::muted),
                token_details,
            ));
        }
        for (visible, label, details) in [
            (tps, rate_label, rate_details),
            (cache, cache_label, cache_details),
        ] {
            if visible {
                info = info.push(footer_separator()).push(footer_tip(
                    text(label).size(11).style(theme::muted),
                    details,
                ));
            }
        }
        container(info)
            .center_y(FOOTER_HEIGHT)
            .padding(iced::Padding::ZERO.bottom(4))
            .width(Fill)
            .into()
    }

    fn footer_options(&self, control: FooterControl) -> Vec<String> {
        match control {
            FooterControl::Model => MODELS.iter().map(|m| m.id.to_owned()).collect(),
            FooterControl::Effort => model(&self.current().expect("footer session").model)
                .expect("catalog model")
                .efforts
                .iter()
                .map(|value| (*value).into())
                .collect(),
        }
    }

    pub(super) fn footer_menu_choice(
        &self,
        label: &str,
        checked: bool,
        highlighted: bool,
        message: Option<Message>,
    ) -> Element<'static, Message> {
        theme::button(
            row![
                ellipsized_text(label, FOOTER_MENU_TEXT_SIZE, None),
                if checked {
                    Icon::Check.colored(16., self.preset().colors.accent)
                } else {
                    space().width(16).height(16).into()
                },
            ]
            .spacing(8)
            .align_y(iced::Center),
        )
        .width(Fill)
        .height(FOOTER_MENU_ROW_HEIGHT)
        .padding([6, 8])
        .on_press_maybe(message)
        .style(move |theme, status| theme::menu_button(theme, status, highlighted))
        .into()
    }

    pub(super) fn footer_popup(&self, available_width: f32) -> Element<'_, Message> {
        let session = self.current().expect("footer menu has a session");
        let enabled = !self.io_busy && !self.running();
        let list_height = (self.window_height - 170.).clamp(60., 240.);
        let heading_height = 28.;
        let column_spacing = 6.;
        let choices = |control, title| {
            let mut options = column![].spacing(FOOTER_MENU_ROW_GAP);
            for option in self.footer_options(control) {
                let (label, chosen, message) = match control {
                    FooterControl::Model => (
                        model(&option).expect("catalog model").name,
                        option == session.model,
                        Message::SessionModel(option.clone()),
                    ),
                    FooterControl::Effort => (
                        effort_name(&option),
                        option == session.effort,
                        Message::SessionEffort(option.clone()),
                    ),
                };
                options = options.push(self.footer_menu_choice(
                    label,
                    chosen,
                    chosen,
                    enabled.then_some(message),
                ));
            }
            column![
                container(text(title).size(12).style(theme::muted))
                    .height(heading_height)
                    .padding([6, 8]),
                scroll(options).height(list_height),
            ]
            .spacing(column_spacing)
        };
        let mut speed = row![].spacing(2);
        for (label, fast) in [("Standard", false), ("Fast", true)] {
            let chosen = session.fast == fast;
            let label = if fast {
                Icon::Zap.label(label, 12.)
            } else {
                text(label).size(12).into()
            };
            speed = speed.push(
                theme::button(label)
                    .padding([5, 8])
                    .on_press_maybe(
                        (enabled
                            && (!fast
                                || model(&session.model).expect("catalog model").supports_fast))
                            .then_some(Message::SessionFast(fast)),
                    )
                    .style(move |theme, status| theme::menu_button(theme, status, chosen)),
            );
        }
        opaque(
            container(
                column![
                    row![
                        choices(FooterControl::Model, "Model").width(iced::Length::FillPortion(3)),
                        widget::rule::vertical(1),
                        choices(FooterControl::Effort, "Reasoning")
                            .width(iced::Length::FillPortion(2)),
                    ]
                    // The fill-height divider must not make this shrink-sized popup
                    // absorb the overlay's spare height on tall windows.
                    .height(heading_height + column_spacing + list_height)
                    .spacing(6),
                    widget::rule::horizontal(1),
                    speed,
                ]
                .spacing(8),
            )
            .padding(6)
            .width(available_width.min(480.))
            .style(card),
        )
    }
}
