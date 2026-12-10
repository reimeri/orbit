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

// Drive one asynchronous stage without delivering its completion to the panel.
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

#[tokio::test(start_paused = true)]
async fn newer_preview_wins_and_deleted_file_can_be_reloaded() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.txt");
    let next = dir.path().join("second.txt");
    fs::write(&first, "first").unwrap();
    let mut app = app();
    let task = app.open_preview(first.clone(), None, Mode::Rendered);
    drain(&mut app, task).await;

    let image = dir.path().join("plot.png");
    ::image::RgbaImage::from_pixel(2, 1, ::image::Rgba([1, 2, 3, 255]))
        .save(&image)
        .unwrap();
    let task = app.open_preview(image.clone(), None, Mode::Rendered);
    assert_eq!(
        copied_text(control(&mut app, Action::CopyPath)).await,
        first.to_str().unwrap()
    );
    let decoded = completion(task).await;
    let stale_control = Message::Preview(current(&app).id, Action::Menu);
    let upload = app.update(decoded);
    assert_eq!(current(&app).editor.text(), "first");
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
    assert!(matches!(shown.loaded, Some(Err(_))));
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
async fn extensionless_attachment_uses_its_name_for_static_svg_or_tsv() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snapshot");
    let load = |name: Option<&str>| {
        file::load(
            path.clone(),
            name.map(OsString::from),
            iced_highlighter::Theme::InspiredGitHub,
        )
    };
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
        Content::Document {source, view: View::Svg(Err(_)), ..} if source == "<svg>"));
    fs::write(&path, b"key\tdetail\na\t\"x,y\"\"z\ncontinued\"").unwrap();
    let copy = file::external_copy(&path, "report.tsv".as_ref(), dir.path()).unwrap();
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
        Content::Document { source, view: View::Text(_), .. } if source == "P1 fix the preview"));
}

#[tokio::test]
async fn pdf_link_renders_the_requested_page_and_reloads_after_replacement() {
    let dir = tempfile::tempdir().unwrap();
    // An attachment or extensionless agent artifact still has a PDF signature.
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

    // Closing cancels an opening PDF even if the renderer already replied.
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
    // A render can already be in the event queue when the user leaves a page
    // and returns to it. Its page number alone no longer identifies the request.
    let task = control(&mut app, Action::Page(2));
    let stale = completion(task).await;
    click(&mut app, Action::Page(1)).await;
    let latest = control(&mut app, Action::Page(2));
    dispatch(&mut app, stale).await;
    assert!(current(&app).page_image.is_none());
    drain(&mut app, latest).await;
    click(&mut app, Action::Reload).await;
    assert_eq!(current(&app).mode, Mode::Page(2));
    fs::write(&path, b"%PDF-1.4\nbroken").unwrap();
    click(&mut app, Action::Reload).await;
    assert!(matches!(&current(&app).loaded, Some(Err(_))));
    fs::write(path, bytes).unwrap();
    click(&mut app, Action::Reload).await;
    assert_eq!(current(&app).mode, Mode::Page(2));
    let (w, h) = dimensions(&app);
    assert!(w < h);
}
