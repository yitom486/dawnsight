//! Manual `session/update` projection: engine notification -> [`AcpEvent`].
//!
//! The engine forwards raw ACP updates as `{ sessionId, update }`. This maps
//! the known `sessionUpdate` variants onto chat UI events. Unknown future
//! variants are ignored (never fatal); display scalars stay raw so missing
//! stays missing.

use serde_json::Value;

use super::{AcpEvent, PermissionOption};

/// Unwrap the engine envelope `{ sessionId, update }` (or a bare update, or a tagged `{ notification, params }`).
fn update_payload(value: &Value) -> Option<&Value> {
    if value.get("sessionUpdate").and_then(Value::as_str).is_some() {
        return Some(value);
    }
    if let Some(inner) = value
        .get("update")
        .filter(|inner| inner.get("sessionUpdate").and_then(Value::as_str).is_some())
    {
        return Some(inner);
    }
    if let Some(params) = value.get("params") {
        return update_payload(params);
    }
    None
}

fn update_kind(update: &Value) -> Option<&str> {
    update.get("sessionUpdate").and_then(Value::as_str)
}

/// Concatenate `content` text blocks. Real agents send all three shapes:
/// a bare string, a single `{type:"text",text}` object (codex streams
/// message chunks this way), or an array mixing both.
pub fn content_blocks_text(content: Option<&Value>) -> String {
    let mut out = String::new();
    let Some(content) = content else {
        return out;
    };
    if let Some(text) = content.as_str() {
        out.push_str(text);
        return out;
    }
    if content.is_object() {
        // Single block object: text only counts for text blocks; image
        // blocks and friends contribute nothing to chat text.
        let is_text = content
            .get("type")
            .and_then(Value::as_str)
            .is_none_or(|kind| kind == "text");
        if is_text {
            if let Some(text) = content.get("text").and_then(Value::as_str) {
                out.push_str(text);
            }
        }
        return out;
    }
    if let Some(items) = content.as_array() {
        for item in items {
            if let Some(text) = item.get("text").and_then(Value::as_str) {
                // Array items may also be image blocks carrying no text.
                let is_text = item
                    .get("type")
                    .and_then(Value::as_str)
                    .is_none_or(|kind| kind == "text");
                if is_text {
                    out.push_str(text);
                }
            } else if let Some(text) = item.as_str() {
                out.push_str(text);
            }
        }
    }
    out
}

fn tool_scalars(update: &Value) -> (Option<String>, Option<String>, Option<String>) {
    let title = update
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            update
                .get("rawInput")
                .and_then(|raw| raw.get("tool"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });
    (
        title,
        update
            .get("status")
            .and_then(Value::as_str)
            .map(str::to_string),
        update
            .get("kind")
            .and_then(Value::as_str)
            .map(str::to_string),
    )
}

fn format_clock_ms(ms: u64) -> String {
    let total_sec = ms / 1000;
    let h = total_sec / 3600;
    let m = (total_sec % 3600) / 60;
    let s = total_sec % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

fn looks_like_sensitive_or_path(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.is_empty()
        || trimmed.contains(":\\")
        || trimmed.contains(":/")
        || trimmed.starts_with('/')
        || trimmed.contains("\\\\")
        || trimmed.starts_with('{')
        || trimmed.starts_with('[')
        || trimmed.to_ascii_lowercase().contains("stderr")
}

fn clean_short_label(raw: &str, max_chars: usize) -> Option<String> {
    let collapsed: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if looks_like_sensitive_or_path(&collapsed) {
        return None;
    }
    let count = collapsed.chars().count();
    if count <= max_chars {
        Some(collapsed)
    } else {
        let truncated: String = collapsed.chars().take(max_chars).collect();
        Some(format!("{truncated}…"))
    }
}

fn scope_label_zh(raw: Option<&str>) -> Option<&'static str> {
    match raw?.trim().to_ascii_lowercase().as_str() {
        "up_to_anchor" => Some("截至当前进度"),
        "up_to_episode" | "current_episode" => Some("本集范围"),
        "full_series" => Some("全剧范围"),
        _ => None,
    }
}

