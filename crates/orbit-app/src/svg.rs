//! Static, self-contained SVGs for chat and file previews. Run on a decoder worker.
use anyhow::{Context, Result};
use iced::Size;
use resvg::{tiny_skia, usvg};
use std::sync::{Arc, LazyLock};

/// Markdown destinations can be extensionless. Let usvg validate XML candidates,
/// including documents with an XML declaration or leading comments.
pub fn looks_like_xml(bytes: &[u8]) -> bool {
    bytes
        .strip_prefix(b"\xef\xbb\xbf")
        .unwrap_or(bytes)
        .trim_ascii_start()
        .starts_with(b"<")
}

pub fn parse(data: &[u8]) -> Result<usvg::Tree> {
    let source = std::str::from_utf8(data).context("Not a UTF-8 SVG")?;
    static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
        let mut fonts = usvg::fontdb::Database::new();
        fonts.load_system_fonts();
        Arc::new(fonts)
    });
    let resolve_data = usvg::ImageHrefResolver::default_data_resolver();
    let options = usvg::Options {
        fontdb: FONTS.clone(),
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _| None), // self-contained SVGs only
            resolve_data: Box::new(move |mime, bytes, options| {
                // resvg decodes embedded images at their own resolution. Apply the
                // raster limits here and only accept uncompressed XML for nested SVGs.
                if !looks_like_xml(&bytes) {
                    orbit_core::media::image_dimensions(&bytes).ok()?;
                }
                resolve_data(mime, bytes, options)
            }),
        },
        ..Default::default()
    };
    usvg::Tree::from_str(source, &options).context("Unable to parse SVG")
}

const VIEWER_SIDE: f32 = orbit_core::media::MAX_PIXELS.isqrt() as f32;
pub const VIEWER_BOUNDS: Size = Size::new(VIEWER_SIDE, VIEWER_SIDE);

fn fit(tree: &usvg::Tree, bounds: Size, max_scale: f32) -> (f32, (u32, u32)) {
    let size = tree.size();
    let scale = (bounds.width / size.width())
        .min(bounds.height / size.height())
        .min(max_scale);
    let width = (size.width() * scale).round().max(1.) as u32;
    let height = (size.height() * scale).round().max(1.) as u32;
    (scale, (width, height))
}

/// The zoom animation must target the same size as the viewer's bounded raster.
pub fn viewer_dimensions(tree: &usvg::Tree) -> (u32, u32) {
    fit(tree, VIEWER_BOUNDS, 1.).1
}

pub fn render(tree: &usvg::Tree, bounds: Size, max_scale: f32) -> Result<image::RgbaImage> {
    let (scale, (width, height)) = fit(tree, bounds, max_scale);
    let mut pixmap =
        tiny_skia::Pixmap::new(width, height).context("Unable to allocate SVG preview")?;
    resvg::render(
        tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    // tiny-skia is premultiplied; iced accepts straight RGBA.
    let mut rgba = pixmap.take();
    for p in rgba.as_chunks_mut::<4>().0 {
        let a = p[3];
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                *c = (u16::from(*c) * 255 / u16::from(a)) as u8;
            }
        }
    }
    Ok(image::RgbaImage::from_raw(width, height, rgba).expect("RGBA pixmap"))
}
