//! Bounded frame and audio extraction through the native media pipeline.

pub mod stills;
pub mod timeline;
mod visual;
pub use visual::{
    sample_clip_frames, sample_for_search, sample_for_search_range, ClipFrame, Similarity,
    VisualLink, VisualSample, VisualSearchError,
};

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;
#[cfg(test)]
use std::time::Instant;

use crate::MediaError;
#[cfg(test)]
use crate::{process::command, tools::resolve_ffmpeg};

pub(crate) const CAPTURE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_FRAME_WIDTH: u32 = 640;
/// At most one sample per second in the capture window (see `sample_times_for_window`).
pub const MAX_CAPTURE_FRAMES: usize = 15;
/// Per-direction span cap at 1 fps → up to 7 + anchor + 7 = 15 frames.
pub const MAX_CAPTURE_SPAN_SEC: u32 = 7;
/// Default scene-cut threshold for `detect_scene_times` (fixed, configurable
/// per call; clamped to 0.1..=0.9). Duration is NOT a density proxy, so no
/// auto-adaptation by media length (review decision).
pub const DEFAULT_SCENE_THRESHOLD: f32 = 0.4;

/// Scene-cut timestamps in seconds.
pub fn detect_scene_times(media_path: &Path, threshold: f32) -> Result<Vec<f64>, MediaError> {
    crate::alhazen_video::detect_scene_times_native(media_path, threshold)
}

/// Merge coverage grid + scene candidates, dedupe (0.5 s), then stride down
/// to budget keeping first/last. Pure; budget comes from `DEFAULT_FRAME_BUDGET`.
pub fn select_keyframes(coverage: &[f64], scenes: &[f64], budget_frames: usize) -> Vec<f64> {
    let mut merged: Vec<f64> = coverage
        .iter()
        .chain(scenes.iter())
        .copied()
        .filter(|value| value.is_finite() && *value >= 0.0)
        .collect();
    merged.sort_by(|left, right| left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal));
    merged.dedup_by(|left, right| (*left - *right).abs() < 0.5);
    if budget_frames == 0 {
        return Vec::new();
    }
    if merged.len() <= budget_frames {
        return merged;
    }
    subsample_times(merged, budget_frames)
}

/// P7-S1 measured budget model. Spike (2026-09-06, 640px JPEG q:v 5):
/// 15 frames = 143 KiB total (~9.5 KiB/frame) in 1.8 s wall.
/// Caps are generous headroom over measured, not tuned optima.
/// Selection algorithms come after Spike review — this only judges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameBudget {
    pub max_frames: usize,
    pub max_width: u32,
    pub max_total_bytes: u64,
    pub max_window_sec: u32,
}

pub const DEFAULT_FRAME_BUDGET: FrameBudget = FrameBudget {
    max_frames: MAX_CAPTURE_FRAMES,
    max_width: MAX_FRAME_WIDTH,
    max_total_bytes: 4 * 1024 * 1024,
    max_window_sec: 2 * MAX_CAPTURE_SPAN_SEC,
};

/// Pure budget check over a capture result: count, bulk, width, window span.
pub fn within_budget(
    frame_count: usize,
    total_bytes: u64,
    width: u32,
    window_sec: u32,
    budget: FrameBudget,
) -> bool {
    frame_count <= budget.max_frames
        && total_bytes <= budget.max_total_bytes
        && width <= budget.max_width
        && window_sec <= budget.max_window_sec
}

/// Quality preset for [`capture_video_clip_with_options`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VideoClipPreset {
    /// Silent 240×134 @ up to 3fps, max 20s, max 4 MiB.
    Low,
    /// Silent 320×180 @ up to 4fps, max 15s, max 6 MiB.
    #[default]
    Standard,
    /// Silent 384×216 @ up to 5fps, max 10s, max 8 MiB.
    High,
}

impl VideoClipPreset {
    pub fn max_duration_ms(self) -> u64 {
        match self {
            Self::Low => 20_000,
            Self::Standard => 15_000,
            Self::High => 10_000,
        }
    }

    pub fn max_bytes(self) -> u64 {
        match self {
            Self::Low => 4 * 1024 * 1024,
            Self::Standard => 6 * 1024 * 1024,
            Self::High => 8 * 1024 * 1024,
        }
    }
}

/// Options for [`capture_video_clip_with_options`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoClipOptions {
    pub preset: VideoClipPreset,
    pub audio_track_index: u32,
}

impl Default for VideoClipOptions {
    fn default() -> Self {
        Self {
            preset: VideoClipPreset::Standard,
            audio_track_index: 0,
        }
    }
}

