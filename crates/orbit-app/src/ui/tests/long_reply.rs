//! Drive the real transcript, including resize observations and the scroll
//! corrections they return. No GPU submission/readback in the timing probe.
use super::*;
use iced::advanced::{
    clipboard,
    widget::{Operation, operation::scrollable::snap_to},
};
use iced::futures::StreamExt;
use iced_runtime::{UserInterface, user_interface::Cache};

fn fixture(source: &str) -> App {
    let mut app = app();
    let mut session = Session::new(app.smoke_dir.clone().unwrap(), &app.catalog.settings);
    session
        .entries
        .push(Entry::new(EntryKind::Reply { final_at: None }, source));
    app.selected = Some(session.id.clone());
    app.current_session = Some(session);
    app.rebuild_transcript();
    app.auto_scroll = false;
    app
}

#[derive(Default)]
struct Viewport {
    bounds: iced::Rectangle,
    dy: f32,
}
impl Operation for Viewport {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
        visit(self);
    }
    fn scrollable(
        &mut self,
        id: Option<&iced::advanced::widget::Id>,
        bounds: iced::Rectangle,
        _: iced::Rectangle,
        translation: iced::Vector,
        _: &mut dyn iced::advanced::widget::operation::Scrollable,
    ) {
        if id == Some(&"chat".into()) {
            self.bounds = bounds;
            self.dy = translation.y;
        }
    }
}

#[derive(Default)]
struct Horizontal {
    ranges: Vec<(iced::Rectangle, f32)>,
    seek: Option<f32>,
}
impl Operation for Horizontal {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
        visit(self)
    }
    fn scrollable(
        &mut self,
        _: Option<&iced::advanced::widget::Id>,
        bounds: iced::Rectangle,
        content: iced::Rectangle,
        t: iced::Vector,
        state: &mut dyn iced::advanced::widget::operation::Scrollable,
    ) {
        if content.width > bounds.width {
            self.ranges.push((bounds, t.x));
            if let Some(x) = self.seek {
                state.snap_to(scrollable::RelativeOffset {
                    x: Some(x),
                    y: None,
                });
            }
        }
    }
}

async fn settle(
    app: &mut App,
    renderer: &mut iced::Renderer,
    cache: &mut Cache,
    size: Size,
    jump: Option<f32>,
) {
    settle_view(App::center, app, renderer, cache, size, jump).await;
}

