//! Short, silent motion previews. Only freshly sampled pixels enter the encoder.
//! In particular, seeking to an earlier keyframe never forwards a source packet.

mod avc;
mod mp4;

use super::{downscale_rgb_fit, ResizeMode, RgbFrame, VideoSession};
use crate::frame_capture::{VideoClipOptions, VideoClipPreset};
use fast_image_resize::Resizer;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

fn slot(pts: Duration, start: Duration, end: Duration, fps: u32) -> Option<u32> {
    // Decide eligibility at decoder precision. Rounding an early timestamp up to
    // the requested millisecond could otherwise admit a frame from outside it.
    if pts < start || pts >= end {
        return None;
    }
    Some(((pts - start).as_nanos() * u128::from(fps) / 1_000_000_000) as u32)
}

pub(crate) fn capture(
    media: &Path,
    start_ms: u64,
    end_ms: u64,
    options: VideoClipOptions,
    cancel: &AtomicBool,
    timeout: Duration,
) -> Option<Vec<u8>> {
    let started = Instant::now();
    let stopped = || cancel.load(Ordering::Acquire) || started.elapsed() >= timeout;
    let duration = end_ms.checked_sub(start_ms)?;
    let preset = options.preset;
    // Zero is the legacy API's default. An alternate audio track cannot be
    // honored by a silent MP4. The public tool separately rejects explicit tracks.
    if options.audio_track_index != 0
        || !(1..=preset.max_duration_ms()).contains(&duration)
        || stopped()
    {
        return None;
    }
    let (width, height, fps) = match preset {
        VideoClipPreset::Low => (240, 134, 3),
        VideoClipPreset::Standard => (320, 180, 4),
        VideoClipPreset::High => (384, 216, 5),
    };
    let start = Duration::from_millis(start_ms);
    let end = Duration::from_millis(end_ms);
    let mut session =
        VideoSession::open_with_output(media, Some(move |pts| pts < start || pts >= end)).ok()?;
    if session
        .stream
        .duration
        .is_some_and(|len| !len.is_zero() && end > len)
    {
        return None;
    }
    if !start.is_zero() {
        session.seek_at_or_before(start);
    }
    let mut resizer = Resizer::new();
    let mut dimensions = None;
    let mut samples: Vec<mp4::Sample> = Vec::new();
    let mut remaining = preset.max_bytes();
    let mut next_slot = 0;
    let mut last_pts = None;
    let mut frame_step = Duration::ZERO;
    let mut reached_end = false;
    // Decode past the boundary if necessary to flush reordered pictures. Never
    // admit pixels by packet timestamp, seek position, or a rounded millisecond.
    let stop_packet = end.saturating_add(Duration::from_millis(500));
    'decode: loop {
        if stopped() {
            return None;
        }
        let packet = session
            .next_video_packet()
            .ok()?
            .filter(|p| p.pts <= stop_packet);
        if let Some(packet) = &packet {
            session.decoder.send_packet(packet).ok()?;
        } else {
            session.decoder.send_eof();
        }
        while let Some(frame) = session.decoder.receive_frame().ok()? {
            if stopped() {
                return None;
            }
            let pts = frame.pts();
            if pts >= end {
                reached_end = true;
                break 'decode;
            }
            // Keep the last decoded cadence even for frames discarded by the
            // preview sampler. Container duration alone cannot prove coverage.
            if let Some(previous) = last_pts.replace(pts) {
                frame_step = pts.checked_sub(previous)?;
            }
            let Some(current) = slot(pts, start, end, fps).filter(|s| *s >= next_slot) else {
                continue;
            };
            // Reject long gaps instead of presenting a frozen image as evidence.
            if current >= next_slot + fps {
                return None;
            }
            next_slot = current + 1;
            // The MP4 clock is in milliseconds. Never move a source picture
            // earlier than its actual PTS, including the first one after a seek.
            let time = (pts - start).as_nanos().div_ceil(1_000_000) as u32;
            if u64::from(time) >= duration {
                continue;
            }
            let rgb = session.frame_to_rgb(&frame)?;
            let scaled = downscale_rgb_fit(
                &mut resizer,
                &rgb,
                width,
                Some(height),
                true,
                ResizeMode::Area,
            )?;
            let size = (scaled.width, scaled.height);
            if dimensions.replace(size).is_some_and(|old| old != size) {
                return None;
            }
            if scaled.data.len() != (scaled.width * scaled.height * 3) as usize {
                return None;
            }
            if samples.last().is_some_and(|previous| time <= previous.time) {
                return None;
            }
            let nal = avc::picture(&scaled, samples.len());
            remaining = remaining.checked_sub(4 + nal.len() as u64)?;
            samples.push(mp4::Sample { time, nal });
        }
        if packet.is_none() {
            break;
        }
    }
    let (w, h) = dimensions?;
    if stopped() || samples.len() < 2 || duration - u64::from(samples.last()?.time) > 1000 {
        return None;
    }
    // At EOF permit the natural duration of the last frame and one tick for
    // rounded container timing. A longer tail would be fabricated evidence.
    if !reached_end
        && end.saturating_sub(last_pts?) > frame_step.saturating_add(Duration::from_millis(1))
    {
        return None;
    }
    let bytes = mp4::movie(w, h, duration as u32, &samples);
    (bytes.len() as u64 <= preset.max_bytes() && !stopped()).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame_capture::{capture_video_clip_with_options, VideoClipPreset};
    use crate::StreamKind;

    #[test]
    fn pre_roll_and_end_boundary_are_excluded_before_rounding() {
        let start = Duration::from_millis(400);
        let end = Duration::from_millis(700);
        let tick = Duration::from_nanos(1);
        assert_eq!(slot(start - tick, start, end, 4), None);
        assert_eq!(slot(start, start, end, 4), Some(0));
        assert_eq!(slot(end - tick, start, end, 4), Some(1));
        assert_eq!(slot(end, start, end, 4), None);
    }

    #[test]
    fn native_mp4_has_only_the_selected_video_and_no_source_metadata() {
        let media = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../dawnsight-player/tests/fixtures/dual-audio.mkv");
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("sample.mp4");
        let options = VideoClipOptions::default();
        let bytes = capture_video_clip_with_options(&media, 250, 1250, options).unwrap();
        assert_eq!(&bytes[4..8], b"ftyp");
        assert!(bytes.len() as u64 <= options.preset.max_bytes());
        std::fs::write(&target, &bytes).unwrap();
        let info = crate::alhazen_probe::probe_file(&target).unwrap();
        assert_eq!(info.duration_ms, Some(1000));
        assert_eq!(info.streams.len(), 1);
        let track = &info.streams[0];
        assert_eq!(track.kind, StreamKind::Video);
        assert_eq!((track.width, track.height), (Some(64), Some(48)));
        assert!(info.chapters.is_empty());
        use alhazen_core::demux::{Demuxer, Mp4Demuxer};
        use alhazen_core::source::MemorySource;
        let mut demux =
            Mp4Demuxer::open(Box::new(MemorySource::new(bytes.clone(), "clip.mp4"))).unwrap();
        let mut pts = Vec::new();
        while let Some(packet) = demux.next_packet().unwrap() {
            pts.push(packet.pts);
        }
        assert_eq!(pts, [50, 250, 550, 750].map(Duration::from_millis));
        // At 10 fps the half-open interval starts at 300 ms and ends before
        // 1,250 ms. Independently decode the precise samples and compare bytes.
        let mut expected = Vec::new();
        for (index, at) in [300, 500, 800, 1000].into_iter().enumerate() {
            let frame = super::super::decode_first_frame_in_range(
                &media,
                at,
                at + 1,
                Duration::from_secs(5),
                || false,
            )
            .unwrap()
            .unwrap();
            expected.push(mp4::Sample {
                time: at as u32 - 250,
                nal: avc::picture(&frame, index),
            });
        }
        assert!(mp4::movie(64, 48, 1000, &expected) == bytes);
    }

    #[test]
    fn maximum_preset_lengths_fit_the_wire_budgets() {
        for (preset, width, height, fps) in [
            (VideoClipPreset::Low, 240, 134, 3),
            (VideoClipPreset::Standard, 320, 180, 4),
            (VideoClipPreset::High, 384, 216, 5),
        ] {
            let frame = RgbFrame {
                pts_ms: 0,
                width,
                height,
                data: [255, 0, 0].repeat((width * height) as usize),
            };
            let duration = preset.max_duration_ms() as u32;
            let pair = [avc::picture(&frame, 0), avc::picture(&frame, 1)];
            let samples = (0..(duration * fps / 1000))
                .map(|i| mp4::Sample {
                    time: i * 1000 / fps,
                    nal: pair[(i % 2) as usize].clone(),
                })
                .collect::<Vec<_>>();
            assert!(
                mp4::movie(width, height, duration, &samples).len() as u64 <= preset.max_bytes()
            );
        }
    }

    #[test]
    fn invalid_windows_tracks_timeout_and_cancellation_return_no_data() {
        let media = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../dawnsight-player/tests/fixtures/dual-audio.mkv");
        let options = VideoClipOptions::default();
        for (start, end) in [(250, 250), (250, 0), (0, 15_001), (12_500, 13_500), (1, 90)] {
            assert!(capture_video_clip_with_options(&media, start, end, options).is_none());
        }
        assert!(capture(
            &media,
            0,
            500,
            options,
            &AtomicBool::new(true),
            Duration::from_secs(1)
        )
        .is_none());
        assert!(capture(
            &media,
            0,
            500,
            options,
            &AtomicBool::new(false),
            Duration::ZERO
        )
        .is_none());
        let second_track = VideoClipOptions {
            preset: VideoClipPreset::High,
            audio_track_index: 1,
        };
        assert!(capture_video_clip_with_options(&media, 0, 500, second_track).is_none());
    }
}
