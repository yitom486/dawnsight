//! Black-box integration gates proving Dawnsight video frame extraction,
//! chat stills (JPEG/PNG crop-before-scale & budget), strict half-open
//! watched/review frames, whole-file timeline scanning, visual retrieval
//! (4-frame selection + earlier-window recall), scene detection, and
//! Y-plane hardsub ROI extraction run end-to-end via Apache-2.0 `alhazen-core`
//! with ZERO `ffmpeg`/`ffprobe`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use dawnsight_media::alhazen_video::{
    extract_frames_at_timestamps, luma_roi_change_score, scan_subtitle_roi, DEFAULT_SUBTITLE_BAND,
};
use dawnsight_media::frame_capture::stills::{
    capture as capture_stills, review_frame, try_window_cuts, watched_frame, window_cuts, Encoding,
    StillError, StillOptions,
};
use dawnsight_media::frame_capture::timeline::{scan as scan_timeline, valid as valid_timeline};
use dawnsight_media::frame_capture::{
    capture_frames, detect_scene_times, sample_clip_frames, sample_for_search_range,
    VisualSearchError, DEFAULT_SCENE_THRESHOLD,
};

fn player_fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../dawnsight-player/tests/fixtures")
        .join(name)
}

fn assert_valid_jpeg(bytes: &[u8]) {
    assert!(
        bytes.len() > 200,
        "jpeg suspiciously small: {} bytes",
        bytes.len()
    );
    assert!(
        bytes.starts_with(&[0xFF, 0xD8, 0xFF, 0xE0]),
        "missing JFIF SOI/APP0"
    );
    assert!(bytes.ends_with(&[0xFF, 0xD9]), "missing JPEG EOI");
}

fn png_dimensions(bytes: &[u8]) -> (u32, u32) {
    assert!(bytes.len() >= 24);
    assert_eq!(&bytes[0..8], b"\x89PNG\r\n\x1a\n");
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    (w, h)
}

#[test]
fn native_capture_frames_and_stills_work_without_ffmpeg() {
    let seek = player_fixture("seek.webm");
    let dir = tempfile::tempdir().expect("tempdir");

    // 1. `capture_frames` produces valid JPEGs on disk for multiple timestamps.
    let paths = capture_frames(&seek, &[0.0, 0.5, 1.4], dir.path()).expect("capture_frames");
    assert_eq!(paths.len(), 3);
    let mut blobs = Vec::new();
    for path in paths {
        let data = std::fs::read(&path).expect("read captured jpg");
        assert_valid_jpeg(&data);
        blobs.push(data);
    }

    // 2. `stills::capture` JPEG & PNG with crop-before-scale (never upscales) + budget error.
    let png_opts = StillOptions {
        encoding: Encoding::Png,
        width: Some(768),
        crop: Some([0.5, 0.0, 0.5, 1.0]),
        jpeg_q: 5,
        webp_quality: 80,
    };
    let pngs = capture_stills(&seek, &[200, 1200], &png_opts, 1024 * 1024).expect("png stills");
    assert_eq!(pngs.len(), 2);
    for png in &pngs {
        // seek.webm is 64x48; right half crop is 32x48; width limit 768 must NOT upscale.
        assert_eq!(png_dimensions(png), (32, 48));
    }

    let downscale_opts = StillOptions {
        encoding: Encoding::Png,
        width: Some(32),
        crop: None,
        jpeg_q: 5,
        webp_quality: 80,
    };
    let small = capture_stills(&seek, &[400], &downscale_opts, 1024 * 1024).expect("scaled png");
    assert_eq!(png_dimensions(&small[0]), (32, 24));

    let jpg_opts = StillOptions {
        encoding: Encoding::Jpeg,
        width: Some(48),
        crop: None,
        jpeg_q: 3,
        webp_quality: 80,
    };
    let jpgs = capture_stills(&seek, &[0, 800, 1600], &jpg_opts, 1024 * 1024).expect("jpg stills");
    assert_eq!(jpgs.len(), 3);
    for jpg in &jpgs {
        assert_valid_jpeg(jpg);
    }

    assert!(matches!(
        capture_stills(&seek, &[200], &png_opts, 1),
        Err(StillError::Budget)
    ));
}

