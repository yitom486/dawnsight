//! Extract media using project-local ffmpeg. Chat stills use the stills module.
//!
//! Legacy chapter and note rules (`.plan/L1-mcp-adaptive-tools.md`):
//! - Anchor = playback position when the user starts typing the prompt (10s idle resets)
//! - Default: one frame at anchor; optional windows sample ~1 frame/sec (max 15)
//! - Scale to 640px width, JPEG `-q:v 5` for moderate size
//! - Write under `.dawnsight/tmp/capture-*`; deleted after MCP returns (next prompt also clears tmp)

pub mod stills;
pub mod timeline;
mod visual;
pub use visual::{
    sample_clip_frames, sample_for_search, sample_for_search_range, ClipFrame, Similarity,
    VisualLink, VisualSample, VisualSearchError,
};

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::process::command;
use crate::tools::resolve_ffmpeg;
use crate::MediaError;

const CAPTURE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_FRAME_WIDTH: u32 = 640;
/// At most one sample per second in the capture window (see `sample_times_for_window`).
pub const MAX_CAPTURE_FRAMES: usize = 15;
/// Per-direction span cap at 1 fps → up to 7 + anchor + 7 = 15 frames.
pub const MAX_CAPTURE_SPAN_SEC: u32 = 7;
/// Default scene-cut threshold for `detect_scene_times` (fixed, configurable
/// per call; clamped to 0.1..=0.9). Duration is NOT a density proxy, so no
/// auto-adaptation by media length (review decision).
pub const DEFAULT_SCENE_THRESHOLD: f32 = 0.4;

fn frame_capture_args(output: &Path) -> Vec<OsString> {
    vec![
        OsString::from("-frames:v"),
        OsString::from("1"),
        OsString::from("-vf"),
        OsString::from(format!("scale={MAX_FRAME_WIDTH}:-1")),
        OsString::from("-c:v"),
        OsString::from("mjpeg"),
        OsString::from("-threads:v"),
        OsString::from("1"),
        // yuvj420p is the full-range JPEG-compatible format expected by the
        // Windows MJPEG encoder for frames decoded from H.264 media.
        OsString::from("-pix_fmt"),
        OsString::from("yuvj420p"),
        OsString::from("-q:v"),
        OsString::from("5"),
        OsString::from("-y"),
        output.as_os_str().to_owned(),
    ]
}

/// Scene-cut timestamps (seconds). Uses native Alhazen decoding first (zero `ffmpeg`),
/// with optional external `ffmpeg` fallback for unsupported codecs. Sorted, possibly empty.
pub fn detect_scene_times(media_path: &Path, threshold: f32) -> Result<Vec<f64>, MediaError> {
    if let Ok(times) = crate::alhazen_video::detect_scene_times_native(media_path, threshold) {
        return Ok(times);
    }
    let ffmpeg = resolve_ffmpeg()?;
    let threshold = threshold.clamp(0.1, 0.9);
    let output = command(&ffmpeg)
        .args(["-hide_banner", "-i"])
        .arg(media_path)
        .args([
            "-vf",
            &format!("select='gt(scene,{threshold:.2})',showinfo"),
            "-f",
            "null",
            "-",
        ])
        .output()
        .map_err(|error| MediaError::internal(Some(&format!("spawn ffmpeg: {error}"))))?;
    if !output.status.success() {
        return Err(MediaError::internal(Some("scene detection failed")));
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut times: Vec<f64> = stderr
        .split_whitespace()
        .filter_map(|token| {
            token
                .strip_prefix("pts_time:")
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite() && *value >= 0.0)
        })
        .collect();
    times.sort_by(|left, right| left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal));
    times.dedup_by(|left, right| (*left - *right).abs() < 0.05);
    Ok(times)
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
    /// 360p @ 6fps, ~500kbps video + 48k mono audio, max 20s, max 4 MiB.
    Low,
    /// 480p @ 12fps, ~1000kbps video + 64k mono audio, max 15s, max 6 MiB.
    #[default]
    Standard,
    /// 720p @ 15fps, ~2000kbps video + 96k mono audio, max 10s, max 8 MiB.
    High,
}

