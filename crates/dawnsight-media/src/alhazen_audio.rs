//! Pure-Rust offline audio extraction, resampling, WAV encoding, silence detection,
//! and BS.1770/EBU R128 momentary loudness analysis powered by `alhazen-core`.
//!
//! Uses only permissively licensed pure-Rust / OS decoders (`ffmpeg-cli` is disabled),
//! eliminating external `ffmpeg` subprocesses for ASR, audio marks, and WAV clips.

use std::path::Path;
use std::time::Duration;

use alhazen_core::backend::Registry;
use alhazen_core::demux::{self, Demuxer, StreamKind};
use alhazen_core::source::FileSource;
use alhazen_core::{FfmpegConfig, Source};

use crate::audio_marks::{EnergyPeak, SilenceMark};
use crate::error::MediaError;

const MAX_AUDIO_SAMPLES: usize = 48_000 * 60 * 60 * 4; // safety cap (~4h @ 48kHz mono)

/// Decode one audio stream (0-based among audio streams) over an optional half-open
/// `[start_ms, end_ms)` range into mono `f32` samples in `[-1.0, 1.0]`.
pub fn decode_mono_f32(
    media_path: &Path,
    audio_track_index: u32,
    range_ms: Option<(u64, u64)>,
    target_rate: Option<u32>,
    cancelled: impl Fn() -> bool,
) -> Result<(Vec<f32>, u32), MediaError> {
    if cancelled() {
        return Err(MediaError::internal(Some("audio extraction cancelled")));
    }
    if !media_path.is_file() {
        return Err(MediaError::file_not_found(&media_path.to_string_lossy()));
    }
    if let Some((start, end)) = range_ms {
        if end <= start {
            return Err(MediaError::internal(Some("invalid audio range")));
        }
    }

    let mut source = FileSource::open(media_path).map_err(|error| {
        MediaError::internal(Some(&format!("alhazen open audio file: {error}")))
    })?;
    let format = demux::probe(&mut source)
        .map_err(|error| MediaError::internal(Some(&format!("alhazen probe audio: {error}"))))?
        .ok_or_else(|| MediaError::invalid_media(Some("unsupported audio container")))?;

    let registry = Registry::with_options(
        &FfmpegConfig {
            enabled: false,
            ..Default::default()
        },
        true,
    );
    let mut demuxer = registry
        .open_demuxer(
            &Source::File(media_path.to_path_buf()),
            format,
            Box::new(source),
            None,
        )
        .map_err(|error| MediaError::internal(Some(&format!("alhazen demux audio: {error}"))))?;

    let stream = demuxer
        .streams()
        .iter()
        .filter(|s| s.kind == StreamKind::Audio)
        .nth(audio_track_index as usize)
        .cloned()
        .ok_or_else(|| {
            MediaError::internal(Some(&format!(
                "audio stream index {audio_track_index} not found"
            )))
        })?;

    let mut decoder = registry
        .open_audio_decoder(&stream, None)
        .map_err(|error| MediaError::internal(Some(&format!("alhazen audio decoder: {error}"))))?;

    if let Some((start_ms, _)) = range_ms {
        if start_ms > 0 {
            let preroll_ms = stream.seek_preroll.as_millis() as u64;
            let seek_ms = start_ms.saturating_sub(preroll_ms).saturating_sub(200);
            if demuxer.seek(Duration::from_millis(seek_ms)).is_ok() {
                decoder.flush();
            }
        }
    }

    let mut src_rate = stream.sample_rate;
    let mut mono = Vec::<f32>::new();
    let mut next_pts_ns: Option<u128> = None;

    let range_ns = range_ms.map(|(a, b)| (u128::from(a) * 1_000_000, u128::from(b) * 1_000_000));
    let stop_after_ns = range_ns.map(|(_, end)| end.saturating_add(150_000_000));

    let push_buf = |buf: alhazen_core::decode::AudioBuffer,
                    src_rate: &mut u32,
                    mono: &mut Vec<f32>,
                    next_pts_ns: &mut Option<u128>|
     -> Result<bool, MediaError> {
        let rate = buf.rate.max(1);
        if *src_rate == 0 {
            *src_rate = rate;
        }
        let channels = usize::from(buf.channels.max(1));
        let frames = buf.samples.len() / channels;
        if frames == 0 {
            return Ok(false);
        }
        let buf_start_ns = if buf.pts.is_zero() {
            next_pts_ns.unwrap_or(0)
        } else {
            buf.pts.as_nanos()
        };
        let ns_per_frame = 1_000_000_000u128 / u128::from(rate);
        let buf_end_ns = buf_start_ns + frames as u128 * ns_per_frame;
        *next_pts_ns = Some(buf_end_ns);

        if let Some((start_ns, end_ns)) = range_ns {
            if buf_end_ns <= start_ns {
                return Ok(false);
            }
            if buf_start_ns >= end_ns {
                return Ok(true);
            }
            let first = if buf_start_ns < start_ns {
                ((start_ns - buf_start_ns) / ns_per_frame.max(1)) as usize
            } else {
                0
            }
            .min(frames);
            let last = if buf_end_ns > end_ns {
                ((end_ns - buf_start_ns).div_ceil(ns_per_frame.max(1))) as usize
            } else {
                frames
            }
            .min(frames);
            if first < last {
                mix_to_mono(
                    &buf.samples[first * channels..last * channels],
                    channels,
                    mono,
                )?;
            }
            return Ok(buf_end_ns >= end_ns);
        }

        mix_to_mono(&buf.samples[..frames * channels], channels, mono)?;
        Ok(false)
    };

    let mut reached_end = false;
    while !reached_end {
        if cancelled() {
            return Err(MediaError::internal(Some("audio extraction cancelled")));
        }
        let Some(packet) = next_stream_packet(demuxer.as_mut(), stream.id)? else {
            break;
        };
        if let Some(limit_ns) = stop_after_ns {
            if packet.pts.as_nanos() > limit_ns {
                break;
            }
        }
        decoder.send_packet(&packet).map_err(|error| {
            MediaError::internal(Some(&format!("alhazen decode audio: {error}")))
        })?;
        while let Some(buf) = decoder.receive_samples().map_err(|error| {
            MediaError::internal(Some(&format!("alhazen receive audio: {error}")))
        })? {
            if push_buf(buf, &mut src_rate, &mut mono, &mut next_pts_ns)? {
                reached_end = true;
                break;
            }
        }
    }

    if !reached_end {
        decoder.send_eof();
        while let Some(buf) = decoder
            .receive_samples()
            .map_err(|error| MediaError::internal(Some(&format!("alhazen flush audio: {error}"))))?
        {
            if push_buf(buf, &mut src_rate, &mut mono, &mut next_pts_ns)? {
                break;
            }
        }
    }

    if mono.is_empty() || src_rate == 0 {
        return Err(MediaError::internal(Some(
            "alhazen decoded zero audio samples",
        )));
    }

    let out_rate = target_rate.unwrap_or(src_rate);
    let samples = if out_rate != src_rate {
        resample_mono(&mono, src_rate, out_rate)
    } else {
        mono
    };

    // Enforce exact sample count cap for bounded windows so WAV length matches requested span.
    let samples = if let Some((start_ms, end_ms)) = range_ms {
        let max_len = ((end_ms - start_ms) as u128 * u128::from(out_rate) / 1000) as usize;
        if samples.len() > max_len && max_len > 0 {
            samples[..max_len].to_vec()
        } else {
            samples
        }
    } else {
        samples
    };

    Ok((samples, out_rate))
}

