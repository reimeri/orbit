use super::*;

#[derive(PartialEq, Eq)]
pub(super) enum RightPanel {
    Agents,
    Browser,
    Changes,
    Forks(forks::Panel),
    Notes,
    Settings,
    Worktrees,
}

pub(super) struct PanelButton {
    pub kind: PanelShortcut,
    pub label: &'static str,
    pub icon: Icon,
    pub open: bool,
    pub toggle: Message,
}

impl App {
    pub(super) fn panel_buttons(&self) -> impl Iterator<Item = PanelButton> {
        use PanelShortcut as P;
        [
            (
                P::Browser,
                "Browser",
                Icon::Globe,
                self.right_panel == Some(RightPanel::Browser),
                Message::Browser(browser::Action::Toggle),
            ),
            (
                P::Notes,
                "Notes",
                Icon::Pencil,
                self.right_panel == Some(RightPanel::Notes),
                Message::Notes(notes::Action::Toggle),
            ),
            (
                P::Changes,
                "Changes",
                Icon::Diff,
                self.right_panel == Some(RightPanel::Changes),
                Message::Changes(changes::Action::Toggle),
            ),
            (
                P::Worktrees,
                "Worktrees",
                Icon::FolderOpen,
                self.right_panel == Some(RightPanel::Worktrees),
                Message::Worktree(worktrees::Action::Panel),
            ),
            (
                P::Agents,
                "Agents",
                Icon::Bot,
                self.right_panel == Some(RightPanel::Agents),
                Message::ToggleAgents,
            ),
            (
                P::Forks,
                "Forks",
                Icon::GitFork,
                matches!(self.right_panel, Some(RightPanel::Forks(_))),
                Message::ShowForks(None),
            ),
            (
                P::Settings,
                "Settings",
                Icon::Settings,
                self.right_panel == Some(RightPanel::Settings),
                Message::ToggleSettings,
            ),
        ]
        .into_iter()
        .filter(|(kind, ..)| match kind {
            P::Browser => self.current_session.is_some(),
            P::Forks => self.fork_family().is_some(),
            _ => true,
        })
        .map(|(kind, label, icon, open, toggle)| PanelButton {
            kind,
            label,
            icon,
            open,
            toggle,
        })
    }

    pub(super) fn panel_menu_key(
        &mut self,
        cursor: Option<usize>,
        key: keyboard::Key,
        modifiers: keyboard::Modifiers,
        repeat: bool,
    ) -> Task<Message> {
        use keyboard::{
            Key::Named,
            key::Named::{ArrowDown, ArrowUp, Enter, Escape, Space},
        };
        if key == Named(Escape) {
            self.context_menu = None;
        } else if modifiers.is_empty() {
            match key {
                Named(ArrowDown | ArrowUp) => {
                    let last = self.panel_buttons().count() - 1; // Settings is always available.
                    let next = if key == Named(ArrowDown) {
                        cursor.map_or(0, |i| (i + 1).min(last))
                    } else {
                        cursor.map_or(last, |i| i.saturating_sub(1).min(last))
                    };
                    self.context_menu = Some(ContextMenu::Panels(Some(next)));
                }
                Named(Enter | Space) if !repeat => {
                    if let Some(panel) = cursor.and_then(|i| self.panel_buttons().nth(i)) {
                        let action = if key == Named(Space) {
                            Message::TogglePanelPin(panel.kind)
                        } else if panel.open {
                            Message::CloseMenu
                        } else {
                            panel.toggle
                        };
                        return self.update_inner(action);
                    }
                }
                _ => {}
            }
        }
        Task::none()
    }

    pub(super) fn panel_menu(&self, cursor: Option<usize>) -> Element<'_, Message> {
        let rows = self.panel_buttons().enumerate().map(|(index, panel)| {
            let pinned = self.catalog.pinned_panels.contains(&panel.kind);
            let open = theme::button(container(panel.icon.label(panel.label, 14.)).center_y(34))
                .padding([0, 8])
                .width(Fill)
                .style(if cursor == Some(index) {
                    secondary
                } else {
                    theme::text_button
                })
                .on_press(if panel.open {
                    Message::CloseMenu
                } else {
                    panel.toggle
                });
            let pin = theme::button(
                container((if pinned { Icon::PinFilled } else { Icon::Pin }).view(16.)).center(32),
            )
            .padding(0)
            .style(theme::text_button)
            .on_press(Message::TogglePanelPin(panel.kind));
            row![open, pin].align_y(iced::Center).into()
        });
        container(column(rows))
            .width(192)
            .padding(6)
            .style(card)
            .into()
    }

    pub(super) fn discard_settings_edits(&mut self) {
        let draft = if let Some(pending) = &mut self.pending_settings {
            pending.close_on_success = false;
            crate::io_worker::with_live_controls(&pending.submitted, &self.catalog.settings)
        } else {
            self.catalog.settings.clone()
        };
        self.reset_settings_editor(draft);
        self.api_key_draft.clear();
    }

    pub(super) fn toggle_right_panel(&mut self, panel: RightPanel) {
        let next = (self.right_panel.as_ref() != Some(&panel)).then_some(panel);
        self.set_right_panel(next);
    }

    pub(super) fn set_right_panel(&mut self, next: Option<RightPanel>) {
        match self.right_panel {
            Some(RightPanel::Settings) => {
                self.discard_settings_edits();
            }
            Some(RightPanel::Changes) => self.changes.clear(),
            _ => {}
        }
        if matches!(self.context_menu, Some(ContextMenu::Panels(_))) {
            self.context_menu = None;
        }
        self.worktrees.popup = None;
        self.right_panel = next;
        self.view_epoch = self.view_epoch.wrapping_add(1);
    }
}