impl VideoClipPreset {
    fn vf_filter(self) -> &'static str {
        match self {
            Self::Low => {
                "fps=6,scale=640:360:force_original_aspect_ratio=decrease:force_divisible_by=2"
            }
            Self::Standard => {
                "fps=12,scale=854:480:force_original_aspect_ratio=decrease:force_divisible_by=2"
            }
            Self::High => {
                "fps=15,scale=1280:720:force_original_aspect_ratio=decrease:force_divisible_by=2"
            }
        }
    }

    fn maxrate(self) -> &'static str {
        match self {
            Self::Low => "500k",
            Self::Standard => "1000k",
            Self::High => "2000k",
        }
    }

    fn audio_bitrate(self) -> &'static str {
        match self {
            Self::Low => "48k",
            Self::Standard => "64k",
            Self::High => "96k",
        }
    }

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

    fn step_down(self) -> Option<Self> {
        match self {
            Self::High => Some(Self::Standard),
            Self::Standard => Some(Self::Low),
            Self::Low => None,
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
    #[default]
    Mp3,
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
            encoding: AudioClipEncoding::Mp3,
            audio_track_index: 0,
        }
    }
}

const MAX_AUDIO_CLIP_DURATION_MS: u64 = 60_000;
const MAX_AUDIO_CLIP_BYTES: u64 = 4 * 1024 * 1024;

/// Re-encode only the requested interval with default balanced settings and audio track 0.
/// Discard container metadata, chapters, attachments and subtitles. Never forward the original media file.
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

/// Re-encode only the requested interval with explicit quality preset and audio stream index.
/// If the encoded MP4 exceeds the preset's byte budget, automatically steps down one preset tier once.
pub fn capture_video_clip_with_options(
    media: &Path,
    start_ms: u64,
    end_ms: u64,
    options: VideoClipOptions,
) -> Option<Vec<u8>> {
    capture_video_clip_cancellable(media, start_ms, end_ms, options, &AtomicBool::new(false))
}

/// Used by visual questions so cancelling the turn also stops the encoder.
pub fn capture_video_clip_cancellable(
    media: &Path,
    start_ms: u64,
    end_ms: u64,
    options: VideoClipOptions,
    cancel: &AtomicBool,
) -> Option<Vec<u8>> {
    let length = end_ms.checked_sub(start_ms)?;
    if length == 0 || length > options.preset.max_duration_ms() || !media.is_file() {
        return None;
    }
    let ffmpeg = resolve_ffmpeg().ok()?;
    if let Some(bytes) = encode_video_clip(
        &ffmpeg,
        media,
        start_ms,
        length,
        options.preset,
        options.audio_track_index,
        cancel,
    ) {
        return Some(bytes);
    }
    let fallback = options.preset.step_down()?;
    encode_video_clip(
        &ffmpeg,
        media,
        start_ms,
        length,
        fallback,
        options.audio_track_index,
        cancel,
    )
}

