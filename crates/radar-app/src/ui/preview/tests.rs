use super::*;
use crate::ui::tests::{app, copied_text, dispatch, drain};
use iced::futures::StreamExt;
use std::fs;

fn current(app: &App) -> &Preview {
    &app.preview.as_ref().unwrap().current
}

fn control(app: &mut App, action: Action) -> Task<Message> {
    app.update(Message::Preview(current(app).id, action))
}

async fn click(app: &mut App, action: Action) {
    let task = control(app, action);
    drain(app, task).await;
}

async fn completion(task: Task<Message>) -> Message {
    let mut stream = iced_runtime::task::into_stream(task).unwrap();
    let Some(iced_runtime::Action::Output(message)) = stream.next().await else {
        panic!("expected preview completion");
    };
    message
}

#[tokio::test(start_paused = true)]
async fn document_links_load_relative_to_file_and_source_is_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("notes.md");
    let code = dir.path().join("source file.rs");
    fs::write(
        &doc,
        "# Example\n\n[code](source%20file.rs#L2)\n\n![plot](plot.png)\n\n![badge](badge.svg)",
    )
    .unwrap();
    ::image::RgbaImage::from_pixel(2, 1, ::image::Rgba([1, 2, 3, 255]))
        .save(dir.path().join("plot.png"))
        .unwrap();
    fs::write(
        dir.path().join("badge.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="9"/>"#,
    )
    .unwrap();
    fs::write(&code, "fn main() {\n    demo();\n}").unwrap();
    let mut app = app();
    dispatch(
        &mut app,
        Message::Link(url::Url::from_file_path(doc).unwrap().into()),
    )
    .await;
    assert!(app.right_panel == Some(RightPanel::Preview) && app.modal.is_none());
    let preview = current(&app);
    assert!(matches!(
        preview.markdown.items().first(),
        Some(markdown::Item::Heading(..))
    ));
    for image in ["plot.png", "badge.svg"] {
        click(&mut app, Action::ShowImage(image.into())).await;
    }
    let images = &current(&app).inline;
    assert!(matches!(images["plot.png"].result, Some(Ok(_))));
    assert!(matches!(
        images["badge.svg"].result,
        Some(Ok(image::Handle::Rgba {
            width: 12,
            height: 9,
            ..
        }))
    ));
    click(&mut app, Action::HideImage("badge.svg".into())).await;
    let images = &current(&app).inline;
    assert!(!images.contains_key("badge.svg") && images.contains_key("plot.png"));
    click(&mut app, Action::Follow("#L3".into())).await;
    assert_eq!(current(&app).editor.cursor().position.line, 2);
    click(&mut app, Action::ToggleSource).await;
    click(&mut app, Action::Reload).await;
    assert!(current(&app).mode == Mode::Rendered);
    click(&mut app, Action::ToggleSource).await;
    click(&mut app, Action::Reload).await;
    assert!(current(&app).mode == Mode::Source);
    click(&mut app, Action::Follow("source%20file.rs#L2".into())).await;
    click(
        &mut app,
        Action::Editor(text_editor::Action::Edit(text_editor::Edit::Insert('x'))),
    )
    .await;
    let p = current(&app);
    assert_eq!(p.path, code);
    assert_eq!(p.editor.cursor().position.line, 1);
    assert_eq!(p.editor.text(), "fn main() {\n    demo();\n}");
    assert_eq!(
        copied_text(control(&mut app, Action::CopyPath)).await,
        code.to_str().unwrap()
    );
    assert!(current(&app).copied_until.is_some());
    click(&mut app, Action::CopyPath).await;
    assert!(current(&app).copied_until.is_none());
    click(&mut app, Action::Follow("https://example.org/".into())).await;
    assert!(matches!(app.modal, Some(Modal::Link(_))));
}

