mod waveform;

use super::*;
use orbit_core::{auth::Auth, recording::Microphone};
use tokio::sync::oneshot;

pub(super) struct State {
    id: String,
    pub(super) owner: String,
    phase: Phase,
    _task: iced::task::Handle,
}

enum Phase {
    Recording {
        mic: Arc<Microphone>,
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
    pub(super) fn dictate(&mut self, owner: String) -> Task<Message> {
        if !self.composer_available()
            || self.current().is_none_or(|s| s.id != owner)
            || self.composer_importing()
        {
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
            stop,
        };
        self.dictation_task(phase, async move {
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
        phase: Phase,
        work: impl Future<Output = Result<String, Failure>> + Send + 'static,
    ) -> Task<Message> {
        let id = orbit_core::store::id();
        let request = id.clone();
        let (task, handle) =
            Task::future(async move { Message::Dictated(request, work.await) }).abortable();
        self.dictation = Some(State {
            id,
            owner: self.current().expect("active composer").id.clone(),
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
                return self.dictation_task(Phase::Processing, transcribe(auth, audio));
            }
            Phase::Processing => {}
        }
        Task::none()
    }

    pub(super) fn leave_dictation(&mut self) -> Task<Message> {
        self.dictation = None;
        if !self.composer_available() || self.browser.page_focused() {
            return Task::none();
        }
        iced_runtime::task::widget(iced::advanced::widget::operation::focusable::count()).then(
            |count| {
                if count.focused.is_none() {
                    widget::operation::focus("composer")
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
            Ok(transcript) => {
                self.apply_composer_input(crate::attachments::Input::Text(transcript), false, true);
            }
            Err(Failure {
                message,
                audio: Some(audio),
            }) => {
                state.phase = Phase::Retained { message, audio };
                return Task::none();
            }
            Err(error) => self.error = Some(error.message),
        }
        self.leave_dictation()
    }
}

impl State {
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

        let pending = app.dictation_task(Phase::Processing, async {
            Err(Failure {
                message: "interrupted".into(),
                audio: Some(Arc::new(vec![1, 2])),
            })
        });
        drain(&mut app, pending).await;
        assert!(app.new_draft.message.is_empty());
        assert!(!app.composer_available());
        dispatch(&mut app, Message::DiscardDictation).await;

        let capture = |app: &mut App| {
            let (stop, finished) = oneshot::channel();
            let phase = Phase::Recording {
                mic: Arc::new(Microphone::default()),
                stop,
            };
            app.dictation_task(phase, async move {
                finished.await.expect("explicit stop");
                Ok("dictated".into())
            })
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
        let pending = app.dictation_task(Phase::Processing, async { Ok("discarded".into()) });
        let mut stream = iced_runtime::task::into_stream(pending).unwrap();
        let iced_runtime::Action::Output(late) = stream.next().await.unwrap() else {
            panic!("expected transcription result");
        };
        dispatch(&mut app, footer_key(keyboard::key::Named::Escape)).await;
        assert!(app.composer_available());
        let next = app.dictation_task(Phase::Processing, async { Ok("the parser".into()) });
        dispatch(&mut app, late).await;
        drain(&mut app, next).await;
        assert_eq!(app.new_draft.message, "Check λ\nFix the parser!");

        dispatch(&mut app, Message::Account(Some("fixture".into()))).await;
        let owner = app.current().unwrap().id.clone();
        let _capture = app.update(Message::Dictate(owner));
        assert!(!app.composer_available());
        dispatch(&mut app, Message::DiscardDictation).await;
        assert_eq!(app.new_draft.message, "Check λ\nFix the parser!");
        dispatch(&mut app, Message::ComposerHistory(Direction::Undo)).await;
        assert_eq!(app.new_draft.message, original);
    }
}
