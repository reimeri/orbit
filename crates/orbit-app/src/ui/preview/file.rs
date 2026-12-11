//! Prepare a bounded display sample on a worker; never modify the original.
use crate::gif;
use anyhow::{Context, Result, bail};
use iced::{Size, widget::image::Handle};
use orbit_core::media;
use resvg::{tiny_skia, usvg};
use std::{
    ffi::{OsStr, OsString},
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
    },
};

const TEXT_BYTES: usize = 64 * 1024;
const TABLE_ROWS: usize = 100;
const TABLE_COLUMNS: usize = 24;
const IMAGE_SIDE: u32 = 1600;

#[derive(Debug)]
pub struct File {
    pub bytes: u64,
    pub content: Content,
}
#[derive(Debug)]
pub enum Content {
    Pdf {
        pages: u32,
    },
    Picture(Handle),
    Animation(Arc<[gif::Frame]>),
    Document {
        source: Arc<str>,
        partial: bool,
        view: View,
    },
    Unsupported,
}
#[derive(Debug)]
pub enum View {
    Text(Option<String>),
    Markdown,
    Table {
        rows: Vec<Vec<String>>,
        partial: bool,
    },
    Svg(Result<(Handle, Size), String>),
}

// Sniff and prepare ordinary documents without queueing behind image decodes.
enum Prepared {
    Pdf(PathBuf, u64),
    Ready(File),
    Image {
        reader: BufReader<std::fs::File>,
        bytes: u64,
        svg: bool,
    },
}

pub async fn load(path: PathBuf, name: Option<OsString>) -> Result<File> {
    let prepared = tokio::task::spawn_blocking(move || {
        let file = orbit_core::open_regular(&path)?;
        let bytes = file.metadata()?.len();
        let mut reader = BufReader::new(file);
        let ext = name
            .as_deref()
            .map(Path::new)
            .unwrap_or(&path)
            .extension()
            .and_then(OsStr::to_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        let head = reader.fill_buf()?;
        let raster = raster_signature(head)
            || matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif");
        if head.starts_with(b"%PDF-") || ext == "pdf" {
            return Ok(Prepared::Pdf(path, bytes));
        }
        if raster || ext == "svg" {
            return Ok::<_, anyhow::Error>(Prepared::Image {
                reader,
                bytes,
                svg: !raster,
            });
        }
        let mut data = Vec::new();
        reader.take(TEXT_BYTES as u64 + 1).read_to_end(&mut data)?;
        let content = document(&data, &ext, TEXT_BYTES)?;
        Ok(Prepared::Ready(File { bytes, content }))
    })
    .await??;
    match prepared {
        Prepared::Pdf(path, bytes) => Ok(File {
            bytes,
            content: Content::Pdf {
                pages: super::pdf::pages(&path).await?,
            },
        }),
        Prepared::Ready(file) => Ok(file),
        Prepared::Image {
            reader,
            bytes,
            svg: vector,
        } => {
            // Aborting a load cannot interrupt spawn_blocking. Let the GIF worker
            // release its decoder permit between frames when the panel moves on.
            let guard = CancelDecode::default();
            let cancel = guard.0.clone();
            decode(move || {
                let content = if vector {
                    svg_document(reader, bytes)?
                } else {
                    raster_preview(&image_bytes(reader, bytes)?, &cancel)?
                };
                Ok(File { bytes, content })
            })
            .await
        }
    }
}

#[derive(Default)]
struct CancelDecode(Arc<AtomicBool>);
impl Drop for CancelDecode {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

fn raster_preview(data: &[u8], cancel: &AtomicBool) -> Result<Content> {
    if image::guess_format(data).ok() != Some(image::ImageFormat::Gif) {
        return Ok(Content::Picture(raster_image(data, IMAGE_SIDE)?));
    }
    let decoded = media::frames_from_bytes(data, cancel)?;
    let mut frames = Vec::with_capacity(decoded.len());
    for frame in decoded {
        if cancel.load(Ordering::Relaxed) {
            bail!("Image decoding cancelled");
        }
        let pixels = image::RgbaImage::from_raw(frame.width, frame.height, frame.rgba)
            .expect("decoded RGBA frame");
        frames.push(gif::Frame {
            delay: frame.delay,
            handle: fitted_handle(pixels.into(), IMAGE_SIDE),
        });
    }
    Ok(if frames.len() == 1 {
        Content::Picture(frames.pop().unwrap().handle)
    } else {
        Content::Animation(frames.into())
    })
}

fn raster_signature(data: &[u8]) -> bool {
    use image::ImageFormat::{Gif, Jpeg, Png, WebP};
    matches!(image::guess_format(data), Ok(Png | Jpeg | WebP | Gif))
}

fn svg_document(mut reader: impl Read, bytes: u64) -> Result<Content> {
    // The sample remains useful even when the complete file cannot be rendered.
    let mut prefix = Vec::new();
    reader
        .by_ref()
        .take(TEXT_BYTES as u64 + 1)
        .read_to_end(&mut prefix)?;
    let Some(source) = text_sample(&prefix, TEXT_BYTES) else {
        return Ok(Content::Unsupported);
    };
    let image = image_bytes(prefix.as_slice().chain(reader), bytes)
        .and_then(|data| {
            // Allow HiDPI rendering at natural size without rasterizing tiny icons to panel size.
            svg(
                std::str::from_utf8(&data).context("Not a UTF-8 SVG")?,
                IMAGE_SIDE,
                2.,
            )
        })
        .map_err(|e| format!("{e:#}"));
    Ok(Content::Document {
        source: source.into(),
        partial: prefix.len() > TEXT_BYTES,
        view: View::Svg(image),
    })
}

async fn decode<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    let permit = crate::image_view::DECODERS
        .clone()
        .acquire_owned()
        .await
        .expect("decoder semaphore");
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        f()
    })
    .await?
}

