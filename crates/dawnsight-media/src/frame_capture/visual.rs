//! Select four observations from one already-authorized, transcoded MP4.
//! No source paths or elapsed wall-clock estimates are used for frame times.

use super::{command, resolve_ffmpeg, VideoClipPreset, CAPTURE_TIMEOUT};
use std::{fs, path::Path, process::Stdio, time::Instant};

mod links;
mod search;
pub use links::VisualLink;
pub use search::{Similarity, VisualSearchError};

const WIDTH: usize = 64;
const HEIGHT: usize = 36;
const PIXELS: usize = WIDTH * HEIGHT;
const RGB_BYTES: usize = PIXELS * 3;
// At most four seconds at the highest host preset (15 fps).
const MAX_FRAMES: usize = 60;

pub struct ClipFrame {
    pub offset_ms: u64,
    pub jpeg: Vec<u8>,
    /// A large one-step change somewhere since the previous selected frame.
    /// A flash, occlusion or cut can all cause this.
    pub abrupt_change: bool,
    pub comparison: Option<VisualLink>,
}

fn difference(a: &[u8; RGB_BYTES], b: &[u8; RGB_BYTES]) -> (usize, bool) {
    let mut score = 0;
    let mut changed = 0;
    for (left, right) in a.as_chunks::<3>().0.iter().zip(b.as_chunks::<3>().0) {
        let delta = left[0]
            .abs_diff(right[0])
            .max(left[1].abs_diff(right[1]))
            .max(left[2].abs_diff(right[2]));
        // Ignore small codec noise and cap very bright differences.
        score += usize::from(delta.saturating_sub(16).min(80));
        changed += usize::from(delta >= 48);
    }
    (score, changed * 5 >= PIXELS * 2)
}

fn select(rgb: &[u8]) -> Option<[(usize, bool); 4]> {
    let (frames, remainder) = rgb.as_chunks::<RGB_BYTES>();
    if !(4..=MAX_FRAMES).contains(&frames.len()) || !remainder.is_empty() {
        return None;
    }
    let last = frames.len() - 1;
    let changes = frames
        .windows(2)
        .map(|pair| difference(&pair[0], &pair[1]).1)
        .collect::<Vec<_>>();
    let mut chosen = vec![0, last];
    // Farthest-first selection preserves short-lived states even when a
    // motion returns to its starting point. Prefer time coverage on ties.
    for target in [last.div_ceil(3), 2 * last / 3] {
        let (index, score) = (1..last)
            .filter(|i| !chosen.contains(i))
            .filter_map(|i| {
                let novelty = chosen
                    .iter()
                    .map(|&j| difference(&frames[i], &frames[j]).0)
                    .min()?;
                let spacing = chosen.iter().map(|&j| i.abs_diff(j)).min()?;
                Some((i, novelty * (2 * last + spacing)))
            })
            .max_by_key(|&(i, score)| (score, std::cmp::Reverse(i.abs_diff(target))))?;
        // With just two stable views, include the frames bordering the
        // transition. For a static clip, space the observations in time.
        let boundary = changes
            .iter()
            .enumerate()
            .filter(|(_, changed)| **changed)
            .flat_map(|(i, _)| [i, i + 1])
            .find(|i| !chosen.contains(i));
        chosen.push(if score == 0 {
            boundary.unwrap_or(index)
        } else {
            index
        });
    }
    chosen.sort_unstable();
    Some(std::array::from_fn(|i| {
        let previous = chosen[i.saturating_sub(1)];
        (chosen[i], changes[previous..chosen[i]].contains(&true))
    }))
}

pub fn sample_clip_frames(clip: &[u8], length_ms: u64) -> Option<[ClipFrame; 4]> {
    sample_for_search(clip, length_ms, &std::sync::atomic::AtomicBool::new(false))
        .map(|sample| sample.frames)
}

/// Short-lived local data only. The host may send the four JPEGs, never the
/// search previews or other candidate frames.
pub struct VisualSample {
    pub frames: [ClipFrame; 4],
    previews: [Box<[u8; RGB_BYTES]>; 4],
}

fn build_visual_sample(
    candidates: crate::alhazen_video::VisualCandidates,
    length_ms: u64,
    cancelled: impl Fn() -> bool,
) -> Option<VisualSample> {
    if cancelled() {
        return None;
    }
    let selection = select(&candidates.previews_rgb)?;
    let previews = candidates.previews_rgb.as_chunks::<RGB_BYTES>().0;
    let comparisons = links::find(
        selection.map(|(i, _)| &previews[i]),
        selection.map(|(_, changed)| changed),
    );
    let quality = crate::alhazen_video::jpeg::ffmpeg_q_to_jpeg_quality(3);
    let mut photos = Vec::with_capacity(4);
    for ((index, changed), comparison) in selection.into_iter().zip(comparisons) {
        if cancelled() {
            return None;
        }
        let frame = candidates.frames.get(index)?;
        if frame.pts_ms >= length_ms {
            return None;
        }
        let jpeg = crate::alhazen_video::jpeg::encode_rgb24(
            &frame.data,
            frame.width,
            frame.height,
            quality,
        )
        .ok()?;
        if jpeg.len() > 1024 * 1024
            || !jpeg.starts_with(&[0xff, 0xd8])
            || !jpeg.ends_with(&[0xff, 0xd9])
        {
            return None;
        }
        photos.push(ClipFrame {
            offset_ms: frame.pts_ms,
            jpeg,
            abrupt_change: changed,
            comparison,
        });
    }
    let photos: [ClipFrame; 4] = photos.try_into().ok()?;
    Some(VisualSample {
        frames: photos,
        previews: selection.map(|(i, _)| Box::new(previews[i])),
    })
}