#[test]
fn native_batch_preserves_order_flushes_eof_and_charges_each_image() {
    let seek = player_fixture("seek.webm");
    let timeout = std::time::Duration::from_secs(10);
    assert!(try_window_cuts(&seek, 100, 150, 0.4, || false)
        .unwrap()
        .is_empty());
    assert!(try_window_cuts(&seek, 100, 150, 0.4, || true).is_err());
    let times = [1901, 101, 102, 100, 1999, 0, 101, 1900];
    let frames = extract_frames_at_timestamps(&seek, &times, timeout, || false).unwrap();
    assert_eq!(
        frames.iter().map(|f| f.pts_ms).collect::<Vec<_>>(),
        [1900, 200, 200, 100, 1900, 0, 200, 1900]
    );
    assert_eq!(frames[0].data, frames[7].data);
    let opts = StillOptions {
        encoding: Encoding::Jpeg,
        width: Some(48),
        crop: None,
        jpeg_q: 5,
        webp_quality: 80,
    };
    for times in [[101, 102, 101], [1900, 1901, 1999]] {
        let single = capture_stills(&seek, &times[..1], &opts, 1024 * 1024).unwrap();
        let budget = 3 * single[0].len();
        let batch = capture_stills(&seek, &times, &opts, budget).unwrap();
        assert_eq!(batch, vec![single[0].clone(); 3]);
        assert!(matches!(
            capture_stills(&seek, &times, &opts, budget - 1),
            Err(StillError::Budget)
        ));
    }
    assert!(extract_frames_at_timestamps(&seek, &times, timeout, || true).is_err());
    assert!(
        extract_frames_at_timestamps(&seek, &times, std::time::Duration::ZERO, || false).is_err()
    );
}

#[test]
fn hevc_main10_extracts_rgb_frames_in_request_order() {
    let path = player_fixture("hevc_10bit.mp4");
    // At 30 fps the first picture at or after 950 ms is the final one.
    let frames =
        extract_frames_at_timestamps(&path, &[950, 0, 500], Duration::from_secs(10), || false)
            .unwrap();
    assert_eq!(
        frames.iter().map(|f| f.pts_ms).collect::<Vec<_>>(),
        [967, 0, 500]
    );
    for frame in &frames {
        assert_eq!((frame.width, frame.height), (320, 240));
        assert_eq!(frame.data.len(), 320 * 240 * 3);
        let (pixels, _) = frame.data.as_chunks::<3>();
        assert!(pixels.iter().any(|px| px != &pixels[0]));
    }
    assert!(frames.windows(2).all(|pair| pair[0].data != pair[1].data));
}

#[test]
fn hevc_seek_matches_linear_capture_between_frames_and_beyond_eof() {
    let path = player_fixture("hevc_10bit.mp4");
    let timeout = Duration::from_secs(10);
    let targets = [0, 717, 950, 1100];
    let linear = extract_frames_at_timestamps(&path, &targets, timeout, || false).unwrap();
    assert_eq!(
        linear.iter().map(|f| f.pts_ms).collect::<Vec<_>>(),
        [0, 733, 967, 967]
    );
    for (&target, expected) in targets.iter().zip(&linear).skip(1) {
        let sought = extract_frames_at_timestamps(&path, &[target], timeout, || false).unwrap();
        assert_eq!(sought[0].pts_ms, expected.pts_ms);
        assert!(
            sought[0].data == expected.data,
            "different pixels at {target} ms"
        );
    }
}

