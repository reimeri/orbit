//! Shared by the image viewer and file preview. Pin the displayed frame while
//! uploading just its successor; wake the UI only when a new frame is due.
use iced::{Task, widget::image};
use iced_runtime::image::{Allocation, allocate};
use std::{sync::Arc, time::Duration};
use tokio::time::Instant;

#[derive(Debug)]
pub struct Frame {
    pub delay: Duration,
    pub handle: image::Handle,
}

#[derive(Clone, Debug)]
pub struct Ready {
    pub allocation: Allocation,
    frames: Arc<[Frame]>,
    index: usize,
    since: Instant,
}

impl Ready {
    pub fn first(frames: Arc<[Frame]>) -> Task<Result<Self, String>> {
        Self::upload(frames, 0, Instant::now())
    }

    pub fn animated(&self) -> bool {
        self.frames.len() > 1
    }

    pub fn resume(&self) -> Task<Result<Self, String>> {
        self.next(Instant::now())
    }

    /// Check the timeline on delivery, not just when the upload completed.
    /// None means keep the old picture until the correct frame is drawable.
    pub fn present(
        mut self,
        current: Option<&Allocation>,
    ) -> (Option<Self>, Task<Result<Self, String>>) {
        let now = Instant::now();
        if let Some(current) = current {
            if now >= self.since + self.frames[self.index].delay {
                let cycle: Duration = self.frames.iter().map(|frame| frame.delay).sum();
                let lag = now - self.since;
                self.since = now - Duration::from_nanos((lag.as_nanos() % cycle.as_nanos()) as u64);
                let mut index = self.index;
                while self.since + self.frames[index].delay <= now {
                    self.since += self.frames[index].delay;
                    index = (index + 1) % self.frames.len();
                }
                if index != self.index {
                    if self.frames[index].handle.id() != current.handle().id() {
                        return (None, Self::upload(self.frames, index, now));
                    }
                    self.index = index;
                    self.allocation = current.clone();
                }
            }
        } else {
            // Start the first frame when the viewer actually opens.
            self.since = now;
        }
        let next = self.next(self.since);
        (Some(self), next)
    }

    fn next(&self, since: Instant) -> Task<Result<Self, String>> {
        let due = since + self.frames[self.index].delay;
        let index = (self.index + 1) % self.frames.len();
        Self::upload(self.frames.clone(), index, due)
    }

    fn upload(frames: Arc<[Frame]>, index: usize, due: Instant) -> Task<Result<Self, String>> {
        allocate(frames[index].handle.clone())
            .and_then(move |allocation| {
                // A late upload still gets its full delay. Otherwise keep the
                // original deadline so timer and UI jitter do not accumulate.
                let now = Instant::now();
                let ready = Self {
                    allocation,
                    frames: frames.clone(),
                    index,
                    since: due.max(now),
                };
                if due > now {
                    Task::perform(tokio::time::sleep_until(due), move |()| Ok(ready))
                } else {
                    Task::done(Ok(ready))
                }
            })
            .map_err(|error| error.to_string())
    }
}