fn encode_video_clip(
    ffmpeg: &Path,
    media: &Path,
    start_ms: u64,
    length_ms: u64,
    preset: VideoClipPreset,
    audio_track_index: u32,
    cancel: &AtomicBool,
) -> Option<Vec<u8>> {
    use std::process::Stdio;
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let dir = tempfile::tempdir().ok()?;
    let output = dir.path().join("clip.mp4");
    let audio_map = format!("0:a:{audio_track_index}?");
    let mut child = command(ffmpeg)
        .args([
            "-nostdin",
            "-loglevel",
            "error",
            "-protocol_whitelist",
            "file",
            "-ss",
        ])
        .arg(format!("{start_ms}ms"))
        .arg("-i")
        .arg(media)
        .arg("-t")
        .arg(format!("{length_ms}ms"))
        .args([
            "-map",
            "0:V:0",
            "-map",
            &audio_map,
            "-map_metadata",
            "-1",
            "-map_chapters",
            "-1",
            "-vf",
            preset.vf_filter(),
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-pix_fmt",
            "yuv420p",
            "-maxrate",
            preset.maxrate(),
            "-bufsize",
            preset.maxrate(),
            "-threads",
            "2",
            "-c:a",
            "aac",
            "-ac",
            "1",
            "-b:a",
            preset.audio_bitrate(),
            "-movflags",
            "+faststart",
        ])
        .arg(&output)
        .stderr(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .ok()?;
    if !wait_for_capture(&mut child, CAPTURE_TIMEOUT, || {
        cancel.load(Ordering::Relaxed)
    }) {
        return None;
    }
    let len = std::fs::metadata(&output).ok()?.len();
    if !(1..=preset.max_bytes()).contains(&len) {
        return None;
    }
    std::fs::read(output).ok()
}

/// Extract a bounded mono audio clip (`mp3` or `wav`) from the requested interval and audio stream.
/// Fails cleanly with a business-facing [`MediaError`] if the media has no audio stream at
/// `options.audio_track_index`, exceeds duration/size caps, or times out.
pub fn capture_audio_clip(
    media: &Path,
    start_ms: u64,
    end_ms: u64,
    options: AudioClipOptions,
) -> Result<Vec<u8>, MediaError> {
    use std::process::Stdio;
    let length_ms = end_ms
        .checked_sub(start_ms)
        .filter(|len| *len > 0 && *len <= MAX_AUDIO_CLIP_DURATION_MS)
        .ok_or_else(|| MediaError::internal(Some("invalid audio clip range")))?;
    if !media.is_file() {
        return Err(MediaError::internal(Some("media file not found")));
    }
    if options.encoding == AudioClipEncoding::Wav {
        if let Ok(wav) = crate::alhazen_audio::extract_wav_16k_mono_bytes(
            media,
            options.audio_track_index,
            Some((start_ms, end_ms)),
            || false,
        ) {
            if (1..=MAX_AUDIO_CLIP_BYTES).contains(&(wav.len() as u64)) {
                return Ok(wav);
            }
        }
    }
    let ffmpeg = resolve_ffmpeg()?;
    let dir = tempfile::tempdir()
        .map_err(|error| MediaError::internal(Some(&format!("create audio clip dir: {error}"))))?;
    let (filename, codec_args): (&str, &[&str]) = match options.encoding {
        AudioClipEncoding::Mp3 => (
            "clip.mp3",
            &[
                "-c:a",
                "libmp3lame",
                "-ac",
                "1",
                "-ar",
                "24000",
                "-b:a",
                "64k",
            ],
        ),
        AudioClipEncoding::Wav => (
            "clip.wav",
            &["-c:a", "pcm_s16le", "-ac", "1", "-ar", "16000"],
        ),
    };
    let output = dir.path().join(filename);
    let audio_map = format!("0:a:{}", options.audio_track_index);
    let mut child = command(&ffmpeg)
        .args([
            "-nostdin",
            "-loglevel",
            "error",
            "-protocol_whitelist",
            "file",
            "-ss",
        ])
        .arg(format!("{start_ms}ms"))
        .arg("-i")
        .arg(media)
        .arg("-t")
        .arg(format!("{length_ms}ms"))
        .args([
            "-vn",
            "-map",
            &audio_map,
            "-map_metadata",
            "-1",
            "-map_chapters",
            "-1",
        ])
        .args(codec_args)
        .arg(&output)
        .stderr(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|error| MediaError::internal(Some(&format!("spawn ffmpeg audio: {error}"))))?;
    if !wait_with_timeout(&mut child, CAPTURE_TIMEOUT) {
        return Err(MediaError::internal(Some(
            "audio clip encode failed or missing audio track",
        )));
    }
    let len = std::fs::metadata(&output)
        .map_err(|error| MediaError::internal(Some(&format!("stat audio clip: {error}"))))?
        .len();
    if !(1..=MAX_AUDIO_CLIP_BYTES).contains(&len) {
        return Err(MediaError::internal(Some(&format!(
            "audio clip size {len} out of budget"
        ))));
    }
    std::fs::read(output)
        .map_err(|error| MediaError::internal(Some(&format!("read audio clip: {error}"))))
}

fn wait_with_timeout(child: &mut std::process::Child, timeout: Duration) -> bool {
    wait_for_capture(child, timeout, || false)
}

fn wait_for_capture(
    child: &mut std::process::Child,
    timeout: Duration,
    cancelled: impl Fn() -> bool,
) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < deadline && !cancelled() => {
                std::thread::sleep(Duration::from_millis(25))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

pub fn capture_frames(
    media_path: &Path,
    sample_times_sec: &[f64],
    output_dir: &Path,
) -> Result<Vec<PathBuf>, MediaError> {
    if sample_times_sec.is_empty() {
        return Ok(Vec::new());
    }
    if let Ok(outputs) = crate::alhazen_video::capture_frames_native(
        media_path,
        sample_times_sec,
        output_dir,
        MAX_FRAME_WIDTH,
        CAPTURE_TIMEOUT,
    ) {
        return Ok(outputs);
    }
    let ffmpeg = resolve_ffmpeg()?;
    std::fs::create_dir_all(output_dir)
        .map_err(|error| MediaError::internal(Some(&format!("create capture dir: {error}"))))?;

    let mut outputs = Vec::new();
    for (index, time_sec) in sample_times_sec.iter().enumerate() {
        let output = output_dir.join(format!("frame-{index:02}.jpg"));
        let started = Instant::now();
        let status = command(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-ss",
                &format!("{time_sec:.3}"),
                "-i",
            ])
            .arg(media_path)
            .args(frame_capture_args(&output))
            .status()
            .map_err(|error| MediaError::internal(Some(&format!("spawn ffmpeg: {error}"))))?;
        if started.elapsed() > CAPTURE_TIMEOUT {
            return Err(MediaError::internal(Some("capture timed out")));
        }
        if !status.success() || !output.is_file() {
            return Err(MediaError::internal(Some("capture failed")));
        }
        outputs.push(output);
    }
    Ok(outputs)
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
    fn frame_capture_args_use_single_threaded_full_range_jpeg() {
        let args = frame_capture_args(Path::new("frame-00.jpg"));
        let args: Vec<String> = args
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();

        assert_eq!(
            args,
            vec![
                "-frames:v",
                "1",
                "-vf",
                "scale=640:-1",
                "-c:v",
                "mjpeg",
                "-threads:v",
                "1",
                "-pix_fmt",
                "yuvj420p",
                "-q:v",
                "5",
                "-y",
                "frame-00.jpg",
            ]
        );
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
    fn captures_video_quality_presets_and_multi_track_audio_clips() {
        let ffmpeg = match resolve_ffmpeg() {
            Ok(path) => path,
            Err(_) => {
                eprintln!("SKIP clip test: ffmpeg not vendored on this machine");
                return;
            }
        };
        let dir = std::env::temp_dir().join(format!("dawnsight-av-clip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let media = dir.join("two-track.mkv");
        let status = command(&ffmpeg)
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=4:size=640x360:rate=15",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=4",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=880:duration=4",
                "-map",
                "0:v:0",
                "-map",
                "1:a:0",
                "-map",
                "2:a:0",
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ])
            .arg(&media)
            .output()
            .expect("spawn ffmpeg");
        assert!(status.status.success(), "two-track fixture failed");

        for preset in [
            VideoClipPreset::Low,
            VideoClipPreset::Standard,
            VideoClipPreset::High,
        ] {
            let mp4 = capture_video_clip_with_options(
                &media,
                500,
                2_500,
                VideoClipOptions {
                    preset,
                    audio_track_index: 1,
                },
            )
            .expect("video clip");
            assert!(mp4.len() > 1000 && mp4.windows(4).any(|w| w == b"ftyp"));
        }

        let mp3 = capture_audio_clip(
            &media,
            500,
            2_500,
            AudioClipOptions {
                encoding: AudioClipEncoding::Mp3,
                audio_track_index: 0,
            },
        )
        .expect("mp3 track 0");
        assert!(mp3.len() > 500);

        let wav = capture_audio_clip(
            &media,
            500,
            2_500,
            AudioClipOptions {
                encoding: AudioClipEncoding::Wav,
                audio_track_index: 1,
            },
        )
        .expect("wav track 1");
        assert!(wav.starts_with(b"RIFF") && wav.len() > 1000);

        // Requesting a non-existent audio stream fails cleanly instead of returning empty bytes.
        let missing = capture_audio_clip(
            &media,
            500,
            2_500,
            AudioClipOptions {
                encoding: AudioClipEncoding::Mp3,
                audio_track_index: 5,
            },
        );
        assert!(missing.is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