/// Output encoding for [`capture_audio_clip`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AudioClipEncoding {
    Mp3,
    #[default]
    Wav,
}

/// Options for [`capture_audio_clip`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioClipOptions {
    pub encoding: AudioClipEncoding,
    pub audio_track_index: u32,
}

impl Default for AudioClipOptions {
    fn default() -> Self {
        Self {
            encoding: AudioClipEncoding::Wav,
            audio_track_index: 0,
        }
    }
}

const MAX_AUDIO_CLIP_DURATION_MS: u64 = 60_000;
const MAX_AUDIO_CLIP_BYTES: u64 = 4 * 1024 * 1024;

/// Capture a low-resolution, silent, locally encoded MP4 motion preview.
pub fn capture_video_clip(media: &Path, start_ms: u64, end_ms: u64) -> Option<Vec<u8>> {
    capture_video_clip_with_options(
        media,
        start_ms,
        end_ms,
        VideoClipOptions {
            preset: VideoClipPreset::Low,
            audio_track_index: 0,
        },
    )
}

/// Only video is encoded. Use the separate WAV tool to request audio.
pub fn capture_video_clip_with_options(
    media: &Path,
    start_ms: u64,
    end_ms: u64,
    options: VideoClipOptions,
) -> Option<Vec<u8>> {
    capture_video_clip_cancellable(media, start_ms, end_ms, options, &AtomicBool::new(false))
}

/// Never expose the original file as a substitute for an encoded clip.
pub fn capture_video_clip_cancellable(
    media: &Path,
    start_ms: u64,
    end_ms: u64,
    options: VideoClipOptions,
    cancel: &AtomicBool,
) -> Option<Vec<u8>> {
    crate::alhazen_video::clip::capture(media, start_ms, end_ms, options, cancel, CAPTURE_TIMEOUT)
}

/// Extract a bounded 16 kHz mono WAV. Explicit requests for other encodings fail.
pub fn capture_audio_clip(
    media: &Path,
    start_ms: u64,
    end_ms: u64,
    options: AudioClipOptions,
) -> Result<Vec<u8>, MediaError> {
    capture_audio_clip_cancellable(media, start_ms, end_ms, options, || false)
}