async fn settle_view(
    view: fn(&App) -> Element<'_, Message>,
    app: &mut App,
    renderer: &mut iced::Renderer,
    cache: &mut Cache,
    size: Size,
    jump: Option<f32>,
) {
    let mut ops: Vec<Box<dyn Operation>> = Vec::new();
    if let Some(y) = jump {
        ops.push(Box::new(snap_to(
            "chat".into(),
            scrollable::RelativeOffset {
                x: None,
                y: Some(y),
            },
        )));
    }
    for _ in 0..20 {
        let mut ui = UserInterface::build(view(app), size, std::mem::take(cache), renderer);
        for mut op in ops.drain(..) {
            ui.operate(renderer, op.as_mut());
        }
        let mut messages = vec![];
        ui.update(
            &[iced::Event::Window(window::Event::RedrawRequested(
                iced::time::Instant::now(),
            ))],
            mouse::Cursor::Unavailable,
            renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        *cache = ui.into_cache();
        let mut geometry_changed = false;
        for message in messages {
            if !matches!(
                message,
                Message::RowGeometry(..)
                    | Message::RowSize(..)
                    | Message::Scroll(..)
                    | Message::Find(find::Action::Located { .. })
            ) {
                continue;
            }
            geometry_changed = true;
            if let Some(mut stream) = iced_runtime::task::into_stream(app.update_inner(message)) {
                while let Some(action) = stream.next().await {
                    if let iced_runtime::Action::Widget(op) = action {
                        ops.push(op);
                    }
                }
            }
        }
        if !geometry_changed {
            return;
        }
    }
    panic!("transcript geometry did not settle");
}

#[tokio::test]
async fn opening_at_bottom_mounts_rendered_markdown_not_an_offset_into_its_source() {
    let url = format!("https://example.org/{}", "segment/".repeat(200));
    let source: String = (0..128).map(|i| format!("[Item {i}]({url})\n\n")).collect();
    let mut app = fixture(&source);
    app.auto_scroll = true;
    app.transcript.end();
    app.prepare_visible();
    // Before any redraw/geometry feedback, the viewport should already have
    // a screenful of tail items, not just the final row after a blank spacer.
    let rendered = chat_text(&app);
    assert!(rendered.contains("Item 127") && rendered.contains("Item 124"));
    assert!(!rendered.contains("Item 0"));
}

#[tokio::test]
async fn a_single_fence_windows_its_lines_but_copies_the_whole_selection() {
    let mut lines: Vec<_> = (0..2000).map(|i| format!("let line_{i} = {i};")).collect();
    lines[12] = "one very wide code line ".repeat(120);
    lines[23] = "a Unicode comment: 界".into();
    let code = lines.join("\n");
    let mut app = fixture(&format!("```rust\n{code}\n```"));
    app.auto_scroll = true;
    app.transcript.end();
    app.prepare_visible();
    let mut cache = Cache::new();
    let mut renderer = header_renderer();
    let size = Size::new(700., 540.);
    let mut top = None;
    for jump in [0., 1., 0.] {
        settle(&mut app, &mut renderer, &mut cache, size, Some(jump)).await;
        let mut ui = UserInterface::build(
            app.center(),
            size,
            std::mem::take(&mut cache),
            &mut renderer,
        );
        let mut horizontal = Horizontal::default();
        ui.operate(&renderer, &mut horizontal);
        if top.is_some() {
            assert!(
                horizontal.ranges.iter().any(|(_, dx)| *dx > 0.),
                "lost horizontal position while moving vertically"
            );
        }
        // Return to the left edge to hit a real line in each slice.
        horizontal.seek = Some(0.);
        ui.operate(&renderer, &mut horizontal);
        let mut labels = UiBounds::default();
        let mut viewport = Viewport::default();
        ui.operate(&renderer, &mut labels);
        ui.operate(&renderer, &mut viewport);
        let (want, absent) = if jump == 0. { (0, 1999) } else { (1999, 0) };
        let row = labels.label(&lines[want]);
        assert!(!labels.labels.iter().any(|(s, _)| s == &lines[absent]));
        let point = iced::Point::new(row.x + 0.2, row.center_y() - viewport.dy);
        assert!(
            viewport.bounds.contains(point),
            "expected line {want} in viewport"
        );
        click_at(&mut ui, &mut renderer, point);
        let hit = app.chat_selection.borrow().anchor.unwrap();
        assert_eq!((hit.block, hit.byte), (want, 0));
        horizontal.seek = Some(1.);
        ui.operate(&renderer, &mut horizontal);
        cache = ui.into_cache();
        if jump == 1. {
            {
                let mut selection = app.chat_selection.borrow_mut();
                selection.anchor = top;
                selection.focus = Some(hit);
            }
            assert_eq!(
                copied_text(app.update_inner(Message::CopySelection)).await,
                code.strip_suffix(lines.last().unwrap()).unwrap()
            );
        } else {
            top = Some(hit);
        }
    }
}

#[tokio::test]
async fn embedded_paragraph_breaks_do_not_hide_the_tail_of_a_fence() {
    // These are one Markdown line but many paragraphs to the text renderer.
    let source = format!(
        "```txt\n{}\n{}last line\n```",
        "first\u{1c}".repeat(200),
        "ordinary line\n".repeat(300)
    );
    let mut app = fixture(&source);
    app.prepare_visible();
    let mut cache = Cache::new();
    let mut renderer = header_renderer();
    let size = Size::new(700., 540.);
    settle(&mut app, &mut renderer, &mut cache, size, Some(0.)).await;
    let extent = app.transcript.total();
    settle(&mut app, &mut renderer, &mut cache, size, Some(1.)).await;
    assert!((app.transcript.total() - extent).abs() < 1.);
    let mut ui = UserInterface::build(app.center(), size, cache, &mut renderer);
    let mut labels = UiBounds::default();
    let mut viewport = Viewport::default();
    ui.operate(&renderer, &mut labels);
    ui.operate(&renderer, &mut viewport);
    assert!(
        viewport
            .bounds
            .contains(labels.label("last line").center() - iced::Vector::new(0., viewport.dy))
    );
}

#[tokio::test]
async fn long_prompt_opens_at_its_tail_and_finds_and_copies_across_unmounted_text() {
    // A single logical paragraph spans many screens and crosses chunk boundaries.
    let mut paragraph = String::new();
    for i in 0..400 {
        if i == 110 {
            paragraph.push_str("ASCII predecessor\r\nMiddleNEEDLE here\r\ncafé following\n");
        }
        paragraph.push_str(&format!(
            "line {i}: **literal** café λ and a varying amount of text.{}\n",
            " More.".repeat(i % 7)
        ));
    }
    let paragraph = paragraph.trim_end();
    let source = format!("Prompt start\n\n{paragraph}\n\nPrompt end");
    let mut app = app();
    let mut session = Session::new(app.smoke_dir.clone().unwrap(), &app.catalog.settings);
    session.accept(source.clone().into());
    session.entries.push(Entry::new(
        EntryKind::Reply { final_at: None },
        "Short reply",
    ));
    app.harness
        .as_ref()
        .unwrap()
        .store
        .save_session(&session)
        .unwrap();
    let size = Size::new(680., 510.);
    let mut renderer = header_renderer();
    let mut cache = Cache::new();
    drive_messages(
        &mut app,
        &mut renderer,
        &mut cache,
        size,
        vec![Message::Select(session.id)],
    )
    .await;

    let initial = chat_text(&app);
    assert!(initial.contains("Prompt end") && initial.contains("Short reply"));
    assert!(!initial.contains("Prompt start") && !initial.contains("MiddleNEEDLE"));

    settle(&mut app, &mut renderer, &mut cache, size, None).await;
    let mut ui = UserInterface::build(app.center(), size, cache, &mut renderer);
    let mut viewport = Viewport::default();
    let mut labels = UiBounds::default();
    ui.operate(&renderer, &mut viewport);
    ui.operate(&renderer, &mut labels);
    assert!(
        viewport
            .bounds
            .contains(labels.label("Prompt end").center() - iced::Vector::new(0., viewport.dy))
    );
    cache = ui.into_cache();
    dispatch(&mut app, Message::Find(find::Action::Open)).await;
    dispatch(
        &mut app,
        Message::Find(find::Action::Query("MiddleNEEDLE".into())),
    )
    .await;
    settle(&mut app, &mut renderer, &mut cache, size, None).await;
    let mut ui = UserInterface::build(app.center(), size, cache, &mut renderer);
    let mut viewport = Viewport::default();
    ui.operate(&renderer, &mut viewport);
    let mut labels = UiBounds::default();
    ui.operate(&renderer, &mut labels);
    let before = labels.label("ASCII predecessor");
    let hit_line = labels.label("MiddleNEEDLE here");
    let after = labels.label("café following");
    // CRLF is one visual break regardless of the adjacent lines' scripts.
    assert!((hit_line.y - before.y - before.height).abs() < 0.5);
    assert!((after.y - hit_line.y - hit_line.height).abs() < 0.5);
    let (_, target, _, _) = app.find.as_ref().unwrap().frame.located.get().unwrap();
    let point = target.center() - iced::Vector::new(0., viewport.dy);
    assert!(viewport.bounds.contains(point));
    click_at(&mut ui, &mut renderer, point);
    let byte = app.chat_selection.borrow().anchor.unwrap().byte;
    let start = source.find("MiddleNEEDLE").unwrap();
    assert!(
        (start..start + "MiddleNEEDLE".len()).contains(&byte),
        "clicked byte {byte}, expected hit at {start}"
    );
    click_at(&mut ui, &mut renderer, point);
    click_at(&mut ui, &mut renderer, point);
    drop(ui);
    assert_eq!(
        copied_text(app.update_inner(Message::CopySelection)).await,
        paragraph
    );
}

#[tokio::test]
async fn large_reply_reaches_tail_and_copies_across_unmounted_mixed_blocks() {
    let mut source = String::from(
        "First\n\n> quoted\n\n- café\n- two\n\n---\n\n```rs\nline1\nline2\n```\n\n| H | I |\n|---|---|\n| C | D |\n\n",
    );
    let mut expected =
        String::from("First\n\nquoted\n\ncafé\n\ntwo\n\nline1\nline2\n\nH\n\nI\n\nC\n\nD");
    let count = 300;
    for i in 0..count {
        let wrap = if i >= count - 32 {
            " wraps at the narrow width".repeat(18)
        } else {
            String::new()
        };
        source.push_str(&format!("**Item {i}**{wrap}\n\n"));
        expected.push_str(&format!("\n\nItem {i}{wrap}"));
    }
    source.push_str("# Tail marker");
    let mut app = fixture(&source);
    app.prepare_visible();
    let mut renderer = header_renderer();
    let mut cache = Cache::new();
    let mut top = None;
    for (location, width) in [(0., 720.), (0.52, 720.), (0.52, 530.), (1., 530.)] {
        let size = Size::new(width, 520.);
        let shaped = crate::chat_selection::tests::shaped_paragraphs();
        settle(&mut app, &mut renderer, &mut cache, size, Some(location)).await;
        let mut ui = UserInterface::build(
            app.center(),
            size,
            std::mem::take(&mut cache),
            &mut renderer,
        );
        let mut labels = UiBounds::default();
        let mut viewport = Viewport::default();
        ui.operate(&renderer, &mut labels);
        ui.operate(&renderer, &mut viewport);
        let entered = crate::chat_selection::tests::shaped_paragraphs() - shaped;
        assert!(
            entered < count / 2,
            "shaped {entered} of {count} paragraphs"
        );
        let visible: Vec<_> = labels
            .labels
            .iter()
            .filter_map(|(label, b)| {
                let point = iced::Point::new(b.x + 0.2, b.center().y - viewport.dy);
                viewport
                    .bounds
                    .contains(point)
                    .then_some((label.as_str(), point))
            })
            .collect();
        if location == 0. || location == 1. {
            let label = if location == 0. {
                "First"
            } else {
                "Tail marker"
            };
            let (_, point) = visible
                .iter()
                .find(|(s, _)| *s == label)
                .unwrap_or_else(|| panic!("{label} not visible: {visible:?}"));
            click_at(&mut ui, &mut renderer, *point);
            let at = app.chat_selection.borrow().anchor.expect("text hit");
            assert_eq!(at.byte, 0);
            if location == 0. {
                top = Some(at);
            } else {
                let mut selection = app.chat_selection.borrow_mut();
                selection.anchor = top;
                selection.focus = Some(at);
            }
        } else {
            assert!(
                visible.iter().any(|(s, _)| s.starts_with("Item ")),
                "blank middle"
            );
        }
        cache = ui.into_cache();
    }
    assert_eq!(
        copied_text(app.update_inner(Message::CopySelection)).await,
        expected + "\n\n"
    );
}

#[tokio::test]
#[ignore = "manual release CPU benchmark; run alone"]
async fn long_reply_layout_benchmark() {
    let source: String = if std::env::var_os("ORBIT_REPLY_BENCH_FENCE").is_some() {
        format!(
            "```rust\n{}\n```",
            (0..2000)
                .map(|i| format!(
                    "let value_{i} = compute_value(input_{i}); // an ordinary code line"
                ))
                .collect::<Vec<_>>()
                .join("\n")
        )
    } else {
        (0..2000).map(|i| format!("Section {i}: scrolling **formatted text** with `inline code`, a [link](https://example.com), and Unicode café λ界. This paragraph describes an ordinary document with several words.\n\n")).collect()
    };
    let mut renderer = header_renderer();
    for sample in 0..4 {
        for eager in [sample % 2 == 0, sample % 2 != 0] {
            let mut app = fixture(&source);
            let mut cache = Cache::new();
            let start = std::time::Instant::now();
            app.prepare_visible();
            if eager {
                app.markdown.values_mut().next().unwrap().window = None;
            }
            let prepare = start.elapsed();
            for (phase, width, jump) in [
                ("mount", 760., Some(0.)),
                ("middle", 760., Some(0.5)),
                ("scroll", 760., Some(0.501)),
                ("reflow", 510., None),
                ("end", 510., Some(1.)),
            ] {
                let start = std::time::Instant::now();
                settle(
                    &mut app,
                    &mut renderer,
                    &mut cache,
                    Size::new(width, 600.),
                    jump,
                )
                .await;
                println!(
                    "LONG_REPLY eager={eager} sample={sample} phase={phase} elapsed_ms={:.3} prepare_ms={:.3}",
                    start.elapsed().as_secs_f64() * 1000.,
                    prepare.as_secs_f64() * 1000.
                );
            }
        }
    }
}

#[tokio::test]
async fn returning_to_measured_reply_preserves_visible_text_and_scroll_anchor() {
    let source: String = (0..160)
        .map(|i| {
            format!(
                "Paragraph {i}: {}\n\n",
                "Unicode λ and wrapping text. ".repeat(1 + i % 24)
            )
        })
        .collect();
    // A measured prefix that will revert to an estimate on a session switch.
    let mut app = fixture(&"Earlier line.  \n".repeat(24));
    let session = app.current_session.as_mut().unwrap();
    let reply = Entry::new(EntryKind::Reply { final_at: None }, source);
    let id = reply.id.clone();
    session.entries.push(reply);
    for i in 0..90 {
        session.entries.push(Entry::new(
            EntryKind::Reply { final_at: None },
            format!("Following {i}"),
        ));
    }
    let session_id = session.id.clone();
    let h = app.harness.as_ref().unwrap().clone();
    h.store.save_session(session).unwrap();
    h.insert(session.clone());
    app.rebuild_transcript();
    app.prepare_visible();
    let mut renderer = header_renderer();
    let size = Size::new(525., 540.);
    let mut cache = Cache::new();
    // Read several non-uniform sections so the row has real measurements on
    // both sides of the eventual anchor. Use absolute wheel-like offsets.
    for offset in [0., 950., 2400., 4100.] {
        move_to(&app, &mut renderer, &mut cache, size, offset);
        settle(&mut app, &mut renderer, &mut cache, size, None).await;
    }
    let (offset, (label, y)) = visible_text(&app, &mut renderer, &mut cache, size);
    settle(&mut app, &mut renderer, &mut cache, size, Some(1.)).await;
    assert!(
        !app.markdown.contains_key(&id),
        "reply must really be unmounted"
    );
    move_to(&app, &mut renderer, &mut cache, size, offset);
    settle(&mut app, &mut renderer, &mut cache, size, None).await;
    let (_, (restored, restored_y)) = visible_text(&app, &mut renderer, &mut cache, size);
    assert_eq!(restored, label);
    assert!(
        (restored_y - y).abs() < 1.,
        "same text moved from {y} to {restored_y}"
    );

    // Unlike scrolling away, switching sessions tears down the height indexes.
    let other = Session::new(app.smoke_dir.clone().unwrap(), &app.catalog.settings);
    let other_id = other.id.clone();
    h.store.save_session(&other).unwrap();
    for id in [other_id, session_id] {
        drive_messages(
            &mut app,
            &mut renderer,
            &mut cache,
            size,
            vec![Message::Select(id)],
        )
        .await;
        settle(&mut app, &mut renderer, &mut cache, size, None).await;
    }
    assert!(!app.auto_scroll);
    let (_, (restored, restored_y)) = visible_text(&app, &mut renderer, &mut cache, size);
    assert_eq!(restored, label);
    assert!((restored_y - y).abs() < 1.);
}

async fn drive_messages(
    app: &mut App,
    renderer: &mut iced::Renderer,
    cache: &mut Cache,
    size: Size,
    messages: Vec<Message>,
) {
    drive_ui_messages(App::center, app, renderer, cache, size, messages).await;
}

fn move_to(app: &App, renderer: &mut iced::Renderer, cache: &mut Cache, size: Size, y: f32) {
    let mut ui = UserInterface::build(app.center(), size, std::mem::take(cache), renderer);
    ui.operate(
        renderer,
        &mut iced::advanced::widget::operation::scrollable::scroll_to::<()>(
            "chat".into(),
            scrollable::AbsoluteOffset {
                x: None,
                y: Some(y),
            },
        ),
    );
    *cache = ui.into_cache();
}
fn visible_text(
    app: &App,
    renderer: &mut iced::Renderer,
    cache: &mut Cache,
    size: Size,
) -> (f32, (String, f32)) {
    let mut ui = UserInterface::build(app.center(), size, std::mem::take(cache), renderer);
    let mut viewport = Viewport::default();
    let mut labels = UiBounds::default();
    ui.operate(renderer, &mut labels);
    ui.operate(renderer, &mut viewport);
    let first = labels
        .labels
        .into_iter()
        .find_map(|(label, b)| {
            let y = b.y - viewport.dy;
            (label.starts_with("Paragraph ")
                && y < viewport.bounds.y + viewport.bounds.height
                && y + b.height > viewport.bounds.y)
                .then_some((label, y))
        })
        .unwrap();
    *cache = ui.into_cache();
    (viewport.dy, first)
}

fn streaming_fixture(source: &str) -> App {
    let mut app = fixture(source);
    let session = app.current_session.take().unwrap();
    app.harness.as_ref().unwrap().insert(session);
    app.refresh();
    app
}

async fn append_text(
    app: &mut App,
    renderer: &mut iced::Renderer,
    cache: &mut Cache,
    size: Size,
    text: &str,
) {
    app.harness
        .as_ref()
        .unwrap()
        .edit(app.selected.as_ref().unwrap(), |s| {
            s.entries[0].text.push_str(text)
        })
        .unwrap();
    drive_messages(app, renderer, cache, size, vec![Message::Changed]).await;
    settle(app, renderer, cache, size, None).await;
}

#[tokio::test]
async fn image_paste_preserves_tail_following_and_scrolled_up_position() {
    let source: String = (0..60).map(|i| format!("Paragraph {i}\n\n")).collect();
    let mut app = streaming_fixture(&source);
    let image = orbit_core::media::MediaStore::new(app.smoke_dir.as_ref().unwrap().join("images"))
        .image(include_bytes!("../../fixtures/media.png"))
        .unwrap();
    let size = Size::new(620., 520.);
    let mut renderer = header_renderer();
    let mut cache = Cache::new();
    settle(&mut app, &mut renderer, &mut cache, size, Some(1.)).await;
    let (end, _) = visible_text(&app, &mut renderer, &mut cache, size);
    let full_height = app.transcript.viewport;

    for (offset, following) in [(end, true), (end / 2., false)] {
        // Wheel scrolling leaves an absolute offset, even at the bottom.
        move_to(&app, &mut renderer, &mut cache, size, offset);
        settle(&mut app, &mut renderer, &mut cache, size, None).await;
        assert_eq!(app.auto_scroll, following);

        let _ = app.update(Message::Paste);
        dispatch(
            &mut app,
            Message::AttachmentLoaded(Ok(crate::attachments::Input::Attachment(
                orbit_core::chat_attachment::ChatAttachment::Image(image.clone()),
            ))),
        )
        .await;
        settle(&mut app, &mut renderer, &mut cache, size, None).await;
        let (after, _) = visible_text(&app, &mut renderer, &mut cache, size);
        let shrink = full_height - app.transcript.viewport;
        assert!(shrink > 0., "the image strip must shrink the chat viewport");
        assert_eq!(app.auto_scroll, following);
        let expected = if following { end + shrink } else { offset };
        assert!((after - expected).abs() <= 1.);

        {
            let msg = Message::RemoveAttachment(0, app.attachment_epoch);
            dispatch(&mut app, msg).await
        };
        settle(&mut app, &mut renderer, &mut cache, size, None).await;
    }
}

#[tokio::test]
async fn streaming_pauses_on_scroll_and_resumes_on_jump() {
    let source: String = (0..12)
        .map(|i| {
            format!(
                "Paragraph {i}: {}\n\n",
                "Long wrapped lines λ. ".repeat(240)
            )
        })
        .collect();
    let mut app = streaming_fixture(&source);
    let mut cache = Cache::new();
    let mut renderer = header_renderer();
    let size = Size::new(525., 540.);
    settle(&mut app, &mut renderer, &mut cache, size, Some(1.)).await;
    let (bottom, _) = visible_text(&app, &mut renderer, &mut cache, size);
    move_to(&app, &mut renderer, &mut cache, size, bottom / 2.);
    settle(&mut app, &mut renderer, &mut cache, size, None).await;
    let (_, (label, y)) = visible_text(&app, &mut renderer, &mut cache, size);
    append_text(
        &mut app,
        &mut renderer,
        &mut cache,
        size,
        &"Next block.\n\n".repeat(160),
    )
    .await;
    let (_, (now, screen_y)) = visible_text(&app, &mut renderer, &mut cache, size);
    assert_eq!(label, now);
    assert!((screen_y - y).abs() < 1.);
    assert!(
        !app.auto_scroll,
        "layout changes must not resume following the tail"
    );

    let mut ui = UserInterface::build(
        app.center(),
        size,
        std::mem::take(&mut cache),
        &mut renderer,
    );
    let mut bounds = UiBounds::default();
    ui.operate(&renderer, &mut bounds);
    let chat = bounds.scroll("chat");
    let jump = bounds
        .containers
        .iter()
        .find(|b| {
            b.width == b.height
                && b.width > 0.
                && b.is_within(&chat)
                && (b.center_x() - chat.center_x()).abs() < 1.
                && b.center_y() > chat.center_y()
        })
        .expect("round control centered above composer")
        .center();
    let messages = click_at(&mut ui, &mut renderer, jump);
    cache = ui.into_cache();
    drive_messages(&mut app, &mut renderer, &mut cache, size, messages).await;
    settle(&mut app, &mut renderer, &mut cache, size, None).await;
    assert!(app.auto_scroll);

    append_text(
        &mut app,
        &mut renderer,
        &mut cache,
        size,
        &format!("{}Stream tail.", "New tokens.\n\n".repeat(80)),
    )
    .await;
    let mut ui = UserInterface::build(app.center(), size, cache, &mut renderer);
    let mut bounds = UiBounds::default();
    let mut viewport = Viewport::default();
    ui.operate(&renderer, &mut bounds);
    ui.operate(&renderer, &mut viewport);
    let tail = bounds.label("Stream tail.").center() - iced::Vector::new(0., viewport.dy);
    assert!(chat.contains(tail), "newly streamed text must be visible");
    assert!(
        !click_at(&mut ui, &mut renderer, jump)
            .iter()
            .any(|m| matches!(m, Message::JumpToLatest))
    );
}

#[tokio::test]
async fn find_refresh_keeps_the_selection_without_scrolling_back() {
    let mut app = streaming_fixture(&format!(
        "Older match.\n\n{}",
        "Conversation.\n\n".repeat(150)
    ));
    let size = Size::new(620., 470.);
    let mut renderer = header_renderer();
    let mut cache = Cache::new();
    settle(&mut app, &mut renderer, &mut cache, size, Some(1.)).await;
    dispatch(&mut app, Message::Find(find::Action::Open)).await;
    assert!(
        app.auto_scroll,
        "opening Find should not detach from the stream"
    );
    dispatch(&mut app, Message::Find(find::Action::Query("match".into()))).await;
    settle(&mut app, &mut renderer, &mut cache, size, None).await;
    assert!(
        !app.auto_scroll,
        "revealing the older match should pause following"
    );

    // Return to the stream without changing Find's selection.
    settle(&mut app, &mut renderer, &mut cache, size, Some(1.)).await;
    append_text(
        &mut app,
        &mut renderer,
        &mut cache,
        size,
        &format!("{}New match.", "New tokens.\n\n".repeat(80)),
    )
    .await;
    let mut ui = UserInterface::build(app.center(), size, cache, &mut renderer);
    let mut bounds = UiBounds::default();
    let mut viewport = Viewport::default();
    ui.operate(&renderer, &mut bounds);
    ui.operate(&renderer, &mut viewport);
    assert!(
        bounds.labels.iter().any(|(s, _)| s == "1 of 2"),
        "Find should count the new match but keep the old selection"
    );
    let tail = bounds.label("New match.").center() - iced::Vector::new(0., viewport.dy);
    assert!(
        viewport.bounds.contains(tail),
        "updating matches must not pull the reader back"
    );
}

#[tokio::test]
async fn find_reveals_offscreen_occurrence_inside_a_virtual_reply_and_wide_code() {
    let filler = "ordinary paragraph with **formatting**.\n\n".repeat(300);
    let wide = format!("{}second NEEDLE", "abcdef".repeat(80));
    let code = "ordinary code line\n".repeat(450);
    let source = format!("first **needle**\n\n{filler}```txt\n{code}{wide}\n{code}```\n\n{filler}");
    let mut app = fixture("a different message");
    let session = app.current_session.as_mut().unwrap();
    for i in 0..250 {
        session.entries.push(Entry::new(
            EntryKind::Reply { final_at: None },
            format!("unrelated {i}"),
        ));
    }
    session
        .entries
        .push(Entry::new(EntryKind::Reply { final_at: None }, source));
    app.rebuild_transcript();
    app.prepare_visible();
    let size = Size::new(680., 460.);
    let mut renderer = header_renderer();
    let mut cache = Cache::new();
    // Drive both native widget handling and the window keyboard subscription.
    async fn key(
        app: &mut App,
        renderer: &mut iced::Renderer,
        cache: &mut Cache,
        size: Size,
        key: keyboard::Key,
        modifiers: keyboard::Modifiers,
    ) {
        let event = iced::Event::Keyboard(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            modifiers,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            text: None,
            repeat: false,
        });
        let mut ui = UserInterface::build(app.center(), size, std::mem::take(cache), renderer);
        let mut messages = vec![];
        ui.update(
            std::slice::from_ref(&event),
            mouse::Cursor::Unavailable,
            renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        *cache = ui.into_cache();
        messages.push(Message::Event(event));
        drive_messages(app, renderer, cache, size, messages).await;
    }
    key(
        &mut app,
        &mut renderer,
        &mut cache,
        size,
        keyboard::Key::Character("f".into()),
        keyboard::Modifiers::CTRL,
    )
    .await;
    settle(&mut app, &mut renderer, &mut cache, size, None).await;
    dispatch(
        &mut app,
        Message::Find(find::Action::Query("needle".into())),
    )
    .await;
    let shaped = crate::chat_selection::tests::shaped_paragraphs();
    for (step, label, count) in [
        (None, "first needle", "1 of 2"),
        (Some(false), wide.as_str(), "2 of 2"),
        (Some(false), "first needle", "1 of 2"),
        (Some(true), wide.as_str(), "2 of 2"),
    ] {
        if let Some(back) = step {
            key(
                &mut app,
                &mut renderer,
                &mut cache,
                size,
                keyboard::Key::Named(keyboard::key::Named::Enter),
                if back {
                    keyboard::Modifiers::SHIFT
                } else {
                    keyboard::Modifiers::NONE
                },
            )
            .await;
        }
        settle(&mut app, &mut renderer, &mut cache, size, None).await;
        let mut ui = UserInterface::build(
            app.center(),
            size,
            std::mem::take(&mut cache),
            &mut renderer,
        );
        let mut labels = UiBounds::default();
        let mut viewport = Viewport::default();
        ui.operate(&renderer, &mut labels);
        ui.operate(&renderer, &mut viewport);
        let target = labels.label(label);
        assert!(labels.labels.iter().any(|(s, _)| s == count));
        assert!(
            (viewport.bounds.y..viewport.bounds.y + viewport.bounds.height)
                .contains(&(target.center_y() - viewport.dy)),
            "target {label} outside chat: {target:?}, offset {}",
            viewport.dy
        );
        if label == wide {
            // The occurrence ends at the last glyph of a line far wider than the viewport.
            let mut horizontal = Horizontal::default();
            ui.operate(&renderer, &mut horizontal);
            assert!(
                horizontal.ranges.iter().any(|(b, dx)| *dx > 0.
                    && (b.x..=b.x + b.width).contains(&(target.x + target.width - dx))),
                "end of code line not visible"
            );
        }
        cache = ui.into_cache();
        if step.is_none() {
            // Final response reconciliation can replace the Arc without changing
            // the text. Subsequent inner-window measurements must still apply.
            let history = &mut app.current_session.as_mut().unwrap().entries;
            let last = history.len() - 1;
            history[last] = history[last].clone();
            app.prepare_visible();
            app.find_sync();
            let task = Task::batch(app.tasks.drain(..));
            drain(&mut app, task).await;
        }
    }
    assert!(
        crate::chat_selection::tests::shaped_paragraphs() - shaped < 300,
        "jumping should not shape the whole reply"
    );
}

#[tokio::test]
async fn find_open_and_close_preserve_scrolled_transcript_and_typing_does_not_wrap() {
    let source: String = (0..150)
        .map(|i| {
            format!(
                "Paragraph {i}{}\n\n",
                if matches!(i, 2 | 70) {
                    " contains a needle"
                } else {
                    ""
                }
            )
        })
        .collect();
    let mut app = fixture(&source);
    app.prepare_visible();
    let size = Size::new(620., 470.);
    let mut cache = Cache::new();
    let mut renderer = header_renderer();
    settle(&mut app, &mut renderer, &mut cache, size, Some(0.85)).await;
    let (offset, (before, _)) = visible_text(&app, &mut renderer, &mut cache, size);
    // Use an absolute scroll (as after wheel/drag), not a relative snap that
    // intentionally moves as the viewport height changes.
    move_to(&app, &mut renderer, &mut cache, size, offset);
    assert!(
        before
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<usize>()
            .unwrap()
            > 70
    );
    dispatch(&mut app, Message::Find(find::Action::Open)).await;
    settle(&mut app, &mut renderer, &mut cache, size, None).await;
    let (opened, (first, _)) = visible_text(&app, &mut renderer, &mut cache, size);
    assert_eq!(
        first, before,
        "opening Find must not replace the scrollable"
    );
    assert!((opened - offset).abs() < 1.);
    dispatch(
        &mut app,
        Message::Find(find::Action::Query("needle".into())),
    )
    .await;
    settle(&mut app, &mut renderer, &mut cache, size, None).await;
    let mut ui = UserInterface::build(
        app.center(),
        size,
        std::mem::take(&mut cache),
        &mut renderer,
    );
    let mut labels = UiBounds::default();
    let mut viewport = Viewport::default();
    ui.operate(&renderer, &mut labels);
    ui.operate(&renderer, &mut viewport);
    assert!(labels.labels.iter().any(|(s, _)| s == "2 of 2"));
    let y = labels.label("Paragraph 70 contains a needle").center_y() - viewport.dy;
    assert!((viewport.bounds.y..viewport.bounds.y + viewport.bounds.height).contains(&y));
    cache = ui.into_cache();
    let (_, (before_close, _)) = visible_text(&app, &mut renderer, &mut cache, size);
    dispatch(&mut app, Message::Find(find::Action::Close)).await;
    settle(&mut app, &mut renderer, &mut cache, size, None).await;
    assert_eq!(
        visible_text(&app, &mut renderer, &mut cache, size).1.0,
        before_close
    );
}

#[tokio::test]
async fn find_popup_overlays_the_upper_right_and_fits_narrow_transcripts() {
    let mut app = fixture("An existing reply");
    app.prepare_visible();
    let mut renderer = header_renderer();
    let mut layout = |app: &App, width| {
        let mut ui = UserInterface::build(
            app.center(),
            Size::new(width, 520.),
            Cache::new(),
            &mut renderer,
        );
        let mut bounds = UiBounds::default();
        ui.operate(&renderer, &mut bounds);
        (bounds.scroll("chat"), bounds.find_input)
    };
    let widths = [980., 790., 320.];
    let closed = widths.map(|width| layout(&app, width).0);
    dispatch(&mut app, Message::Find(find::Action::Open)).await;
    let fields: [iced::Rectangle; 3] = std::array::from_fn(|i| {
        let (chat, field) = layout(&app, widths[i]);
        let field = field.unwrap();
        assert_eq!(
            chat, closed[i],
            "opening Find must not take space from the transcript"
        );
        assert!(field.is_within(&chat) && field.center_y() < chat.center_y());
        field
    });
    assert!(
        fields[0].x > closed[0].center_x(),
        "popup should not occupy the left half of a wide transcript"
    );
    assert_eq!(fields[0].width, fields[1].width);
    assert_eq!(
        widths[0] - fields[0].x,
        widths[1] - fields[1].x,
        "popup should follow the right edge"
    );
    assert!(
        fields[2].width > 0. && fields[2].width < fields[1].width,
        "input should shrink in a narrow pane"
    );
}

#[tokio::test]
async fn window_rails_stay_in_place_when_the_composer_grows() {
    let mut app = app();
    let mut session = Session::new(app.smoke_dir.clone().unwrap(), &app.catalog.settings);
    session.accept("Opening question".into());
    let prompt = session.entries[0].id.clone();
    session.entries.push(Entry::new(
        EntryKind::Reply { final_at: None },
        format!("{}Last paragraph.", "A paragraph.\n\n".repeat(80)),
    ));
    app.selected = Some(session.id.clone());
    app.harness.as_ref().unwrap().insert(session);
    app.refresh();
    app.window_width += app.catalog.settings.chat_width - app.center_dimensions().1 + 200.;
    let size = Size::new(app.window_width, app.window_height);
    let mut renderer = header_renderer();
    let mut cache = Cache::new();
    let mut previous_height = None;
    for draft in ["one line", "one\ntwo\nthree\nfour\nfive"] {
        app.editor = text_editor::Content::with_text(draft);
        settle_view(
            App::view,
            &mut app,
            &mut renderer,
            &mut cache,
            size,
            Some(1.),
        )
        .await;
        let mut ui = UserInterface::build(app.view(), size, cache, &mut renderer);
        let mut viewport = Viewport::default();
        ui.operate(&renderer, &mut viewport);
        assert!(viewport.dy > 0.);
        if let Some(height) = previous_height {
            assert!(viewport.bounds.height < height);
        }
        previous_height = Some(viewport.bounds.height);
        let middle = iced::Point::new(viewport.bounds.x + 6., size.height / 2.);
        assert!(
            click_at(&mut ui, &mut renderer, middle)
                .iter()
                .any(|m| matches!(m, Message::JumpToPrompt(id) if *id == prompt))
        );
        // Grab the thumb beside the footer, below the actual transcript, then drag to the top.
        let x = viewport.bounds.x + viewport.bounds.width - theme::SCROLLBAR_WIDTH / 2.;
        let inset = theme::CHAT_SCROLLBAR_VERTICAL_INSET;
        for y in [inset / 2., size.height - inset / 2.] {
            assert!(
                !click_at(&mut ui, &mut renderer, iced::Point::new(x, y))
                    .iter()
                    .any(|m| matches!(m, Message::ChatRail(..)))
            );
        }
        let bottom = iced::Point::new(x, size.height - inset - 1.);
        let top = iced::Point::new(x, inset);
        cache = ui.into_cache();
        for (point, event) in [
            (bottom, mouse::Event::ButtonPressed(mouse::Button::Left)),
            (top, mouse::Event::CursorMoved { position: top }),
            (top, mouse::Event::ButtonReleased(mouse::Button::Left)),
            (bottom, mouse::Event::CursorMoved { position: bottom }),
        ] {
            let mut ui = UserInterface::build(app.view(), size, cache, &mut renderer);
            let mut messages = vec![];
            ui.update(
                &[iced::Event::Mouse(event)],
                mouse::Cursor::Available(point),
                &mut renderer,
                &mut clipboard::Null,
                &mut messages,
            );
            cache = ui.into_cache();
            drive_ui_messages(
                App::view,
                &mut app,
                &mut renderer,
                &mut cache,
                size,
                messages,
            )
            .await;
        }
        settle_view(App::view, &mut app, &mut renderer, &mut cache, size, None).await;
        let mut ui = UserInterface::build(app.view(), size, cache, &mut renderer);
        ui.operate(&renderer, &mut viewport);
        assert_eq!(
            viewport.dy, 0.,
            "the extended thumb drags all the way to the top"
        );
        let messages = click_at(&mut ui, &mut renderer, bottom);
        cache = ui.into_cache();
        drive_ui_messages(
            App::view,
            &mut app,
            &mut renderer,
            &mut cache,
            size,
            messages,
        )
        .await;
        settle_view(App::view, &mut app, &mut renderer, &mut cache, size, None).await;
        let mut ui = UserInterface::build(app.view(), size, cache, &mut renderer);
        ui.operate(&renderer, &mut viewport);
        let mut bounds = UiBounds::default();
        ui.operate(&renderer, &mut bounds);
        let last = bounds.label("Last paragraph.") - iced::Vector::new(0., viewport.dy);
        assert!(viewport.dy > 0. && last.is_within(&viewport.bounds));
        assert!(last.y + last.height <= bounds.composer.unwrap().y);
        assert!(app.auto_scroll);
        cache = ui.into_cache();
    }
}

#[tokio::test]
async fn prompt_rail_browses_independently_and_jumps_across_virtualized_history() {
    let mut app = app();
    let mut session = Session::new("/chat".into(), &app.catalog.settings);
    for i in 0..10_000 {
        session.accept(format!("Question {i}").into());
        session
            .entries
            .push(Entry::new(EntryKind::Reply { final_at: None }, "Answer"));
    }
    app.selected = Some(session.id.clone());
    app.current_session = Some(session);
    app.rebuild_transcript();
    app.prepare_visible();
    let mut renderer = header_renderer();
    let mut cache = Cache::new();
    // Leave half a panel of spare room. Opening the panel consumes that margin,
    // without any change to the width of the window itself.
    app.window_width +=
        app.catalog.settings.chat_width - app.center_dimensions().1 + app.panel_width() / 2.;
    let wide = app.window_width;
    let mut target = None;
    for (width, panel, shown) in [
        (wide, false, true),
        (wide, true, false),
        (wide - app.panel_width(), false, false),
        (wide, false, true),
    ] {
        app.window_width = width;
        app.right_panel = panel.then_some(RightPanel::Agents);
        let size = Size::new(width, 700.);
        let mut ui = UserInterface::build(app.view(), size, cache, &mut renderer);
        let mut before = Viewport::default();
        ui.operate(&renderer, &mut before);
        let point = iced::Point::new(before.bounds.x + 4., before.bounds.center_y());
        let click = |ui: &mut UserInterface<'_, Message, Theme, iced::Renderer>,
                     renderer: &mut iced::Renderer| {
            click_at(ui, renderer, point)
                .into_iter()
                .find_map(|m| match m {
                    Message::JumpToPrompt(id) => Some(id),
                    _ => None,
                })
        };
        let hit = click(&mut ui, &mut renderer);
        assert_eq!(hit.is_some(), shown, "panel={panel}, width={width}");
        if shown && target.is_none() {
            let mut messages = vec![];
            ui.update(
                &[iced::Event::Mouse(mouse::Event::WheelScrolled {
                    delta: mouse::ScrollDelta::Lines { x: 0., y: -150. },
                })],
                mouse::Cursor::Available(point),
                &mut renderer,
                &mut clipboard::Null,
                &mut messages,
            );
            assert!(messages.is_empty(), "wheel input stays local to the rail");
            let mut after = Viewport::default();
            ui.operate(&renderer, &mut after);
            assert_eq!(before.dy, after.dy);
            target = click(&mut ui, &mut renderer);
            assert_ne!(hit, target);
        } else if shown {
            assert_eq!(
                hit, target,
                "temporarily hiding the rail should not reset its position"
            );
        }
        cache = ui.into_cache();
    }
    let id = target.unwrap();
    let s = app.current().unwrap();
    let i = s.entries.index_of(&id).unwrap();
    let label = s.entries[i].text.clone();
    assert!(matches!(s.entries[i].kind, EntryKind::User { .. }));
    assert!(!app.transcript.order[app.chat_range()].contains(&i));
    // Drive the actual jump and settle the newly mounted row measurements.
    let size = Size::new(app.center_dimensions().1, 700.);
    cache = Cache::new();
    drive_messages(
        &mut app,
        &mut renderer,
        &mut cache,
        size,
        vec![Message::JumpToPrompt(id)],
    )
    .await;
    settle(&mut app, &mut renderer, &mut cache, size, None).await;
    let mut ui = UserInterface::build(app.center(), size, cache, &mut renderer);
    let mut viewport = Viewport::default();
    ui.operate(&renderer, &mut viewport);
    let mut bounds = UiBounds::default();
    ui.operate(&renderer, &mut bounds);
    let prompt = bounds.label(&label) - iced::Vector::new(0., viewport.dy);
    assert!(
        viewport.bounds.contains(prompt.center()),
        "jump reveals the clicked prompt: {prompt:?}, view={:?}, dy={}, indexed y={}",
        viewport.bounds,
        viewport.dy,
        app.transcript.offset
    );
    assert!(!app.auto_scroll);
}

#[tokio::test]
async fn removing_working_line_does_not_resume_a_paused_reader_near_the_tail() {
    let mut app = fixture("Earlier reply");
    let session = app.current_session.as_mut().unwrap();
    for i in 0..50 {
        session.accept(format!("Prompt {i}").into());
    }
    let session_id = session.id.clone();
    let h = app.harness.as_ref().unwrap().clone();
    h.store.save_session(session).unwrap();
    h.insert(session.clone());
    app.refresh();
    app.auto_scroll = true;
    app.current_status = ConversationStatus::Thinking;
    app.append_transcript();
    app.prepare_visible();
    let mut renderer = header_renderer();
    let mut cache = Cache::new();
    let size = Size::new(700., 540.);
    settle(&mut app, &mut renderer, &mut cache, size, Some(1.)).await;
    assert!(app.auto_scroll);
    let extent = |app: &App| {
        let view = app.chat_scroll.unwrap().1;
        view.content_height - view.height
    };
    let row_height = app.transcript.height(app.transcript.order.len() - 1);
    let near_tail = extent(&app) - CHAT_FOLLOW_DISTANCE - row_height / 2.;
    move_to(&app, &mut renderer, &mut cache, size, near_tail);
    settle(&mut app, &mut renderer, &mut cache, size, None).await;
    assert!(!app.auto_scroll);

    app.current_status = ConversationStatus::Stopped;
    app.append_transcript();
    app.prepare_visible();
    settle(&mut app, &mut renderer, &mut cache, size, None).await;
    assert!(extent(&app) - app.chat_scroll.unwrap().1.offset < CHAT_FOLLOW_DISTANCE);
    assert!(!app.auto_scroll, "the tail moved, not the reader");
    let other = Session::new(app.smoke_dir.clone().unwrap(), &app.catalog.settings);
    h.store.save_session(&other).unwrap();
    for id in [other.id, session_id] {
        drive_messages(
            &mut app,
            &mut renderer,
            &mut cache,
            size,
            vec![Message::Select(id)],
        )
        .await;
        settle(&mut app, &mut renderer, &mut cache, size, None).await;
    }
    assert!(extent(&app) - app.chat_scroll.unwrap().1.offset < CHAT_FOLLOW_DISTANCE);
    assert!(
        !app.auto_scroll,
        "restoring the bookmark is not a scroll toward the tail"
    );
    settle(&mut app, &mut renderer, &mut cache, size, Some(1.)).await;
    assert!(app.auto_scroll, "scrolling back down resumes following");
}

#[tokio::test]
async fn prompt_rail_jump_clamped_to_bottom_stays_put_as_reply_grows() {
    let mut app = app();
    let mut session = Session::new("/chat".into(), &app.catalog.settings);
    session.accept("Explain the result".into());
    let prompt = session.entries[0].id.clone();
    session
        .entries
        .push(Entry::new(EntryKind::Reply { final_at: None }, "Working…"));
    app.selected = Some(session.id.clone());
    let h = app.harness.as_ref().unwrap().clone();
    h.insert(session);
    app.refresh();
    let mut renderer = header_renderer();
    let mut cache = Cache::new();
    let size = Size::new(app.catalog.settings.chat_width + 200., 700.);
    settle(&mut app, &mut renderer, &mut cache, size, None).await;
    drive_messages(
        &mut app,
        &mut renderer,
        &mut cache,
        size,
        vec![Message::JumpToPrompt(prompt)],
    )
    .await;
    // Resize while the entire conversation still fits: another at-bottom
    // observation must not override the explicit jump.
    let size = Size::new(size.width, size.height - 50.);
    settle(&mut app, &mut renderer, &mut cache, size, None).await;
    h.edit(app.selected.as_ref().unwrap(), |s| {
        s.entries[1].text.push_str(
            &"

More detail."
                .repeat(150),
        )
    })
    .unwrap();
    drive_messages(
        &mut app,
        &mut renderer,
        &mut cache,
        size,
        vec![Message::Changed],
    )
    .await;
    settle(&mut app, &mut renderer, &mut cache, size, None).await;
    let mut ui = UserInterface::build(app.center(), size, cache, &mut renderer);
    let mut viewport = Viewport::default();
    ui.operate(&renderer, &mut viewport);
    let mut bounds = UiBounds::default();
    ui.operate(&renderer, &mut bounds);
    assert!(viewport.bounds.contains(
        bounds.label("Explain the result").center() - iced::Vector::new(0., viewport.dy)
    ));
    assert!(!app.auto_scroll);
}

#[tokio::test]
async fn last_prompt_jump_keeps_the_whole_bottom_viewport_rendered() {
    let mut app = app();
    let mut session = Session::new("/chat".into(), &app.catalog.settings);
    for i in 0..30 {
        session.accept(format!("Question {i}").into());
    }
    let last = session.entries[29].id.clone();
    session.entries.push(Entry::new(
        EntryKind::Reply { final_at: None },
        "Short final reply.",
    ));
    app.selected = Some(session.id.clone());
    app.current_session = Some(session);
    app.rebuild_transcript();
    app.prepare_visible();
    let size = Size::new(app.catalog.settings.chat_width + 200., 1000.);
    let mut renderer = header_renderer();
    let mut cache = Cache::new();
    settle(&mut app, &mut renderer, &mut cache, size, Some(1.)).await;

    let visible = |app: &App, renderer: &mut iced::Renderer, cache: &mut Cache| {
        let mut ui = UserInterface::build(app.center(), size, std::mem::take(cache), renderer);
        let mut viewport = Viewport::default();
        let mut labels = UiBounds::default();
        ui.operate(renderer, &mut viewport);
        ui.operate(renderer, &mut labels);
        *cache = ui.into_cache();
        assert!(viewport.dy > 0., "the transcript overflows");
        labels
            .labels
            .into_iter()
            .filter_map(|(label, bounds)| {
                (label.starts_with("Question ")
                    && viewport
                        .bounds
                        .contains(bounds.center() - iced::Vector::new(0., viewport.dy)))
                .then_some(label)
            })
            .collect::<Vec<_>>()
    };
    let before = visible(&app, &mut renderer, &mut cache);
    assert!(before.len() > 3 && before.last().unwrap() == "Question 29");
    drive_messages(
        &mut app,
        &mut renderer,
        &mut cache,
        size,
        vec![Message::JumpToPrompt(last)],
    )
    .await;
    settle(&mut app, &mut renderer, &mut cache, size, None).await;
    assert_eq!(
        visible(&app, &mut renderer, &mut cache),
        before,
        "the clamped jump does not scroll, so earlier visible prompts must not become blank space"
    );
}
