//! Native Wayland image clipboard input. Snapshot the offer on paste; wait and decode off the UI and storage threads.
use anyhow::Context;
use orbit_core::media::{MAX_BYTES, Media, MediaStore};
use std::{path::PathBuf, sync::Arc, time::Duration};

#[derive(Clone, Debug)]
pub enum Input<I = Media> {
    Image(I),
    Text(String),
    Empty,
}

pub enum Source {
    File(PathBuf),
    Clipboard(Clipboard),
}

/// The MIME and transfer pipe are captured together at the keypress.
pub struct Clipboard {
    pub image: bool,
    transfer: tokio::task::JoinHandle<anyhow::Result<Input<Arc<Vec<u8>>>>>,
}

impl Clipboard {
    pub fn capture() -> std::io::Result<Self> {
        let offer = winit::platform::wayland::clipboard_offer()?;
        let image = offer
            .as_ref()
            .is_some_and(|(mime, _)| mime.starts_with("image/"));
        // Drain immediately, even if an earlier paste is still being applied.
        let transfer = tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let Some((_, fd)) = offer else {
                return Ok(Input::Empty);
            };
            let mut pipe =
                tokio::net::unix::pipe::Receiver::from_owned_fd(fd)?.take((MAX_BYTES + 1) as u64);
            let mut bytes = Vec::new();
            tokio::time::timeout(Duration::from_secs(10), pipe.read_to_end(&mut bytes)).await??;
            anyhow::ensure!(
                bytes.len() <= MAX_BYTES,
                "Clipboard exceeds the {MAX_BYTES} byte limit"
            );
            if image {
                Ok(Input::Image(Arc::new(bytes)))
            } else {
                Ok(Input::Text(
                    String::from_utf8(bytes)?
                        .replace("\r\n", "\n")
                        .replace('\r', "\n"),
                ))
            }
        });
        Ok(Self { image, transfer })
    }

    pub async fn read(mut self) -> anyhow::Result<Input<Arc<Vec<u8>>>> {
        (&mut self.transfer).await?
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        self.transfer.abort();
    }
}

impl Source {
    pub async fn prepare(self, root: PathBuf) -> anyhow::Result<Input> {
        let store = MediaStore::new(root);
        let image = match self {
            Self::File(path) => {
                tokio::task::spawn_blocking(move || {
                    store
                        .image(&orbit_core::media::read(&path)?)
                        .with_context(|| format!("Cannot attach {}", path.display()))
                })
                .await??
            }
            Self::Clipboard(clipboard) => match clipboard.read().await? {
                Input::Image(bytes) => {
                    tokio::task::spawn_blocking(move || store.image(&bytes)).await??
                }
                Input::Text(text) => return Ok(Input::Text(text)),
                Input::Empty => return Ok(Input::Empty),
            },
        };
        Ok(Input::Image(image))
    }
}
// Exercise the exact backend URI parser in the normal workspace test suite.
#[cfg(test)]
mod uri_list {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../.build-deps/winit/src/platform_impl/linux/wayland/data_device/uri_list.rs"
    ));
}
