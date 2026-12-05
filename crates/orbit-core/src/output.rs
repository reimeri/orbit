//! Lossless output: budgets limit inline text, never the captured data.
use anyhow::{Context, Result};
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
};

pub(crate) const DEFAULT_OUTPUT_TOKENS: usize = 10_000;

pub(crate) fn character_budget(tokens: usize) -> usize {
    tokens.min(100_000) * 4
}

pub(crate) fn preserve_default(text: &str) -> String {
    preserve_text(text, character_budget(DEFAULT_OUTPUT_TOKENS))
}

// Keep a possible token prefix for the next network chunk. Redact before
// bytes reach either the transcript or an oversized diagnostic's spool.
pub(crate) fn redact_prefix(
    bytes: &mut Vec<u8>,
    secrets: &[&[u8]],
    eof: bool,
    mut emit: impl FnMut(&[u8]),
) {
    let keep = if eof {
        0
    } else {
        secrets
            .iter()
            .map(|s| s.len())
            .max()
            .unwrap_or(0)
            .saturating_sub(1)
    };
    let end = bytes.len().saturating_sub(keep);
    let mut at = 0;
    let mut matches: Vec<_> = secrets
        .iter()
        .copied()
        .filter(|s| !s.is_empty())
        .map(|s| (s, memchr::memmem::find(bytes, s)))
        .collect();
    while at < end {
        let found = matches
            .iter()
            .filter_map(|(s, next)| next.map(|i| (i, s.len())))
            .min_by_key(|&(offset, len)| (offset, std::cmp::Reverse(len)));
        let Some((start, len)) = found.filter(|(start, _)| *start < end) else {
            emit(&bytes[at..end]);
            at = end;
            break;
        };
        emit(&bytes[at..start]);
        emit(b"[redacted]");
        at = start + len;
        for (secret, next) in &mut matches {
            if next.is_some_and(|i| i < at) {
                *next = memchr::memmem::find(&bytes[at..], secret).map(|i| at + i);
            }
        }
    }
    bytes.drain(..at);
}

struct Spill {
    file: File,
    path: PathBuf,
    bytes: u64,
}
impl Spill {
    fn new() -> Result<Self> {
        let path = PathBuf::from(format!("/tmp/orbit-output-{}", uuid::Uuid::new_v4()));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .with_context(|| format!("Could not create output file {}", path.display()))?;
        Ok(Self {
            file,
            path,
            bytes: 0,
        })
    }
    fn notice(&self) -> String {
        format!(
            "Output saved in full to a temporary file ({} bytes).\nPath: {}\nRead or search this file with shell commands to retrieve the content you need.",
            self.bytes,
            self.path.display()
        )
    }
}

#[derive(Default)]
pub(crate) struct OutputBuffer {
    pending: Vec<u8>,
    spill: Option<Spill>,
    // Keep unwritten bytes in memory on failure and retry when the caller reads.
    spill_failed: bool,
}
impl OutputBuffer {
    pub(crate) fn is_empty(&self) -> bool {
        self.pending.is_empty() && self.spill.is_none()
    }

    /// Whether appending would write to the spool file (blocking disk I/O).
    pub(crate) fn would_spill(&self, incoming: usize, memory_limit: usize) -> bool {
        !self.spill_failed && self.pending.len() + incoming > memory_limit
    }

    pub(crate) fn append(&mut self, bytes: &[u8], memory_limit: usize) {
        // Batch subsequent writes too; a poll flushes any remaining tail before
        // publishing the spool, even when the tail is smaller than the limit.
        let flush = self.would_spill(bytes.len(), memory_limit);
        self.pending.extend_from_slice(bytes);
        if flush && self.flush().is_err() {
            self.spill_failed = true;
        }
    }