pub fn capture_audio_clip_cancellable(
    media: &Path,
    start_ms: u64,
    end_ms: u64,
    options: AudioClipOptions,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<u8>, MediaError> {
    end_ms
        .checked_sub(start_ms)
        .filter(|len| *len > 0 && *len <= MAX_AUDIO_CLIP_DURATION_MS)
        .ok_or_else(|| MediaError::internal(Some("invalid audio clip range")))?;
    if !media.is_file() {
        return Err(MediaError::internal(Some("media file not found")));
    }
    if options.encoding != AudioClipEncoding::Wav {
        return Err(MediaError::invalid_media(Some(
            "unsupported audio clip encoding",
        )));
    }
    let wav = crate::alhazen_audio::extract_wav_16k_mono_bytes(
        media,
        options.audio_track_index,
        Some((start_ms, end_ms)),
        cancelled,
    )?;
    if !(1..=MAX_AUDIO_CLIP_BYTES).contains(&(wav.len() as u64)) {
        return Err(MediaError::internal(Some("audio clip exceeds size limit")));
    }
    Ok(wav)
}

pub fn capture_frames(
    media_path: &Path,
    sample_times_sec: &[f64],
    output_dir: &Path,
) -> Result<Vec<PathBuf>, MediaError> {
    capture_frames_cancellable(media_path, sample_times_sec, output_dir, || false)
}

pub fn capture_frames_cancellable(
    media_path: &Path,
    sample_times_sec: &[f64],
    output_dir: &Path,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<PathBuf>, MediaError> {
    if sample_times_sec.is_empty() {
        return Ok(Vec::new());
    }
    crate::alhazen_video::capture_frames_native(
        media_path,
        sample_times_sec,
        output_dir,
        MAX_FRAME_WIDTH,
        CAPTURE_TIMEOUT,
        cancelled,
    )
}

pub fn sample_times_for_window(
    center_ms: u64,
    duration_ms: Option<u64>,
    before_sec: u32,
    after_sec: u32,
) -> Vec<f64> {
    let center_sec = center_ms as f64 / 1000.0;
    // Never sample exactly at EOF: decoders yield zero frames there and the
    // whole capture fails. 100 ms is invisible; unknown duration stays open.
    let max_sec = duration_ms
        .map(|ms| (ms as f64 / 1000.0 - 0.1).max(0.0))
        .unwrap_or(f64::MAX);
    if before_sec == 0 && after_sec == 0 {
        return vec![center_sec.clamp(0.0, max_sec)];
    }

    let window_start = (center_sec - f64::from(before_sec)).clamp(0.0, max_sec);
    let window_end = (center_sec + f64::from(after_sec)).clamp(0.0, max_sec);
    let mut times = Vec::new();
    let mut sec = window_start.floor();
    while sec <= window_end + f64::EPSILON {
        times.push(sec.clamp(0.0, max_sec));
        sec += 1.0;
    }
    if times.is_empty() {
        times.push(center_sec.clamp(0.0, max_sec));
    }
    times.sort_by(|left, right| left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal));
    times.dedup_by(|left, right| (*left - *right).abs() < 0.05);
    if times.len() > MAX_CAPTURE_FRAMES {
        times = subsample_times(times, MAX_CAPTURE_FRAMES);
    }
    times
}

fn subsample_times(times: Vec<f64>, max_len: usize) -> Vec<f64> {
    if times.len() <= max_len {
        return times;
    }
    if max_len == 0 {
        return Vec::new();
    }
    if max_len == 1 {
        return vec![times[times.len() / 2]];
    }
    let last_index = times.len() - 1;
    (0..max_len)
        .map(|index| {
            let pick = index * last_index / (max_len - 1);
            times[pick]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_clip_defaults_use_wav_and_silent_mp4() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../dawnsight-player/tests/fixtures/dual-audio.mkv");
        let bytes = capture_audio_clip(&path, 0, 500, AudioClipOptions::default()).unwrap();
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        let mp3 = AudioClipOptions {
            encoding: AudioClipEncoding::Mp3,
            ..Default::default()
        };
        assert!(capture_audio_clip(&path, 0, 500, mp3).is_err());
        let video = capture_video_clip(&path, 0, 500).unwrap();
        assert_eq!(&video[4..8], b"ftyp");
    }

    #[test]
    fn sample_times_default_is_anchor_only() {
        assert_eq!(
            sample_times_for_window(30_000, Some(120_000), 0, 0),
            vec![30.0]
        );
    }

    #[test]
    fn sample_times_asymmetric_window_samples_one_per_second() {
        let times = sample_times_for_window(30_000, Some(120_000), 3, 2);
        assert_eq!(times, vec![27.0, 28.0, 29.0, 30.0, 31.0, 32.0]);
    }

    #[test]
    fn sample_times_symmetric_radius_samples_one_per_second() {
        let times = sample_times_for_window(30_000, Some(120_000), 3, 3);
        assert_eq!(times, vec![27.0, 28.0, 29.0, 30.0, 31.0, 32.0, 33.0]);
    }

    #[test]
    fn sample_times_respects_max_frame_cap() {
        let times = sample_times_for_window(600_000, Some(1_800_000), 10, 10);
        assert_eq!(times.len(), MAX_CAPTURE_FRAMES);
    }

    #[test]
    fn sample_times_never_touch_eof() {
        // 4 s media, ±2 s window: 4.0 itself must not be sampled (zero frames).
        let times = sample_times_for_window(3_500, Some(4_000), 2, 2);
        assert!(!times.is_empty());
        assert!(times.iter().all(|time| *time < 4.0));
        assert!(times.contains(&3.0));
    }

    #[test]
    fn budget_judges_count_bulk_width_and_window() {
        let ok = DEFAULT_FRAME_BUDGET;
        assert!(within_budget(15, 143_000, 640, 14, ok));
        assert!(within_budget(1, 10_000, 640, 0, ok));
        assert!(!within_budget(16, 143_000, 640, 14, ok));
        assert!(!within_budget(15, 9 * 1024 * 1024, 640, 14, ok));
        assert!(!within_budget(15, 143_000, 1280, 14, ok));
        assert!(!within_budget(15, 143_000, 640, 15, ok));
    }

    #[test]
    fn select_keyframes_merges_dedupes_and_strides() {
        // Under budget: union, sorted, 0.5 s dedupe.
        let picked = select_keyframes(&[0.0, 5.0, 10.0], &[5.2, 20.0], 15);
        assert_eq!(picked, vec![0.0, 5.0, 10.0, 20.0]);
        // Over budget: even stride keeping first/last.
        let coverage: Vec<f64> = (0..10).map(|i| i as f64).collect();
        let picked = select_keyframes(&coverage, &[], 4);
        assert_eq!(picked.len(), 4);
        assert_eq!(picked.first(), Some(&0.0));
        assert_eq!(picked.last(), Some(&9.0));
        // Degenerate inputs.
        assert!(select_keyframes(&[], &[], 15).is_empty());
        assert!(select_keyframes(&[1.0, f64::NAN, -2.0], &[], 15) == vec![1.0]);
        assert!(select_keyframes(&[1.0, 2.0], &[], 0).is_empty());
    }

    /// Synthetic hard cut (red 2 s + blue 2 s): expect a cut near the boundary.
    /// Needs ffmpeg; SKIP otherwise.
    #[test]
    fn detect_scene_times_finds_synthetic_cut() {
        let ffmpeg = match resolve_ffmpeg() {
            Ok(path) => path,
            Err(_) => {
                eprintln!("SKIP scene detect: ffmpeg not vendored on this machine");
                return;
            }
        };
        let dir = std::env::temp_dir().join(format!("dawnsight-scene-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scene temp dir");
        let media = dir.join("cut.mp4");
        let status = command(&ffmpeg)
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=red:duration=2:size=320x240:rate=10",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:duration=2:size=320x240:rate=10",
                "-filter_complex",
                "[0:v][1:v]concat=n=2:v=1",
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-pix_fmt",
                "yuv420p",
                "-an",
            ])
            .arg(&media)
            .output()
            .expect("spawn ffmpeg");
        assert!(status.status.success(), "cut fixture failed to encode");
        let cuts = detect_scene_times(&media, DEFAULT_SCENE_THRESHOLD).expect("detect");
        assert!(
            cuts.iter().any(|t| (t - 2.0).abs() < 0.6),
            "expected a cut near 2.0s, got {cuts:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// P7-S1 spike measurement: real numbers for the budget model.
    /// Prints per-run figures with `--nocapture`; asserts structure only.
    #[test]
    fn spike_measures_fifteen_frame_capture() {
        let ffmpeg = match resolve_ffmpeg() {
            Ok(path) => path,
            Err(_) => {
                eprintln!("SKIP frame spike: ffmpeg not vendored on this machine");
                return;
            }
        };
        let dir =
            std::env::temp_dir().join(format!("dawnsight-frame-spike-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("spike temp dir");
        let media = dir.join("spike-20s.mp4");
        let status = command(&ffmpeg)
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=20:size=640x360:rate=30",
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-pix_fmt",
                "yuv420p",
                "-an",
            ])
            .arg(&media)
            .output()
            .expect("spawn ffmpeg");
        assert!(status.status.success(), "spike fixture failed to encode");

        let times = sample_times_for_window(10_000, Some(20_000), 7, 7);
        assert_eq!(times.len(), MAX_CAPTURE_FRAMES);
        let out_dir = dir.join("frames");
        let started = Instant::now();
        let frames = capture_frames(&media, &times, &out_dir).expect("capture 15 frames");
        let wall_ms = started.elapsed().as_millis();
        assert_eq!(frames.len(), MAX_CAPTURE_FRAMES);
        let mut total_bytes = 0u64;
        for frame in &frames {
            let size = std::fs::metadata(frame).expect("frame file").len();
            assert!(size > 0, "empty frame: {}", frame.display());
            total_bytes += size;
        }
        eprintln!(
            "SPIKE frames=15 width=640 wall_ms={wall_ms} total_bytes={total_bytes} per_frame_bytes={}",
            total_bytes / frames.len() as u64
        );
        assert!(
            total_bytes < 30 * 1024 * 1024,
            "unexpected 15-frame bulk: {total_bytes} bytes"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn native_clips_keep_audio_track_selection_and_reject_missing_tracks() {
        let media = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../dawnsight-player/tests/fixtures/dual-audio.mkv");
        let clip = |audio_track_index| {
            capture_audio_clip(
                &media,
                0,
                500,
                AudioClipOptions {
                    encoding: AudioClipEncoding::Wav,
                    audio_track_index,
                },
            )
        };
        let first = clip(0).expect("first track");
        let second = clip(1).expect("second track");
        assert_eq!(&first[..4], b"RIFF");
        assert_eq!(&second[..4], b"RIFF");
        assert_ne!(&first[44..], &second[44..]);
        assert!(clip(5).is_err());
        for preset in [
            VideoClipPreset::Low,
            VideoClipPreset::Standard,
            VideoClipPreset::High,
        ] {
            let options = VideoClipOptions {
                preset,
                audio_track_index: 1,
            };
            assert!(capture_video_clip_with_options(&media, 500, 2500, options).is_none());
        }
    }
}