fn next_stream_packet(
    demuxer: &mut dyn Demuxer,
    stream_id: u32,
) -> Result<Option<demux::Packet>, MediaError> {
    #[cfg(alhazen_local_subtitles)]
    {
        demuxer
            .next_packet_for(stream_id)
            .map(|sample| sample.map(|timed| timed.packet))
            .map_err(|error| MediaError::internal(Some(&format!("alhazen read packet: {error}"))))
    }
    #[cfg(not(alhazen_local_subtitles))]
    {
        while let Some(packet) = demuxer
            .next_packet()
            .map_err(|error| MediaError::internal(Some(&format!("alhazen read packet: {error}"))))?
        {
            if packet.stream == stream_id {
                return Ok(Some(packet));
            }
        }
        Ok(None)
    }
}

fn mix_to_mono(interleaved: &[f32], channels: usize, out: &mut Vec<f32>) -> Result<(), MediaError> {
    let frames = interleaved.len() / channels;
    if out.len().saturating_add(frames) > MAX_AUDIO_SAMPLES {
        return Err(MediaError::internal(Some(
            "audio stream exceeds sample cap",
        )));
    }
    out.reserve(frames);
    if channels == 1 {
        out.extend_from_slice(interleaved);
    } else {
        let scale = 1.0 / channels as f32;
        for frame in interleaved.chunks_exact(channels) {
            let sum: f32 = frame.iter().copied().sum();
            out.push(sum * scale);
        }
    }
    Ok(())
}

