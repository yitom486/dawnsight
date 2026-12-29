//! Chat screenshots. Explicit still parameters always take precedence over legacy MP4 negotiation.
use super::media::{parse_capture_mode, parse_capture_window_args, parse_scene_threshold};
use super::{require_anchor, snapshot_duration_ms, vision_capable, DawnsightMcpSnapshot};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use dawnsight_core::tool_contract::{self as contract, stills::*};
use dawnsight_media::frame_capture::stills::{self, Encoding, StillError, StillOptions};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

mod history;
pub(crate) use history::FrameHistory;

const INVALID: &str = "截图参数无效，请检查画质、时间或裁剪范围";
const FAILED: &str = "无法获取当前画面";
const TOO_LARGE: &str = "截图总大小超出限制，请减少帧数、降低画质或裁剪画面";
const WINDOW: [&str; 5] = ["centerMs", "atSec", "radiusSec", "beforeSec", "afterSec"];

pub(crate) fn legacy_window(args: &Value) -> bool {
    args.as_object().is_some_and(|map| {
        map.keys()
            .all(|k| WINDOW.contains(&k.as_str()) && args[k].is_u64())
    })
}

pub(crate) fn schema() -> &'static Value {
    static SCHEMA: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    SCHEMA.get_or_init(build_schema)
}

fn build_schema() -> Value {
    let seconds = json!({"type":"integer","minimum":0,"maximum":contract::CAPTURE_MAX_SEC});
    let coordinate = json!({"type":"number","minimum":0,"exclusiveMaximum":1});
    let length = json!({"type":"number","exclusiveMinimum":0,"maximum":1});
    json!({
        "type":"object","additionalProperties":false,
        "properties":{
            "centerMs":{"type":"integer","minimum":0},
            "atSec":{"type":"integer","minimum":0},
            "beforeSec": seconds,"afterSec":seconds,"radiusSec":seconds,
            "timestampsMs":{"type":"array","items":{"type":"integer","minimum":0},"minItems":1,"maxItems":MAX_FRAMES,"uniqueItems":true,
                "description":"Exact requested positions in ms, returned in chronological order. Replaces window, mode and fps. Increase maxFrames for more than 15."},
            "quality":{"type":"string","enum":["low","standard","high","ultra","original"],"default":"standard",
                "description":"Width limits 480, 768, 1280, 1920 or native PNG. original excludes width and lossy formats."},
            "format":{"type":"string","enum":["jpeg","png"],"description":"JPEG unless original quality is requested."},
            "width":{"type":"integer","minimum":MIN_WIDTH,"maximum":MAX_WIDTH,"description":"Override preset width after cropping. Never enlarges."},
            "crop":{"type":"object","additionalProperties":false,"required":["x","y","width","height"],
                "description":"Normalized top-left and size in the source frame. Must fit inside [0,1].",
                "properties":{"x":coordinate,"y":coordinate,"width":length,"height":length}},
            "fps":{"type":"number","minimum":MIN_FPS,"maximum":MAX_FPS,"default":1},
            "maxFrames":{"type":"integer","minimum":1,"maximum":MAX_FRAMES,"default":DEFAULT_FRAMES},
            "mode":{"type":"string","enum":["uniform","scene"],"description":"Uniform by default. Scene prioritizes detected cuts in the requested window."},
            "sceneThreshold":{"type":"number","minimum":contract::SCENE_THRESHOLD_MIN,"maximum":contract::SCENE_THRESHOLD_MAX}
        }
    })
}

fn options(args: &Value) -> Result<StillOptions, &'static str> {
    let (mut width, jpeg_q, webp_quality) = match args.get("quality").map(Value::as_str) {
        Some(Some("low")) => (Some(480), 7, 65),
        None | Some(Some("standard")) => (Some(768), 5, 80),
        Some(Some("high")) => (Some(1280), 3, 90),
        Some(Some("ultra")) => (Some(1920), 2, 95),
        Some(Some("original")) => (None, 2, 100),
        _ => return Err(INVALID),
    };
    let encoding = match args.get("format").map(Value::as_str) {
        None if width.is_none() => Encoding::Png,
        None | Some(Some("jpeg")) => Encoding::Jpeg,
        Some(Some("png")) => Encoding::Png,
        _ => return Err(INVALID),
    };
    if width.is_none() && (encoding != Encoding::Png || args.get("width").is_some()) {
        return Err(INVALID);
    }
    if let Some(value) = args.get("width") {
        width = Some(
            value
                .as_u64()
                .and_then(|v| u32::try_from(v).ok())
                .filter(|v| (MIN_WIDTH..=MAX_WIDTH).contains(v))
                .ok_or(INVALID)?,
        );
    }
    let crop = if let Some(area) = args.get("crop") {
        let coord = |key: &str| area[key].as_f64().ok_or(INVALID);
        let (x, y, w, h) = (coord("x")?, coord("y")?, coord("width")?, coord("height")?);
        if area.as_object().is_none_or(|a| a.len() != 4)
            || x < 0.0
            || y < 0.0
            || x >= 1.0
            || y >= 1.0
            || w <= 0.0
            || h <= 0.0
            || x + w > 1.0
            || y + h > 1.0
        {
            return Err(INVALID);
        }
        Some([x, y, w, h])
    } else {
        None
    };
    Ok(StillOptions {
        encoding,
        width,
        crop,
        jpeg_q,
        webp_quality,
    })
}

