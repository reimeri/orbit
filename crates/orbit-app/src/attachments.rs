//! Snapshot the Wayland offer at paste time; prepare and publish off the UI thread.
use anyhow::{Context, Result, ensure};
use orbit_core::{
    chat_attachment::{AttachedFile, ChatAttachment},
    media::{MAX_BYTES, MediaStore},
};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

#[derive(Clone, Debug)]
pub enum Input<I = ChatAttachment> {
    Attachment(I),
    Text(String),
    Empty,
}

pub enum Source {
    File(PathBuf),
    Clipboard(Clipboard),
}

pub enum Prepared {
    Input(Input),
    Paths(Vec<PathBuf>),
}

enum Payload {
    Image(Arc<Vec<u8>>),
    Paths(Vec<PathBuf>),
    File(AttachedFile),
}

pub struct Clipboard {
    pub attachment: bool,
    pub can_insert_text: bool,
    transfer: tokio::task::JoinHandle<Result<Input<Payload>>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Inline {
    Image,
    Text,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    UriList,
    GnomeFiles,
    Inline(Inline),
    File(&'static str),
}

/// Known clipboard file payloads and their safe on-disk suffixes.
pub(crate) fn file_extension(essence: &str) -> Option<&'static str> {
    Some(match essence {
        "video/mp4" => "mp4",
        "video/webm" | "audio/webm" => "webm",
        "video/quicktime" => "mov",
        "video/x-matroska" => "mkv",
        "video/mpeg" => "mpeg",
        "video/x-msvideo" => "avi",
        "video/ogg" => "ogv",
        "audio/mpeg" => "mp3",
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "audio/wav" | "audio/wave" | "audio/x-wav" | "audio/vnd.wave" => "wav",
        "audio/ogg" => "ogg",
        "audio/opus" => "opus",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/aac" => "aac",
        "audio/aiff" | "audio/x-aiff" => "aiff",
        "image/svg+xml" => "svg",
        "image/tiff" => "tiff",
        "image/bmp" => "bmp",
        "image/avif" => "avif",
        "image/heic" => "heic",
        "application/pdf" => "pdf",
        "application/epub+zip" => "epub",
        "application/rtf" | "text/rtf" => "rtf",
        "application/msword" => "doc",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => "pptx",
        "application/vnd.ms-excel" => "xls",
        "application/vnd.ms-powerpoint" => "ppt",
        "application/vnd.oasis.opendocument.text" => "odt",
        "application/vnd.oasis.opendocument.spreadsheet" => "ods",
        "application/vnd.oasis.opendocument.presentation" => "odp",
        "text/csv" => "csv",
        "text/tab-separated-values" => "tsv",
        "text/markdown" => "md",
        "text/x-python" => "py",
        "text/javascript" | "application/javascript" => "js",
        "application/json" => "json",
        "application/xml" => "xml",
        "application/zip" => "zip",
        "application/x-tar" => "tar",
        "application/gzip" | "application/x-gzip" => "gz",
        "application/x-7z-compressed" => "7z",
        "application/vnd.rar" => "rar",
        "application/octet-stream" => "bin",
        _ => return None,
    })
}

// Only negotiate representations we can interpret. Arbitrary local files are
// supported through URI lists; private clipboard protocol tokens aren't files.
fn preferred(mimes: &[String], files: bool, allow_text: bool) -> Option<(&str, Format)> {
    mimes
        .iter()
        .filter_map(|raw| {
            let mut parts = raw.split(';');
            let essence = parts.next()?.trim().to_ascii_lowercase();
            let (rank, format) = match essence.as_str() {
                "x-special/gnome-copied-files" if files => (0, Format::GnomeFiles),
                "text/uri-list" if files => (1, Format::UriList),
                "image/png" => (3, Format::Inline(Inline::Image)),
                "image/jpeg" => (4, Format::Inline(Inline::Image)),
                "image/webp" => (5, Format::Inline(Inline::Image)),
                "image/gif" => (6, Format::Inline(Inline::Image)),
                "text/plain" | "utf8_string" if allow_text => {
                    let utf8 = parts
                        .filter_map(|p| p.split_once('='))
                        .filter(|(k, _)| k.trim().eq_ignore_ascii_case("charset"))
                        .all(|(_, v)| {
                            matches!(
                                v.trim().trim_matches('"').to_ascii_lowercase().as_str(),
                                "utf-8" | "utf8" | "us-ascii"
                            )
                        });
                    if !utf8 {
                        return None;
                    }
                    (7, Format::Inline(Inline::Text))
                }
                mime if files => {
                    let extension = file_extension(mime)?;
                    let rank = if mime.starts_with("video/") || mime.starts_with("audio/") {
                        2
                    } else {
                        8
                    };
                    (rank, Format::File(extension))
                }
                _ => return None,
            };
            Some((rank, raw.as_str(), format))
        })
        .min_by_key(|(rank, _, _)| *rank)
        .map(|(_, raw, format)| (raw, format))
}

impl Clipboard {
    /// Capture the primary pipe at keypress. Keep the identity of the same offer
    /// for URI fallback, but do not ask its owner to write a second payload yet.
    pub fn capture(root: Option<PathBuf>, allow_text: bool) -> std::io::Result<Self> {
        use winit::platform::wayland::clipboard_offer;
        let selection = clipboard_offer().and_then(|offer| {
            let (mime, format) = preferred(offer.mime_types(), root.is_some(), allow_text)?;
            let mime = mime.to_owned();
            Some((offer, mime, format))
        });
        let Some((offer, mime, format)) = selection else {
            return Ok(Self {
                attachment: false,
                can_insert_text: allow_text,
                transfer: tokio::spawn(async { Ok(Input::Empty) }),
            });
        };
        let primary_fd = offer.receive(&mime)?;
        let fallback = if format == Format::UriList {
            preferred(offer.mime_types(), false, allow_text).map(|(mime, format)| {
                let Format::Inline(kind) = format else {
                    unreachable!("inline selection")
                };
                (mime.to_owned(), kind)
            })
        } else {
            None
        };
        let can_insert_text = format == Format::Inline(Inline::Text)
            || fallback
                .as_ref()
                .is_some_and(|(_, kind)| *kind == Inline::Text);
        let attachment = !can_insert_text;
        let transfer = tokio::spawn(async move {
            let pipe = tokio::net::unix::pipe::Receiver::from_owned_fd(primary_fd)?;
            receive(pipe, &mime, format, root, || {
                fallback
                    .map(|(mime, kind)| {
                        let fd = offer.receive(&mime)?;
                        Ok((kind, tokio::net::unix::pipe::Receiver::from_owned_fd(fd)?))
                    })
                    .transpose()
            })
            .await
        });
        Ok(Self {
            attachment,
            can_insert_text,
            transfer,
        })
    }