/// Resample mono `f32` audio with anti-aliased decimation (box average when downsampling)
/// and linear interpolation. Clean, deterministic, and dependency-free.
pub fn resample_mono(input: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if input.is_empty() || src_rate == 0 || dst_rate == 0 || src_rate == dst_rate {
        return input.to_vec();
    }
    let ratio = f64::from(src_rate) / f64::from(dst_rate);
    let out_len = ((input.len() as f64) / ratio).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);

    if ratio > 1.0 {
        // Downsampling: integrate over each output bin [start, end) to prevent aliasing.
        for i in 0..out_len {
            let start = i as f64 * ratio;
            let end = ((i + 1) as f64 * ratio).min(input.len() as f64);
            let idx0 = start.floor() as usize;
            let idx1 = end.ceil() as usize;
            let mut acc = 0.0f64;
            let mut weight = 0.0f64;
            for (j, &sample) in input
                .iter()
                .enumerate()
                .take(idx1.min(input.len()))
                .skip(idx0)
            {
                let lo = (j as f64).max(start);
                let hi = ((j + 1) as f64).min(end);
                let w = (hi - lo).max(0.0);
                acc += f64::from(sample) * w;
                weight += w;
            }
            out.push(if weight > 0.0 {
                (acc / weight) as f32
            } else {
                0.0
            });
        }
    } else {
        // Upsampling: linear interpolation.
        let last = input.len() - 1;
        for i in 0..out_len {
            let pos = i as f64 * ratio;
            let idx = (pos.floor() as usize).min(last);
            let next = (idx + 1).min(last);
            let frac = (pos - idx as f64) as f32;
            out.push(input[idx] * (1.0 - frac) + input[next] * frac);
        }
    }
    out
}

/// Encode mono `f32` samples as a metadata-free 16-bit PCM RIFF/WAVE payload.
pub fn encode_wav_pcm16_mono(samples: &[f32], rate: u32) -> Result<Vec<u8>, MediaError> {
    let data_bytes = samples
        .len()
        .checked_mul(2)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| MediaError::internal(Some("wav payload size overflow")))?;
    let mut wav = Vec::with_capacity(data_bytes as usize + 44);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(data_bytes.saturating_add(36)).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate.saturating_mul(2)).to_le_bytes()); // byte rate
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    for &sample in samples {
        let clamped = sample.clamp(-1.0, 1.0);
        let pcm = (clamped * 32767.0).round() as i16;
        wav.extend_from_slice(&pcm.to_le_bytes());
    }
    Ok(wav)
}

/// Extract a bounded mono 16kHz 16-bit PCM WAV buffer natively via `alhazen-core`.
pub fn extract_wav_16k_mono_bytes(
    media_path: &Path,
    audio_track_index: u32,
    range_ms: Option<(u64, u64)>,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<u8>, MediaError> {
    let (samples, rate) = decode_mono_f32(
        media_path,
        audio_track_index,
        range_ms,
        Some(16_000),
        cancelled,
    )?;
    encode_wav_pcm16_mono(&samples, rate)
}

/// Extract a mono 16kHz 16-bit PCM WAV file natively via `alhazen-core` (for ASR).
pub fn extract_wav_16k_mono_file(
    media_path: &Path,
    out_wav: &Path,
    range_ms: Option<(u64, u64)>,
) -> Result<(), MediaError> {
    let wav = extract_wav_16k_mono_bytes(media_path, 0, range_ms, || false)?;
    if let Some(parent) = out_wav.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            MediaError::internal(Some(&format!("create audio output dir: {error}")))
        })?;
    }
    std::fs::write(out_wav, wav)
        .map_err(|error| MediaError::internal(Some(&format!("write wav file: {error}"))))
}

/// Compute up to ten 50ms RMS dB bins over `[at, end)` (max 500ms) natively via `alhazen-core`.
pub fn review_levels_native(
    media_path: &Path,
    at: u64,
    end: u64,
    cancelled: impl Fn() -> bool,
) -> Option<Vec<i16>> {
    let span = end.checked_sub(at)?;
    if !(1..=501).contains(&span) || cancelled() {
        return None;
    }
    let clamped_end = at.saturating_add(span.min(500));
    let (samples, _) = decode_mono_f32(
        media_path,
        0,
        Some((at, clamped_end)),
        Some(8_000),
        cancelled,
    )
    .ok()?;
    if samples.is_empty() {
        return None;
    }
    Some(
        samples
            .chunks(400) // 50ms @ 8kHz
            .map(|bin| {
                let power = bin.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>()
                    / bin.len().max(1) as f64;
                if power <= 0.0 {
                    -96
                } else {
                    (10.0 * power.log10()).max(-96.0).round() as i16
                }
            })
            .collect(),
    )
}

