//! Native window capture workflow for smoke checks and marketing screenshots.
use super::*;

/// Stage the durable state of a posted questionnaire without invoking the agent.
pub(super) fn post_fixture_question(session: &mut Session, id: &str, args: &str) {
    session.entries.push(Entry {
        id: id.into(),
        text: String::new(),
        kind: EntryKind::Tool {
            name: "ask_user_async".into(),
            input: args.into(),
            output: r#"{"accepted":true}"#.into(),
            complete: true,
            failed: false,
            command_status: None,
            cell_id: None,
            parent: None,
            media: vec![],
            web: None,
        },
    });
    session
        .async_questions
        .push(orbit_core::questionnaire::Pending {
            id: id.into(),
            request: Arc::new(orbit_core::questionnaire::Request::parse(args).unwrap()),
        });
}

impl App {
    pub(super) fn start_staged_capture(&mut self, id: window::Id) -> Task<Message> {
        match self.launch {
            crate::Launch::Normal => Task::none(),
            crate::Launch::Marketing(_) => {
                self.stage_marketing_session();
                next_capture()
            }
            crate::Launch::Smoke => {
                // Change the view and request capture in the same update;
                // no timer can hide an ordering bug in the screenshot API.
                self.screenshot_check = Some(Default::default());
                window::screenshot(id).map(Message::CheckScreenshot)
            }
        }
    }

    pub(super) fn check_screenshot(&mut self, screenshot: window::Screenshot) -> Task<Message> {
        use crate::screenshot_check::Progress;
        match self
            .screenshot_check
            .as_mut()
            .expect("capture check is active")
            .receive(screenshot)
        {
            Ok(Progress::CaptureUpdatedPair) => {
                let id = self.window_id.expect("smoke window is open");
                Task::batch((0..2).map(|_| window::screenshot(id).map(Message::CheckScreenshot)))
            }
            Ok(Progress::AwaitSecond) => Task::none(),
            Ok(Progress::Complete) => {
                self.screenshot_check = None;
                println!("SCREENSHOT_CHECK_OK: fresh text and content in queued native captures");
                next_capture()
            }
            Err(error) => {
                eprintln!("Screenshot ordering check failed: {error}");
                iced::exit()
            }
        }
    }

    pub(super) fn smoke_open_tool(&self, session_id: &str) -> Task<Message> {
        let index = self
            .current_session
            .as_ref()
            .filter(|session| session.id == session_id)
            .and_then(|session| session.entries.index_of("smoke-tool"))
            .expect("selected smoke fixture must contain the tool");
        assert!(
            self.transcript
                .position(ActivityRole::Activity.at(index))
                .is_some(),
            "selected smoke tool must have a projected activity row"
        );
        Task::done(Message::ToggleEntry("smoke-tool".into())).chain(next_capture())
    }

    pub(super) fn capture_frame(&self) -> Task<Message> {
        if let Some(id) = self.window_id {
            if self.io_busy {
                // A frame requested before Selected was applied cannot count,
                // even if the storage job completes before it is delivered.
                window::screenshot(id).map(|_| Message::Capture)
            } else {
                window::screenshot(id).map(Message::Screenshot)
            }
        } else {
            Task::none()
        }
    }

    #[cfg(test)]
    pub(super) fn stage_smoke_questionnaire(
        &mut self,
        request: orbit_core::questionnaire::Request,
    ) {
        let id = "smoke-questionnaire".to_owned();
        self.questionnaires.insert(
            id.clone(),
            questionnaire::Draft::new(
                orbit_core::questionnaire::Pending {
                    id: id.clone(),
                    request: Arc::new(request),
                },
                None,
            ),
        );
        self.staged_questionnaire = Some(id.clone());
        self.active_questionnaire = Some(id);
    }

    pub(super) fn staged_frame(&mut self, screenshot: window::Screenshot) -> Task<Message> {
        // Capture the settled layout. Only real display frames advance a panel slide.
        if self.io_busy || self.panel_motion.is_some() {
            return next_capture();
        }
        let pixels = &screenshot.rgba;
        if let crate::Launch::Marketing(path) = &self.launch {
            match image::save_buffer_with_format(
                path,
                pixels,
                screenshot.size.width,
                screenshot.size.height,
                image::ColorType::Rgba8,
                image::ImageFormat::Png,
            ) {
                Ok(()) => {
                    self.smoke_passed.store(true, Ordering::Relaxed);
                    println!(
                        "Saved {} × {} window to {}",
                        screenshot.size.width,
                        screenshot.size.height,
                        path.display()
                    );
                }
                Err(error) => eprintln!("Cannot save {}: {error}", path.display()),
            }
            return iced::exit();
        }
        if let Some(path) = std::env::var_os("ORBIT_SMOKE_RGBA") {
            let path = PathBuf::from(path);
            let _ = std::fs::write(
                path.with_extension(format!("{}.rgba", self.smoke_stage)),
                pixels,
            );
            println!(
                "SMOKE_FRAME {} {} {}",
                self.smoke_stage, screenshot.size.width, screenshot.size.height
            );
        }
        self.smoke_stage += 1;
        match self.smoke_stage {
            1 => {
                let h = self.harness.as_ref().expect("smoke storage");
                let path = self.smoke_dir.clone().expect("smoke path");
                self.catalog.projects.push(Project {
                    path: path.clone(),
                    favorite: true,
                    display_name: None,
                    stashed: false,
                });
                let mut s = Session::new(path, &self.catalog.settings);
                s.title = "Native Wayland smoke check".into();
                s.entries = vec![
                    Entry::new(
                        EntryKind::User {
                            questionnaire: None,
                            skill_links: vec![],
                            skills: vec![],
                            tagged_files: vec![],
                            attachments: vec![],
                            sent_at: 1_750_000_123,
                            steering: false,
                        },
                        "Inspect this project and run its tests.",
                    ),
                    Entry::new(
                        EntryKind::Reply { final_at: None },
                        "## Project checked\n\nThe **agent loop** is ready.\n\n- Streaming Markdown\n- Durable sessions\n\n```rust\nfn main() { println!(\"Orbit\"); }\n```\n\n[Documentation](https://openai.com)",
                    ),
                    Entry {
                        id: "smoke-tool".into(),
                        text: String::new(),
                        kind: EntryKind::Tool {
                            name: "exec".into(),
                            input: "text(await tools.exec_command({cmd: 'cargo test'}));".into(),
                            output: "Script completed\n14 tests passed".into(),
                            complete: true,
                            failed: false,
                            command_status: None,
                            cell_id: None,
                            parent: None,
                            media: vec![],
                            web: None,
                        },
                    },
                ]
                .into();
                let id = s.id.clone();
                h.insert(s);
                self.select(Selection::Session(id.clone()));
                // Deliver Selected (which projects the transcript) before opening the tool.
                Task::batch(self.tasks.drain(..)).chain(Task::done(Message::SmokeOpenTool(id)))
            }
            2 => {
                self.right_panel = Some(RightPanel::Settings);
                self.settings_tab = SettingsTab::General;
                bottom().chain(next_capture())
            }
            _ => {
                self.smoke_passed.store(true, Ordering::Relaxed);
                println!(
                    "SMOKE_OK: native Wayland verified screenshot ordering and rendered populated chat, sidebar, expanded tool, and settings panel"
                );
                iced::exit()
            }
        }
    }
}

fn next_capture() -> Task<Message> {
    Task::done(Message::Capture)
}