#[tokio::test]
async fn code_is_selectable_before_colors_and_keeps_selection_across_batches() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("example.rs");
    let line = "let value = 2;";
    let wrapped = "comment ".repeat(120);
    let source = format!(
        "/*\n{wrapped}\n{}*/\n{line}",
        format!("{line}\n").repeat(212)
    );
    fs::write(&path, &source).unwrap();

    let mut app = app();
    let anchor = 101;
    let open = app.open_preview(path, None, Mode::Line(anchor));
    drain(&mut app, open).await;
    assert_eq!(current(&app).editor.text(), source);
    assert_eq!(current(&app).editor.cursor().position.line, anchor - 1);
    click(
        &mut app,
        Action::Editor(text_editor::Action::Select(text_editor::Motion::WordRight)),
    )
    .await;
    let selection = current(&app).editor.cursor();
    assert!(selection.selection.is_some());
    let menu = Message::TextMenu(
        text_menu::Target::Preview(current(&app).id),
        iced::Point::ORIGIN,
    );
    dispatch(&mut app, menu).await;
    assert_eq!(
        copied_text(app.update(Message::TextAction(text_menu::Action::Copy))).await,
        "let"
    );

    let mut renderer = crate::test_renderer::new(16.);
    let mut cache = Default::default();
    let mut redraw = |app: &App| {
        let mut ui = iced_runtime::UserInterface::build(
            app.preview_panel(),
            iced::Size::new(450., 240.),
            std::mem::take(&mut cache),
            &mut renderer,
        );
        let mut messages = Vec::new();
        ui.update(
            &[iced::Event::Window(iced::window::Event::RedrawRequested(
                iced::time::Instant::now(),
            ))],
            iced::mouse::Cursor::Unavailable,
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        ui.draw(
            &mut renderer,
            &app.theme(),
            &Default::default(),
            iced::mouse::Cursor::Unavailable,
        );
        cache = ui.into_cache();
        messages
    };
    let numbers = |app: &App| {
        let p = current(app);
        p.editor.with_editor(|e| {
            numbers::numbered_rows(e.buffer(), p.visible_lines)
                .map(|(number, _)| number)
                .collect::<Vec<_>>()
        })
    };
    let spans = |app: &App, row: usize| {
        current(app).editor.with_editor(|e| {
            e.buffer().lines[row]
                .attrs_list()
                .spans_iter()
                .map(|(range, _)| range.clone())
                .collect::<Vec<_>>()
        })
    };
    let shown = redraw(&app)
        .into_iter()
        .find(|msg| matches!(msg, Message::Preview(_, Action::StartHighlight(_))))
        .unwrap();
    assert!(numbers(&app).contains(&anchor));
    assert!(spans(&app, anchor - 1).is_empty());
    let task = app.update(shown);
    let mut stream = iced_runtime::task::into_stream(task).unwrap();
    let Some(iced_runtime::Action::Output(first)) = stream.next().await else {
        panic!("missing visible highlight");
    };
    dispatch(&mut app, first).await;
    redraw(&app);
    let comment = spans(&app, anchor - 1);
    assert!(!comment.is_empty());
    assert!(spans(&app, anchor / 2).is_empty());
    assert_eq!(current(&app).editor.cursor(), selection);

    let last = source.lines().count() - 1;
    click(&mut app, Action::Follow(format!("#L{}", last + 1))).await;
    redraw(&app);
    assert!(spans(&app, last).is_empty());
    while let Some(iced_runtime::Action::Output(update)) = stream.next().await {
        dispatch(&mut app, update).await;
    }
    redraw(&app);
    assert_eq!(spans(&app, last - 2), comment);
    let code = spans(&app, last);
    assert!(!code.is_empty() && code != comment);

    click(&mut app, Action::Follow("#L2".into())).await;
    redraw(&app);
    assert_eq!(numbers(&app).iter().filter(|&&n| n == 2).count(), 1);
    let rows = current(&app)
        .editor
        .with_editor(|e| e.buffer().lines[1].layout_opt().as_ref().unwrap().len());
    click(
        &mut app,
        Action::Editor(text_editor::Action::Scroll {
            lines: rows as i32 - 2,
        }),
    )
    .await;
    redraw(&app);
    let visible = current(&app).editor.with_editor(|e| {
        let b = e.buffer();
        (b.scroll().line, b.layout_runs().last().unwrap().line_i)
    });
    assert!(visible.0 == 1 && visible.1 > 2);
    assert_eq!(numbers(&app), (3..=visible.1 + 1).collect::<Vec<_>>());
    assert_eq!(spans(&app, visible.1), comment);
}