pub async fn thumbnail(path: PathBuf) -> Result<Handle> {
    const SIDE: u32 = 640;
    decode(move || {
        let file = orbit_core::open_regular(&path)?;
        let bytes = file.metadata()?.len();
        let data = image_bytes(file, bytes)?;
        if !raster_signature(&data)
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
        {
            svg(std::str::from_utf8(&data)?, SIDE, 1.).map(|(image, _)| image)
        } else {
            raster_image(&data, SIDE)
        }
    })
    .await
}

fn raster_image(data: &[u8], side: u32) -> Result<Handle> {
    let (image, _) = media::decode_image(data)?;
    Ok(fitted_handle(image, side))
}

fn fitted_handle(image: image::DynamicImage, side: u32) -> Handle {
    let image = if image.width().max(image.height()) > side {
        image.thumbnail(side, side)
    } else {
        image
    }
    .into_rgba8();
    Handle::from_rgba(image.width(), image.height(), image.into_raw())
}

/// External editors may save in place. Never hand them an immutable chat snapshot.
pub fn external_copy(path: &Path, name: &OsStr, parent: &Path) -> Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let mut source = orbit_core::open_regular(path)?;
    let dir = tempfile::Builder::new()
        .prefix("orbit-preview-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)?;
    let filename = Path::new(name)
        .file_name()
        .context("Missing attachment filename")?;
    let copy = dir.path().join(filename);
    let mut output = std::fs::File::create_new(&copy)?;
    std::io::copy(&mut source, &mut output)?;
    Ok(dir.keep().join(filename))
}

fn image_bytes(reader: impl Read, bytes: u64) -> Result<Vec<u8>> {
    let max = media::MAX_BYTES;
    if bytes > max as u64 {
        bail!("Image is too large to preview");
    }
    let mut data = Vec::new();
    reader.take(max as u64 + 1).read_to_end(&mut data)?;
    if data.len() > max {
        bail!("Image is too large to preview");
    }
    Ok(data)
}

