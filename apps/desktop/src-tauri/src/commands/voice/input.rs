//! Own CPAL on one worker. The real-time callback only downmixes into bounded
//! preallocated memory. Stop the device before resampling or starting ASR.
use super::{Finish, Result};
use crate::asr::{AsrError, AsrErrorCode};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use dawnsight_media::alhazen_audio::{encode_wav_pcm16_mono, resample_mono};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

const RATE: u32 = 16_000;
const MAX_SECONDS: usize = 60;
const MIN_FRAMES: usize = RATE as usize / 4;
const MAX_FRAMES: usize = RATE as usize * MAX_SECONDS;

/// Only the exact canonical format produced by the recorder is accepted on
/// the way back into the chat command. Disallow metadata or trailing chunks.
pub(crate) fn validate_wav(wav: &[u8]) -> bool {
    const HEADER: usize = 44;
    let size = wav.len();
    if !(HEADER + MIN_FRAMES * 2..=HEADER + MAX_FRAMES * 2).contains(&size)
        || !size.is_multiple_of(2)
    {
        return false;
    }
    let Ok(header) = encode_wav_pcm16_mono(&[], RATE) else {
        return false;
    };
    wav[..4] == header[..4]
        && wav[4..8] == ((size - 8) as u32).to_le_bytes()
        && wav[8..40] == header[8..40]
        && wav[40..44] == ((size - HEADER) as u32).to_le_bytes()
}

fn unavailable(error: cpal::Error) -> AsrError {
    tracing::warn!(%error, "could not open microphone");
    AsrError::new(
        AsrErrorCode::ExtractFailed,
        "无法使用麦克风，请检查系统录音权限和输入设备",
        Some(error.to_string()),
    )
}

struct Buffer {
    samples: Mutex<Vec<f32>>,
    channels: usize,
    rate: u32,
    failed: AtomicBool,
}

impl Buffer {
    fn new(config: &cpal::StreamConfig) -> Result<Self> {
        if !(8_000..=192_000).contains(&config.sample_rate) || !(1..=32).contains(&config.channels)
        {
            return Err(AsrError::invalid("暂不支持这个录音格式，请更换输入设备"));
        }
        Ok(Self {
            samples: Mutex::new(Vec::with_capacity(
                config.sample_rate as usize * MAX_SECONDS,
            )),
            channels: config.channels as usize,
            rate: config.sample_rate,
            failed: AtomicBool::new(false),
        })
    }

    fn append<T: Sample>(&self, raw: &[T])
    where
        f32: FromSample<T>,
    {
        // Never block the audio thread, allocate, or exceed the sample budget.
        let Ok(mut samples) = self.samples.try_lock() else {
            return;
        };
        let remaining = self.rate as usize * MAX_SECONDS - samples.len();
        for frame in raw.chunks_exact(self.channels).take(remaining) {
            let value =
                frame.iter().map(|&s| f32::from_sample(s)).sum::<f32>() / self.channels as f32;
            samples.push(if value.is_finite() {
                value.clamp(-1.0, 1.0)
            } else {
                0.0
            });
        }
    }

    fn build<T: SizedSample>(
        self: &Arc<Self>,
        device: &cpal::Device,
        config: cpal::StreamConfig,
    ) -> std::result::Result<cpal::Stream, cpal::Error>
    where
        f32: FromSample<T>,
    {
        let data = self.clone();
        let errors = self.clone();
        device.build_input_stream(
            config,
            move |chunk: &[T], _| data.append(chunk),
            move |error| {
                if !matches!(
                    error.kind(),
                    cpal::ErrorKind::RealtimeDenied | cpal::ErrorKind::Xrun
                ) {
                    errors.failed.store(true, Ordering::Release);
                }
            },
            Some(Duration::from_secs(5)),
        )
    }

    fn wav(&self) -> Result<Vec<u8>> {
        if self.failed.load(Ordering::Acquire) {
            return Err(AsrError::invalid("录音中断，请检查输入设备后重试"));
        }
        let raw = std::mem::take(&mut *self.samples.lock().map_err(|_| AsrError::internal(None))?);
        let samples = resample_mono(&raw, self.rate, RATE);
        if samples.len() < MIN_FRAMES {
            return Err(AsrError::invalid("录音过短，请重新录制"));
        }
        if !samples.iter().any(|sample| sample.abs() > 1.0 / 32767.0) {
            return Err(AsrError::invalid("没有录到声音，请检查麦克风后重试"));
        }
        encode_wav_pcm16_mono(&samples, RATE).map_err(|e| AsrError::internal(e.details.as_deref()))
    }
}

pub(super) struct Microphone {
    stream: cpal::Stream,
    buffer: Arc<Buffer>,
}