#[tokio::test(start_paused = true)]
async fn newer_preview_wins_and_deleted_file_can_be_reloaded() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.rs");
    let next = dir.path().join("second.txt");
    let original = "let value = 2;\n".repeat(75);
    fs::write(&first, &original).unwrap();
    let mut app = app();
    let task = app.open_preview(first.clone(), None, Mode::Rendered);
    drain(&mut app, task).await;

    let image = dir.path().join("plot.png");
    ::image::RgbaImage::from_pixel(2, 1, ::image::Rgba([1, 2, 3, 255]))
        .save(&image)
        .unwrap();
    let coloring = control(&mut app, Action::StartHighlight(0..1));
    let mut coloring = iced_runtime::task::into_stream(coloring).unwrap();
    let Some(iced_runtime::Action::Output(batch)) = coloring.next().await else {
        panic!("missing visible highlight");
    };
    dispatch(&mut app, batch).await;
    let task = app.open_preview(image.clone(), None, Mode::Rendered);
    assert!(coloring.next().await.is_none());
    assert_eq!(
        copied_text(control(&mut app, Action::CopyPath)).await,
        first.to_str().unwrap()
    );
    let decoded = completion(task).await;
    let stale_control = Message::Preview(current(&app).id, Action::Menu);
    let upload = app.update(decoded);
    assert_eq!(current(&app).editor.text(), original);
    drain(&mut app, upload).await;
    dispatch(&mut app, stale_control).await;
    assert!(app.context_menu.is_none());
    assert_eq!(
        copied_text(control(&mut app, Action::CopyPath)).await,
        image.to_str().unwrap()
    );

    let task = app.open_preview(first, None, Mode::Rendered);
    let stale = completion(task).await;
    let newest = app.open_preview(next.clone(), None, Mode::Rendered);
    dispatch(&mut app, stale).await;
    assert_eq!(current(&app).path, image);
    drain(&mut app, newest).await;
    let shown = current(&app);
    assert_eq!(shown.path, next);
    assert!(matches!(&shown.loaded, Some(Err(e)) if e.problem == Problem::Missing));
    assert_eq!(
        copied_text(control(&mut app, Action::CopyPath)).await,
        next.to_str().unwrap()
    );
    fs::write(&next, "restored").unwrap();
    click(&mut app, Action::Menu).await;
    click(&mut app, Action::Reload).await;
    assert!(app.context_menu.is_none());
    assert_eq!(current(&app).editor.text(), "restored");
    dispatch(&mut app, Message::Link("#section".into())).await;
    assert!(app.error.is_none());
    assert_eq!(current(&app).editor.text(), "restored");
    dispatch(&mut app, Message::CloseRightPanel).await;
    assert!(app.preview.is_none());
}

#[tokio::test]
async fn audio_link_opens_without_autoplay_and_replacing_the_preview_stops_playback() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../radar-core/tests/fixtures/tone.wav");
    let mut app = app();
    dispatch(
        &mut app,
        Message::Link(url::Url::from_file_path(&path).unwrap().into()),
    )
    .await;
    let audio_duration = |app: &App| {
        let file = current(app).loaded.as_ref().unwrap().as_ref().unwrap();
        let Content::Audio { duration } = file.content else {
            panic!("expected audio preview")
        };
        duration
    };
    let duration = audio_duration(&app);
    assert!(!app.audio.active());
    let clip = current(&app).path.clone();
    let _ = app.update(Message::Audio(audio::Action::Seek {
        path: clip.clone(),
        duration,
        seconds: duration / 2.,
    }));
    let _ = app.update(Message::Audio(audio::Action::Release));
    assert!(!app.audio.active());
    assert!((app.audio.position(&clip) - duration / 2.).abs() < f32::EPSILON);
    let _play = app.update(Message::Audio(audio::Action::Toggle(clip, Some(duration))));
    assert!(app.audio.active());
    let dir = tempfile::tempdir().unwrap();
    let snapshot = dir.path().join("snapshot");
    let encoded = tokio::process::Command::new(radar_core::recording::executable("ffmpeg"))
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(&path)
        .args(["-f", "mp3"])
        .arg(&snapshot)
        .status()
        .await
        .unwrap();
    assert!(encoded.success());
    dispatch(
        &mut app,
        Message::PreviewAttachment(snapshot, "effect.MP3".into()),
    )
    .await;
    assert!(!app.audio.active());
    let duration = audio_duration(&app);
    let _play = app.update(Message::Audio(audio::Action::Toggle(
        current(&app).path.clone(),
        Some(duration),
    )));
    assert!(app.audio.active());
    dispatch(&mut app, Message::CloseRightPanel).await;
    assert!(!app.audio.active());
}

