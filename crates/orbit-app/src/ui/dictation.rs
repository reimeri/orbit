mod waveform;

use super::*;
use orbit_core::{auth::Auth, recording::Microphone};
use std::time::Instant;
use tokio::sync::oneshot;

#[derive(Clone, Debug)]
pub enum Target {
    Composer(String),
    Answer(String, usize),
    Note(PathBuf, u64),
}

impl Target {
    pub(super) fn current(&self, app: &App) -> bool {
        match self {
            Self::Composer(id) => app.current().is_some_and(|s| s.id == *id),
            Self::Answer(id, question) => {
                app.active_questionnaire.as_ref() == Some(id)
                    && app.questionnaires[id].current == *question
            }
            Self::Note(path, generation) => {
                app.notes.active_note() == Some((path.as_path(), *generation))
            }
        }
    }

    pub(super) fn busy_hint(&self) -> &'static str {
        match self {
            Self::Composer(_) => "Dictation in progress in chat",
            Self::Answer(..) => "Dictation in progress in the questionnaire",
            Self::Note(..) => "Dictation in progress in Notes",
        }
    }
}

pub(crate) struct State {
    id: String,
    pub(super) target: Target,
    phase: Phase,
    _task: iced::task::Handle,
}

enum Phase {
    Recording {
        mic: Arc<Microphone>,
        started: Instant,
        stop: oneshot::Sender<()>,
    },
    Processing,
    Retained {
        message: String,
        audio: Arc<Vec<u8>>,
    },
}

#[derive(Clone)]
pub struct Failure {
    message: String,
    audio: Option<Arc<Vec<u8>>>,
}

impl std::fmt::Debug for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Failure").field(&self.message).finish()
    }
}

async fn transcribe(auth: Arc<Auth>, wav: Arc<Vec<u8>>) -> Result<String, Failure> {
    auth.transcribe(&wav).await.map_err(|error| Failure {
        message: format!("Transcription failed: {error:#}"),
        audio: Some(wav),
    })
}

impl App {
    pub(super) fn dictation_target(&self) -> Option<&Target> {
        self.dictation.as_ref().map(|state| &state.target)
    }

    pub(super) fn dictating_note(&self) -> bool {
        matches!(self.dictation_target(), Some(Target::Note(..)))
    }

    pub(super) fn dictating_answer(&self) -> bool {
        matches!(self.dictation_target(), Some(Target::Answer(..)))
    }

    pub(super) fn composer_dictation(&self) -> Option<&State> {
        self.dictation
            .as_ref()
            .filter(|s| matches!(s.target, Target::Composer(_)))
    }

    pub(super) fn block_dictation_navigation(&mut self) -> bool {
        if !self.dictating_note() && !self.dictating_answer() {
            return false;
        }
        self.notice = Some((
            "Finish dictation or press Esc to discard it before leaving.".into(),
            Instant::now(),
        ));
        true
    }

    pub(super) fn dictate(&mut self, target: Target) -> Task<Message> {
        if self.dictation.is_some() || !self.editor_available() || !target.current(self) {
            return Task::none();
        }
        let available = match &target {
            Target::Composer(_) => self.draft_editable() && !self.composer_importing(),
            Target::Answer(id, _) => self.questionnaires[id].can_edit_text(),
            Target::Note(..) => self.editable_note().is_some(),
        };
        if !available {
            return Task::none();
        }
        if self.account.is_none() {
            self.error = Some("Sign in to ChatGPT in Settings to use dictation.".into());
            return Task::none();
        }
        self.file_completion.dismiss();
        let auth = self.harness.as_ref().expect("signed in").auth.clone();
        let mic = Arc::new(Microphone::default());
        let (stop, finished) = oneshot::channel();
        let phase = Phase::Recording {
            mic: mic.clone(),
            started: Instant::now(),
            stop,
        };
        self.dictation_task(target, phase, async move {
            let clip = mic.record(finished).await.map_err(|error| Failure {
                message: format!("{error:#}"),
                audio: None,
            })?;
            let wav = Arc::new(clip.wav);
            if let Some(error) = clip.interruption {
                return Err(Failure {
                    message: format!("{error:#}."),
                    audio: Some(wav),
                });
            }
            transcribe(auth, wav).await
        })
    }

