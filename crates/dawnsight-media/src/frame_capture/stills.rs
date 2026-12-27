//! Chat stills share one deadline per request.
use super::CAPTURE_TIMEOUT;
pub use crate::alhazen_video::sequence::StillSequence;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Jpeg,
    Png,
    Webp,
}

impl Encoding {
    pub fn mime(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
            Self::Webp => "image/webp",
        }
    }
    pub fn suffix(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Png => "png",
            Self::Webp => "webp",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StillOptions {
    pub encoding: Encoding,
    pub width: Option<u32>,
    pub crop: Option<[f64; 4]>,
    pub jpeg_q: u8,
    pub webp_quality: u8,
}

#[derive(Debug)]
pub enum StillError {
    Capture,
    Budget,
}

impl From<crate::error::MediaError> for StillError {
    fn from(_: crate::error::MediaError) -> Self {
        Self::Capture
    }
}

/// At most one bounded window is decoded for scene detection, even for multi-hour inputs.
pub fn window_cuts(media: &Path, start: u64, end: u64, threshold: f32) -> Vec<u64> {
    window_cuts_cancellable(media, start, end, threshold, || false)
}

pub fn window_cuts_cancellable(
    media: &Path,
    start: u64,
    end: u64,
    threshold: f32,
    cancelled: impl Fn() -> bool,
) -> Vec<u64> {
    try_window_cuts(media, start, end, threshold, cancelled).unwrap_or_default()
}

/// Keep a successful scan with no cuts distinct from a timeout or failed scan.
pub fn try_window_cuts(
    media: &Path,
    start: u64,
    end: u64,
    threshold: f32,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<u64>, StillError> {
    crate::alhazen_video::window_cuts_native(media, start, end, threshold, cancelled)
        .map_err(Into::into)
}

pub fn capture(
    media: &Path,
    times: &[u64],
    options: &StillOptions,
    remaining: usize,
) -> Result<Vec<Vec<u8>>, StillError> {
    capture_cancellable(media, times, options, remaining, || false)
}

pub fn capture_cancellable(
    media: &Path,
    times: &[u64],
    options: &StillOptions,
    remaining: usize,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<Vec<u8>>, StillError> {
    crate::alhazen_video::capture_stills_native(
        media,
        times,
        options,
        remaining,
        CAPTURE_TIMEOUT,
        cancelled,
    )
    .ok_or(StillError::Capture)?
}

/// First presented frame at or after a requested point, strictly before
/// the cue ends. A gap in a variable-frame-rate video must not reveal the
/// next line. Do not duplicate a later frame to satisfy a missing sample.
pub fn watched_frame(
    media: &Path,
    at: u64,
    end: u64,
    cancelled: impl Fn() -> bool,
) -> Option<Vec<u8>> {
    crate::alhazen_video::bounded_still_jpeg_native(
        media,
        at,
        end,
        crate::alhazen_video::BoundedStillOptions {
            crop_permille: None,
            max_width: 768,
            max_height: None,
            even_dims: true,
            mode: crate::alhazen_video::ResizeMode::Area,
            timeout: CAPTURE_TIMEOUT,
        },
        &cancelled,
    )
    .ok()
    .flatten()
}

/// Report review requests may only crop within the original sample.
pub fn review_frame(
    media: &Path,
    at: u64,
    end: u64,
    crop: Option<[u16; 4]>,
    cancelled: impl Fn() -> bool,
) -> Option<Vec<u8>> {
    // The report selector includes 1ms of preroll for timestamp rounding.
    if end.checked_sub(at)? > 501 {
        return None;
    }
    if let Some([x, y, w, h]) = crop {
        if w < 50
            || h < 50
            || x.checked_add(w)? > 1000
            || y.checked_add(h)? > 1000
            || (w == 1000 && h == 1000)
        {
            return None;
        }
    }
    crate::alhazen_video::bounded_still_jpeg_native(
        media,
        at,
        end,
        crate::alhazen_video::BoundedStillOptions {
            crop_permille: crop,
            max_width: 1920,
            max_height: Some(1920),
            even_dims: true,
            mode: crate::alhazen_video::ResizeMode::Lanczos,
            timeout: CAPTURE_TIMEOUT,
        },
        &cancelled,
    )
    .ok()
    .flatten()
}

/// Ten 50ms RMS bins at most. Do not retain or send raw audio.
pub fn review_levels(
    media: &Path,
    at: u64,
    end: u64,
    cancelled: impl Fn() -> bool,
) -> Option<Vec<i16>> {
    let span = end.checked_sub(at)?;
    if !(1..=501).contains(&span) || cancelled() {
        return None;
    }
    crate::alhazen_audio::review_levels_native(media, at, end, cancelled)
}

/// One local first-track excerpt, stripped of container metadata.
pub fn review_audio(
    media: &Path,
    at: u64,
    end: u64,
    cancelled: impl Fn() -> bool,
) -> Option<Vec<u8>> {
    let span = end.checked_sub(at)?;
    if !(1..=4000).contains(&span) || cancelled() {
        return None;
    }
    crate::alhazen_audio::extract_wav_16k_mono_bytes(media, 0, Some((at, end)), cancelled).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{process::command, tools::resolve_ffmpeg};
    #[test]
    #[ignore = "requires ffmpeg with lavfi and libx264"]
    fn review_is_bounded_and_uses_only_local_levels() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tone.mp4");
        assert!(command(resolve_ffmpeg().unwrap())
            .args([
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:duration=1",
                "-f",
                "lavfi",
                "-i",
                "sine=duration=1",
                "-c:v",
                "libx264",
                "-threads",
                "1"
            ])
            .arg(&path)
            .status()
            .unwrap()
            .success());
        let frame = |crop| review_frame(&path, 100, 600, crop, || false);
        assert!(frame(None).is_some());
        assert!(frame(Some([250, 0, 500, 500])).is_some());
        assert!(frame(Some([501, 0, 500, 500])).is_none());
        assert!(frame(Some([65535, 0, 500, 500])).is_none());
        assert!(review_frame(&path, 0, 502, None, || false).is_none());
        assert!(review_frame(&path, 99, 600, None, || false).is_some());
        assert_eq!(review_levels(&path, 99, 600, || false).unwrap().len(), 10);
        assert!(review_levels(&path, 100, 600, || true).is_none());
        let wav = review_audio(&path, 100, 600, || false).unwrap();
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(wav.len(), 16044);
        assert!(review_audio(&path, 0, 4001, || false).is_none());
        assert!(review_audio(&path, 0, 500, || true).is_none());
        let levels = review_levels(&path, 100, 600, || false).unwrap();
        assert_eq!(levels.len(), 10);
        assert!(levels.iter().all(|v| (-24..=-18).contains(v)));
    }
    #[test]
    #[ignore = "requires ffmpeg with lavfi and libx264"]
    fn watched_frame_never_observes_the_next_presentation_time() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("slow.mp4");
        assert!(command(resolve_ffmpeg().unwrap())
            .args([
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=160x90:rate=2:duration=2",
                "-c:v",
                "libx264",
                "-threads",
                "1"
            ])
            .arg(&source)
            .status()
            .unwrap()
            .success());
        assert!(review_audio(&source, 0, 500, || false).is_none());
        assert!(review_levels(&source, 0, 500, || false).is_none());
        assert!(watched_frame(&source, 100, 500, || false).is_none());
        assert!(watched_frame(&source, 100, 480, || false).is_none());
        assert!(watched_frame(&source, 100, 600, || false).is_some());
        assert!(watched_frame(&source, 500, 1000, || true).is_none());
    }

    #[test]
    fn crop_before_scale_and_extract_multiple_positions() {
        let Ok(ffmpeg) = resolve_ffmpeg() else { return };
        let dir = tempfile::tempdir().expect("workspace");
        let source = dir.path().join("cuts.mp4");
        let status = command(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=black:s=320x180:r=24:d=2",
                "-vf",
                "drawbox=color=white:t=fill:enable='gte(t,1)'",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
            ])
            .arg(&source)
            .status()
            .expect("create source");
        assert!(status.success());
        let cuts = window_cuts(&source, 500, 1500, 0.4);
        assert!(cuts.iter().any(|t| t.abs_diff(1000) < 50), "{cuts:?}");
        let opts = StillOptions {
            encoding: Encoding::Png,
            width: Some(768),
            crop: Some([0.5, 0.0, 0.5, 1.0]),
            jpeg_q: 5,
            webp_quality: 80,
        };
        let frames = capture(&source, &[500, 1250], &opts, 1024 * 1024).expect("batch");
        assert_eq!(frames.len(), 2);
        assert_ne!(frames[0], frames[1]);
        for frame in frames {
            assert_eq!(&frame[0..8], b"\x89PNG\r\n\x1a\n");
            assert_eq!(&frame[16..20], &160_u32.to_be_bytes());
            assert_eq!(&frame[20..24], &180_u32.to_be_bytes());
        }
        assert!(matches!(
            capture(&source, &[500], &opts, 1),
            Err(StillError::Budget)
        ));
    }
}