fn text_sample(data: &[u8], limit: usize) -> Option<&str> {
    let partial = data.len() > limit;
    // Do not split a CRLF into a spurious standalone carriage return.
    let end = limit.min(data.len());
    let end = if partial && data[..end].ends_with(b"\r") && data[end] == b'\n' {
        end - 1
    } else {
        end
    };
    let sample = &data[..end];
    let source = match std::str::from_utf8(sample) {
        Ok(s) => s,
        Err(e) if partial && e.error_len().is_none() => {
            std::str::from_utf8(&sample[..e.valid_up_to()]).expect("valid UTF-8 prefix")
        }
        Err(_) => return None,
    }
    .trim_start_matches('\u{feff}');
    (!source.contains('\0')).then_some(source)
}

fn document(data: &[u8], ext: &str, limit: usize) -> Result<Content> {
    let Some(source) = text_sample(data, limit) else {
        return Ok(Content::Unsupported);
    };
    let partial = data.len() > limit;
    let view = match ext {
        "md" | "markdown" | "mdown" => View::Markdown,
        "csv" | "tsv" => {
            let mut reader = csv::ReaderBuilder::new()
                .delimiter(if ext == "tsv" { b'\t' } else { b',' })
                .has_headers(false)
                .flexible(true)
                .from_reader(source.as_bytes());
            let mut record = csv::StringRecord::new();
            let mut rows = Vec::new();
            let mut sampled = partial;
            while reader.read_record(&mut record)? {
                // A byte-limited sample can end inside a quoted field (even after a newline).
                if rows.len() == TABLE_ROWS
                    || (partial && reader.position().byte() == source.len() as u64)
                {
                    sampled = true;
                    break;
                }
                sampled |= record.len() > TABLE_COLUMNS;
                rows.push(
                    record
                        .iter()
                        .take(TABLE_COLUMNS)
                        .map(str::to_owned)
                        .collect(),
                );
            }
            View::Table {
                rows,
                partial: sampled,
            }
        }
        _ => View::Text(
            (!source.is_empty()
                && !ext.is_empty()
                && !matches!(ext, "txt" | "log")
                && source.lines().all(|l| !l.contains('\r') && l.len() <= 4096))
            .then(|| ext.to_owned()),
        ),
    };
    Ok(Content::Document {
        source: source.into(),
        partial,
        view,
    })
}

fn svg(source: &str, side: u32, max_scale: f32) -> Result<(Handle, Size)> {
    static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
        let mut fonts = usvg::fontdb::Database::new();
        fonts.load_system_fonts();
        Arc::new(fonts)
    });
    let options = usvg::Options {
        fontdb: FONTS.clone(),
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _| None), // self-contained SVGs only
            ..Default::default()
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(source, &options)?;
    let size = tree.size();
    let scale = (side as f32 / size.width().max(size.height())).min(max_scale);
    let mut pixmap = tiny_skia::Pixmap::new(
        (size.width() * scale).round().max(1.) as u32,
        (size.height() * scale).round().max(1.) as u32,
    )
    .context("Unable to allocate SVG preview")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let (width, height) = (pixmap.width(), pixmap.height());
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
    Ok((
        Handle::from_rgba(width, height, rgba),
        Size::new(size.width(), size.height()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_and_csv_samples_do_not_invent_characters_or_partial_records() {
        let sample = document("abcλz".as_bytes(), "txt", 4).unwrap();
        assert!(
            matches!(sample, Content::Document { source, partial: true, .. } if &*source == "abc")
        );
        let csv = "name,note\na,\"x,y\"\nb,\"unfinished\nmore\"\n";
        let Content::Document {
            view: View::Table {
                rows,
                partial: true,
            },
            ..
        } = document(csv.as_bytes(), "csv", csv.find("more").unwrap()).unwrap()
        else {
            panic!("expected a sampled table")
        };
        assert_eq!(rows, [vec!["name", "note"], vec!["a", "x,y"]]);
    }
}