/// Detect silence intervals in `[from_sec, to_sec)` natively via `alhazen-core`.
pub fn detect_silence_native(
    media_path: &Path,
    from_sec: f64,
    to_sec: f64,
    noise_db: i32,
    min_sec: f64,
) -> Result<Vec<SilenceMark>, MediaError> {
    let from_ms = (from_sec.max(0.0) * 1000.0).round() as u64;
    let to_ms = (to_sec.max(0.0) * 1000.0).round() as u64;
    if to_ms <= from_ms {
        return Ok(Vec::new());
    }
    let (samples, rate) =
        decode_mono_f32(media_path, 0, Some((from_ms, to_ms)), Some(16_000), || {
            false
        })?;
    Ok(detect_silence_in_pcm(
        &samples, rate, from_sec, to_sec, noise_db, min_sec,
    ))
}

/// Pure-DSP silence interval detector over mono `f32` PCM.
pub fn detect_silence_in_pcm(
    samples: &[f32],
    rate: u32,
    from_sec: f64,
    to_sec: f64,
    noise_db: i32,
    min_sec: f64,
) -> Vec<SilenceMark> {
    if samples.is_empty() || rate == 0 {
        return Vec::new();
    }
    let threshold_power = 10.0f64.powf(f64::from(noise_db) / 10.0);
    let win_samples = ((u64::from(rate) * 20) / 1000).max(1) as usize; // 20ms frame
    let min_ms = (min_sec.max(0.0) * 1000.0).round() as u64;
    let from_ms = (from_sec.max(0.0) * 1000.0).round() as u64;
    let to_ms = (to_sec.max(0.0) * 1000.0).round() as u64;

    let mut marks = Vec::new();
    let mut run_start_idx: Option<usize> = None;

    for (idx, chunk) in samples.chunks(win_samples).enumerate() {
        let power =
            chunk.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / chunk.len().max(1) as f64;
        let is_silent = power <= threshold_power;
        match (run_start_idx, is_silent) {
            (None, true) => run_start_idx = Some(idx),
            (Some(start_idx), false) => {
                let start_ms =
                    from_ms + (start_idx as u64 * win_samples as u64 * 1000) / u64::from(rate);
                let end_ms = (from_ms + (idx as u64 * win_samples as u64 * 1000) / u64::from(rate))
                    .min(to_ms);
                if end_ms.saturating_sub(start_ms) >= min_ms {
                    marks.push(SilenceMark { start_ms, end_ms });
                }
                run_start_idx = None;
            }
            _ => {}
        }
    }

    if let Some(start_idx) = run_start_idx {
        let start_ms = from_ms + (start_idx as u64 * win_samples as u64 * 1000) / u64::from(rate);
        let end_ms = (from_ms + (samples.len() as u64 * 1000) / u64::from(rate)).min(to_ms);
        if end_ms.saturating_sub(start_ms) >= min_ms {
            marks.push(SilenceMark { start_ms, end_ms });
        }
    }

    marks
}

/// Detect EBU R128 / ITU-R BS.1770 momentary loudness peaks natively via `alhazen-core`.
pub fn detect_loudness_peaks_native(
    media_path: &Path,
    from_sec: f64,
    to_sec: f64,
) -> Result<Vec<EnergyPeak>, MediaError> {
    let from_ms = (from_sec.max(0.0) * 1000.0).round() as u64;
    let to_ms = (to_sec.max(0.0) * 1000.0).round() as u64;
    if to_ms <= from_ms {
        return Ok(Vec::new());
    }
    let (samples, rate) =
        decode_mono_f32(media_path, 0, Some((from_ms, to_ms)), Some(48_000), || {
            false
        })?;
    let momentary = bs1770_momentary_lufs_48k(&samples, rate);
    Ok(crate::audio_marks::pick_peaks(&momentary, from_sec))
}

