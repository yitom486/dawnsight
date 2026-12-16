use super::*;

fn states(values: &[u8]) -> Vec<u8> {
    values.iter().flat_map(|&v| [v; RGB_BYTES]).collect()
}

#[test]
fn static_and_small_exposure_noise_keep_time_coverage() {
    assert_eq!(
        select(&states(&[0, 2, 5, 7, 1, 4, 3, 8, 4, 3])),
        Some([(0, false), (3, false), (6, false), (9, false)])
    );
}

#[test]
fn single_cut_keeps_both_sides_and_marks_only_the_transition() {
    let frames = states(&[10, 10, 10, 10, 10, 200, 200, 200, 200]);
    assert_eq!(
        select(&frames),
        Some([(0, false), (4, false), (5, true), (8, false)])
    );
}

#[test]
fn brief_local_changes_survive_without_becoming_cuts() {
    let mut frames = states(&[4; 48]);
    // A small object appears for one frame, then elsewhere in the image.
    frames[8 * RGB_BYTES..8 * RGB_BYTES + 36].fill(200);
    frames[25 * RGB_BYTES + 90..25 * RGB_BYTES + 126].fill(200);
    assert_eq!(
        select(&frames),
        Some([(0, false), (8, false), (25, false), (47, false)])
    );
}

#[test]
fn flash_and_return_are_changes_not_a_claim_of_two_cuts() {
    let frames = states(&[0, 0, 0, 220, 0, 0, 0, 0]);
    let selected = select(&frames).unwrap();
    assert!(selected.contains(&(3, true)));
    assert_eq!(selected.iter().filter(|(_, changed)| *changed).count(), 2);
}

#[test]
fn reject_incomplete_excess_and_invalid_input() {
    assert!(select(&states(&[5; 3])).is_none());
    assert!(select(&states(&[5; MAX_FRAMES + 1])).is_none());
    assert!(select(&states(&[5; 6])[1..]).is_none());
    assert!(sample_clip_frames(&[], 4000).is_none());
    assert!(sample_clip_frames(&[1], 999).is_none());
    assert!(sample_clip_frames(&[1], 4001).is_none());
}