    fn dictation_task(
        &mut self,
        target: Target,
        phase: Phase,
        work: impl Future<Output = Result<String, Failure>> + Send + 'static,
    ) -> Task<Message> {
        let id = orbit_core::store::id();
        let request = id.clone();
        let (task, handle) =
            Task::future(async move { Message::Dictated(request, work.await) }).abortable();
        self.dictation = Some(State {
            id,
            target,
            phase,
            _task: handle.abort_on_drop(),
        });
        task
    }

    pub(super) fn finish_dictation(&mut self) -> Task<Message> {
        let Some(state) = &mut self.dictation else {
            return Task::none();
        };
        match std::mem::replace(&mut state.phase, Phase::Processing) {
            Phase::Recording { stop, .. } => {
                let _ = stop.send(());
            }
            Phase::Retained { audio, .. } => {
                let auth = self.harness.as_ref().expect("signed in").auth.clone();
                let target = state.target.clone();
                return self.dictation_task(target, Phase::Processing, transcribe(auth, audio));
            }
            Phase::Processing => {}
        }
        Task::none()
    }

    pub(super) fn leave_dictation(&mut self) -> Task<Message> {
        let Some(state) = self.dictation.take() else {
            return Task::none();
        };
        if !self.editor_available() || self.browser.page_focused() {
            return Task::none();
        }
        let editor: widget::Id = match state.target {
            Target::Composer(_) => "composer".into(),
            Target::Note(..) => "project-note".into(),
            Target::Answer(id, _) => self.questionnaires[&id]
                .focus_target()
                .expect("expanded questionnaire"),
        };
        iced_runtime::task::widget(iced::advanced::widget::operation::focusable::count()).then(
            move |count| {
                if count.focused.is_none() {
                    widget::operation::focus(editor.clone())
                } else {
                    Task::none()
                }
            },
        )
    }

    pub(super) fn dictated(
        &mut self,
        id: String,
        result: Result<String, Failure>,
    ) -> Task<Message> {
        let Some(state) = &mut self.dictation else {
            return Task::none();
        };
        if state.id != id {
            return Task::none();
        }
        match result {
            Ok(transcript) => match &state.target {
                Target::Composer(_) => self.insert_text(transcript),
                Target::Answer(request, question) => {
                    let draft = self
                        .questionnaires
                        .get_mut(request)
                        .expect("dictated answer");
                    draft.update(questionnaire::Message {
                        question: *question,
                        action: questionnaire::Action::Editor(text_editor::Action::Edit(
                            text_editor::Edit::Paste(transcript.into()),
                        )),
                    });
                    draft.sync_spelling(&mut self.spellcheck.draft);
                }
                Target::Note(path, _) => {
                    let path = path.clone();
                    self.edit_note(
                        &path,
                        notes::Input::Editor(text_editor::Action::Edit(text_editor::Edit::Paste(
                            transcript.into(),
                        ))),
                    );
                }
            },
            Err(Failure {
                message,
                audio: Some(audio),
            }) => {
                if !matches!(state.target, Target::Composer(_)) {
                    self.notice = Some((
                        format!(
                            "{message} Audio kept. Retry transcription or press Esc to discard."
                        ),
                        Instant::now(),
                    ));
                }
                state.phase = Phase::Retained { message, audio };
                return Task::none();
            }
            Err(error) => self.error = Some(error.message),
        }
        self.leave_dictation()
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Control<'a> {
    Ready,
    Busy(&'static str),
    Active(&'a State),
}

impl App {
    pub(super) fn dictation_control(&self, active: bool) -> Control<'_> {
        match &self.dictation {
            None => Control::Ready,
            Some(state) if active => Control::Active(state),
            Some(state) => Control::Busy(state.target.busy_hint()),
        }
    }
}

impl<'a> Control<'a> {
    pub(crate) fn view<M: Clone + 'a>(
        self,
        label: &'static str,
        start: Option<M>,
        finish: M,
    ) -> Element<'a, M> {
        let button = |icon: Icon, hint: &'static str, action: Option<M>| {
            let style = if matches!(icon, Icon::StopRecording) {
                theme::danger
            } else {
                theme::composer_action
            };
            footer_tip(
                theme::button(container(icon.view(17.)).center(30))
                    .padding(0)
                    .style(style)
                    .on_press_maybe(action),
                hint.into(),
            )
        };
        let state = match self {
            Self::Ready => return button(Icon::Mic, label, start),
            Self::Busy(hint) => return button(Icon::Mic, hint, None),
            Self::Active(state) => state,
        };
        let controls = match &state.phase {
            Phase::Recording { mic, started, .. } => {
                let elapsed = started.elapsed().as_secs();
                row![
                    text(format!("{}:{:02}", elapsed / 60, elapsed % 60)).size(13),
                    Element::new(waveform::Wave {
                        mic: Some(mic),
                        height: 30.
                    }),
                    button(
                        Icon::StopRecording,
                        "Stop and transcribe · Esc to discard",
                        Some(finish)
                    )
                ]
            }
            Phase::Processing => row![
                text("Transcribing…")
                    .size(13)
                    .width(Fill)
                    .style(theme::muted),
                container(Icon::LoaderCircle.spinning(16., true)).center(30),
            ],
            Phase::Retained { message, .. } => row![
                footer_tip(
                    text("Audio kept · Esc to discard").size(12).width(Fill),
                    message.clone(),
                ),
                button(Icon::RotateCcw, "Transcribe recording", Some(finish)),
            ],
        };
        controls
            .spacing(10)
            .align_y(iced::Center)
            .width(Fill)
            .into()
    }
}

