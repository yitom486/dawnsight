//! Bounded local previews for whole-file reports. Keep the original PTS
//! (including irregular gaps), never infer a timestamp from the file index.
use super::{command, resolve_ffmpeg, wait_for_capture};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path, process::Stdio, time::Duration};

const PIXELS: usize = 32 * 18;
const LIMIT: usize = 1800;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Feature {
    pub at: u64,
    pub change: u8,
    pub mean: [u8; 3],
    pub edges: u64,
}

impl Feature {
    pub fn distance(&self, other: &Self) -> u32 {
        let shape = (self.edges ^ other.edges).count_ones();
        let color = self
            .mean
            .iter()
            .zip(other.mean)
            .map(|(&a, b)| u32::from(a.abs_diff(b)))
            .max()
            .unwrap_or_default();
        color + shape * 4
    }
}

fn describe(at: u64, bytes: &[u8], previous: &[u8]) -> Feature {
    let mut sums = [0u32; 3];
    let mut grid = [0i32; 72];
    let mut change = 0u32;
    for (i, &v) in bytes.iter().enumerate() {
        let pixel = i / 3;
        sums[i % 3] += u32::from(v);
        grid[(pixel / 32 * 8 / 18) * 9 + pixel % 32 * 9 / 32] += i32::from(v);
        if let Some(&p) = previous.get(i) {
            change += u32::from(v.abs_diff(p).saturating_sub(8));
        }
    }
    // Normalise the uneven 9x8 cell sizes before comparing horizontal edges.
    let mut counts = [0i32; 72];
    for p in 0..PIXELS {
        counts[(p / 32 * 8 / 18) * 9 + p % 32 * 9 / 32] += 3;
    }
    let mut edges = 0u64;
    for i in 0..64 {
        let k = i + i / 8;
        if grid[k] / counts[k] > grid[k + 1] / counts[k + 1] + 8 {
            edges |= 1 << i;
        }
    }
    Feature {
        at,
        change: (change / (PIXELS * 3) as u32) as u8,
        mean: sums.map(|v| (v / PIXELS as u32) as u8),
        edges,
    }
}

pub fn valid(features: &[Feature], duration: u64) -> bool {
    (1..=LIMIT).contains(&features.len())
        && features.iter().all(|f| f.at < duration)
        && features.windows(2).all(|w| w[0].at < w[1].at)
}

pub fn scan(path: &Path, duration: u64, cancelled: impl Fn() -> bool) -> Option<Vec<Feature>> {
    if duration == 0 || duration > i32::MAX as u64 || cancelled() {
        return None;
    }
    if let Ok(native) =
        crate::alhazen_video::scan_timeline_native(path, duration, LIMIT, &cancelled)
    {
        let previews = native?;
        let mut previous = Vec::new();
        let mut features = Vec::with_capacity(previews.len());
        for (at, bytes) in previews {
            if cancelled() {
                return None;
            }
            if bytes.len() != PIXELS * 3 {
                return None;
            }
            features.push(describe(at, &bytes, &previous));
            previous = bytes;
        }
        return valid(&features, duration).then_some(features);
    }
    let dir = tempfile::tempdir().ok()?;
    let step = duration.div_ceil(LIMIT as u64).max(500);
    let filter=format!("settb=1/1000,select='isnan(prev_selected_pts)+gte(pts-prev_selected_pts,{step})',scale=32:18:flags=area");
    let mut cmd = command(&resolve_ffmpeg().ok()?);
    cmd.args([
        "-nostdin",
        "-loglevel",
        "error",
        "-xerror",
        "-protocol_whitelist",
        "file",
        "-threads",
        "2",
    ]);
    // Avoid decoding hours of inter frames just to retain a sparse index.
    if duration > 600_000 {
        cmd.args(["-skip_frame", "nokey"]);
    }
    let mut child = cmd
        .args(["-t", &format!("{duration}ms"), "-i"])
        .arg(path)
        .args([
            "-map",
            "0:V:0",
            "-an",
            "-sn",
            "-dn",
            "-vf",
            &filter,
            "-threads:v",
            "1",
            "-fps_mode",
            "passthrough",
            "-frames:v",
            &(LIMIT + 1).to_string(),
            "-c:v",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "-enc_time_base",
            "1:1000",
            "-f",
            "image2",
            "-frame_pts",
            "1",
        ])
        .arg(dir.path().join("%010d.rgb"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if !wait_for_capture(&mut child, Duration::from_secs(180), &cancelled) || cancelled() {
        return None;
    }
    let mut frames = vec![];
    for entry in fs::read_dir(dir.path()).ok()? {
        let path = entry.ok()?.path();
        let at = path.file_stem()?.to_str()?.parse::<u64>().ok()?;
        if at < duration {
            frames.push((at, path))
        }
    }
    frames.sort_unstable();
    let mut previous = vec![];
    let mut features = vec![];
    for (at, path) in frames {
        if cancelled() {
            return None;
        }
        let bytes = fs::read(path).ok()?;
        if bytes.len() != PIXELS * 3 {
            return None;
        }
        features.push(describe(at, &bytes, &previous));
        previous = bytes;
    }
    valid(&features, duration).then_some(features)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires local FFmpeg with lavfi"]
    fn real_previews_keep_pts_changes_and_allow_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cuts.mp4");
        assert!(command(resolve_ffmpeg().unwrap())
            .args([
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=red:s=160x90:r=10:d=6,drawbox=color=blue:t=fill:enable='between(t,1.4,1.7)'",
                "-sc_threshold",
                "0",
                "-g",
                "10",
                "-c:v",
                "libx264"
            ])
            .arg(&path)
            .status()
            .unwrap()
            .success());
        let all = scan(&path, 6000, || false).unwrap();
        assert_eq!(all.len(), 12);
        assert_eq!(all[3].at, 1500);
        assert!(all[3].change > 90 && all[3].distance(&all[2]) > 120);
        assert!(all[0].distance(&all[11]) < 10);
        let sparse = scan(&path, 601000, || false).unwrap();
        assert_eq!(
            sparse.iter().map(|f| f.at).collect::<Vec<_>>(),
            [0, 1000, 2000, 3000, 4000, 5000]
        );
        let count = std::cell::Cell::new(0);
        assert!(scan(&path, 6000, || {
            count.set(count.get() + 1);
            count.get() > 1
        })
        .is_none());
    }
}