    pub async fn read_image_text(mut self) -> Result<Input<Arc<Vec<u8>>>> {
        Ok(match (&mut self.transfer).await?? {
            Input::Attachment(Payload::Image(bytes)) => Input::Attachment(bytes),
            Input::Text(text) => Input::Text(text),
            Input::Empty => Input::Empty,
            Input::Attachment(_) => unreachable!("file offers disabled for Notes"),
        })
    }
}

async fn bounded(reader: impl AsyncRead + Unpin, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(10),
        reader.take(limit as u64 + 1).read_to_end(&mut bytes),
    )
    .await??;
    ensure!(
        bytes.len() <= limit,
        "Clipboard exceeds the {limit} byte limit"
    );
    Ok(bytes)
}

fn inline(bytes: Vec<u8>, kind: Inline) -> Result<Input<Payload>> {
    Ok(match kind {
        Inline::Image => Input::Attachment(Payload::Image(Arc::new(bytes))),
        Inline::Text => Input::Text(
            String::from_utf8(bytes)?
                .replace("\r\n", "\n")
                .replace('\r', "\n"),
        ),
    })
}

async fn receive(
    mut pipe: impl AsyncRead + Unpin,
    mime: &str,
    format: Format,
    root: Option<PathBuf>,
    fallback: impl FnOnce() -> Result<Option<(Inline, tokio::net::unix::pipe::Receiver)>>,
) -> Result<Input<Payload>> {
    let extension = match format {
        Format::UriList | Format::GnomeFiles => {
            let bytes = bounded(pipe, 1024 * 1024).await?;
            let entries = if format == Format::GnomeFiles {
                bytes
                    .strip_prefix(b"copy\n")
                    .or_else(|| bytes.strip_prefix(b"cut\n"))
                    .context("Invalid copied-file list")?
            } else {
                &bytes
            };
            let paths = winit::platform::wayland::local_file_paths(entries)
                .map_err(anyhow::Error::from)
                .and_then(|paths| {
                    ensure!(!paths.is_empty(), "No local files on the clipboard");
                    Ok(paths)
                });
            return match paths {
                Ok(paths) => Ok(Input::Attachment(Payload::Paths(paths))),
                Err(_) if let Some((kind, pipe)) = fallback()? => {
                    let bytes = bounded(pipe, MAX_BYTES).await?;
                    ensure!(
                        !bytes.is_empty(),
                        "Empty clipboard fallback; copy and paste again"
                    );
                    inline(bytes, kind)
                }
                Err(error) => Err(error),
            };
        }
        Format::Inline(kind) => return inline(bounded(pipe, MAX_BYTES).await?, kind),
        Format::File(extension) => extension,
    };
    let root = root.expect("file clipboard enabled");
    let (file, output) = tokio::task::spawn_blocking(move || -> Result<_> {
        let file = AttachedFile::stage(&root, Some(extension))?;
        let output = file.as_file().try_clone()?;
        Ok((file, output))
    })
    .await??;
    let mut output = tokio::fs::File::from_std(output);
    let mut buffer = vec![0; 64 * 1024];
    loop {
        // Bound stalls, not the total duration or size of a large video.
        let n = tokio::time::timeout(Duration::from_secs(10), pipe.read(&mut buffer)).await??;
        if n == 0 {
            break;
        }
        output.write_all(&buffer[..n]).await?;
    }
    output.flush().await?;
    let mime = mime.to_owned();
    let file = tokio::task::spawn_blocking(move || {
        AttachedFile::publish(file, "Clipboard attachment".into(), Some(mime))
    })
    .await??;
    Ok(Input::Attachment(Payload::File(file)))
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        self.transfer.abort();
    }
}

