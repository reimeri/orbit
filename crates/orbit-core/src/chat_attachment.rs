//! An imported chat attachment is either a model-visible image or a local file reference.
use crate::media::{MAX_BYTES, Media, MediaStore};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt},
    },
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChatAttachment {
    Image(Media),
    File(AttachedFile),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AttachedFile {
    pub name: String,
    pub snapshot: PathBuf,
    pub bytes: u64,
    pub mime: Option<String>,
}

impl ChatAttachment {
    pub fn image(&self) -> Option<&Media> {
        match self {
            Self::Image(image) => Some(image),
            Self::File(_) => None,
        }
    }

    pub fn import(path: &Path, root: &Path) -> Result<Self> {
        let mut reader = BufReader::new(crate::open_regular(path)?);
        let before = reader.get_ref().metadata()?;
        let extension = path.extension().and_then(|ext| ext.to_str());
        let image = image::guess_format(reader.fill_buf()?)
            .ok()
            .or_else(|| extension.and_then(image::ImageFormat::from_extension));
        if matches!(
            image,
            Some(
                image::ImageFormat::Png
                    | image::ImageFormat::Jpeg
                    | image::ImageFormat::WebP
                    | image::ImageFormat::Gif
            )
        ) {
            let mut bytes = Vec::new();
            reader
                .by_ref()
                .take(MAX_BYTES as u64 + 1)
                .read_to_end(&mut bytes)?;
            ensure!(bytes.len() <= MAX_BYTES, "Image exceeds {MAX_BYTES} bytes");
            verify_copy(&before, reader.get_ref(), bytes.len() as u64)?;
            Ok(Self::Image(MediaStore::new(root.into()).image(&bytes)?))
        } else {
            let mut file = AttachedFile::stage(root, extension)?;
            let bytes = std::io::copy(&mut reader, &mut file)?;
            verify_copy(&before, reader.get_ref(), bytes)?;
            let basename = path.file_name().context("Missing filename")?;
            let name = basename
                .to_str()
                .map(str::to_owned)
                .unwrap_or_else(|| crate::file_tags::escaped_path_bytes(basename.as_bytes()));
            Ok(Self::File(AttachedFile::publish(file, name, None)?))
        }
    }
}

/// Check the open descriptor, not the pathname (which could now point elsewhere).
fn verify_copy(before: &fs::Metadata, source: &File, copied: u64) -> Result<()> {
    let after = source.metadata()?;
    ensure!(
        copied == before.len()
            && copied == after.len()
            && before.modified()? == after.modified()?
            && (before.ctime(), before.ctime_nsec()) == (after.ctime(), after.ctime_nsec()),
        "File changed during import; retry when it stops changing"
    );
    Ok(())
}

impl AttachedFile {
    /// Called under the store's exclusive instance lock, before workers can stage files.
    pub(crate) fn initialize(root: &Path) -> Result<()> {
        for directory in [root, root.join("files").as_path()] {
            match fs::DirBuilder::new().mode(0o700).create(directory) {
                Ok(()) => {
                    let parent = directory.parent().expect("store directory");
                    if let Err(error) = File::open(parent).and_then(|d| d.sync_all()) {
                        // An initialization retry must not mistake this newly created,
                        // unsynced directory for an existing durable entry.
                        fs::remove_dir(directory).with_context(|| {
                            format!(
                                "Sync failed ({error}); could not roll back empty {}",
                                directory.display()
                            )
                        })?;
                        return Err(error.into());
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    /// Stage inside the initialized store, on the same filesystem as the final snapshot.
    pub fn stage(root: &Path, extension: Option<&str>) -> Result<NamedTempFile> {
        let suffix = extension
            .filter(|s| {
                !s.is_empty() && s.len() <= 16 && s.bytes().all(|b| b.is_ascii_alphanumeric())
            })
            .map(|s| format!(".{s}"));
        Ok(tempfile::Builder::new()
            .prefix("attachment-")
            .suffix(suffix.as_deref().unwrap_or(""))
            .tempfile_in(root.join("files"))?)
    }

    pub fn publish(file: NamedTempFile, name: String, mime: Option<String>) -> Result<Self> {
        let bytes = file.as_file().metadata()?.len();
        file.as_file().sync_all()?;
        let dir = File::open(file.path().parent().expect("attachment directory"))?;
        let (_, snapshot) = file.keep()?;
        dir.sync_all()?;
        Ok(Self {
            name,
            snapshot,
            bytes,
            mime,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        ffi::OsStr,
        time::{Duration, SystemTime},
    };

    #[test]
    fn imports_images_by_contents_and_preserves_non_utf8_file_names() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("attachments");
        AttachedFile::initialize(&root)?;
        let path = dir.path().join("extensionless");
        image::GrayImage::new(4, 3).save_with_format(&path, image::ImageFormat::Png)?;
        let ChatAttachment::Image(image) = ChatAttachment::import(&path, &root)? else {
            panic!("expected image")
        };
        assert_eq!((image.width, image.height), (4, 3));

        let path = dir.path().join(OsStr::from_bytes(b"clip \xff.mp4"));
        fs::write(&path, [0xff, 0, 3])?;
        let ChatAttachment::File(file) = ChatAttachment::import(&path, &root)? else {
            panic!("expected local file")
        };
        assert_eq!(file.name, r"clip \xff.mp4");
        assert_eq!(fs::read(file.snapshot)?, [0xff, 0, 3]);
        Ok(())
    }

    #[test]
    fn special_files_are_not_opened_as_streams() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let fifo = dir.path().join("pipe");
        nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRUSR)?;
        for path in [dir.path(), fifo.as_path()] {
            let error = ChatAttachment::import(path, dir.path()).unwrap_err();
            assert!(error.to_string().contains("not a regular file"));
        }
        Ok(())
    }

    #[test]
    fn snapshot_rejects_short_reads_and_edits_even_without_growth() -> Result<()> {
        let source = tempfile::tempfile()?;
        source.set_len(11)?;
        let before = source.metadata()?;
        assert!(verify_copy(&before, &source, 10).is_err());
        source.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(30))?;
        assert!(verify_copy(&before, &source, 11).is_err());
        Ok(())
    }
}