#[tokio::test]
async fn extensionless_attachment_uses_its_name_for_static_svg_or_tsv() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("state");
    fs::create_dir_all(root.join("attachments")).unwrap();
    let alias = dir.path().join("alias");
    std::os::unix::fs::symlink(&root, &alias).unwrap();
    let path = alias.join("attachments/snapshot");
    let load = |name: Option<&str>| file::load(path.clone(), name.map(OsString::from));
    fs::write(&path, r#"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="9"><circle cx="4" cy="3" r="2"/></svg>"#).unwrap();
    let svg = load(Some("diagram.SVG")).await.unwrap();
    assert!(matches!(
        svg.content,
        Content::Document {
            view: View::Svg(Ok(_)),
            ..
        }
    ));
    fs::write(&path, "<svg>").unwrap();
    assert!(matches!(load(Some("diagram.SVG")).await.unwrap().content,
        Content::Document {source, view: View::Svg(Err(_)), ..} if &*source == "<svg>"));
    fs::write(&path, b"key\tdetail\na\t\"x,y\"\"z\ncontinued\"").unwrap();
    assert!(file::is_snapshot(&path, &root).await);
    let copy = file::external_copy(&path, "report.tsv".as_ref(), dir.path()).unwrap();
    assert!(!file::is_snapshot(&copy, &root).await);
    assert_eq!(fs::read(&copy).unwrap(), fs::read(&path).unwrap());
    fs::write(&copy, b"edited").unwrap();
    let table = load(Some("report.tsv")).await.unwrap();
    let Content::Document {
        view: View::Table {
            rows,
            partial: false,
        },
        ..
    } = table.content
    else {
        panic!("expected table");
    };
    assert_eq!(
        rows,
        [vec!["key", "detail"], vec!["a", "x,y\"z\ncontinued"]]
    );
    fs::write(&path, b"BM\x00\x00").unwrap();
    assert!(matches!(
        load(None).await.unwrap().content,
        Content::Unsupported
    ));
    fs::write(&path, "P1 fix the preview").unwrap();
    assert!(matches!(load(None).await.unwrap().content,
        Content::Document { source, view: View::Text(_), .. } if &*source == "P1 fix the preview"));
}

#[test]
fn missing_preview_tools_are_not_missing_documents() {
    for (stage, problem) in [
        (Problem::Pdf, Problem::Poppler),
        (Problem::Audio, Problem::Ffmpeg),
    ] {
        let error = anyhow::Error::new(std::io::Error::from(std::io::ErrorKind::NotFound))
            .context("Start preview tool");
        assert_eq!(Failure::new(stage, error).problem, problem);
    }
}