#[test]
fn silent_h264_preview_round_trips_through_native_software_decoder() {
    use alhazen_core::backend::Registry;
    use alhazen_core::decode::DecodedFrame;
    use alhazen_core::demux::{Codec, Demuxer, Mp4Demuxer};
    use alhazen_core::source::MemorySource;
    use dawnsight_media::frame_capture::{capture_video_clip_with_options, VideoClipOptions};

    let media = player_fixture("dual-audio.mkv");
    let bytes =
        capture_video_clip_with_options(&media, 250, 1250, VideoClipOptions::default()).unwrap();
    let mut demux = Mp4Demuxer::open(Box::new(MemorySource::new(bytes, "clip.mp4"))).unwrap();
    assert_eq!(demux.streams().len(), 1);
    let stream = &demux.streams()[0];
    assert_eq!(stream.codec, Codec::H264);
    let mut decoder = Registry::empty_with_native()
        .open_video_decoder_from("native", stream, 1, Default::default())
        .unwrap();
    let mut frames = Vec::new();
    loop {
        let packet = demux.next_packet().unwrap();
        if let Some(packet) = &packet {
            decoder.send_packet(packet).unwrap();
        } else {
            decoder.send_eof();
        }
        while let Some(picture) = decoder.receive_frame().unwrap() {
            let DecodedFrame::Yuv(frame) = picture else {
                panic!("expected software-decoded YUV");
            };
            frames.push(frame);
        }
        if packet.is_none() {
            break;
        }
    }

    // The preview stores unfiltered I_PCM blocks, so each luma sample must
    // match the limited-range BT.601 conversion of its source pixel exactly.
    let times = [300, 500, 800, 1000];
    let originals =
        extract_frames_at_timestamps(&media, &times, Duration::from_secs(10), || false).unwrap();
    assert_eq!(frames.len(), times.len());
    assert_eq!(originals.len(), times.len());
    for ((frame, rgb), at) in frames.iter().zip(originals).zip(times) {
        assert_eq!(frame.pts, Duration::from_millis(at - 250));
        assert_eq!((frame.width, frame.height, frame.bit_depth), (64, 48, 8));
        let expected_y = rgb.data.as_chunks::<3>().0.iter().map(|px| {
            let [r, g, b] = px.map(u32::from);
            (16 + ((66 * r + 129 * g + 25 * b + 128) >> 8)) as u8
        });
        let y = &frame.u8_planes().unwrap()[0];
        assert!(y.iter().copied().eq(expected_y), "luma mismatch at {at} ms");
    }
}

#[test]
fn native_watched_and_review_frames_enforce_strict_half_open_bounds() {
    // seek.webm is 10fps (frames at 0, 100, 200, ..., 1900 ms).
    let seek = player_fixture("seek.webm");

    // No frame has PTS in [10, 100): MUST return None (never leak frame at 100ms!).
    assert!(
        watched_frame(&seek, 10, 100, || false).is_none(),
        "frame at end_ms=100 must not leak into [10, 100)"
    );
    assert!(watched_frame(&seek, 10, 90, || false).is_none());

    // [10, 150) includes frame at 100ms -> valid JPEG.
    let inside = watched_frame(&seek, 10, 150, || false).expect("frame at 100ms in [10, 150)");
    assert_valid_jpeg(&inside);

    // Cancellation stops cleanly.
    assert!(watched_frame(&seek, 0, 500, || true).is_none());

    // `review_frame` validates 501ms max window and crop bounds, and produces valid JPEG.
    assert!(review_frame(&seek, 0, 502, None, || false).is_none());
    assert!(review_frame(&seek, 100, 600, Some([501, 0, 500, 500]), || false).is_none());
    assert!(review_frame(&seek, 100, 600, Some([0, 0, 1000, 1000]), || false).is_none());
    assert!(review_frame(&seek, 100, 600, Some([0, 0, 49, 100]), || false).is_none());

    let rev = review_frame(&seek, 99, 600, Some([250, 0, 500, 500]), || false)
        .expect("cropped review frame");
    assert_valid_jpeg(&rev);
}