#[derive(Clone, Copy, PartialEq)]
struct Scene {
    center: u64,
    start: u64,
    end: u64,
    fps: f64,
    threshold: f32,
    limit: usize,
}

fn plan(
    args: &Value,
    anchor: u64,
    duration: Option<u64>,
    media: &Path,
    cancel: &AtomicBool,
    window: Option<&mut history::Window<'_>>,
) -> Result<(u64, Vec<u64>), &'static str> {
    let limit = match args.get("maxFrames") {
        None => DEFAULT_FRAMES,
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=MAX_FRAMES as u64).contains(n))
            .ok_or(INVALID)? as usize,
    };
    if let Some(value) = args.get("timestampsMs") {
        if WINDOW
            .iter()
            .chain(["fps", "mode", "sceneThreshold"].iter())
            .any(|k| args.get(k).is_some())
        {
            return Err(INVALID);
        }
        let positions = value
            .as_array()
            .filter(|a| !a.is_empty() && a.len() <= limit)
            .ok_or(INVALID)?;
        let mut times = positions
            .iter()
            .map(|p| {
                p.as_u64()
                    .filter(|t| duration.is_none_or(|d| *t < d))
                    .ok_or(INVALID)
            })
            .collect::<Result<Vec<_>, _>>()?;
        times.sort_unstable();
        if times.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(INVALID);
        }
        return Ok((anchor, times));
    }
    if WINDOW
        .iter()
        .any(|k| args.get(k).is_some_and(|v| !v.is_u64()))
    {
        return Err(INVALID);
    }
    let fps = match args.get("fps") {
        None => 1.0,
        Some(v) => v
            .as_f64()
            .filter(|f| (MIN_FPS..=MAX_FPS).contains(f))
            .ok_or(INVALID)?,
    };
    let scene = parse_capture_mode(args);
    if (!scene && args.get("mode").is_some_and(|v| v != "uniform"))
        || args
            .get("sceneThreshold")
            .is_some_and(|v| v.as_f64().is_none_or(|t| !(0.1..=0.9).contains(&t)))
    {
        return Err(INVALID);
    }
    let (before, after) = parse_capture_window_args(args);
    let last = duration.map_or(u64::MAX, |d| d.saturating_sub(100));
    let center = super::transcript::parse_time_center_ms(args, anchor, duration).min(last);
    let start = center.saturating_sub(u64::from(before) * 1000);
    let end = center.saturating_add(u64::from(after) * 1000).min(last);
    let coverage = grid(center, start, end, fps);
    if scene && limit > 1 {
        let threshold = parse_scene_threshold(args);
        let request = Scene {
            center,
            start,
            end,
            fps,
            threshold,
            limit,
        };
        if let Some(times) = window.as_ref().and_then(|w| w.selection(request)) {
            return Ok((center, times));
        }
        if let Ok(cuts) = stills::try_window_cuts(media, start, end, threshold, || {
            cancel.load(Ordering::Acquire)
        }) {
            let times = select(center, &coverage, &cuts, limit);
            if let Some(window) = window {
                window.pending_scene = Some((request, times.clone()));
            }
            return Ok((center, times));
        }
    }
    Ok((center, select(center, &coverage, &[], limit)))
}