impl Source {
    pub async fn prepare(self, root: PathBuf) -> Result<Prepared> {
        let input = match self {
            Self::File(path) => Input::Attachment(
                tokio::task::spawn_blocking(move || {
                    ChatAttachment::import(&path, &root)
                        .with_context(|| format!("Cannot attach {}", path.display()))
                })
                .await??,
            ),
            Self::Clipboard(mut clipboard) => match (&mut clipboard.transfer).await?? {
                Input::Attachment(Payload::Paths(paths)) => return Ok(Prepared::Paths(paths)),
                Input::Attachment(Payload::Image(bytes)) => {
                    Input::Attachment(ChatAttachment::Image(
                        tokio::task::spawn_blocking(move || MediaStore::new(root).image(&bytes))
                            .await??,
                    ))
                }
                Input::Attachment(Payload::File(file)) => {
                    Input::Attachment(ChatAttachment::File(file))
                }
                Input::Text(text) => Input::Text(text),
                Input::Empty => Input::Empty,
            },
        };
        Ok(Prepared::Input(input))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn copied_files_take_precedence_over_their_text_or_thumbnail_alternatives() {
        let offers = ["text/plain", "image/png", "text/uri-list"].map(String::from);
        assert_eq!(
            preferred(&offers, true, true),
            Some(("text/uri-list", Format::UriList))
        );
        assert_eq!(
            preferred(&offers, false, true),
            Some(("image/png", Format::Inline(Inline::Image)))
        );
        let transfer = b"cut\nfile:///tmp/first%20clip.mp4\nfile:///tmp/second.pdf";
        let Input::Attachment(Payload::Paths(paths)) = receive(
            &transfer[..],
            "x-special/gnome-copied-files",
            Format::GnomeFiles,
            None,
            || panic!("unexpected fallback"),
        )
        .await
        .unwrap() else {
            panic!("expected local file list")
        };
        assert_eq!(
            paths,
            [
                PathBuf::from("/tmp/first clip.mp4"),
                PathBuf::from("/tmp/second.pdf")
            ]
        );
    }

    #[tokio::test]
    async fn nonlocal_uri_offer_uses_the_copied_text_without_opening_the_url() {
        for bytes in [
            b"https://example.org/".as_slice(),
            b"http://localhost/local-looking",
            b"",
            b"# comment\r\n",
        ] {
            let (mut writer, pipe) = tokio::net::unix::pipe::pipe().unwrap();
            writer
                .write_all(b"copied label\r\nsecond line")
                .await
                .unwrap();
            drop(writer);
            let Input::Text(text) = receive(bytes, "text/uri-list", Format::UriList, None, || {
                Ok(Some((Inline::Text, pipe)))
            })
            .await
            .unwrap() else {
                panic!("expected text")
            };
            assert_eq!(text, "copied label\nsecond line");
        }
    }

    #[test]
    fn private_offers_are_not_files_and_plain_text_parameters_are_respected() {
        let mut mimes = [
            "x-special/nautilus-clipboard",
            "chromium/x-web-custom-data",
            "text/x-moz-url-priv",
            "application/x-qt-token",
            "application/vnd.portal.filetransfer",
            "text/html",
            "text/plain; charset=iso-8859-1",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(preferred(&mimes, true, true), None);
        mimes.push("text/plain; Charset=\"UTF-8\"".into());
        assert_eq!(
            preferred(&mimes, true, true).unwrap().1,
            Format::Inline(Inline::Text)
        );
    }

    #[tokio::test]
    async fn raw_clipboard_media_streams_to_a_private_file_instead_of_becoming_text() {
        let dir = tempfile::tempdir().unwrap();
        let store = orbit_core::store::Store::open(dir.path().into()).unwrap();
        let data = [0xff, 0, 3, 0x80, 52].repeat(40_001);
        let offers = ["text/plain", "audio/x-wav; rate=44100"].map(String::from);
        let (mime, format) = preferred(&offers, true, true).unwrap();
        let Input::Attachment(Payload::File(file)) = receive(
            data.as_slice(),
            mime,
            format,
            Some(store.root().join("attachments")),
            || panic!("unexpected fallback"),
        )
        .await
        .unwrap() else {
            panic!("expected a file")
        };
        assert_eq!(file.mime.as_deref(), Some("audio/x-wav; rate=44100"));
        assert_eq!(file.snapshot.extension().unwrap(), "wav");
        assert_eq!(file.bytes, data.len() as u64);
        assert_eq!(std::fs::read(&file.snapshot).unwrap(), data);
        assert_eq!(
            file.snapshot.metadata().unwrap().permissions().mode() & 0o077,
            0
        );
    }
}
