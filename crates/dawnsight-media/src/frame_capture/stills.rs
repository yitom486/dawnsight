//! Chat stills use an isolated scratch directory and one deadline per request.
use super::{command, resolve_ffmpeg, wait_with_timeout, CAPTURE_TIMEOUT};
use std::{fs, path::Path, process::Stdio, time::Instant};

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

#[derive(Debug)]
pub struct StillOptions {
    pub encoding: Encoding,
    pub width: Option<u32>,
    pub crop: Option<[f64; 4]>,
    pub jpeg_q: u8,
    pub webp_quality: u8,
}

impl StillOptions {
    fn filters(&self) -> String {
        let mut filters = Vec::new();
        if let Some([x, y, w, h]) = self.crop {
            filters.push(format!("crop=w=max(1\\,floor(iw*{w})):h=max(1\\,floor(ih*{h})):x=floor(iw*{x}):y=floor(ih*{y}):exact=1"));
        }
        if let Some(width) = self.width {
            filters.push(format!("scale=min(iw\\,{width}):-1:flags=lanczos"));
        }
        filters.join(",")
    }
}

#[derive(Debug)]
pub enum StillError {
    Capture,
    Budget,
}

/// At most one bounded window is decoded for scene detection, even for multi-hour inputs.
/// Uses native Alhazen decoding first (zero `ffmpeg`), with external fallback.
pub fn window_cuts(media: &Path, start: u64, end: u64, threshold: f32) -> Vec<u64> {
    if let Ok(cuts) = crate::alhazen_video::window_cuts_native(media, start, end, threshold) {
        return cuts;
    }
    let detect = || -> Option<Vec<u64>> {
        let span = end.checked_sub(start)?;
        if span == 0 || span > 14_000 {
            return None;
        }
        let ffmpeg = resolve_ffmpeg().ok()?;
        let log = tempfile::NamedTempFile::new().ok()?;
        let mut child = command(&ffmpeg)
            .args([
                "-nostdin",
                "-hide_banner",
                "-nostats",
                "-ss",
                &format!("{:.3}", start as f64 / 1000.0),
                "-t",
                &format!("{:.3}", span as f64 / 1000.0),
                "-i",
            ])
            .arg(media)
            .args([
                "-an",
                "-sn",
                "-dn",
                "-vf",
                &format!("scale=min(iw\\,320):-2,select='gt(scene,{threshold:.3})',showinfo"),
                "-f",
                "null",
                "-",
            ])
            .stdout(Stdio::null())
            .stderr(log.reopen().ok()?)
            .spawn()
            .ok()?;
        if !wait_with_timeout(&mut child, std::time::Duration::from_secs(5)) {
            return None;
        }
        let bytes = fs::read(log.path()).ok()?;
        Some(
            String::from_utf8_lossy(&bytes)
                .split_whitespace()
                .filter_map(|token| token.strip_prefix("pts_time:")?.parse::<f64>().ok())
                .filter(|s| s.is_finite() && *s >= 0.0)
                .map(|s| start.saturating_add((s * 1000.0).round() as u64))
                .filter(|ms| *ms <= end)
                .collect(),
        )
    };
    detect().unwrap_or_default()
}

