use super::*;
use crate::ui::tests::{app, copied_text, dispatch};
use std::fs;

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
    let preview = app.preview.as_ref().unwrap();
    assert!(matches!(
        preview.markdown.items().first(),
        Some(markdown::Item::Heading(..))
    ));
    for image in ["plot.png", "badge.svg"] {
        dispatch(&mut app, msg(Action::ShowImage(image.into()))).await;
    }
    let images = &app.preview.as_ref().unwrap().inline;
    assert!(matches!(images["plot.png"].result, Some(Ok(_))));
    assert!(matches!(
        images["badge.svg"].result,
        Some(Ok(image::Handle::Rgba {
            width: 12,
            height: 9,
            ..
        }))
    ));
    dispatch(&mut app, msg(Action::HideImage("badge.svg".into()))).await;
    let images = &app.preview.as_ref().unwrap().inline;
    assert!(!images.contains_key("badge.svg") && images.contains_key("plot.png"));
    dispatch(&mut app, msg(Action::Follow("#L3".into()))).await;
    assert_eq!(
        app.preview.as_ref().unwrap().editor.cursor().position.line,
        2
    );
    dispatch(&mut app, msg(Action::ToggleSource)).await;
    dispatch(&mut app, msg(Action::Reload)).await;
    assert!(app.preview.as_ref().unwrap().mode == Mode::Rendered);
    dispatch(&mut app, msg(Action::ToggleSource)).await;
    dispatch(&mut app, msg(Action::Reload)).await;
    assert!(app.preview.as_ref().unwrap().mode == Mode::Source);
    dispatch(&mut app, msg(Action::Follow("source%20file.rs#L2".into()))).await;
    dispatch(
        &mut app,
        msg(Action::Editor(text_editor::Action::Edit(
            text_editor::Edit::Insert('x'),
        ))),
    )
    .await;
    let p = app.preview.as_ref().unwrap();
    assert_eq!(p.path, code);
    assert_eq!(p.editor.cursor().position.line, 1);
    assert_eq!(p.editor.text(), "fn main() {\n    demo();\n}");
    assert_eq!(
        copied_text(app.update(msg(Action::CopyPath))).await,
        code.to_str().unwrap()
    );
    assert!(app.preview.as_ref().unwrap().copied_until.is_some());
    dispatch(&mut app, msg(Action::CopyPath)).await;
    assert!(app.preview.as_ref().unwrap().copied_until.is_none());
    dispatch(&mut app, msg(Action::Follow("https://example.org/".into()))).await;
    assert!(matches!(app.modal, Some(Modal::Link(_))));
}

#[tokio::test]
async fn newer_preview_wins_and_deleted_file_can_be_reloaded() {
    use iced::futures::StreamExt;
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.txt");
    let next = dir.path().join("second.txt");
    fs::write(&first, "first").unwrap();
    let mut app = app();
    let task = app.open_preview(first, None, Mode::Rendered);
    let mut stream = iced_runtime::task::into_stream(task).unwrap();
    let Some(iced_runtime::Action::Output(completed)) = stream.next().await else {
        panic!("expected preview completion");
    };
    dispatch(
        &mut app,
        Message::Link(url::Url::from_file_path(&next).unwrap().into()),
    )
    .await;
    dispatch(&mut app, completed).await;
    assert!(matches!(
        &app.preview.as_ref().unwrap().loaded,
        Some(Err(_))
    ));
    fs::write(&next, "restored").unwrap();
    dispatch(&mut app, msg(Action::Menu)).await;
    dispatch(&mut app, msg(Action::Reload)).await;
    assert!(app.context_menu.is_none());
    assert_eq!(app.preview.as_ref().unwrap().editor.text(), "restored");
    dispatch(&mut app, Message::Link("#section".into())).await;
    assert!(app.error.is_none());
    assert_eq!(app.preview.as_ref().unwrap().editor.text(), "restored");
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
    use iced::futures::StreamExt;
    let dir = tempfile::tempdir().unwrap();
    // An attachment or extensionless agent artifact still has a PDF signature.
    let path = dir.path().join("field notes");
    let bytes = include_bytes!("../../fixtures/field-notes.pdf");
    fs::write(&path, bytes).unwrap();
    let mut link = url::Url::from_file_path(&path).unwrap();
    link.set_fragment(Some("page=2"));
    let mut app = app();
    dispatch(&mut app, Message::Link(link.into())).await;
    let dimensions = |app: &App| {
        let p = app.preview.as_ref().unwrap();
        let image::Handle::Rgba { width, height, .. } =
            p.page_image.as_ref().unwrap().as_ref().unwrap()
        else {
            panic!("expected a rendered page")
        };
        (*width, *height)
    };
    let p = app.preview.as_ref().unwrap();
    assert!(matches!(
        p.loaded.as_ref().unwrap().as_ref().unwrap().content,
        Content::Pdf { pages: 2 }
    ));
    let (w, h) = dimensions(&app);
    assert!(w < h, "second page is portrait");
    dispatch(&mut app, msg(Action::Page(1))).await;
    let (w, h) = dimensions(&app);
    assert!(w > h, "first page is landscape");
    // A render can already be in the event queue when the user leaves a page
    // and returns to it. Its page number alone no longer identifies the request.
    let task = app.update(msg(Action::Page(2)));
    let mut stream = iced_runtime::task::into_stream(task).unwrap();
    let Some(iced_runtime::Action::Output(stale)) = stream.next().await else {
        panic!("expected rendered page");
    };
    dispatch(&mut app, msg(Action::Page(1))).await;
    let current = app.update(msg(Action::Page(2)));
    dispatch(&mut app, stale).await;
    assert!(app.preview.as_ref().unwrap().page_image.is_none());
    crate::ui::tests::drain(&mut app, current).await;
    dispatch(&mut app, msg(Action::Reload)).await;
    assert_eq!(app.preview.as_ref().unwrap().mode, Mode::Page(2));
    fs::write(&path, b"%PDF-1.4\nbroken").unwrap();
    dispatch(&mut app, msg(Action::Reload)).await;
    assert!(matches!(
        &app.preview.as_ref().unwrap().loaded,
        Some(Err(_))
    ));
    fs::write(path, bytes).unwrap();
    dispatch(&mut app, msg(Action::Reload)).await;
    assert_eq!(app.preview.as_ref().unwrap().mode, Mode::Page(2));
    let (w, h) = dimensions(&app);
    assert!(w < h);
}
