use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};

use crate::snapshot::{resolve_snapshot_path, DawnsightMcpSnapshot};
use dawnsight_core::tool_contract::{
    resolve_clip_interval, AudioClipFormat, ClipIntervalError, VideoClipQuality,
    AUDIO_CLIP_DEFAULT_AFTER_SEC, AUDIO_CLIP_DEFAULT_BEFORE_SEC, AUDIO_CLIP_MAX_DURATION_SEC,
    DEFAULT_AUDIO_TRACK_INDEX, MAX_AUDIO_TRACK_INDEX, VIDEO_CLIP_DEFAULT_AFTER_SEC,
    VIDEO_CLIP_DEFAULT_BEFORE_SEC,
};
use dawnsight_media::frame_capture::{
    AudioClipEncoding, AudioClipOptions, VideoClipOptions, VideoClipPreset, DEFAULT_SCENE_THRESHOLD,
};
use dawnsight_notes::proposal::{build_proposal, save_latest_proposal};

use super::transcript::{parse_time_center_ms, parse_window_args};
use super::{require_anchor, snapshot_duration_ms, text_result, vision_capable};

pub(super) fn propose_video_annotation(
    snapshot: &DawnsightMcpSnapshot,
    args: &Value,
) -> Result<Value, String> {
    let anchor = require_anchor(snapshot)?;
    let body = args
        .get("body")
        .and_then(Value::as_str)
        .ok_or_else(|| "缺少 body".to_string())?;
    let position_ms = args
        .get("positionMs")
        .and_then(Value::as_u64)
        .unwrap_or(anchor.position_ms);
    let include_quotes = args
        .get("includeQuotes")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let anchor_cue_index = args
        .get("anchorCueIndex")
        .and_then(Value::as_u64)
        .map(|value| value as u32);
    let quote_cue_indices = args.get("quoteCueIndices").and_then(|value| {
        value.as_array().map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_u64().map(|index| index as u32))
                .collect::<Vec<_>>()
        })
    });
    let quote_hint = args
        .get("quoteHint")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string);
    let subtitle_choice_id = args
        .get("subtitleChoiceId")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| anchor.subtitle_choice_id.clone());

    let proposal = build_proposal(
        &anchor.media_path,
        position_ms,
        body,
        subtitle_choice_id,
        anchor_cue_index,
        quote_cue_indices.filter(|items| !items.is_empty()),
        quote_hint,
        include_quotes,
    )?;

    let workspace = workspace_from_snapshot_path()?;
    save_latest_proposal(&workspace, &proposal)?;

    text_result(&json!({
        "status": "pending_confirmation",
        "proposalId": proposal.proposal_id,
        "message": "批注提议已生成，请用户在 Dawnsight 界面确认后再写入笔记库。",
        "previewMarkdown": proposal.preview_markdown,
    }))
}

fn workspace_from_snapshot_path() -> Result<PathBuf, String> {
    let snapshot_path =
        resolve_snapshot_path().ok_or_else(|| "无法定位 Agent 工作目录".to_string())?;
    snapshot_path
        .parent()
        .and_then(|path| path.parent())
        .map(PathBuf::from)
        .ok_or_else(|| "无法定位 Agent 工作目录".to_string())
}

pub(crate) fn video_clip(
    snapshot: &DawnsightMcpSnapshot,
    args: &Value,
    cancel: &AtomicBool,
) -> Option<Value> {
    let anchor = snapshot.anchor.as_ref()?;
    let duration = snapshot_duration_ms(snapshot)?;
    let center = parse_time_center_ms(args, anchor.position_ms, Some(duration));
    let (before, after) = parse_capture_window_args(args);
    let start = center.saturating_sub(u64::from(before) * 1000);
    let end = center.saturating_add(u64::from(after) * 1000).min(duration);
    if end <= start || end > anchor.position_ms || parse_capture_mode(args) {
        return None;
    }
    let media = std::path::Path::new(&anchor.media_path);
    if !media.is_file() {
        return None;
    }
    let bytes = clip_bytes_with_options(media, start, end, VideoClipQuality::Low, cancel)?;
    Some(json!({"isError": false, "content": [
        {"type":"text","text":format!("anchorMs: {}, startMs: {start}, endMs: {end}, audio: none", anchor.position_ms)},
        {"type":"resource","resource":{
            "uri":format!("dawnsight://clip/{}/{start}-{end}", anchor.sent_at_ms),
            "mimeType":"video/mp4","blob":STANDARD.encode(bytes)
        }}
    ]}))
}