pub fn capture(
    media: &Path,
    times: &[u64],
    options: &StillOptions,
    mut remaining: usize,
) -> Result<Vec<Vec<u8>>, StillError> {
    if let Some(native) = crate::alhazen_video::capture_stills_native(
        media,
        times,
        options,
        remaining,
        CAPTURE_TIMEOUT,
    ) {
        return native;
    }
    let ffmpeg = resolve_ffmpeg().map_err(|_| StillError::Capture)?;
    let dir = tempfile::tempdir().map_err(|_| StillError::Capture)?;
    let ext = options.encoding.suffix();
    let output = dir.path().join(format!("frame-%02d.{ext}"));
    let started = Instant::now();
    let mut frames = Vec::with_capacity(times.len());
    let mut single = false;
    while let Some(&first) = times.get(frames.len()) {
        // Decode nearby requests together. A separate seek is cheaper across large gaps.
        // Keep native/large outputs sequential to check their byte budget immediately.
        let pending = &times[frames.len()..];
        let mut count = 1;
        if !single && options.width.is_some_and(|w| w <= 1920) {
            for pair in pending.windows(2) {
                if pair[1].saturating_sub(pair[0]) > 1000 || pair[1].saturating_sub(first) > 14000 {
                    break;
                }
                count += 1;
            }
        }
        let batch = &pending[..count];
        let mut filters = options.filters();
        if count > 1 {
            // Take the first decoded frame crossing each requested presentation time.
            // If two positions resolve to one source frame, fall back to individual seeks.
            let mut select = String::from("select='isnan(prev_t)");
            for ms in &batch[1..] {
                let offset = (ms - first) as f64 / 1000.0;
                select.push_str(&format!("+lt(prev_t,{offset:.3})*gte(t,{offset:.3})"));
            }
            select.push_str("',");
            filters.insert_str(0, &select);
        }
        let timeout = CAPTURE_TIMEOUT
            .checked_sub(started.elapsed())
            .ok_or(StillError::Capture)?;
        let mut cmd = command(&ffmpeg);
        cmd.args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-ss",
            &format!("{}.{:03}", first / 1000, first % 1000),
            "-t",
            &format!("{:.3}", (batch[count - 1] - first) as f64 / 1000.0 + 2.0),
            "-i",
        ])
        .arg(media)
        .args([
            "-frames:v",
            &count.to_string(),
            "-fps_mode",
            "passthrough",
            "-an",
            "-sn",
            "-dn",
            "-threads:v",
            "1",
        ]);
        if !filters.is_empty() {
            cmd.args(["-vf", &filters]);
        }
        match options.encoding {
            Encoding::Jpeg => cmd.args([
                "-c:v",
                "mjpeg",
                "-pix_fmt",
                "yuvj420p",
                "-q:v",
                &options.jpeg_q.to_string(),
            ]),
            Encoding::Png => cmd.args(["-c:v", "png"]),
            Encoding::Webp => cmd.args([
                "-c:v",
                "libwebp",
                "-quality",
                &options.webp_quality.to_string(),
            ]),
        };
        let mut child = cmd
            .arg("-y")
            .arg(&output)
            .stderr(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .map_err(|_| StillError::Capture)?;
        if !wait_with_timeout(&mut child, timeout) {
            return Err(StillError::Capture);
        }
        let files: Vec<_> = (1..=count)
            .map(|n| dir.path().join(format!("frame-{n:02}.{ext}")))
            .collect();
        if count > 1 && files.iter().any(|p| !p.is_file()) {
            for path in files.iter().filter(|p| p.is_file()) {
                fs::remove_file(path).map_err(|_| StillError::Capture)?;
            }
            single = true;
            continue;
        }
        for path in files {
            let size = fs::metadata(&path).map_err(|_| StillError::Capture)?.len();
            if size == 0 {
                return Err(StillError::Capture);
            }
            if size > remaining as u64 {
                return Err(StillError::Budget);
            }
            remaining -= size as usize;
            frames.push(fs::read(&path).map_err(|_| StillError::Capture)?);
            fs::remove_file(&path).map_err(|_| StillError::Capture)?;
        }
    }
    Ok(frames)
}

/// First presented frame at or after a requested point, strictly before
/// the cue ends. A gap in a variable-frame-rate video must not reveal the
/// next line. Do not duplicate a later frame to satisfy a missing sample.
/// Uses native Alhazen decoding first (zero `ffmpeg`), with external fallback.
pub fn watched_frame(
    media: &Path,
    at: u64,
    end: u64,
    cancelled: impl Fn() -> bool,
) -> Option<Vec<u8>> {
    match crate::alhazen_video::bounded_still_jpeg_native(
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
    ) {
        Ok(result) => result,
        Err(_) => bounded_frame(media, at, end, None, cancelled),
    }
}

/// Report review requests may only crop within the original sample.
/// Uses native Alhazen decoding first (zero `ffmpeg`), with external fallback.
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
    let mut filters = String::new();
    if let Some([x, y, w, h]) = crop {
        if w < 50
            || h < 50
            || x.checked_add(w)? > 1000
            || y.checked_add(h)? > 1000
            || (w == 1000 && h == 1000)
        {
            return None;
        }
        filters = format!("crop=iw*{w}/1000:ih*{h}/1000:iw*{x}/1000:ih*{y}/1000:exact=1,");
    }
    match crate::alhazen_video::bounded_still_jpeg_native(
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
    ) {
        Ok(result) => result,
        Err(_) => {
            filters.push_str("scale=w='min(iw,1920)':h='min(ih,1920)':force_original_aspect_ratio=decrease:force_divisible_by=2:flags=lanczos");
            bounded_frame(media, at, end, Some(&filters), cancelled)
        }
    }
}