impl State {
    pub(crate) fn needs_timer(&self) -> bool {
        matches!(self.phase, Phase::Recording { .. }) && !matches!(self.target, Target::Composer(_))
    }

    pub(super) fn action(&self) -> (Icon, Option<&'static str>, Option<Message>) {
        match self.phase {
            Phase::Recording { .. } => (Icon::StopRecording, None, Some(Message::FinishDictation)),
            Phase::Processing => (Icon::LoaderCircle, None, None),
            Phase::Retained { .. } => (
                Icon::RotateCcw,
                Some("Transcribe recording"),
                Some(Message::FinishDictation),
            ),
        }
    }

    pub(super) fn view(
        &self,
        editor: &text_editor::Content,
        font_size: f32,
    ) -> Element<'_, Message> {
        use crate::growing_editor::PADDING;
        use iced::advanced::text::Editor as _;

        let mic = match &self.phase {
            Phase::Recording { mic, .. } => Some(mic.as_ref()),
            Phase::Processing => None,
            Phase::Retained { message, .. } => {
                return container(
                    row![
                        text(format!(
                            "{message} Audio retained. Transcribe or discard it."
                        ))
                        .size(13)
                        .width(Fill),
                        footer_tip(
                            theme::button(Icon::X.view(16.))
                                .padding(5)
                                .style(theme::text_button)
                                .on_press(Message::DiscardDictation),
                            "Discard recording".into(),
                        )
                    ]
                    .align_y(iced::Center)
                    .spacing(8),
                )
                .padding(PADDING)
                .into();
            }
        };
        let line_height = font_size * COMPOSER_LINE_HEIGHT_FACTOR;
        let min_height = COMPOSER_MIN_LINES as f32 * line_height;
        let draft_height = editor
            .with_editor(|e| e.min_bounds().height)
            .clamp(min_height, COMPOSER_MAX_LINES as f32 * line_height);
        container(Element::new(waveform::Wave {
            mic,
            height: min_height + 2. * PADDING,
        }))
        .padding([0., PADDING])
        .center_y(draft_height + 2. * PADDING)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests::{app, dispatch, drain, footer_key};
    use iced::futures::StreamExt;