/// Select four observations directly from a host-authorized source interval `[start_ms, end_ms)`
/// using native `alhazen-core` decoding (zero MP4 re-encoding, zero `ffmpeg`).
pub fn sample_for_search_range(
    media: &Path,
    start_ms: u64,
    end_ms: u64,
    cancel: &std::sync::atomic::AtomicBool,
) -> Option<VisualSample> {
    let cancelled = || cancel.load(std::sync::atomic::Ordering::Relaxed);
    let length_ms = end_ms.checked_sub(start_ms)?;
    if cancelled() || !(1000..=4000).contains(&length_ms) || !media.is_file() {
        return None;
    }
    let candidates = crate::alhazen_video::decode_visual_candidates_from_range(
        media,
        start_ms,
        end_ms,
        MAX_FRAMES,
        CAPTURE_TIMEOUT,
        cancelled,
    )
    .ok()??;
    build_visual_sample(candidates, length_ms, cancelled)
}

pub fn sample_for_search(
    clip: &[u8],
    length_ms: u64,
    cancel: &std::sync::atomic::AtomicBool,
) -> Option<VisualSample> {
    let cancelled = || cancel.load(std::sync::atomic::Ordering::Relaxed);
    if cancelled()
        || !(1000..=4000).contains(&length_ms)
        || clip.is_empty()
        || clip.len() as u64 > VideoClipPreset::High.max_bytes()
    {
        return None;
    }
    if let Ok(native) = crate::alhazen_video::decode_visual_candidates_from_bytes(
        clip,
        length_ms,
        MAX_FRAMES,
        CAPTURE_TIMEOUT,
        cancelled,
    ) {
        return native.and_then(|cand| build_visual_sample(cand, length_ms, cancelled));
    }
    let started = Instant::now();
    let ffmpeg = resolve_ffmpeg().ok()?;
    let dir = tempfile::tempdir().ok()?;
    let input = dir.path().join("clip.mp4");
    fs::write(&input, clip).ok()?;
    // Same decode order and half-open interval in both passes. Preserve the
    // input frame cadence even if the host encoded at the lower preset.
    let run = |filter: &str, options: &[&str], output: &Path| -> Option<()> {
        if cancelled() {
            return None;
        }
        let mut child = command(&ffmpeg)
            .args([
                "-nostdin",
                "-loglevel",
                "error",
                "-protocol_whitelist",
                "file",
                "-i",
            ])
            .arg(&input)
            .args([
                "-map",
                "0:V:0",
                "-an",
                "-sn",
                "-dn",
                "-vf",
                &format!("settb=1/1000,trim=end_pts={length_ms},{filter}"),
                "-fps_mode",
                "passthrough",
                "-threads:v",
                "1",
            ])
            .args(options)
            .arg(output)
            .stderr(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .ok()?;
        super::wait_for_capture(
            &mut child,
            CAPTURE_TIMEOUT.saturating_sub(started.elapsed()),
            cancelled,
        )
        .then_some(())
    };
    let preview = dir.path().join("preview.rgb");
    run(
        "scale=64:36:flags=area,format=rgb24",
        &["-frames:v", &(MAX_FRAMES + 1).to_string(), "-f", "rawvideo"],
        &preview,
    )?;
    if fs::metadata(&preview).ok()?.len() > (MAX_FRAMES * RGB_BYTES) as u64 {
        return None;
    }
    let rgb = fs::read(preview).ok()?;
    let selection = select(&rgb)?;
    let previews = rgb.as_chunks::<RGB_BYTES>().0;
    let comparisons = links::find(
        selection.map(|(i, _)| &previews[i]),
        selection.map(|(_, changed)| changed),
    );
    let indices = selection.map(|(i, _)| format!("eq(n,{i})")).join("+");
    run(
        &format!("select='{indices}'"),
        &[
            "-frames:v",
            "4",
            "-enc_time_base",
            "1:1000",
            "-frame_pts",
            "1",
            "-q:v",
            "3",
            "-pix_fmt",
            "yuvj420p",
        ],
        &dir.path().join("%d.jpg"),
    )?;

    let mut photos = Vec::with_capacity(4);
    for entry in fs::read_dir(dir.path()).ok()? {
        let path = entry.ok()?.path();
        if path.extension().is_none_or(|ext| ext != "jpg") {
            continue;
        }
        let offset_ms = path.file_stem()?.to_str()?.parse::<u64>().ok()?;
        if offset_ms >= length_ms || fs::metadata(&path).ok()?.len() > 1024 * 1024 {
            return None;
        }
        let jpeg = fs::read(path).ok()?;
        if !jpeg.starts_with(&[0xff, 0xd8]) || !jpeg.ends_with(&[0xff, 0xd9]) {
            return None;
        }
        photos.push(ClipFrame {
            offset_ms,
            jpeg,
            abrupt_change: false,
            comparison: None,
        });
    }
    photos.sort_unstable_by_key(|photo| photo.offset_ms);
    let mut photos: [ClipFrame; 4] = photos.try_into().ok()?;
    for ((photo, (_, changed)), comparison) in photos.iter_mut().zip(selection).zip(comparisons) {
        photo.comparison = comparison;
        photo.abrupt_change = changed;
    }
    Some(VisualSample {
        frames: photos,
        previews: selection.map(|(i, _)| Box::new(previews[i])),
    })
}

#[cfg(test)]
mod tests;
