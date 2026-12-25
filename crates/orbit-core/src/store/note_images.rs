use super::*;
use image::ImageFormat;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct NoteImage {
    dir: PathBuf,
    format: ImageFormat,
}

pub struct PublishedImage {
    pub image: NoteImage,
    pub preview: image::RgbaImage,
    pub synced: std::io::Result<()>,
}

impl NoteImage {
    pub fn warning_dismissed(&self) -> bool {
        self.dir.join(".warning-dismissed").is_file()
    }

    pub fn dismiss_warning(&self) -> Result<()> {
        atomic_write(&self.dir.join(".warning-dismissed"), b"")
            .with_context(|| format!("Save image warning dismissal in {}", self.dir.display()))
    }

    pub fn thumbnail(&self) -> PathBuf {
        self.dir.join("preview.png")
    }

    pub fn original_path(&self) -> PathBuf {
        self.dir.join("original")
    }

    pub fn original(&self) -> Result<(&'static str, File)> {
        let path = self.original_path();
        Ok((
            self.format.to_mime_type(),
            crate::open_regular(&path).with_context(|| format!("Open {}", path.display()))?,
        ))
    }

    pub fn delete(&self) -> Result<()> {
        remove_note_image_dir(&self.dir)
            .with_context(|| format!("Delete note image {}", self.dir.display()))
    }
}

pub(crate) fn remove_note_image_dir(path: &Path) -> Result<()> {
    crate::media::remove(path)?;
    match File::open(path.parent().expect("note image directory")) {
        Ok(dir) => dir.sync_all().context("Sync note image deletion"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

impl Store {
    pub(crate) fn note_image_dir(&self, project: &Path) -> PathBuf {
        self.root.join("note-images").join(format!(
            "{:x}",
            Sha256::digest(project.as_os_str().as_bytes())
        ))
    }

    pub fn note_images(&self, project: &Path) -> Result<Vec<NoteImage>> {
        let root = self.note_image_dir(project);
        let context = || format!("Read note images in {}", root.display());
        let entries = match fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e).with_context(context),
        };
        let mut images = Vec::new();
        for entry in entries {
            let entry = entry.with_context(context)?;
            let dir = entry.path();
            let Some((stamp, uuid)) = dir
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| s.split_once('-'))
            else {
                continue;
            };
            if stamp.len() != 32
                || u128::from_str_radix(stamp, 16).is_err()
                || Uuid::parse_str(uuid).is_err()
                || !entry.file_type().with_context(context)?.is_dir()
            {
                continue;
            }
            let Some(
                format @ (ImageFormat::Png
                | ImageFormat::Jpeg
                | ImageFormat::WebP
                | ImageFormat::Gif),
            ) = dir.extension().and_then(ImageFormat::from_extension)
            else {
                continue;
            };
            images.push(NoteImage { dir, format });
        }
        images.sort_by(|a, b| a.dir.cmp(&b.dir));
        Ok(images)
    }

    pub fn paste_note_image(&self, project: &Path, original: &[u8]) -> Result<PublishedImage> {
        let (preview, format) = {
            let _decoder = crate::media::DECODER.lock().expect("image decoder lock");
            let (decoded, format) = crate::media::validated_image(original)?;
            (decoded.thumbnail(160, 120), format)
        };
        let root = self.note_image_dir(project);
        for dir in [root.parent().expect("image store"), &root] {
            match fs::create_dir(dir) {
                Ok(()) => File::open(dir.parent().expect("storage parent"))?.sync_all()?,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        let stage = tempfile::Builder::new()
            .prefix(".paste-")
            .tempdir_in(&root)?;

        let mut png = std::io::Cursor::new(Vec::new());
        preview.write_to(&mut png, ImageFormat::Png)?;
        for (name, bytes) in [("original", original), ("preview.png", png.get_ref())] {
            let mut file = File::options()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(stage.path().join(name))?;
            file.write_all(bytes)?;
            file.sync_all()?;
        }
        File::open(stage.path())?.sync_all()?;
        let parent = File::open(&root)?;
        let time = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let dir = root.join(format!(
            "{time:032x}-{}.{}",
            id(),
            format.extensions_str()[0]
        ));
        fs::rename(stage.path(), &dir)?;
        let _ = stage.keep();
        Ok(PublishedImage {
            image: NoteImage { dir, format },
            preview: preview.into_rgba8(),
            synced: parent.sync_all(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_copies_survive_restart_and_delete_leaves_no_image_files() -> Result<()> {
        let root = tempfile::tempdir()?;
        let project = Path::new("/project");
        let original = crate::media::tests::png();
        let store = Store::open(root.path().into())?;
        let PublishedImage {
            image: first,
            synced,
            ..
        } = store.paste_note_image(project, &original)?;
        synced?;
        let PublishedImage {
            image: second,
            synced,
            ..
        } = store.paste_note_image(project, &original)?;
        synced?;
        assert_ne!(first, second);
        drop(store);
        let store = Store::open(root.path().into())?;
        assert_eq!(store.note_images(project)?, [first.clone(), second.clone()]);
        assert!(store.note_images(Path::new("/another/project"))?.is_empty());
        assert!(first.thumbnail().is_file());
        first.delete()?;
        assert_eq!(store.note_images(project)?, std::slice::from_ref(&second));
        let (mime, mut file) = second.original()?;
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut file, &mut bytes)?;
        assert_eq!(mime, "image/png");
        assert_eq!(bytes, original);
        drop(file);
        second.delete()?;
        assert!(store.note_images(project)?.is_empty());
        Ok(())
    }

    #[test]
    fn supported_formats_roundtrip_through_note_images() -> Result<()> {
        let root = tempfile::tempdir()?;
        let store = Store::open(root.path().into())?;
        let project = Path::new("/p");
        let pixels = image::DynamicImage::new_rgb8(7, 3);
        let mut saved = Vec::new();
        for (format, mime) in [
            (ImageFormat::Jpeg, "image/jpeg"),
            (ImageFormat::WebP, "image/webp"),
            (ImageFormat::Gif, "image/gif"),
        ] {
            let mut encoded = std::io::Cursor::new(Vec::new());
            pixels.write_to(&mut encoded, format)?;
            let PublishedImage { image, synced, .. } =
                store.paste_note_image(project, encoded.get_ref())?;
            synced?;
            assert_eq!(fs::read(image.original_path())?, encoded.into_inner());
            assert_eq!(image.original()?.0, mime);
            assert!(image.thumbnail().is_file());
            saved.push(image);
        }
        let listed = store.note_images(project)?;
        assert_eq!(listed.len(), saved.len());
        for image in &saved {
            assert!(listed.contains(image));
        }
        Ok(())
    }
}