impl Microphone {
    pub(super) fn open(cancelled: &AtomicBool) -> Result<Self> {
        if cancelled.load(Ordering::Acquire) {
            return Err(AsrError::cancelled());
        }
        let device = cpal::default_host()
            .default_input_device()
            .ok_or_else(|| AsrError::invalid("未找到麦克风，请检查系统录音权限和默认输入设备"))?;
        let supported = device.default_input_config().map_err(unavailable)?;
        let config = supported.config();
        let buffer = Arc::new(Buffer::new(&config)?);
        let stream = match supported.sample_format() {
            SampleFormat::F32 => buffer.build::<f32>(&device, config),
            SampleFormat::F64 => buffer.build::<f64>(&device, config),
            SampleFormat::I8 => buffer.build::<i8>(&device, config),
            SampleFormat::I16 => buffer.build::<i16>(&device, config),
            SampleFormat::I24 => buffer.build::<cpal::I24>(&device, config),
            SampleFormat::I32 => buffer.build::<i32>(&device, config),
            SampleFormat::I64 => buffer.build::<i64>(&device, config),
            SampleFormat::U8 => buffer.build::<u8>(&device, config),
            SampleFormat::U16 => buffer.build::<u16>(&device, config),
            SampleFormat::U24 => buffer.build::<cpal::U24>(&device, config),
            SampleFormat::U32 => buffer.build::<u32>(&device, config),
            SampleFormat::U64 => buffer.build::<u64>(&device, config),
            _ => return Err(AsrError::invalid("暂不支持这个录音格式，请更换输入设备")),
        }
        .map_err(unavailable)?;
        if cancelled.load(Ordering::Acquire) {
            return Err(AsrError::cancelled());
        }
        stream.play().map_err(unavailable)?;
        Ok(Self { stream, buffer })
    }

    pub(super) fn record(self, rx: &mpsc::Receiver<Finish>) -> Option<(Finish, Result<Vec<u8>>)> {
        let deadline = Instant::now() + Duration::from_secs(MAX_SECONDS as u64);
        let mut request = None;
        while !self.buffer.failed.load(Ordering::Acquire) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match rx.recv_timeout(remaining.min(Duration::from_millis(100))) {
                Ok(finish) => {
                    request = Some(finish);
                    break;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            }
        }
        drop(self.stream);
        // UI timers may be throttled while the window is in the background.
        // Hold the bounded clip briefly without keeping the device open.
        let finish = request.or_else(|| rx.recv_timeout(Duration::from_secs(15)).ok())?;
        Some((finish, self.buffer.wav()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer(rate: u32, channels: u16) -> Result<Buffer> {
        Buffer::new(&cpal::StreamConfig {
            sample_rate: rate,
            channels,
            buffer_size: cpal::BufferSize::Default,
        })
    }

    #[test]
    fn stereo_input_becomes_bounded_mono_pcm_and_checks_exact_header() {
        let input = buffer(48_000, 2).unwrap();
        input.append(&[16_384i16, 0].repeat(12_000));
        let wav = input.wav().unwrap();
        assert!(validate_wav(&wav));
        assert_eq!(wav.len(), 44 + 8_000);
        assert_eq!(&wav[44..46], &8192i16.to_le_bytes());
        for offset in [0, 4, 8, 16, 20, 22, 24, 28, 32, 34, 36, 40] {
            let mut invalid = wav.clone();
            invalid[offset] ^= 1;
            assert!(!validate_wav(&invalid));
        }
        assert!(!validate_wav(&wav[..43]));
        assert!(!validate_wav(&wav[..wav.len() - 1]));
        assert!(!validate_wav(
            &encode_wav_pcm16_mono(&[0.1; 4000], 44_100).unwrap()
        ));
        assert!(!validate_wav(
            &encode_wav_pcm16_mono(&vec![0.1; MAX_FRAMES + 1], RATE).unwrap()
        ));
    }

    #[test]
    fn full_buffer_does_not_grow_and_silent_or_interrupted_input_is_rejected() {
        let input = buffer(8_000, 1).unwrap();
        input.append(&vec![255u8; MAX_SECONDS * 8_000 + 5]);
        input.append(&[128u8; 1000]);
        let wav = input.wav().unwrap();
        assert_eq!(wav.len(), 44 + 2 * MAX_FRAMES);
        assert!(validate_wav(&wav));
        assert!(input.wav().is_err());
        let input = buffer(RATE, 1).unwrap();
        input.append(&[f32::NAN; 4000]);
        assert!(input.wav().is_err());
        input.append(&[0.4f32; 4000]);
        input.failed.store(true, Ordering::Release);
        assert!(input.wav().is_err());
        assert!(buffer(0, 1).is_err());
        assert!(buffer(RATE, 0).is_err());
    }
}