#[test]
fn native_timeline_scene_and_visual_search_work_without_ffmpeg() {
    let dual = player_fixture("dual-audio.mkv"); // 12s VP9 64x48
    let tracks_mp4 = player_fixture("tracks.mp4"); // VP9 in MP4 container

    // 1. Timeline scan (full cadence + keyframe-only sparse path + cancellation).
    let features = scan_timeline(&dual, 12_000, || false).expect("timeline scan");
    assert!(valid_timeline(&features, 12_000));
    assert!(features.len() >= 10, "features={}", features.len());
    assert!(features.windows(2).all(|w| w[0].at < w[1].at));

    let sparse = scan_timeline(&dual, 601_000, || false).expect("keyframe-only timeline scan");
    assert!(valid_timeline(&sparse, 601_000));
    assert!(!sparse.is_empty());

    assert!(scan_timeline(&dual, 12_000, || true).is_none());

    // 2. Scene detection runs cleanly without ffmpeg.
    let cuts = detect_scene_times(&dual, DEFAULT_SCENE_THRESHOLD).expect("detect_scene_times");
    assert!(cuts.windows(2).all(|w| w[0] <= w[1]));
    let _win_cuts = window_cuts(&dual, 0, 5000, 0.4);

    // 3. Visual 4-frame search directly from source range (zero MP4 encode!) AND from in-memory bytes.
    let cancel = AtomicBool::new(false);
    let sample =
        sample_for_search_range(&dual, 1000, 5000, &cancel).expect("sample_for_search_range");
    assert!(sample
        .frames
        .windows(2)
        .all(|pair| pair[0].offset_ms < pair[1].offset_ms));
    for frame in &sample.frames {
        assert!(frame.offset_ms < 4000);
        assert_valid_jpeg(&frame.jpeg);
    }

    // Earlier-window lookup over watched span works natively without ffmpeg.
    let windows = sample
        .earlier_windows(&dual, &[(5000, 11_000)], &cancel)
        .expect("earlier_windows");
    assert!(windows.len() <= 2);
    for &(a, b) in &windows {
        assert!(a >= 5000 && b <= 11_000 && b > a);
    }

    // Cancellation propagates as VisualSearchError::Cancelled.
    cancel.store(true, Ordering::SeqCst);
    assert!(sample_for_search_range(&dual, 1000, 5000, &cancel).is_none());
    assert_eq!(
        sample.earlier_windows(&dual, &[(5000, 11_000)], &cancel),
        Err(VisualSearchError::Cancelled)
    );

    // MemorySource path: `sample_clip_frames` works natively on VP9 MP4 bytes.
    let mp4_bytes = std::fs::read(&tracks_mp4).expect("read tracks.mp4");
    let mem_frames = sample_clip_frames(&mp4_bytes, 1000).expect("sample_clip_frames memory mp4");
    assert!(mem_frames
        .windows(2)
        .all(|pair| pair[0].offset_ms < pair[1].offset_ms));
    for frame in &mem_frames {
        assert!(frame.offset_ms < 1000);
        assert_valid_jpeg(&frame.jpeg);
    }
}

#[test]
fn native_hardsub_y_plane_roi_extractor_works_without_ffmpeg() {
    let seek = player_fixture("seek.webm"); // 64x48, 2s
    let rois = scan_subtitle_roi(&seek, 0, 1500, 300, DEFAULT_SUBTITLE_BAND, || false)
        .expect("scan_subtitle_roi");
    assert!(rois.len() >= 3, "rois={}", rois.len());
    for roi in &rois {
        assert_eq!(roi.width, 64);
        assert!(
            roi.height >= 8 && roi.height <= 12,
            "roi.height={}",
            roi.height
        );
        assert_eq!(roi.luma.len(), (roi.width * roi.height) as usize);
    }
    assert!(rois.windows(2).all(|w| w[0].pts_ms < w[1].pts_ms));
    // Identical ROI has 0.0 change score; inverted ROI has ~1.0 change score.
    assert_eq!(luma_roi_change_score(&rois[0], &rois[0]), 0.0);
    let mut inverted = rois[0].clone();
    for px in &mut inverted.luma {
        *px = 255 - *px;
    }
    assert!(luma_roi_change_score(&rois[0], &inverted) > 0.5);
}