/// Ten 50ms RMS bins at most. Do not retain or send raw audio.
/// Uses native Alhazen decoding first (zero `ffmpeg`), with external fallback.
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
    if let Some(levels) = crate::alhazen_audio::review_levels_native(media, at, end, &cancelled) {
        return Some(levels);
    }
    let bytes = review_pcm(media, at, span.min(500), 8000, cancelled)?;
    Some(
        bytes
            .chunks(800)
            .map(|bin| {
                let power = bin
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|s| (f64::from(i16::from_le_bytes(*s)) / 32768.).powi(2))
                    .sum::<f64>()
                    / (bin.len() / 2) as f64;
                (10. * power.log10()).max(-96.).round() as i16
            })
            .collect(),
    )
}

fn review_pcm(
    media: &Path,
    at: u64,
    span: u64,
    rate: u32,
    cancelled: impl Fn() -> bool,
) -> Option<Vec<u8>> {
    let ffmpeg = resolve_ffmpeg().ok()?;
    let dir = tempfile::tempdir().ok()?;
    let output = dir.path().join("audio.pcm");
    let mut child = command(&ffmpeg)
        .args([
            "-nostdin",
            "-loglevel",
            "error",
            "-protocol_whitelist",
            "file",
            "-ss",
            &format!("{at}ms"),
            "-t",
            &format!("{span}ms"),
            "-i",
        ])
        .arg(media)
        .args([
            "-map",
            "0:a:0",
            "-vn",
            "-sn",
            "-dn",
            "-ac",
            "1",
            "-ar",
            &rate.to_string(),
            "-t",
            &format!("{span}ms"),
            "-f",
            "s16le",
        ])
        .arg(&output)
        .stderr(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .ok()?;
    if !super::wait_for_capture(&mut child, CAPTURE_TIMEOUT, &cancelled)
        || cancelled()
        || fs::metadata(&output).ok()?.len() > span * u64::from(rate) / 500
    {
        return None;
    }
    let bytes = fs::read(&output).ok()?;
    if bytes.is_empty() || !bytes.len().is_multiple_of(2) {
        return None;
    }
    Some(bytes)
}

/// One local first-track excerpt, stripped of container metadata.
/// Uses native Alhazen decoding first (zero `ffmpeg`), with external fallback.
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
    if let Ok(wav) =
        crate::alhazen_audio::extract_wav_16k_mono_bytes(media, 0, Some((at, end)), &cancelled)
    {
        return Some(wav);
    }
    let pcm = review_pcm(media, at, span, 16000, cancelled)?;
    let size = u32::try_from(pcm.len()).ok()?;
    let mut wav = Vec::with_capacity(pcm.len() + 44);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(size + 36).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    for value in [1u16, 1] {
        wav.extend_from_slice(&value.to_le_bytes());
    }
    for value in [16000u32, 32000] {
        wav.extend_from_slice(&value.to_le_bytes());
    }
    for value in [2u16, 16] {
        wav.extend_from_slice(&value.to_le_bytes());
    }
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&size.to_le_bytes());
    wav.extend_from_slice(&pcm);
    Some(wav)
}

fn bounded_frame(
    media: &Path,
    at: u64,
    end: u64,
    detail: Option<&str>,
    cancelled: impl Fn() -> bool,
) -> Option<Vec<u8>> {
    let remaining = end.checked_sub(at)?.min(2000);
    if remaining == 0 || cancelled() {
        return None;
    }
    let ffmpeg = resolve_ffmpeg().ok()?;
    let dir = tempfile::tempdir().ok()?;
    let output = dir.path().join("still.jpg");
    let scale = detail.unwrap_or(r"scale=min(iw\,768):-2:flags=area");
    let filter = format!("settb=1/1000,trim=start_pts=0:end_pts={remaining},{scale}");
    let mut child = command(&ffmpeg)
        .args([
            "-nostdin",
            "-loglevel",
            "error",
            "-protocol_whitelist",
            "file",
        ])
        .args([
            "-ss",
            &format!("{at}ms"),
            "-t",
            &format!("{remaining}ms"),
            "-i",
        ])
        .arg(media)
        .args(["-map", "0:V:0", "-an", "-sn", "-dn", "-map_metadata", "-1"])
        .args(["-vf", &filter, "-frames:v", "1", "-fps_mode", "passthrough"])
        .args(["-threads:v", "1", "-q:v", "3", "-pix_fmt", "yuvj420p"])
        .arg(&output)
        .stderr(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .ok()?;
    if !super::wait_for_capture(&mut child, CAPTURE_TIMEOUT, &cancelled)
        || cancelled()
        || fs::metadata(&output).ok()?.len() > 1024 * 1024
    {
        return None;
    }
    let data = fs::read(output).ok()?;
    (data.starts_with(&[0xff, 0xd8]) && data.ends_with(&[0xff, 0xd9])).then_some(data)
}

#[cfg(test)]
mod tests {
    use super::*;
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