#[tokio::test]
async fn pdf_link_renders_the_requested_page_and_reloads_after_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("field notes");
    let bytes = include_bytes!("../../fixtures/field-notes.pdf");
    fs::write(&path, bytes).unwrap();
    let mut link = url::Url::from_file_path(&path).unwrap();
    link.set_fragment(Some("page=2"));
    let mut app = app();
    let text = dir.path().join("notes.txt");
    fs::write(&text, "previous file").unwrap();
    let task = app.open_preview(text.clone(), None, Mode::Rendered);
    drain(&mut app, task).await;
    let open = Message::Link(link.into());
    let metadata = completion(app.update(open.clone())).await;
    let render = app.update(metadata);
    assert_eq!(current(&app).path, text);
    let rendered = completion(render).await;
    let upload = app.update(rendered);
    assert_eq!(current(&app).path, text);
    let mut stream = iced_runtime::task::into_stream(upload).unwrap();
    let Some(iced_runtime::Action::Image(iced_runtime::image::Action::Allocate(handle, reply))) =
        stream.next().await
    else {
        panic!("expected a renderer allocation before presenting the page");
    };
    use iced::advanced::image::Renderer as _;
    reply
        .send(Ok(crate::test_renderer::new(16.)
            .load_image(&handle)
            .unwrap()))
        .unwrap();
    let Some(iced_runtime::Action::Output(stale_upload)) = stream.next().await else {
        panic!("expected a GPU-ready preview");
    };

    dispatch(&mut app, Message::CloseRightPanel).await;
    let reopen = app.open_preview(text.clone(), None, Mode::Rendered);
    drain(&mut app, reopen).await;
    let replacement = app.update(open);
    dispatch(&mut app, stale_upload).await;
    assert_eq!(current(&app).path, text);
    drain(&mut app, replacement).await;
    let dimensions = |app: &App| {
        let p = current(app);
        let image::Handle::Rgba { width, height, .. } =
            p.page_image.as_ref().unwrap().as_ref().unwrap()
        else {
            panic!("expected a rendered page")
        };
        (*width, *height)
    };
    let p = current(&app);
    assert!(matches!(
        p.loaded.as_ref().unwrap().as_ref().unwrap().content,
        Content::Pdf { pages: 2 }
    ));
    let (w, h) = dimensions(&app);
    assert!(w < h, "second page is portrait");
    click(&mut app, Action::Page(1)).await;
    let (w, h) = dimensions(&app);
    assert!(w > h, "first page is landscape");
    let task = control(&mut app, Action::Page(2));
    let stale = completion(task).await;
    click(&mut app, Action::Page(1)).await;
    let latest = control(&mut app, Action::Page(2));
    dispatch(&mut app, stale).await;
    assert!(current(&app).page_image.is_none());
    drain(&mut app, latest).await;
    click(&mut app, Action::Page(1)).await;
    fs::remove_file(&path).unwrap();
    click(&mut app, Action::Page(2)).await;
    assert!(matches!(&current(&app).page_image, Some(Err(e)) if e.problem == Problem::Missing));
    fs::write(&path, bytes).unwrap();
    click(&mut app, Action::Reload).await;
    assert_eq!(current(&app).mode, Mode::Page(2));
    assert!(matches!(current(&app).page_image, Some(Ok(_))));
    fs::write(&path, b"%PDF-1.4\nbroken").unwrap();
    click(&mut app, Action::Reload).await;
    assert!(matches!(&current(&app).loaded, Some(Err(e)) if e.problem == Problem::Pdf));
    fs::write(path, bytes).unwrap();
    click(&mut app, Action::Reload).await;
    assert_eq!(current(&app).mode, Mode::Page(2));
    let (w, h) = dimensions(&app);
    assert!(w < h);
}

#[tokio::test(start_paused = true)]
async fn gif_playback_waits_for_upload_and_frame_delay_and_ignores_stale_frames() {
    use iced::advanced::image::Renderer as _;
    use iced_runtime::Action as Runtime;
    use tokio::time::{Instant, advance};

    let dir = tempfile::tempdir().unwrap();
    let still = dir.path().join("notes.txt");
    let gif = dir.path().join("snapshot");
    fs::write(&still, "notes").unwrap();
    fs::write(&gif, include_bytes!("../../fixtures/media.gif")).unwrap();

    let mut app = app();
    let open = app.open_preview(still.clone(), None, Mode::Rendered);
    drain(&mut app, open).await;
    let open = app.open_preview(gif.clone(), None, Mode::Rendered);
    let mut task = app.update(completion(open).await);
    let renderer = crate::test_renderer::new(16.);
    let mut displayed = Vec::new();
    for (index, delay) in [(0, 0), (1, 70), (0, 230), (1, 70)] {
        let mut stream = iced_runtime::task::into_stream(task).unwrap();
        let Some(Runtime::Image(iced_runtime::image::Action::Allocate(handle, sender))) =
            stream.next().await
        else {
            panic!("expected frame upload");
        };
        let wait = Duration::from_millis(delay);
        if displayed.len() < 2 {
            advance(wait + Duration::from_millis(229)).await;
        }
        if displayed.is_empty() {
            assert_eq!(current(&app).path, still);
        } else {
            assert_eq!(current(&app).path, gif);
            assert_eq!(
                current(&app)
                    .allocation
                    .as_ref()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .handle()
                    .id(),
                *displayed.last().unwrap()
            );
        }
        let uploaded = Instant::now();
        sender.send(renderer.load_image(&handle)).unwrap();
        let Some(Runtime::Output(ready)) = stream.next().await else {
            panic!("expected drawable frame");
        };
        if displayed.len() >= 2 {
            assert!(uploaded.elapsed().abs_diff(wait) <= Duration::from_millis(1));
            assert_eq!(handle.id(), displayed[index]);
        }
        if displayed.len() == 3 {
            let open = app.open_preview(still.clone(), None, Mode::Rendered);
            drain(&mut app, open).await;
            dispatch(&mut app, ready).await;
            assert_eq!(current(&app).path, still);
            assert!(current(&app).allocation.is_none());
            break;
        }
        task = app.update(ready);
        displayed.push(handle.id());
    }
    assert_ne!(displayed[0], displayed[1]);
}