    fn flush(&mut self) -> Result<()> {
        if self.spill.is_none() {
            self.spill = Some(Spill::new()?);
        }
        let spill = self.spill.as_mut().expect("created spill file");
        let mut written = 0;
        let result = (|| -> io::Result<()> {
            while written < self.pending.len() {
                match spill.file.write(&self.pending[written..]) {
                    Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                    Ok(n) => {
                        written += n;
                        spill.bytes += n as u64;
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => return Err(error),
                }
            }
            Ok(())
        })();
        // Even a partial write is accounted for exactly; retries never duplicate bytes.
        self.pending.drain(..written);
        result.with_context(|| {
            format!("Could not save complete output to {}", spill.path.display())
        })?;
        self.spill_failed = false;
        Ok(())
    }

    /// A completed request cannot be polled again. Even if the spool fails
    /// mid-write, expose the saved prefix and all remaining bytes in order.
    pub(crate) fn finish_diagnostic(mut self) -> String {
        match self.read(0) {
            Ok(notice) => notice,
            Err(error) => {
                let prefix = self.spill.as_ref().map(Spill::notice);
                format!(
                    "Could not finish saving diagnostics: {error:#}. {}Remaining bytes:\n{}",
                    prefix.map(|p| p + "\n").unwrap_or_default(),
                    preserve_bytes(&self.pending, usize::MAX)
                )
            }
        }
    }
    /// Consume only after successful preservation. A returned file is a closed,
    /// immutable snapshot of this read, not a live log. Files are left to the OS.
    pub(crate) fn read(&mut self, characters: usize) -> Result<String> {
        let result = self.prepare_read(characters)?;
        *self = Self::default();
        Ok(result)
    }
    /// Prepare without consuming: ordered multimodal batches commit all buffers together.
    pub(crate) fn prepare_read(&mut self, characters: usize) -> Result<String> {
        let inline = if self.spill.is_some() || self.spill_failed {
            None
        } else {
            std::str::from_utf8(&self.pending)
                .ok()
                .filter(|text| text.chars().count() <= characters)
        };
        Ok(match inline {
            Some(text) => text.to_owned(),
            None => {
                self.flush().context("Output is retained for retry. Check /tmp disk space and permissions, then poll again; do not rerun the command")?;
                self.spill.as_ref().expect("flushed spill file").notice()
            }
        })
    }
}

/// Already-materialized diagnostics/summaries cannot be polled again. If saving
/// fails, return all their text inline with an explicit warning, never a fragment.
pub(crate) fn preserve_text(text: &str, characters: usize) -> String {
    preserve_bytes(text.as_bytes(), characters)
}

pub(crate) fn preserve_bytes(bytes: &[u8], characters: usize) -> String {
    if bytes.len() <= characters.saturating_mul(4)
        && let Ok(text) = std::str::from_utf8(bytes)
        && text.chars().count() <= characters
    {
        return text.to_owned();
    }
    let saved = (|| -> Result<String> {
        let mut spill = Spill::new()?;
        let mut written = 0;
        while written < bytes.len() {
            match spill.file.write(&bytes[written..]) {
                Ok(0) => return Err(io::Error::from(io::ErrorKind::WriteZero).into()),
                Ok(n) => {
                    written += n;
                    spill.bytes += n as u64;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.into()),
            }
        }
        Ok(spill.notice())
    })();
    match saved {
        Ok(result) => result,
        Err(error) => {
            let complete = match std::str::from_utf8(bytes) {
                Ok(text) => text.to_owned(),
                Err(_) => {
                    use std::fmt::Write;
                    let mut hex = String::from("Complete raw bytes in hexadecimal:\n");
                    for byte in bytes {
                        write!(&mut hex, "{byte:02x}").expect("write to String");
                    }
                    hex
                }
            };
            format!(
                "[Could not preserve oversized data in /tmp: {error:#}. Returning the complete data inline.]\n{complete}"
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::saved_output;

    #[test]
    fn diagnostics_redact_split_and_overlapping_secrets_without_changing_other_bytes() {
        let secrets: &[&[u8]] = &[b"key", b"key-long"];
        let mut tail = Vec::new();
        let mut output = Vec::new();
        for chunk in [b"\xffke".as_slice(), b"y-lo", b"ng:ke", b"y!"] {
            tail.extend_from_slice(chunk);
            redact_prefix(&mut tail, secrets, false, |part| {
                output.extend_from_slice(part)
            });
        }
        redact_prefix(&mut tail, secrets, true, |part| {
            output.extend_from_slice(part)
        });
        assert_eq!(output, b"\xff[redacted]:[redacted]!");
    }
    #[test]
    fn budgets_preserve_unicode_boundaries_and_zero_budget_output() {
        let text = "first λ\nimportant middle 界\nlast";
        let characters = text.chars().count();
        assert_eq!(preserve_text(text, characters), text);
        for budget in [0, characters - 1] {
            let notice = preserve_text(text, budget);
            assert_eq!(saved_output(&notice), text.as_bytes());
            assert!(!notice.contains("important middle"));
        }
        assert_eq!(preserve_text("", 0), "");
        assert!(character_budget(usize::MAX) >= character_budget(DEFAULT_OUTPUT_TOKENS));
    }

    #[test]
    fn streamed_spills_are_complete_immutable_and_consume_only_new_bytes() {
        let mut buffer = OutputBuffer::default();
        // The last chunk stays buffered after earlier batches have spilled.
        let bytes: Vec<_> = (0..937)
            .map(|i| b"abcdefghijklmnopqrstuvwxyz0123456789"[(i * 17 + i / 29) % 36])
            .collect();
        for chunk in bytes.chunks(193) {
            buffer.append(chunk, 256);
        }
        let notice = buffer.read(usize::MAX).unwrap();
        assert_eq!(saved_output(&notice), bytes);
        buffer.append(b"new bytes", 1024);
        assert_eq!(buffer.read(100).unwrap(), "new bytes");
        assert_eq!(buffer.read(0).unwrap(), "");
        drop(buffer);
        assert_eq!(saved_output(&notice), bytes);

        // Even tiny non-UTF-8 output must not be decoded with replacement chars.
        let mut binary = OutputBuffer::default();
        binary.append(b"before\xffafter", 1024);
        assert_eq!(saved_output(&binary.read(100).unwrap()), b"before\xffafter");
    }

    #[test]
    fn failed_spill_keeps_unwritten_bytes_and_can_be_retried() {
        let mut buffer = OutputBuffer {
            spill: Some(Spill {
                file: OpenOptions::new().write(true).open("/dev/full").unwrap(),
                path: PathBuf::from("/dev/full"),
                bytes: 0,
            }),
            ..Default::default()
        };
        buffer.append(b"before", 0);
        buffer.append(b"\xffafter", 0);
        assert!(buffer.read(100).is_err());
        buffer.spill = Some(Spill::new().unwrap());
        assert_eq!(saved_output(&buffer.read(100).unwrap()), b"before\xffafter");
        assert_eq!(buffer.read(100).unwrap(), "");
    }
}