fn ffmpeg(directory: &Path, args: &[&str]) -> Vec<u8> {
    let output = command(resolve_ffmpeg().unwrap())
        .current_dir(directory)
        .args(["-loglevel", "error", "-nostdin"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

// Decode each exported JPEG. Check what is actually visible in the middle
// of the frame, independently of the selection timestamps.
fn center_pixels(directory: &Path, pattern: &str) -> Vec<u8> {
    ffmpeg(
        directory,
        &[
            "-i",
            pattern,
            "-vf",
            "crop=16:16,scale=1:1:flags=area,format=gray",
            "-threads:v",
            "1",
            "-f",
            "rawvideo",
            "-",
        ],
    )
}

#[test]
#[ignore = "requires local ffmpeg with lavfi and libx264"]
fn compare_exported_frames_with_single_and_uniform_baselines() {
    // 48 frames per clip. The central patch is white only during the event
    // except for the occlusion, which covers a white patch with a dark box.
    let cases = [
        ("movement",
         "drawbox=x=12:y=64:w=52:h=52:color=white:t=fill:enable='lt(n,10)',drawbox=x=134:y=64:w=52:h=52:color=white:t=fill:enable='between(n,10,13)',drawbox=x=256:y=64:w=52:h=52:color=white:t=fill:enable='gt(n,13)'",
         10..=13, false, false),
        ("occlusion",
         "drawbox=x=110:y=40:w=100:h=100:color=white:t=fill,drawbox=x=130:y=0:w=60:h=180:color=black:t=fill:enable='between(n,4,7)'",
         4..=7, true, false),
        ("cutaway",
         "drawbox=x=0:y=0:w=320:h=180:color=yellow:t=fill:enable='between(n,34,37)'",
         34..=37, false, true),
        ("flash",
         "drawbox=x=0:y=0:w=320:h=180:color=white:t=fill:enable='between(n,23,25)'",
         23..=25, false, true),
    ];
    let mut totals = [0; 3];
    for (name, filter, event, dark, large) in cases {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        ffmpeg(
            path,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=black:size=320x180:rate=12:duration=4",
                "-vf",
                filter,
                "-c:v",
                "libx264",
                "-threads:v",
                "1",
                "clip.mp4",
            ],
        );
        // Original V1 took four frames via fps=4000/length_ms.
        for (vf, suffix) in [
            ("select='eq(n,24)'", "single-%d.jpg"),
            ("fps=4000/4000", "uniform-%d.jpg"),
        ] {
            ffmpeg(
                path,
                &[
                    "-i",
                    "clip.mp4",
                    "-vf",
                    vf,
                    "-fps_mode",
                    "passthrough",
                    "-q:v",
                    "3",
                    "-pix_fmt",
                    "yuvj420p",
                    "-threads:v",
                    "1",
                    suffix,
                ],
            );
        }
        let frames = sample_clip_frames(&fs::read(path.join("clip.mp4")).unwrap(), 4000).unwrap();
        for (i, frame) in frames.iter().enumerate() {
            fs::write(path.join(format!("adaptive-{}.jpg", i + 1)), &frame.jpeg).unwrap();
        }
        let times = frames.each_ref().map(|f| f.offset_ms);
        assert!(times.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(frames.iter().any(|f| f.abrupt_change), large, "{name}");
        let mut hits = [false; 3];
        for (i, pattern) in ["single-%d.jpg", "uniform-%d.jpg", "adaptive-%d.jpg"]
            .iter()
            .enumerate()
        {
            let pixels = center_pixels(path, pattern);
            assert_eq!(pixels.len(), if i == 0 { 1 } else { 4 });
            let visible = |pixel: u8| if dark { pixel < 40 } else { pixel > 180 };
            hits[i] = pixels.iter().any(|p| visible(*p));
            totals[i] += usize::from(hits[i]);
            if i == 2 {
                for (pixel, ms) in pixels.iter().zip(times) {
                    assert_eq!(
                        visible(*pixel),
                        event.contains(&((ms * 12 + 500) / 1000)),
                        "{name} at {ms}"
                    );
                }
                assert!(!visible(pixels[0]) && !visible(pixels[3]));
            }
        }
        eprintln!("{name}: single/uniform/adaptive {hits:?}, sampled ms {times:?}");
        assert!(hits[2], "{name}");
    }
    assert_eq!(totals, [1, 1, 4]);
}

#[test]
fn two_intervening_views_return_to_the_original_in_order() {
    let observations = states(&[0, 0, 0, 180, 180, 0, 0, 70, 70, 0, 0, 0]);
    let result = select(&observations).unwrap();
    assert_eq!(
        result.map(|(i, _)| observations[i * RGB_BYTES]),
        [0, 180, 70, 0]
    );
    assert_eq!(result.map(|(_, change)| change), [false, true, true, true]);
}

#[test]
#[ignore = "requires local ffmpeg with lavfi and libx264"]
fn shortest_clip_and_odd_end_respect_the_actual_frame_rate() {
    let dir = tempfile::tempdir().unwrap();
    for (rate, end_ms, expected_last) in [(6, 1000, 833), (12, 1167, 1083), (15, 4000, 3933)] {
        let name = format!("{rate}.mp4");
        ffmpeg(
            dir.path(),
            &[
                "-f",
                "lavfi",
                "-i",
                &format!("color=blue:size=128x72:rate={rate}:duration=4"),
                "-c:v",
                "libx264",
                "-threads:v",
                "1",
                &name,
            ],
        );
        let frames = sample_clip_frames(&fs::read(dir.path().join(name)).unwrap(), end_ms).unwrap();
        assert_eq!(frames[0].offset_ms, 0);
        assert_eq!(frames[3].offset_ms, expected_last);
        assert!(frames
            .windows(2)
            .all(|pair| pair[0].offset_ms < pair[1].offset_ms));
        assert!(frames.iter().all(|f| !f.abrupt_change));
    }
    assert!(sample_clip_frames(b"damaged media", 1000).is_none());
}
mod links;

#[cfg(unix)]
#[test]
fn visual_cancel_and_timeout_reap_running_child() {
    use std::time::Duration;
    for cancel in [true, false] {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let timeout = if cancel {
            Duration::from_secs(5)
        } else {
            Duration::ZERO
        };
        let started = std::time::Instant::now();
        assert!(!super::super::wait_for_capture(&mut child, timeout, || {
            cancel
        }));
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(child.try_wait().unwrap().is_some());
    }
}