fn clip_bytes_with_options(
    media: &std::path::Path,
    start: u64,
    end: u64,
    quality: VideoClipQuality,
    cancel: &AtomicBool,
) -> Option<Vec<u8>> {
    #[cfg(feature = "test-support")]
    if let Some(dir) = std::env::var_os("DAWNSIGHT_MCP_TEST_CAPTURE_FIXTURE_DIR") {
        let dir = PathBuf::from(dir);
        if dir.join("pause-clip").exists() {
            fs::write(dir.join("clip-started"), []).ok()?;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
            while dir.join("pause-clip").exists() {
                if cancel.load(Ordering::Acquire) || std::time::Instant::now() >= deadline {
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        return fs::read(dir.join("clip.mp4"))
            .ok()
            .filter(|bytes| !bytes.is_empty());
    }
    let preset = match quality {
        VideoClipQuality::Low => VideoClipPreset::Low,
        VideoClipQuality::Standard => VideoClipPreset::Standard,
        VideoClipQuality::High => VideoClipPreset::High,
    };
    dawnsight_media::frame_capture::capture_video_clip_cancellable(
        media,
        start,
        end,
        VideoClipOptions {
            preset,
            ..VideoClipOptions::default()
        },
        cancel,
    )
}

fn audio_clip_bytes(
    media: &std::path::Path,
    start: u64,
    end: u64,
    format: AudioClipFormat,
    audio_track_index: u32,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, String> {
    #[cfg(feature = "test-support")]
    if let Some(dir) = std::env::var_os("DAWNSIGHT_MCP_TEST_CAPTURE_FIXTURE_DIR") {
        let filename = match format {
            AudioClipFormat::Mp3 => "clip.mp3",
            AudioClipFormat::Wav => "clip.wav",
        };
        let _ = audio_track_index;
        return fs::read(PathBuf::from(dir).join(filename))
            .ok()
            .filter(|bytes| !bytes.is_empty())
            .ok_or_else(|| "无法截取当前媒体音频片段，请确认存在可用音轨".to_string());
    }
    let encoding = match format {
        AudioClipFormat::Mp3 => AudioClipEncoding::Mp3,
        AudioClipFormat::Wav => AudioClipEncoding::Wav,
    };
    dawnsight_media::frame_capture::capture_audio_clip_cancellable(
        media,
        start,
        end,
        AudioClipOptions {
            encoding,
            audio_track_index,
        },
        || cancel.load(Ordering::Acquire),
    )
    .map_err(|_| "无法截取完整音频片段，请缩短时间范围或检查音轨".to_string())
}

fn parse_audio_track_index(args: &Value) -> Result<u32, String> {
    match args.get("audioTrackIndex") {
        None | Some(Value::Null) => Ok(DEFAULT_AUDIO_TRACK_INDEX),
        Some(value) => {
            let index = value
                .as_u64()
                .ok_or_else(|| "audioTrackIndex 必须为非负整数".to_string())?;
            if index > u64::from(MAX_AUDIO_TRACK_INDEX) {
                return Err(format!("audioTrackIndex 不能超过 {MAX_AUDIO_TRACK_INDEX}"));
            }
            Ok(index as u32)
        }
    }
}

#[derive(Clone, Copy)]
enum Clip {
    Audio,
    Video(VideoClipQuality),
}

/// Both clip tools reject ambiguous windows before reading media. Other tools
/// may use the looser, precedence-based window rules for transcript browsing.
fn clip_interval(
    args: &Value,
    anchor_ms: u64,
    duration_ms: Option<u64>,
    clip: Clip,
) -> Result<(u64, u64), String> {
    let (max_side, max_duration, before, after) = match clip {
        Clip::Audio => (
            AUDIO_CLIP_MAX_DURATION_SEC,
            AUDIO_CLIP_MAX_DURATION_SEC,
            AUDIO_CLIP_DEFAULT_BEFORE_SEC,
            AUDIO_CLIP_DEFAULT_AFTER_SEC,
        ),
        Clip::Video(quality) => (
            VideoClipQuality::Low.max_duration_sec(),
            quality.max_duration_sec(),
            VIDEO_CLIP_DEFAULT_BEFORE_SEC,
            VIDEO_CLIP_DEFAULT_AFTER_SEC,
        ),
    };
    let fields = args.as_object().ok_or("片段参数无效")?;
    for (key, value) in fields {
        let valid = match (clip, key.as_str()) {
            (Clip::Video(_), "quality") | (Clip::Audio, "format") => value.is_string(),
            (Clip::Video(_), "audioTrackIndex") => {
                return Err("视频片段不含声音，请单独请求所选音轨的音频片段".into())
            }
            (Clip::Audio, "audioTrackIndex") => value.is_u64(),
            (_, "startMs" | "endMs" | "centerMs" | "atSec") => value.is_u64(),
            (_, "beforeSec" | "afterSec") => {
                value.as_u64().is_some_and(|v| v <= u64::from(max_side))
            }
            (_, "radiusSec") => value.as_u64().is_some_and(|v| v <= u64::from(max_side / 2)),
            _ => false,
        };
        if !valid {
            return Err("片段参数无效，请检查时间范围和输出选项".into());
        }
    }
    let has = |key: &str| fields.contains_key(key);
    let explicit = has("startMs") || has("endMs");
    let sides = has("beforeSec") || has("afterSec");
    if explicit && (sides || has("radiusSec") || has("centerMs") || has("atSec"))
        || has("centerMs") && has("atSec")
        || sides && has("radiusSec")
    {
        return Err("请只指定一种片段时间范围，避免混用起止时间、中心时间或窗口长度".into());
    }
    let center = parse_time_center_ms(args, anchor_ms, None);
    let (before, after) = parse_window_args(args, before, after);
    resolve_clip_interval(
        args.get("startMs").and_then(Value::as_u64),
        args.get("endMs").and_then(Value::as_u64),
        center,
        before,
        after,
        anchor_ms,
        duration_ms,
        max_duration,
    )
    .map_err(|error| map_clip_interval_error(error, max_duration))
}

fn parse_video_quality(args: &Value) -> Result<VideoClipQuality, String> {
    match args.get("quality") {
        None | Some(Value::Null) => Ok(VideoClipQuality::Standard),
        Some(value) => value
            .as_str()
            .and_then(VideoClipQuality::parse)
            .ok_or_else(|| "quality 仅支持 low、standard 或 high".to_string()),
    }
}

fn parse_audio_format(args: &Value) -> Result<AudioClipFormat, String> {
    match args.get("format") {
        None | Some(Value::Null) => Ok(AudioClipFormat::default()),
        Some(value) => value
            .as_str()
            .and_then(AudioClipFormat::parse)
            .filter(|format| *format == AudioClipFormat::Wav)
            .ok_or_else(|| "当前仅支持 WAV 音频片段".to_string()),
    }
}

fn map_clip_interval_error(error: ClipIntervalError, max_duration_sec: u32) -> String {
    match error {
        ClipIntervalError::BeyondMedia => "片段超出当前媒体时长，请缩短时间范围".to_string(),
        ClipIntervalError::MissingPair => "startMs 与 endMs 必须同时提供".to_string(),
        ClipIntervalError::InvalidRange => "片段时间区间无效，endMs 必须大于 startMs".to_string(),
        ClipIntervalError::ExceedsSpoilerAnchor => {
            "片段结束时间不能超过当前播放锚点（防剧透限制）".to_string()
        }
        ClipIntervalError::ExceedsMaxDuration => {
            format!("片段时长不能超过 {max_duration_sec} 秒")
        }
    }
}

/// How `dawnsight_capture_audio_clip` delivers encoded audio bytes.
///
/// Standard MCP 2025-03-26+ clients (`codex-mcp-client`, `gemini-cli`, etc.)
/// consume `type: "audio"` directly. Clients that drop `type: "audio"` but
/// offload binary `type: "resource"` blocks to local files readable by the
/// model (e.g. `antigravity-client`) receive an embedded audio resource instead
/// with zero payload duplication.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum AudioDeliveryMode {
    #[default]
    InlineAudio,
    EmbeddedResource,
}

impl AudioDeliveryMode {
    pub(crate) fn for_client_name(client_name: Option<&str>) -> Self {
        let Some(name) = client_name.map(str::trim) else {
            return Self::InlineAudio;
        };
        if name.to_ascii_lowercase().starts_with("antigravity") {
            Self::EmbeddedResource
        } else {
            Self::InlineAudio
        }
    }
}

pub(crate) fn capture_video_clip_cancellable(
    snapshot: &DawnsightMcpSnapshot,
    args: &Value,
    cancel: &AtomicBool,
) -> Result<Value, String> {
    if snapshot.online.is_some() {
        return Err("在线视频暂不支持截取本地原生视频片段，请改用字幕或截图".to_string());
    }
    if !vision_capable(snapshot) {
        return Err("当前会话未启用画面能力".to_string());
    }
    let anchor = require_anchor(snapshot)?;
    let media = Path::new(&anchor.media_path);
    if !media.is_file() {
        return Err("无法读取当前本地视频文件".to_string());
    }
    let quality = parse_video_quality(args)?;
    let (start_ms, end_ms) = clip_interval(
        args,
        anchor.position_ms,
        snapshot_duration_ms(snapshot),
        Clip::Video(quality),
    )?;

    let bytes = clip_bytes_with_options(media, start_ms, end_ms, quality, cancel)
        .ok_or_else(|| "无法截取视频片段，请缩短时间范围或改用截图".to_string())?;
    super::check_cancelled(cancel)?;
    let byte_len = bytes.len();
    Ok(json!({
        "isError": false,
        "content": [
            {
                "type": "text",
                "text": format!(
                    "anchorMs: {}, startMs: {start_ms}, endMs: {end_ms}, quality: {}, audio: none, bytes: {byte_len}",
                    anchor.position_ms,
                    quality.as_str(),
                )
            },
            {
                "type": "resource",
                "resource": {
                    "uri": format!("dawnsight://clip/{}/{start_ms}-{end_ms}.mp4", anchor.sent_at_ms),
                    "mimeType": "video/mp4",
                    "blob": STANDARD.encode(bytes),
                }
            }
        ]
    }))
}

pub(crate) fn capture_audio_clip_tool_with_delivery(
    snapshot: &DawnsightMcpSnapshot,
    args: &Value,
    delivery: AudioDeliveryMode,
    cancel: &AtomicBool,
) -> Result<Value, String> {
    if snapshot.online.is_some() {
        return Err("在线视频暂不支持截取本地音频片段，请改用字幕".to_string());
    }
    let anchor = require_anchor(snapshot)?;
    let media = Path::new(&anchor.media_path);
    if !media.is_file() {
        return Err("无法读取当前本地媒体文件".to_string());
    }
    let format = parse_audio_format(args)?;
    let audio_track_index = parse_audio_track_index(args)?;
    let (start_ms, end_ms) = clip_interval(
        args,
        anchor.position_ms,
        snapshot_duration_ms(snapshot),
        Clip::Audio,
    )?;

    let bytes = audio_clip_bytes(media, start_ms, end_ms, format, audio_track_index, cancel)?;
    super::check_cancelled(cancel)?;
    let byte_len = bytes.len();
    let encoded = STANDARD.encode(bytes);
    let media_block = match delivery {
        AudioDeliveryMode::InlineAudio => json!({
            "type": "audio",
            "data": encoded,
            "mimeType": format.mime_type(),
        }),
        AudioDeliveryMode::EmbeddedResource => json!({
            "type": "resource",
            "resource": {
                "uri": format!(
                    "dawnsight://audio/{}/{start_ms}-{end_ms}.{}",
                    anchor.sent_at_ms,
                    format.as_str(),
                ),
                "mimeType": format.mime_type(),
                "blob": encoded,
            }
        }),
    };
    Ok(json!({
        "isError": false,
        "content": [
            {
                "type": "text",
                "text": format!(
                    "anchorMs: {}, startMs: {start_ms}, endMs: {end_ms}, format: {}, audioTrackIndex: {audio_track_index}, bytes: {byte_len}",
                    anchor.position_ms,
                    format.as_str(),
                )
            },
            media_block
        ]
    }))
}

/// Non-semantic audio signals around a time point (P7-M2): silence intervals
/// and loudness-spike candidates. Never laughter/applause/music labels —
/// the detectors cannot distinguish them (review decision).
pub(super) fn audio_marks(
    snapshot: &DawnsightMcpSnapshot,
    args: &Value,
    cancel: &AtomicBool,
) -> Result<Value, String> {
    use dawnsight_media::audio_marks::AudioMarks;
    let anchor = require_anchor(snapshot)?;
    let media_path = PathBuf::from(&anchor.media_path);
    if !media_path.is_file() {
        return Err("无法读取当前媒体音频".to_string());
    }
    let duration_ms = snapshot_duration_ms(snapshot);
    let center_ms = parse_time_center_ms(args, anchor.position_ms, duration_ms);
    // Same window language as the transcript tools; audio-only decode is cheap
    // but still bounded (300 s per side, default 60/60).
    let (before_sec, after_sec) = parse_window_args(args, 60, 60);
    let from_ms = center_ms.saturating_sub(u64::from(before_sec) * 1000);
    let to_ms = center_ms
        .saturating_add(u64::from(after_sec) * 1000)
        .min(duration_ms.unwrap_or(u64::MAX));
    if to_ms <= from_ms {
        return Err("音频分析时间窗无效".to_string());
    }
    let AudioMarks { silences, peaks } =
        dawnsight_media::alhazen_audio::analyze_audio_window(&media_path, from_ms, to_ms, || {
            cancel.load(Ordering::Acquire)
        })
        .map_err(|_| "无法分析当前媒体音频".to_string())?;
    Ok(json!({
        "content": [{
            "type": "text",
            "text": serde_json::to_string_pretty(&json!({
                "anchorMs": anchor.position_ms,
                "centerMs": center_ms,
                "silences": silences,
                "peaks": peaks,
            })).unwrap_or_default(),
        }],
        "isError": false
    }))
}

pub(super) fn parse_capture_window_args(args: &Value) -> (u32, u32) {
    dawnsight_core::tool_contract::resolve_capture_window(
        args.get("beforeSec").and_then(Value::as_u64),
        args.get("afterSec").and_then(Value::as_u64),
        args.get("radiusSec").and_then(Value::as_u64),
    )
}

/// P7-M1 opt-in sampling: `"scene"` merges scene cuts into the coverage grid.
/// Anything else (or absent) keeps the uniform behavior unchanged.
pub(super) fn parse_capture_mode(args: &Value) -> bool {
    dawnsight_core::tool_contract::is_scene_mode(args.get("mode").and_then(Value::as_str))
}

pub(super) fn parse_scene_threshold(args: &Value) -> f32 {
    dawnsight_core::tool_contract::clamp_scene_threshold(
        args.get("sceneThreshold").and_then(Value::as_f64),
        DEFAULT_SCENE_THRESHOLD,
    )
}

/// `--dawnsight-mcp` 子进程不持有播放器：seek 请求写入会话目录的控制文件，
/// 由主 GUI 进程的 watcher 消费并写回执（nonce 匹配 + 限时轮询）。
const SEEK_CONTROL_FILE: &str = "mcp-control.json";
const SEEK_RESULT_FILE: &str = "mcp-control-result.json";
const SEEK_CONFIRM_TIMEOUT_MS: u64 = 8_000;
const SEEK_POLL_INTERVAL_MS: u64 = 200;

fn seek_nonce() -> String {
    static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default();
    let sequence = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{unix_ms}-{sequence}")
}

pub(crate) fn seek_control_paths() -> Result<(PathBuf, PathBuf), String> {
    let snapshot_dir = crate::snapshot::resolve_snapshot_path()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .ok_or_else(|| "无法定位会话目录".to_string())?;
    Ok((
        snapshot_dir.join(SEEK_CONTROL_FILE),
        snapshot_dir.join(SEEK_RESULT_FILE),
    ))
}

pub(super) fn seek_playback(
    snapshot: &DawnsightMcpSnapshot,
    args: &Value,
    cancel: &AtomicBool,
) -> Result<Value, String> {
    // 播放器在主 GUI 进程：本工具把跳转请求写入会话控制文件，由宿主
    // watcher 消费并写回执；这里只做参数校验、下发与限时确认。
    if snapshot
        .anchor
        .as_ref()
        .map(|anchor| anchor.media_path.trim().is_empty())
        .unwrap_or(true)
    {
        return Err("当前没有打开的视频，无法跳转".to_string());
    }

    let position_ms = args
        .get("positionMs")
        .and_then(Value::as_u64)
        .ok_or_else(|| "跳转请求缺少 positionMs".to_string())?;
    let reason = args
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();

    let (control_path, result_path) = seek_control_paths()?;
    if let Some(parent) = control_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let nonce = seek_nonce();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default();
    let request = json!({
        "kind": "seek",
        "positionMs": position_ms,
        "reason": reason,
        "nonce": nonce,
        "requestedAtMs": now_ms,
    });
    super::check_cancelled(cancel)?;
    fs::write(
        &control_path,
        serde_json::to_string(&request).map_err(|error| error.to_string())?,
    )
    .map_err(|error| format!("写入跳转请求失败: {error}"))?;

    let deadline =
        std::time::Instant::now() + std::time::Duration::from_millis(SEEK_CONFIRM_TIMEOUT_MS);
    loop {
        super::check_cancelled(cancel)?;
        std::thread::sleep(std::time::Duration::from_millis(SEEK_POLL_INTERVAL_MS));
        if let Ok(text) = fs::read_to_string(&result_path) {
            if let Ok(value) = serde_json::from_str::<Value>(&text) {
                if value.get("nonce").and_then(Value::as_str) == Some(nonce.as_str()) {
                    let status = value
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("error");
                    if status != "ok" {
                        return Err(value
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("播放器未能完成跳转")
                            .to_string());
                    }
                    let landed = value.get("landedPositionMs").and_then(Value::as_u64);
                    return text_result(&json!({
                        "requestedPositionMs": position_ms,
                        "landedPositionMs": landed,
                    }));
                }
            }
        }
        if std::time::Instant::now() >= deadline {
            return Err("播放器未确认跳转请求，请稍后重试".to_string());
        }
    }
}