fn images(
    media: &Path,
    times: &[u64],
    opts: &StillOptions,
    budget: usize,
    sequence: Option<&mut stills::StillSequence>,
    cancel: &Arc<AtomicBool>,
) -> Result<Vec<Vec<u8>>, StillError> {
    #[cfg(feature = "test-support")]
    if let Some(dir) = std::env::var_os("DAWNSIGHT_MCP_TEST_CAPTURE_FIXTURE_DIR") {
        let dir = Path::new(&dir);
        // Optional stdio test barrier. Reject a second decode for any claimed
        // timestamp, even if the two callers finish in a different order.
        let claims = dir.join("decode-once");
        if claims.is_dir() {
            for time in times {
                std::fs::File::create_new(claims.join(time.to_string()))
                    .map_err(|_| StillError::Capture)?;
            }
            let pause = claims.join("pause");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while pause.exists() {
                if cancel.load(Ordering::Acquire) || std::time::Instant::now() >= deadline {
                    return Err(StillError::Capture);
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        let mut remaining = budget;
        return times
            .iter()
            .enumerate()
            .map(|(index, _)| {
                let ext = opts.encoding.suffix();
                let candidate = dir.join(format!("frame-{index:02}.{ext}"));
                let file = if candidate.is_file() {
                    candidate
                } else {
                    dir.join(format!("frame.{ext}"))
                };
                let data = std::fs::read(file).map_err(|_| StillError::Capture)?;
                remaining = remaining
                    .checked_sub(data.len())
                    .ok_or(StillError::Budget)?;
                Ok(data)
            })
            .collect();
    }
    if let Some(sequence) = sequence {
        return sequence.capture(times, opts, budget, cancel);
    }
    stills::capture_cancellable(media, times, opts, budget, || {
        cancel.load(Ordering::Acquire)
    })
}

#[cfg(test)]
pub(super) fn capture_frame_tool(
    snapshot: &DawnsightMcpSnapshot,
    args: &Value,
    cancel: &Arc<AtomicBool>,
) -> Result<Value, String> {
    capture(snapshot, args, cancel, None)
}

pub(super) fn capture(
    snapshot: &DawnsightMcpSnapshot,
    args: &Value,
    cancel: &Arc<AtomicBool>,
    history: Option<&FrameHistory>,
) -> Result<Value, String> {
    if !vision_capable(snapshot) {
        return Err("当前模型不支持识图截图".into());
    }
    let anchor = require_anchor(snapshot)?;
    let media = Path::new(&anchor.media_path);
    if !media.is_file() {
        return Err(FAILED.into());
    }
    let fields = args.as_object().ok_or(INVALID)?;
    let allowed = schema();
    if fields
        .keys()
        .any(|name| allowed["properties"].get(name).is_none())
    {
        return Err(INVALID.into());
    }
    let opts = options(args)?;
    let history = history.filter(|_| snapshot.online.is_none());
    let mut window = history
        .map(|h| h.start(snapshot))
        .transpose()
        .map_err(|_| FAILED)?;
    let limit = anchor.preview_through_ms();
    if super::transcript::parse_time_center_ms(args, anchor.position_ms, None) > limit {
        return Err("截图超出本轮取证范围".into());
    }
    let (center, times) = plan(
        args,
        anchor.position_ms,
        Some(
            snapshot_duration_ms(snapshot)
                .unwrap_or(u64::MAX)
                .min(limit.saturating_add(1)),
        ),
        media,
        cancel,
        window.as_mut(),
    )?;
    super::check_cancelled(cancel)?;
    let frames = history::load(
        window.as_mut(),
        &times,
        opts,
        cancel,
        |missing, budget, sequence| images(media, missing, &opts, budget, sequence, cancel),
    )
    .map_err(|err| match err {
        StillError::Capture => FAILED,
        StillError::Budget => TOO_LARGE,
    })?;
    let mut content = vec![
        json!({"type":"text","text":format!("anchorMs: {}, centerMs: {center}",anchor.position_ms)}),
    ];
    for (index, (time, bytes)) in times.iter().zip(&frames).enumerate() {
        super::check_cancelled(cancel)?;
        let seconds = if time % 100 == 0 {
            format!("{:.1}", *time as f64 / 1000.0)
        } else {
            format!("{}.{:03}", time / 1000, time % 1000)
        };
        content.push(
            json!({"type":"image","data":STANDARD.encode(bytes),"mimeType":opts.encoding.mime()}),
        );
        content.push(json!({"type":"text","text":format!("frame {index} @ {seconds}s")}));
    }
    super::check_cancelled(cancel)?;
    if let Some(window) = window {
        window
            .finish(snapshot, &times, opts, frames, cancel)
            .map_err(|_| FAILED)?;
    }
    Ok(json!({"content":content,"isError":false}))
}
