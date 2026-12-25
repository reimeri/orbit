use super::executable;
use anyhow::{Context, Result, ensure};
use nix::{
    sys::signal::{Signal, kill},
    unistd::Pid,
};
use std::{
    io::Cursor,
    process::Stdio,
    sync::atomic::{AtomicU16, Ordering},
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command, sync::oneshot};

const RATE: u32 = 24_000;

pub struct Clip {
    pub wav: Vec<u8>,
    pub interruption: Option<anyhow::Error>,
}

#[derive(Default, Debug)]
pub struct Microphone {
    peak: AtomicU16,
}

impl Microphone {
    pub fn level(&self) -> f32 {
        (self.peak.load(Ordering::Relaxed) as f32 / 32768.).sqrt()
    }

    pub async fn record(&self, stop: oneshot::Receiver<()>) -> Result<Clip> {
        let mut pcm = Vec::new();
        let recording = self.capture(stop, &mut pcm).await;
        if pcm.len() < RATE as usize * 2 {
            recording?;
            anyhow::bail!(
                "Record at least one second of audio. Check your microphone and try again"
            );
        }
        let wav = tokio::task::spawn_blocking(move || encode_wav(&pcm)).await??;
        Ok(Clip {
            wav,
            interruption: recording.err(),
        })
    }

    async fn capture(&self, mut stop: oneshot::Receiver<()>, pcm: &mut Vec<u8>) -> Result<()> {
        let mut recorder = Command::new(executable("pw-record"))
            .args(["--raw", "--format=s16", "--channels=1", "--rate"])
            .arg(RATE.to_string())
            .arg("-")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("Cannot start pw-record. Install PipeWire tools and try again")?;
        let mut stdout = recorder.stdout.take().expect("piped microphone");
        let limit = tokio::time::sleep(Duration::from_secs(5 * 60));
        tokio::pin!(limit);
        let finished = loop {
            let start = pcm.len() / 2 * 2;
            let read = tokio::select! {
                result = &mut stop => break result,
                _ = &mut limit => anyhow::bail!("Recording stopped at five minutes"),
                result = tokio::time::timeout(Duration::from_secs(5), stdout.read_buf(pcm)) =>
                    result.context("No microphone input. Check your PipeWire input device")??,
            };
            ensure!(
                read != 0,
                "Microphone stopped unexpectedly. Check PipeWire and your input device"
            );
            self.peak.store(peak(&pcm[start..]), Ordering::Relaxed);
        };
        let pid = recorder.id().expect("running recorder");
        kill(Pid::from_raw(pid as i32), Signal::SIGTERM)?;
        tokio::time::timeout(Duration::from_secs(3), async {
            stdout.read_to_end(pcm).await?;
            recorder.wait().await
        })
        .await
        .context("Timed out stopping pw-record")??;
        ensure!(finished.is_ok(), "Recording was interrupted");
        Ok(())
    }
}

fn samples(pcm: &[u8]) -> impl Iterator<Item = i16> + '_ {
    pcm.as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(i16::from_le_bytes)
}

fn peak(pcm: &[u8]) -> u16 {
    samples(pcm).map(i16::unsigned_abs).max().unwrap_or(0)
}

fn encode_wav(pcm: &[u8]) -> Result<Vec<u8>> {
    let peak = peak(pcm);
    ensure!(
        peak > 0,
        "No sound recorded. Check that the microphone is not muted"
    );
    let gain = 0.9 * i16::MAX as f32 / peak as f32;
    let mut wav = Vec::with_capacity(pcm.len() + 44);
    let mut writer = hound::WavWriter::new(
        Cursor::new(&mut wav),
        hound::WavSpec {
            channels: 1,
            sample_rate: RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for sample in samples(pcm) {
        writer.write_sample((sample as f32 * gain).round() as i16)?;
    }
    writer.finalize()?;
    Ok(wav)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_preserves_signed_mono_samples_and_normalizes_the_loudest_peak() {
        let wav = encode_wav(&[0x00, 0x80, 0x00, 0x40, 0, 0]).unwrap();
        let reader = hound::WavReader::new(Cursor::new(wav)).unwrap();
        assert_eq!(reader.spec().sample_rate, 24_000);
        assert_eq!(reader.spec().channels, 1);
        assert_eq!(
            reader
                .into_samples::<i16>()
                .collect::<Result<Vec<_>, _>>()
                .unwrap(),
            [-29490, 14745, 0]
        );
        assert!(encode_wav(&[0; 8]).is_err());
    }
}