    #[tokio::test]
    async fn only_an_explicit_stop_approves_upload_and_escape_aborts_capture() {
        let mut app = app();
        let root = app.smoke_dir.clone().unwrap();
        dispatch(&mut app, Message::Create(root.clone())).await;

        let pending = app.dictation_task(
            Target::Composer(app.current().unwrap().id.clone()),
            Phase::Processing,
            async {
                Err(Failure {
                    message: "interrupted".into(),
                    audio: Some(Arc::new(vec![1, 2])),
                })
            },
        );
        drain(&mut app, pending).await;
        assert!(app.new_draft.message.is_empty());
        assert!(!app.composer_available());
        dispatch(&mut app, Message::DiscardDictation).await;

        let capture = |app: &mut App| {
            let (stop, finished) = oneshot::channel();
            let phase = Phase::Recording {
                mic: Arc::new(Microphone::default()),
                started: Instant::now(),
                stop,
            };
            app.dictation_task(
                Target::Composer(app.current().unwrap().id.clone()),
                phase,
                async move {
                    finished.await.expect("explicit stop");
                    Ok("dictated".into())
                },
            )
        };
        let cancelled = capture(&mut app);
        dispatch(&mut app, footer_key(keyboard::key::Named::Escape)).await;
        let mut stream = iced_runtime::task::into_stream(cancelled).unwrap();
        assert!(stream.next().await.is_none());

        let media = orbit_core::media::MediaStore::new(root.join("media"))
            .image(include_bytes!("../fixtures/media.gif"))
            .unwrap();
        let pending = capture(&mut app);
        let _load = app.update(Message::OpenImage(ImageTarget::Saved(media), None));
        assert!(matches!(app.modal, Some(Modal::Image(_))));
        dispatch(&mut app, footer_key(keyboard::key::Named::Escape)).await;
        assert!(app.modal.is_none());
        dispatch(&mut app, Message::Logout).await;
        assert!(matches!(app.modal, Some(Modal::Logout)));
        dispatch(&mut app, Message::Dismiss).await;
        for event in [window::Event::Unfocused, window::Event::Focused] {
            dispatch(&mut app, Message::Event(iced::Event::Window(event))).await;
        }
        let mut stream = iced_runtime::task::into_stream(pending).unwrap();
        assert!(iced::futures::poll!(stream.next()).is_pending());
        dispatch(&mut app, Message::FinishDictation).await;
        let iced_runtime::Action::Output(result) = stream.next().await.unwrap() else {
            panic!("expected transcription result");
        };
        dispatch(&mut app, result).await;
        assert_eq!(app.new_draft.message, "dictated");
    }

    #[tokio::test]
    async fn questionnaire_dictation_preserves_preset_on_escape_and_retries_into_custom_answer() {
        use questionnaire::{Action, Resolution};
        let mut app = app();
        let root = app.smoke_dir.clone().unwrap();
        app.new_draft.message = "unsent chat".into();
        dispatch(&mut app, Message::Create(root)).await;
        dispatch(&mut app, Message::Account(Some("fixture".into()))).await;
        app.stage_smoke_questionnaire(orbit_core::questionnaire::Request::parse(
            r#"{"questions":[{"id":"style","question":"Which format?","kind":"select","options":["PDF","Text"]}]}"#
        ).unwrap());
        let request = app.active_questionnaire.clone().unwrap();
        let answer = |action| {
            Message::Questionnaire(
                request.clone(),
                questionnaire::Message {
                    question: 0,
                    action,
                },
            )
        };
        let start = || Message::Dictate(Target::Answer(request.clone(), 0));
        let submit = |app: &mut App| {
            let update =
                app.questionnaires
                    .get_mut(&request)
                    .unwrap()
                    .update(questionnaire::Message {
                        question: 0,
                        action: Action::Next,
                    });
            let Some(Resolution::Answer(answers)) = update.resolution else {
                panic!("missing answer")
            };
            answers.into_iter().next().unwrap().text
        };
        dispatch(&mut app, answer(Action::Select(1))).await;
        let _capture = app.update(start());
        dispatch(&mut app, answer(Action::Next)).await;
        dispatch(&mut app, footer_key(keyboard::key::Named::Escape)).await;
        assert_eq!(app.active_questionnaire.as_ref(), Some(&request));
        assert_eq!(submit(&mut app), "Text");

        let _capture = app.update(start());
        let failed = app.dictation.as_ref().unwrap().id.clone();
        dispatch(&mut app, Message::FinishDictation).await;
        dispatch(
            &mut app,
            Message::Dictated(
                failed.clone(),
                Err(Failure {
                    message: "offline".into(),
                    audio: Some(Arc::new(vec![1, 2])),
                }),
            ),
        )
        .await;
        dispatch(&mut app, Message::Notes(notes::Action::Toggle)).await;
        let _retry = app.update(Message::FinishDictation);
        let retry = app.dictation.as_ref().unwrap().id.clone();
        dispatch(&mut app, Message::Dictated(failed, Ok("stale".into()))).await;
        dispatch(
            &mut app,
            Message::Dictated(retry, Ok("Plain Markdown".into())),
        )
        .await;
        assert_eq!(submit(&mut app), "Plain Markdown");
        assert!(app.note_editor().unwrap().1.is_empty());
        assert_eq!(app.editor.text(), "unsent chat");
        dispatch(&mut app, answer(Action::History(Direction::Undo))).await;
        assert!(app.questionnaires[&request].editor().is_empty());
    }