/// ITU-R BS.1770-4 K-weighted 400ms momentary loudness (100ms hop) at 48kHz.
pub fn bs1770_momentary_lufs_48k(samples: &[f32], rate: u32) -> Vec<(f64, f64)> {
    if samples.is_empty() || rate == 0 {
        return Vec::new();
    }
    // Exact ITU-R BS.1770-4 Table 1 & 2 biquad coefficients at 48 kHz.
    let mut stage1 = Biquad::new(
        1.53512485958697,
        -2.69169618940638,
        1.19839281085285,
        -1.69065929318241,
        0.73248077421585,
    );
    let mut stage2 = Biquad::new(1.0, -2.0, 1.0, -1.99004745483398, 0.99007225036621);

    let mut weighted_sq = Vec::with_capacity(samples.len());
    for &s in samples {
        let y = stage2.process(stage1.process(f64::from(s)));
        weighted_sq.push(y * y);
    }

    let win = ((u64::from(rate) * 400) / 1000).max(1) as usize; // 400ms
    let hop = ((u64::from(rate) * 100) / 1000).max(1) as usize; // 100ms
    if weighted_sq.len() < win {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut sum: f64 = weighted_sq[..win].iter().sum();
    let mut pos = 0usize;
    loop {
        let mean_sq = sum / win as f64;
        let lufs = if mean_sq > 1e-12 {
            -0.691 + 10.0 * mean_sq.log10()
        } else {
            -70.0
        };
        let end_time_sec = (pos + win) as f64 / f64::from(rate);
        out.push((end_time_sec, lufs));

        let next = pos + hop;
        if next + win > weighted_sq.len() {
            break;
        }
        for &v in &weighted_sq[pos..next] {
            sum -= v;
        }
        for &v in &weighted_sq[pos + win..next + win] {
            sum += v;
        }
        sum = sum.max(0.0);
        pos = next;
    }
    out
}

struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}

impl Biquad {
    fn new(b0: f64, b1: f64, b2: f64, a1: f64, a2: f64) -> Self {
        Self {
            b0,
            b1,
            b2,
            a1,
            a2,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    fn process(&mut self, x0: f64) -> f64 {
        let y0 = self.b0 * x0 + self.b1 * self.x1 + self.b2 * self.x2
            - self.a1 * self.y1
            - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x0;
        self.y2 = self.y1;
        self.y1 = y0;
        y0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    fn sine_samples(freq_hz: f32, rate: u32, secs: f32, amp: f32) -> Vec<f32> {
        let n = (rate as f32 * secs) as usize;
        (0..n)
            .map(|i| amp * (TAU * freq_hz * i as f32 / rate as f32).sin())
            .collect()
    }

    #[test]
    fn encodes_and_decodes_synthetic_wav_with_silence_and_burst() {
        let dir = tempfile::tempdir().expect("tempdir");
        let rate = 48_000u32;

        // 2s tone + 2s silence + 2s tone
        let mut gap = sine_samples(440.0, rate, 2.0, 0.5);
        gap.extend(vec![0.0f32; (rate * 2) as usize]);
        gap.extend(sine_samples(440.0, rate, 2.0, 0.5));
        let gap_path = dir.path().join("gap.wav");
        std::fs::write(&gap_path, encode_wav_pcm16_mono(&gap, rate).unwrap()).unwrap();

        let marks = detect_silence_native(&gap_path, 0.0, 6.0, -30, 0.5).unwrap();
        assert_eq!(marks.len(), 1, "marks={marks:?}");
        assert!((marks[0].start_ms as i64 - 2000).abs() < 100);
        assert!((marks[0].end_ms as i64 - 4000).abs() < 100);

        // 2s quiet + 1s loud burst + 2s quiet
        let mut burst = sine_samples(440.0, rate, 2.0, 0.03);
        burst.extend(sine_samples(440.0, rate, 1.0, 0.8));
        burst.extend(sine_samples(440.0, rate, 2.0, 0.03));
        let burst_path = dir.path().join("burst.wav");
        std::fs::write(&burst_path, encode_wav_pcm16_mono(&burst, rate).unwrap()).unwrap();

        let peaks = detect_loudness_peaks_native(&burst_path, 0.0, 5.0).unwrap();
        assert_eq!(peaks.len(), 1, "peaks={peaks:?}");
        assert!(
            (peaks[0].at_ms as i64 - 2500).abs() < 600,
            "peaks={peaks:?}"
        );

        // 16kHz mono WAV extraction + review RMS levels (zero ffmpeg!)
        let wav_16k = extract_wav_16k_mono_bytes(&burst_path, 0, Some((2000, 3000)), || false)
            .expect("16k wav");
        assert_eq!(&wav_16k[0..4], b"RIFF");
        assert_eq!(&wav_16k[8..12], b"WAVE");
        assert_eq!(wav_16k.len(), 32_044);

        let levels = review_levels_native(&burst_path, 2000, 2500, || false).expect("levels");
        assert_eq!(levels.len(), 10);
        assert!(
            levels.iter().all(|&db| (-12..=0).contains(&db)),
            "levels={levels:?}"
        );
    }
}