fn normalize_tool_key(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    let stripped = trimmed
        .rsplit_once("__")
        .or_else(|| trimmed.rsplit_once('/'))
        .or_else(|| trimmed.rsplit_once(':'))
        .map(|(_, tail)| tail)
        .unwrap_or(&trimmed);
    stripped.to_string()
}

fn extract_tool_args(update: &Value) -> Option<&Value> {
    let raw = update.get("rawInput")?;
    if let Some(args) = raw.get("arguments").filter(|v| v.is_object()) {
        return Some(args);
    }
    if raw.is_object() {
        return Some(raw);
    }
    None
}

fn arg_u64(args: &Value, keys: &[&str]) -> Option<u64> {
    for key in keys {
        if let Some(val) = args.get(*key) {
            if let Some(u) = val.as_u64() {
                return Some(u);
            }
            if let Some(f) = val.as_f64().filter(|f| f.is_finite() && *f >= 0.0) {
                return Some(f.round() as u64);
            }
        }
    }
    None
}

fn arg_str<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(s) = args.get(*key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

fn arg_string_list(args: &Value, keys: &[&str], limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    for key in keys {
        if let Some(arr) = args.get(*key).and_then(Value::as_array) {
            for item in arr {
                if let Some(s) = item.as_str().and_then(|v| clean_short_label(v, 18)) {
                    if !out.contains(&s) {
                        out.push(s);
                    }
                    if out.len() >= limit {
                        return out;
                    }
                }
            }
        }
    }
    out
}

fn format_episode_tag(season: Option<u64>, episode: Option<u64>) -> Option<String> {
    let ep = episode?;
    match season {
        Some(s) if s > 1 => Some(format!("第 {s} 季第 {ep} 集")),
        _ => Some(format!("第 {ep} 集")),
    }
}

fn format_time_span(args: &Value) -> Option<String> {
    let start_ms = arg_u64(args, &["startMs", "start_ms"]);
    let end_ms = arg_u64(args, &["endMs", "end_ms"]);
    if let (Some(s), Some(e)) = (start_ms, end_ms) {
        return Some(format!("{}–{}", format_clock_ms(s), format_clock_ms(e)));
    }
    if let Some(center) = arg_u64(args, &["centerMs", "center_ms"]) {
        return Some(format!("{} 附近", format_clock_ms(center)));
    }
    if let Some(at_sec) = arg_u64(args, &["atSec", "at_sec"]) {
        return Some(format!(
            "{} 附近",
            format_clock_ms(at_sec.saturating_mul(1000))
        ));
    }
    None
}

fn code_mode_mentioned_tools_summary(code: &str) -> Option<String> {
    const MAP: &[(&str, &str)] = &[
        ("dawnsight_get_display_guide", "查阅展示说明"),
        ("dawnsight_query_story", "检索剧情档案"),
        ("dawnsight_record_story_memory", "记录剧情记忆"),
        ("dawnsight_get_entity_timeline", "查人物跨集线索"),
        ("dawnsight_get_episode_transcript", "读分集台词"),
        ("dawnsight_get_episode_index", "查分集列表"),
        ("dawnsight_get_library_context", "查剧集背景"),
        ("dawnsight_search_transcript", "搜索台词"),
        ("dawnsight_get_transcript_window", "读当前台词"),
        ("dawnsight_capture_audio_clip", "听原声音频"),
        ("dawnsight_capture_video_clip", "看视频片段"),
        ("dawnsight_capture_frames", "截取画面"),
        ("dawnsight_get_audio_marks", "分析音频信号"),
        ("dawnsight_collect_chapter_evidence", "收集章节台词"),
    ];
    let lower = code.to_ascii_lowercase();
    let mut hits = Vec::new();
    for (needle, label) in MAP {
        if lower.contains(needle) && !hits.contains(label) {
            hits.push(*label);
            if hits.len() >= 3 {
                break;
            }
        }
    }
    if hits.is_empty() {
        None
    } else {
        Some(hits.join("、"))
    }
}

/// Extract a strictly allowlisted, path-free Chinese business summary of what
/// a tool call is doing so release UI can show concrete agent intent without
/// ever leaking raw paths, payloads, or stderr.
fn safe_tool_input_summary(update: &Value, title: Option<&str>) -> Option<String> {
    let args = extract_tool_args(update)?;
    let tool_key = title.map(normalize_tool_key).unwrap_or_default();

    if tool_key.contains("query_story") {
        let mut parts = Vec::new();
        let mut entities = arg_string_list(args, &["entities"], 3);
        if let Some(single) = arg_str(args, &["entity"]).and_then(|s| clean_short_label(s, 18)) {
            if !entities.contains(&single) {
                entities.insert(0, single);
            }
        }
        if !entities.is_empty() {
            parts.push(entities.join("、"));
        }
        if let Some(q) = arg_str(args, &["query"]).and_then(|s| clean_short_label(s, 24)) {
            parts.push(format!("「{q}」"));
        } else {
            let kws = arg_string_list(args, &["keywords"], 3);
            if !kws.is_empty() {
                parts.push(format!("「{}」", kws.join(" / ")));
            }
        }
        if let Some(scope) = scope_label_zh(arg_str(args, &["scope"])) {
            parts.push(scope.to_string());
        }
        return if parts.is_empty() {
            None
        } else {
            Some(parts.join(" · "))
        };
    }

    if tool_key.contains("record_story_memory") {
        let entity_count = args
            .get("entities")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        let claim_count = args
            .get("claims")
            .or_else(|| args.get("memories"))
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        let mut labels = Vec::new();
        if let Some(arr) = args.get("entities").and_then(Value::as_array) {
            for item in arr.iter().take(2) {
                if let Some(name) = item
                    .get("name")
                    .and_then(Value::as_str)
                    .and_then(|s| clean_short_label(s, 14))
                {
                    labels.push(name);
                }
            }
        }
        if labels.len() < 2 {
            if let Some(arr) = args
                .get("claims")
                .or_else(|| args.get("memories"))
                .and_then(Value::as_array)
            {
                for item in arr.iter().take(2) {
                    if let Some(t) = item
                        .get("title")
                        .and_then(Value::as_str)
                        .and_then(|s| clean_short_label(s, 16))
                    {
                        if !labels.contains(&t) {
                            labels.push(t);
                        }
                    }
                    if labels.len() >= 2 {
                        break;
                    }
                }
            }
        }
        let mut counts = Vec::new();
        if entity_count > 0 {
            counts.push(format!("{entity_count} 个人物/实体"));
        }
        if claim_count > 0 {
            counts.push(format!("{claim_count} 条线索"));
        }
        let head = if counts.is_empty() {
            "更新档案".to_string()
        } else {
            counts.join("、")
        };
        return if labels.is_empty() {
            Some(head)
        } else {
            Some(format!("{head}（{}）", labels.join("、")))
        };
    }

    if tool_key.contains("entity_timeline") {
        let mut parts = Vec::new();
        let names = arg_string_list(args, &["names", "entities"], 3);
        if !names.is_empty() {
            parts.push(names.join("、"));
        } else if let Some(single) =
            arg_str(args, &["name", "entity"]).and_then(|s| clean_short_label(s, 18))
        {
            parts.push(single);
        }
        if let Some(scope) = scope_label_zh(arg_str(args, &["scope"])) {
            parts.push(scope.to_string());
        }
        return if parts.is_empty() {
            None
        } else {
            Some(parts.join(" · "))
        };
    }

    if tool_key.contains("episode_transcript") {
        let mut parts = Vec::new();
        if let Some(ep) =
            format_episode_tag(arg_u64(args, &["season"]), arg_u64(args, &["episode"]))
        {
            parts.push(ep);
        }
        if let Some(span) = format_time_span(args) {
            parts.push(span);
        }
        return if parts.is_empty() {
            None
        } else {
            Some(parts.join(" · "))
        };
    }

    if tool_key.contains("search_transcript") {
        return arg_str(args, &["query", "keyword"])
            .and_then(|s| clean_short_label(s, 24))
            .map(|q| format!("「{q}」"));
    }

    if tool_key.contains("transcript_window") {
        if let Some(span) = format_time_span(args) {
            return Some(span);
        }
        if let Some(radius) = arg_u64(args, &["radiusSec", "radius_sec"]) {
            return Some(format!("前后 {radius} 秒"));
        }
        return None;
    }

    if tool_key.contains("subtitle_cues") {
        let offset = arg_u64(args, &["offset"]).unwrap_or(0);
        if let Some(limit) = arg_u64(args, &["limit"]) {
            return Some(format!("第 {}–{} 句", offset + 1, offset + limit));
        }
        return None;
    }

    if tool_key.contains("capture_audio_clip") {
        let mut parts = Vec::new();
        if let Some(span) = format_time_span(args) {
            parts.push(span);
        }
        if let Some(fmt) = arg_str(args, &["format"]) {
            if matches!(fmt.to_ascii_lowercase().as_str(), "mp3" | "wav") {
                parts.push(fmt.to_ascii_lowercase());
            }
        }
        return if parts.is_empty() {
            None
        } else {
            Some(parts.join(" · "))
        };
    }

    if tool_key.contains("capture_video_clip") {
        let mut parts = Vec::new();
        if let Some(span) = format_time_span(args) {
            parts.push(span);
        }
        if let Some(quality) = arg_str(args, &["quality"]) {
            if matches!(
                quality.to_ascii_lowercase().as_str(),
                "low" | "standard" | "high"
            ) {
                parts.push(quality.to_ascii_lowercase());
            }
        }
        return if parts.is_empty() {
            None
        } else {
            Some(parts.join(" · "))
        };
    }

    if tool_key.contains("capture_frames") || tool_key.contains("capture_chapter_evidence") {
        let mut parts = Vec::new();
        if let Some(span) = format_time_span(args) {
            parts.push(span);
        }
        if let Some(count) = arg_u64(args, &["count", "maxFrames"]) {
            parts.push(format!("{count} 张"));
        }
        return if parts.is_empty() {
            None
        } else {
            Some(parts.join(" · "))
        };
    }

    if tool_key.contains("seek_playback") {
        if let Some(ms) = arg_u64(args, &["positionMs", "position_ms"]) {
            return Some(format_clock_ms(ms));
        }
        return None;
    }

    if tool_key.contains("audio_marks") || tool_key.contains("collect_chapter_evidence") {
        return format_time_span(args);
    }

    if tool_key.contains("propose_video_annotation") {
        return arg_str(args, &["title"]).and_then(|s| clean_short_label(s, 22));
    }

    if tool_key.contains("execute_code")
        || tool_key.contains("code_mode")
        || tool_key.contains("run_code")
    {
        if let Some(code) = arg_str(args, &["code", "script"]) {
            return code_mode_mentioned_tools_summary(code);
        }
    }

    None
}

fn tool_call_id(update: &Value) -> String {
    update
        .get("toolCallId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// Project one engine `session/update` notification onto chat events.
/// Returns an empty vec for ignorable updates (mode changes, diffs, …).
pub fn project_session_update(value: &Value) -> Vec<AcpEvent> {
    let Some(update) = update_payload(value) else {
        return Vec::new();
    };
    let Some(kind) = update_kind(update) else {
        return Vec::new();
    };
    match kind {
        "provider_notice" if value.get("isReplay").and_then(Value::as_bool) != Some(true) => {
            use super::model::ProviderNoticeKind;
            let kind = match update.get("kind").and_then(Value::as_str) {
                Some("quota") => ProviderNoticeKind::Quota,
                Some("retry") => ProviderNoticeKind::Retry,
                _ => return Vec::new(),
            };
            vec![AcpEvent::ProviderNotice { kind }]
        }
        "agent_message_chunk" => {
            let text = content_blocks_text(update.get("content"));
            if text.is_empty() {
                Vec::new()
            } else {
                vec![AcpEvent::AgentMessage { text }]
            }
        }
        "agent_thought_chunk" => {
            let text = content_blocks_text(update.get("content"));
            if text.is_empty() {
                Vec::new()
            } else {
                vec![AcpEvent::AgentThought { text }]
            }
        }
        "tool_call" => {
            let (title, status, kind) = tool_scalars(update);
            let detail = safe_tool_input_summary(update, title.as_deref());
            vec![AcpEvent::ToolCall {
                tool_call_id: tool_call_id(update),
                title,
                kind,
                status,
                detail,
            }]
        }
        "tool_call_update" => {
            let (title, status, _) = tool_scalars(update);
            let detail = safe_tool_input_summary(update, title.as_deref());
            vec![AcpEvent::ToolCallUpdate {
                tool_call_id: tool_call_id(update),
                status,
                title,
                detail,
                append_detail: false,
            }]
        }
        // codex extension: streams tool result text.
        "tool_call_content_chunk" => {
            let text = content_blocks_text(update.get("content"));
            if text.is_empty() {
                Vec::new()
            } else {
                vec![AcpEvent::ToolCallUpdate {
                    tool_call_id: tool_call_id(update),
                    status: None,
                    title: None,
                    detail: Some(text),
                    append_detail: true,
                }]
            }
        }
        "plan" => {
            let mut text = update
                .get("entries")
                .map(|entries| content_blocks_text(Some(entries)))
                .unwrap_or_default();
            if text.is_empty() {
                text = content_blocks_text(update.get("content"));
            }
            if text.is_empty() {
                Vec::new()
            } else {
                vec![AcpEvent::Plan { text }]
            }
        }
        _ => Vec::new(),
    }
}

/// Project an engine `permission/request` notification onto [`AcpEvent`].
/// Returns `None` when the payload is unusable (caller then auto-cancels).
pub fn project_permission_request(value: &Value) -> Option<AcpEvent> {
    let request_id = value
        .get("requestId")
        .and_then(Value::as_str)
        .map(str::to_string)?;
    let tool_call = value.get("toolCall");
    let tool_call_id = tool_call
        .and_then(|call| call.get("id"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let title = tool_call
        .and_then(|call| call.get("title"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let params = value.get("params");
    let options = params
        .and_then(|params| params.get("options"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let option_id = item
                        .get("optionId")
                        .and_then(Value::as_str)
                        .or_else(|| item.get("id").and_then(Value::as_str))?;
                    Some(PermissionOption {
                        option_id: option_id.to_string(),
                        name: item
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or(option_id)
                            .to_string(),
                        kind: item.get("kind").and_then(Value::as_str).map(str::to_string),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(AcpEvent::PermissionRequest {
        request_id,
        tool_call_id,
        title,
        options,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn message_chunk_projects_text() {
        let value = json!({
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": [{ "type": "text", "text": "hello" }],
            },
        });
        let events = project_session_update(&value);
        assert_eq!(events.len(), 1);
        assert!(matches!(
            events[0],
            AcpEvent::AgentMessage { ref text } if text == "hello"
        ));
    }

    #[test]
    fn message_chunk_projects_single_object_content() {
        // Real codex streams chunks as one object, not an array. Dropping
        // this shape produced permanently empty replies (NoOutput).
        for content in [
            json!({ "type": "text", "text": "hello" }),
            json!({ "text": "hello" }),
        ] {
            let value = json!({
                "sessionId": "s1",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": content,
                },
            });
            let events = project_session_update(&value);
            assert_eq!(events.len(), 1, "content: {content}");
            assert!(matches!(
                events[0],
                AcpEvent::AgentMessage { ref text } if text == "hello"
            ));
        }
    }

    #[test]
    fn image_blocks_contribute_no_text() {
        let value = json!({
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "image", "mimeType": "image/png", "data": "aGk=" },
            },
        });
        assert!(project_session_update(&value).is_empty());
    }

    #[test]
    fn unknown_update_is_ignored() {
        let value = json!({
            "sessionId": "s1",
            "update": { "sessionUpdate": "available_commands_update" },
        });
        assert!(project_session_update(&value).is_empty());
    }

    #[test]
    fn projects_only_live_quota_and_retry_notices_without_provider_message() {
        let update = |kind: &str| {
            json!({
                "update": {
                    "sessionUpdate": "provider_notice",
                    "kind": kind,
                    "message": "provider diagnostic not suitable for the UI"
                }
            })
        };
        assert_eq!(
            serde_json::to_value(project_session_update(&update("quota"))).unwrap(),
            json!([{"type": "providerNotice", "kind": "quota"}]),
        );
        assert_eq!(
            serde_json::to_value(project_session_update(&update("retry"))).unwrap(),
            json!([{"type": "providerNotice", "kind": "retry"}]),
        );
        assert!(project_session_update(&update("info")).is_empty());
        let mut replay = update("quota");
        replay["isReplay"] = json!(true);
        assert!(project_session_update(&replay).is_empty());
    }

    #[test]
    fn permission_request_projects_options() {
        let value = json!({
            "requestId": "req_1",
            "sessionId": "s1",
            "toolCall": { "id": "t1", "title": "run tests" },
            "params": { "options": [{ "optionId": "allow", "name": "Allow" }] },
        });
        let event = project_permission_request(&value).expect("projects");
        assert!(matches!(
            event,
            AcpEvent::PermissionRequest { ref request_id, .. } if request_id == "req_1"
        ));
    }

    #[test]
    fn tagged_notification_envelope_projects_text() {
        let value = json!({
            "notification": "session/update",
            "params": {
                "sessionId": "s1",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": [{ "type": "text", "text": "streaming reply" }],
                },
            },
        });
        let events = project_session_update(&value);
        assert_eq!(events.len(), 1);
        assert!(matches!(
            events[0],
            AcpEvent::AgentMessage { ref text } if text == "streaming reply"
        ));
    }

    #[test]
    fn tool_call_projects_safe_business_summary_without_leaking_paths() {
        let story_query = json!({
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "call-1",
                "title": "dawnsight_query_story",
                "status": "in_progress",
                "rawInput": {
                    "type": "mcpToolCall",
                    "tool": "dawnsight_query_story",
                    "arguments": {
                        "entity": "吴贞喜",
                        "query": "亲生女儿",
                        "scope": "up_to_anchor",
                        "mediaPath": "D:\\secret\\episode5.mkv"
                    }
                }
            }
        });
        let events = project_session_update(&story_query);
        assert!(matches!(
            &events[0],
            AcpEvent::ToolCall { detail: Some(d), .. }
            if d == "吴贞喜 · 「亲生女儿」 · 截至当前进度" && !d.contains("secret")
        ));

        let episode_call = json!({
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "call-2",
                "title": "dawnsight_get_episode_transcript",
                "status": "in_progress",
                "rawInput": {
                    "arguments": { "season": 1, "episode": 5, "startMs": 60_000, "endMs": 180_000 }
                }
            }
        });
        let ep_events = project_session_update(&episode_call);
        assert!(matches!(
            &ep_events[0],
            AcpEvent::ToolCall { detail: Some(d), .. }
            if d == "第 5 集 · 01:00–03:00"
        ));

        let record_call = json!({
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "call-3",
                "title": "dawnsight_record_story_memory",
                "status": "in_progress",
                "rawInput": {
                    "arguments": {
                        "entities": [{ "name": "卞恩雅" }],
                        "claims": [{ "title": "吴贞喜与卞恩雅的母女关系" }]
                    }
                }
            }
        });
        let rec_events = project_session_update(&record_call);
        assert!(matches!(
            &rec_events[0],
            AcpEvent::ToolCall { detail: Some(d), .. }
            if d == "1 个人物/实体、1 条线索（卞恩雅、吴贞喜与卞恩雅的母女关系）"
        ));
    }
}
