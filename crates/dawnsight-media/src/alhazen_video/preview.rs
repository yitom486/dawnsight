//! One-shot seek previews use their own local decoder and never touch playback.

use super::{downscale_rgb_fit, first_frame, jpeg, ResizeMode, VideoSession};
use crate::MediaError;
use fast_image_resize::Resizer;
use std::path::Path;
use std::time::{Duration, Instant};

/// The actual presentation time of the encoded picture, rounded to milliseconds.
pub struct SeekPreview {
    pub pts_ms: u64,
    pub jpeg: Vec<u8>,
}

/// First picture at or after the requested time, at most 250 ms later. The
/// inclusive upper bound is enforced at decoder precision before rounding.
/// A slow seek, unindexed gap or cancellation leaves the time label usable.
pub fn seek_preview_jpeg(
    media: &Path,
    target_ms: u64,
    max_ms: u64,
    timeout: Duration,
    cancelled: impl Fn() -> bool,
) -> Result<Option<SeekPreview>, MediaError> {
    let started = Instant::now();
    let stopped = || cancelled() || started.elapsed() >= timeout;
    if target_ms > max_ms || stopped() {
        return Ok(None);
    }
    let start = Duration::from_millis(target_ms);
    let last = Duration::from_millis(max_ms.min(target_ms.saturating_add(250)));
    let end = last + Duration::from_nanos(1);
    let mut session =
        VideoSession::open_with_output(media, Some(move |pts| pts < start || pts >= end))?;
    if stopped()
        || session
            .stream
            .duration
            .is_some_and(|d| !d.is_zero() && start >= d)
    {
        return Ok(None);
    }
    if !start.is_zero() {
        // Interactive previews may not fall back to decoding from the beginning.
        let Ok(landed) = session.demuxer.seek(start) else {
            return Ok(None);
        };
        if landed > start || start - landed > Duration::from_secs(10) {
            return Ok(None);
        }
        session.decoder.flush();
    }
    let Some(frame) = first_frame(&mut session, start, end, 320, stopped)? else {
        return Ok(None);
    };
    drop(session);
    if stopped() {
        return Ok(None);
    }
    let Some(scaled) = downscale_rgb_fit(
        &mut Resizer::new(),
        &frame,
        320,
        Some(180),
        false,
        ResizeMode::Area,
    ) else {
        return Ok(None);
    };
    let jpeg = jpeg::encode_rgb24(&scaled.data, scaled.width, scaled.height, 78)?;
    if stopped() || jpeg.len() > 128 * 1024 {
        return Ok(None);
    }
    Ok(Some(SeekPreview {
        pts_ms: frame.pts_ms,
        jpeg,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(10);

    fn preview(file: &str, target: u64, max: u64) -> Option<SeekPreview> {
        let media = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../dawnsight-player/tests/fixtures")
            .join(file);
        seek_preview_jpeg(&media, target, max, TIMEOUT, || false).unwrap()
    }

    #[test]
    fn invalid_bounds_timeout_and_cancellation_do_not_open_media() {
        let missing = Path::new("no-file");
        for (max, timeout, cancel) in [
            (99, TIMEOUT, false),
            (100, Duration::ZERO, false),
            (100, TIMEOUT, true),
        ] {
            assert!(seek_preview_jpeg(missing, 100, max, timeout, || cancel)
                .unwrap()
                .is_none());
        }
    }

    #[test]
    fn avc_and_hevc_scrub_backwards_with_real_timestamps_and_distinct_pixels() {
        for file in ["h264_10bit.mkv", "hevc_10bit.mp4"] {
            let last = preview(file, 950, 999).unwrap();
            let first = preview(file, 0, 0).unwrap();
            let middle = preview(file, 490, 500).unwrap();
            assert_eq!([last.pts_ms, first.pts_ms, middle.pts_ms], [967, 0, 500]);
            assert_ne!(first.jpeg, middle.jpeg);
            assert_ne!(middle.jpeg, last.jpeg);
            for frame in [last, first, middle] {
                assert!(frame.jpeg.starts_with(&[0xff, 0xd8]));
                assert!(frame.jpeg.ends_with(&[0xff, 0xd9]));
                // Baseline JPEG SOF0. The 320×240 source fits in 240×180.
                assert!(frame
                    .jpeg
                    .windows(9)
                    .any(|header| header == [0xff, 0xc0, 0, 17, 8, 0, 180, 0, 240]));
            }
        }
    }

    #[test]
    fn neither_rounding_nor_eof_can_substitute_an_out_of_range_frame() {
        // The second HEVC picture is just *after* 33 ms but rounds down to it.
        assert!(preview("hevc_10bit.mp4", 1, 33).is_none());
        assert_eq!(preview("hevc_10bit.mp4", 1, 34).unwrap().pts_ms, 33);
        assert!(preview("seek.webm", 1901, 1999).is_none());
        assert_eq!(preview("seek.webm", 101, 200).unwrap().pts_ms, 200);
    }
}