    #[tokio::test]
    async fn note_dictation_keeps_its_insertion_point_and_autosaves_while_a_question_is_open() {
        use notes::{Action, Input};
        let mut app = app();
        let path = app.smoke_dir.clone().unwrap();
        let store = app.harness.as_ref().unwrap().store.clone();
        let original = "Before λ\nAfter";
        store.save_project_note(&path, original).unwrap();
        dispatch(&mut app, Message::Create(path.clone())).await;
        dispatch(&mut app, Message::Account(Some("fixture".into()))).await;
        dispatch(&mut app, Message::Notes(Action::Toggle)).await;
        let edit = |action| Message::Notes(Action::Edit(path.clone(), action));
        dispatch(
            &mut app,
            edit(Input::Editor(text_editor::Action::Move(
                text_editor::Motion::DocumentStart,
            ))),
        )
        .await;
        dispatch(
            &mut app,
            edit(Input::Editor(text_editor::Action::Move(
                text_editor::Motion::End,
            ))),
        )
        .await;
        let (_, generation) = app.notes.active_note().unwrap();
        let start = || Message::Dictate(Target::Note(path.clone(), generation));
        let _capture = app.update(start());
        dispatch(&mut app, footer_key(keyboard::key::Named::Escape)).await;
        assert_eq!(app.editable_note().unwrap().text(), original);
        let _capture = app.update(start());
        let recording = app.dictation.as_ref().unwrap().id.clone();
        app.stage_smoke_questionnaire(
            orbit_core::questionnaire::Request::parse(
                r#"{"questions":[{"id":"q","question":"Any constraints?","kind":"text"}]}"#,
            )
            .unwrap(),
        );
        let id = app.active_questionnaire.clone().unwrap();
        let _other = app.update(Message::Dictate(Target::Answer(id.clone(), 0)));
        dispatch(&mut app, Message::CloseRightPanel).await;
        dispatch(&mut app, Message::New).await;
        dispatch(
            &mut app,
            edit(Input::Editor(text_editor::Action::SelectAll)),
        )
        .await;
        dispatch(&mut app, Message::FinishDictation).await;
        dispatch(
            &mut app,
            Message::Dictated(recording, Ok(" and café".into())),
        )
        .await;
        assert!(app.questionnaires[&id].editor().is_empty());
        assert!(app.editor.is_empty());
        assert_eq!(
            app.note_editor().unwrap().1.text(),
            "Before λ and café\nAfter"
        );
        dispatch(
            &mut app,
            Message::Notes(Action::Autosave(Instant::now() + Duration::from_secs(60))),
        )
        .await;
        assert_eq!(
            store.load_project_note(&path).unwrap(),
            "Before λ and café\nAfter"
        );
        dispatch(&mut app, edit(Input::History(Direction::Undo))).await;
        assert_eq!(app.note_editor().unwrap().1.text(), original);
    }

    #[tokio::test]
    async fn cancelled_result_cannot_replace_the_next_dictation_and_insertion_is_undoable() {
        let mut app = app();
        let root = app.smoke_dir.clone().unwrap();
        let original = "Check λ\nFix !";
        app.new_draft.message = original.into();
        dispatch(&mut app, Message::Create(root)).await;
        dispatch(
            &mut app,
            Message::Editor(text_editor::Action::Move(text_editor::Motion::Left)),
        )
        .await;
        let pending = app.dictation_task(
            Target::Composer(app.current().unwrap().id.clone()),
            Phase::Processing,
            async { Ok("discarded".into()) },
        );
        let mut stream = iced_runtime::task::into_stream(pending).unwrap();
        let iced_runtime::Action::Output(late) = stream.next().await.unwrap() else {
            panic!("expected transcription result");
        };
        dispatch(&mut app, footer_key(keyboard::key::Named::Escape)).await;
        assert!(app.composer_available());
        let next = app.dictation_task(
            Target::Composer(app.current().unwrap().id.clone()),
            Phase::Processing,
            async { Ok("the parser".into()) },
        );
        dispatch(&mut app, late).await;
        drain(&mut app, next).await;
        assert_eq!(app.new_draft.message, "Check λ\nFix the parser!");

        dispatch(&mut app, Message::Account(Some("fixture".into()))).await;
        let owner = app.current().unwrap().id.clone();
        let _capture = app.update(Message::Dictate(Target::Composer(owner)));
        assert!(!app.composer_available());
        dispatch(&mut app, Message::DiscardDictation).await;
        assert_eq!(app.new_draft.message, "Check λ\nFix the parser!");
        dispatch(&mut app, Message::ComposerHistory(Direction::Undo)).await;
        assert_eq!(app.new_draft.message, original);
    }
}
