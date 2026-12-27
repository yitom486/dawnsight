//! Wire-shape projections between `turnforge` / `acp-client` types and the
//! JSON-RPC contract consumed by `service.rs`, `watched.rs`, `isolated.rs`,
//! `discovery.rs`, `quota.rs`, and `updates.rs`.

use std::path::PathBuf;

use serde_json::{json, Map, Value};
use turnforge::native::{codex, mcp, stdio};
use turnforge::runtime::{
    CapabilitySnapshot, ContentBlock, Controls, Feature, NativeEvent, NativePayload, NativeTool,
    Protocol, QuotaStatusResponse, SessionEvent, SessionUpdate, StopReason, Support, ToolPayload,
    UsageSnapshot,
};

/// Project `CapabilitySnapshot` + `Controls` into `{ controls, capabilities }`.
pub(super) fn capabilities_payload(
    session_id: &str,
    snapshot: &CapabilitySnapshot,
    controls: Controls,
) -> Value {
    let steering = if controls.steer { "inject" } else { "queue" };
    let rewind = match snapshot.protocol {
        Protocol::Codex => "conversation",
        Protocol::Claude => "files",
        _ if controls.rewind => "conversation",
        _ => "none",
    };
    let image_cap = snapshot.get(Feature::Image);
    let audio_cap = snapshot.get(Feature::Audio);
    let image_prompts = image_cap.available == Support::Yes || image_cap.declared == Support::Yes;
    let (audio_prompts, audio_support) = match (audio_cap.declared, audio_cap.available) {
        (Support::Yes, Support::Yes) => (true, "supported"),
        (Support::No, _) | (_, Support::No) => (false, "unsupported"),
        _ => (false, "unknown"),
    };
    json!({
        "sessionId": session_id,
        "controls": {
            "steering": steering,
            "rewind": rewind,
            "fork": controls.fork,
            "close": controls.close,
            "archive": controls.archive,
            "delete": controls.delete,
            "compact": controls.compact,
        },
        "capabilities": {
            "imagePrompts": image_prompts,
            "audioPrompts": audio_prompts,
            "audioPromptSupport": audio_support,
        }
    })
}

/// Project `stdio::Conversation` capabilities directly (for custom ACP sessions).
pub(super) fn stdio_capabilities_payload(session_id: &str, chat: &stdio::Conversation) -> Value {
    let prompt_caps = chat.prompt_capabilities();
    let sess_caps = chat.session_capabilities();
    let audio_support = if prompt_caps.audio {
        "supported"
    } else {
        "unsupported"
    };
    json!({
        "sessionId": session_id,
        "controls": {
            "steering": "queue",
            "rewind": "none",
            "fork": sess_caps.fork.is_some(),
            "close": sess_caps.close.is_some(),
            "archive": sess_caps.archive.is_some(),
            "delete": sess_caps.delete.is_some(),
            "compact": chat.has_compact_command(),
        },
        "capabilities": {
            "imagePrompts": prompt_caps.image,
            "audioPrompts": prompt_caps.audio,
            "audioPromptSupport": audio_support,
        }
    })
}

/// Serialize raw ACP `SessionConfigOption` list to JSON array.
pub(super) fn acp_config_options(options: &[stdio::SessionConfigOption]) -> Value {
    serde_json::to_value(options).unwrap_or_else(|_| json!([]))
}

/// Project Codex model catalog + active selection into ACP `configOptions` shape.
pub(super) fn codex_config_options(
    models: &[codex::Model],
    current_model: &str,
    current_effort: Option<&str>,
) -> Value {
    let mut out = Vec::new();
    let visible: Vec<&codex::Model> = models.iter().filter(|m| !m.hidden).collect();
    let source: Vec<&codex::Model> = if visible.is_empty() {
        models.iter().collect()
    } else {
        visible
    };
    if !source.is_empty() {
        let model_entries: Vec<Value> = source
            .iter()
            .map(|m| {
                json!({
                    "value": m.model,
                    "name": m.display_name,
                })
            })
            .collect();
        out.push(json!({
            "id": "model",
            "name": "Model",
            "category": "model",
            "type": "select",
            "currentValue": current_model,
            "options": model_entries,
        }));
    }
    let active = models
        .iter()
        .find(|m| m.model == current_model || m.id == current_model);
    if let Some(model) = active {
        if !model.efforts.is_empty() {
            let effective_effort = current_effort
                .filter(|e| model.efforts.iter().any(|x| x == e))
                .or(model.default_effort.as_deref())
                .or_else(|| model.efforts.first().map(String::as_str))
                .unwrap_or("medium");
            let effort_entries: Vec<Value> = model
                .efforts
                .iter()
                .map(|effort| json!({ "value": effort, "name": effort }))
                .collect();
            out.push(json!({
                "id": "reasoning_effort",
                "name": "Reasoning Effort",
                "category": "thought_level",
                "type": "select",
                "currentValue": effective_effort,
                "_dawnsightInferred": current_effort != Some(effective_effort),
                "options": effort_entries,
            }));
        }
    }
    Value::Array(out)
}

/// Project `QuotaStatusResponse` to `{ quota: { status, primaryWindow, secondaryWindow, extraWindows } }`.
pub(super) fn quota_payload(response: &QuotaStatusResponse) -> Value {
    let mut status = "ok";
    let mut windows = Vec::new();
    for pool in &response.pools {
        let state_str = format!("{:?}", pool.state).to_ascii_lowercase();
        if state_str.contains("exhausted") || state_str.contains("unavailable") {
            status = "exhausted";
        } else if state_str.contains("warning") && status == "ok" {
            status = "warning";
        }
        for meter in &pool.meters {
            let Some(used) = meter.used_percent else {
                continue;
            };
            let percent_left = (100.0 - used).clamp(0.0, 100.0);
            if percent_left <= 0.0 {
                status = "exhausted";
            } else if percent_left <= 15.0 && status == "ok" {
                status = "warning";
            }
            let window_duration_mins = meter.window.as_deref().and_then(parse_iso_duration_minutes);
            let mut win = Map::new();
            let meter_label = meter
                .label
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(meter.meter_id.0.as_ref());
            let pool_label = pool
                .label
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(pool.pool_id.0.as_ref());
            win.insert("label".into(), json!(meter_label));
            win.insert("group".into(), json!(pool_label));
            win.insert("percentLeft".into(), json!(percent_left));
            if let Some(mins) = window_duration_mins {
                win.insert("windowDurationMins".into(), json!(mins));
            }
            if let Some(resets_at) = &meter.resets_at {
                win.insert("resetsAt".into(), json!(resets_at));
            }
            windows.push(Value::Object(win));
        }
    }
    let mut iter = windows.into_iter();
    let primary = iter.next();
    let secondary = iter.next();
    let extra: Vec<Value> = iter.collect();
    let mut quota = Map::new();
    quota.insert("status".into(), json!(status));
    if let Some(p) = primary {
        quota.insert("primaryWindow".into(), p);
    }
    if let Some(s) = secondary {
        quota.insert("secondaryWindow".into(), s);
    }
    if !extra.is_empty() {
        quota.insert("extraWindows".into(), Value::Array(extra));
    }
    json!({ "quota": Value::Object(quota) })
}

fn parse_iso_duration_minutes(raw: &str) -> Option<u64> {
    let body = raw.strip_prefix("PT")?;
    if let Some(mins) = body.strip_suffix('M') {
        return mins.parse::<u64>().ok();
    }
    if let Some(hours) = body.strip_suffix('H') {
        return hours.parse::<u64>().ok().map(|h| h.saturating_mul(60));
    }
    None
}

/// Parse Dawnsight's JSON `mcpServers` array into `Vec<mcp::McpServer>`.
pub(super) fn parse_mcp_servers(value: Option<&Value>) -> Result<Vec<mcp::McpServer>, String> {
    let Some(items) = value.and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut servers = Vec::with_capacity(items.len());
    for item in items {
        let Some(obj) = item.as_object() else {
            return Err("mcpServers entry must be an object".to_string());
        };
        let kind = obj.get("type").and_then(Value::as_str).unwrap_or("stdio");
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| "mcpServers entry missing name".to_string())?;
        match kind {
            "http" => {
                let url = obj
                    .get("url")
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("http mcpServer {name} missing url"))?;
                let headers = parse_headers(obj.get("headers"));
                servers.push(mcp::McpServer::Http(
                    mcp::McpServerHttp::new(name.to_string(), url.to_string()).headers(headers),
                ));
            }
            "sse" => {
                let url = obj
                    .get("url")
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("sse mcpServer {name} missing url"))?;
                let headers = parse_headers(obj.get("headers"));
                servers.push(mcp::McpServer::Sse(
                    mcp::McpServerSse::new(name.to_string(), url.to_string()).headers(headers),
                ));
            }
            _ => {
                let command = obj
                    .get("command")
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("stdio mcpServer {name} missing command"))?;
                let args: Vec<String> = obj
                    .get("args")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                let env = parse_env_vars(obj.get("env"));
                servers.push(mcp::McpServer::Stdio(
                    mcp::McpServerStdio::new(name.to_string(), PathBuf::from(command))
                        .args(args)
                        .env(env),
                ));
            }
        }
    }
    Ok(servers)
}

fn parse_env_vars(value: Option<&Value>) -> Vec<mcp::EnvVariable> {
    if let Some(arr) = value.and_then(Value::as_array) {
        return arr
            .iter()
            .filter_map(|item| {
                let name = item.get("name").and_then(Value::as_str)?;
                let val = item.get("value").and_then(Value::as_str)?;
                Some(mcp::EnvVariable::new(name.to_string(), val.to_string()))
            })
            .collect();
    }
    if let Some(obj) = value.and_then(Value::as_object) {
        return obj
            .iter()
            .filter_map(|(k, v)| {
                let val = v.as_str()?;
                Some(mcp::EnvVariable::new(k.clone(), val.to_string()))
            })
            .collect();
    }
    Vec::new()
}

fn parse_headers(value: Option<&Value>) -> Vec<mcp::HttpHeader> {
    if let Some(arr) = value.and_then(Value::as_array) {
        return arr
            .iter()
            .filter_map(|item| {
                let name = item.get("name").and_then(Value::as_str)?;
                let val = item.get("value").and_then(Value::as_str)?;
                Some(mcp::HttpHeader::new(name.to_string(), val.to_string()))
            })
            .collect();
    }
    if let Some(obj) = value.and_then(Value::as_object) {
        return obj
            .iter()
            .filter_map(|(k, v)| {
                let val = v.as_str()?;
                Some(mcp::HttpHeader::new(k.clone(), val.to_string()))
            })
            .collect();
    }
    Vec::new()
}

/// Build ordered ACP v1 `ContentBlock`s from `session/prompt` params.
pub(super) fn build_prompt_blocks(params: &Value) -> Result<Vec<ContentBlock>, String> {
    let mut blocks = Vec::new();
    if let Some(text) = params.get("promptText").and_then(Value::as_str) {
        if !text.is_empty() {
            blocks.push(ContentBlock::from(text.to_string()));
        }
    }
    if let Some(images) = params.get("images").and_then(Value::as_array) {
        for img in images {
            let mime_type = img
                .get("mimeType")
                .and_then(Value::as_str)
                .ok_or_else(|| "image block missing mimeType".to_string())?;
            let data = img
                .get("data")
                .and_then(Value::as_str)
                .ok_or_else(|| "image block missing data".to_string())?;
            let block: ContentBlock = serde_json::from_value(json!({
                "type": "image",
                "mimeType": mime_type,
                "data": data,
            }))
            .map_err(|e| format!("invalid image block: {e}"))?;
            blocks.push(block);
        }
    }
    if let Some(extra) = params.get("blocks").and_then(Value::as_array) {
        for raw in extra {
            let block: ContentBlock =
                serde_json::from_value(raw.clone()).map_err(|e| format!("invalid block: {e}"))?;
            blocks.push(block);
        }
    }
    if blocks.is_empty() {
        return Err("prompt requires non-empty text, images, or blocks".to_string());
    }
    Ok(blocks)
}

/// Convert `StopReason` to the wire string expected by `service.rs` and `watched.rs`.
pub(super) fn stop_reason_str(reason: StopReason) -> &'static str {
    match reason {
        StopReason::EndTurn => "end_turn",
        StopReason::MaxTokens => "max_tokens",
        StopReason::MaxTurnRequests => "max_turn_requests",
        StopReason::Refusal => "refusal",
        StopReason::Cancelled => "cancelled",
        _ => "end_turn",
    }
}

/// Build a `context_usage` notification carrying `turnSpend` for `turn.rs`.
pub(super) fn spend_notification(session_id: &str, usage: &UsageSnapshot) -> Option<Value> {
    let (sample, accounting) = if let Some(turn) = &usage.turn {
        (turn, "turn_cumulative")
    } else if let Some(unscoped) = &usage.unscoped {
        (unscoped, "snapshot")
    } else {
        return None;
    };
    let cached_read = sample.cached_read_tokens.unwrap_or(0);
    let cached_write = sample.cached_write_tokens.unwrap_or(0);
    let uncached = sample
        .input_tokens
        .saturating_sub(cached_read)
        .saturating_sub(cached_write);
    let reasoning = sample.thought_tokens.unwrap_or(0);
    let reasoning_included = sample.output_tokens >= reasoning;
    let cost_usd = usage
        .unscoped_cost
        .as_ref()
        .or(usage.session_cost.as_ref())
        .filter(|c| c.currency.eq_ignore_ascii_case("USD"))
        .map(|c| c.amount);
    Some(json!({
        "notification": "session/update",
        "params": {
            "sessionId": session_id,
            "update": {
                "sessionUpdate": "context_usage",
                "turnSpend": {
                    "accounting": accounting,
                    "uncachedInputTokens": uncached,
                    "cachedReadTokens": cached_read,
                    "cachedWriteTokens": cached_write,
                    "outputTokens": sample.output_tokens,
                    "reasoningTokens": reasoning,
                    "reasoningIncludedInOutput": reasoning_included,
                    "costUsd": cost_usd,
                }
            }
        }
    }))
}

/// Project one `NativeEvent` into zero or more tagged engine notifications.
///
/// Tracks message segmentation across tool calls so `turn.rs` `Reply::answer()`
/// cleanly separates pre-tool commentary from the final JSON answer.
#[derive(Default)]
pub(super) struct NativeProjector {
    segment_seq: u64,
    active_segment: Option<String>,
}

impl NativeProjector {
    pub(super) fn project(&mut self, event: &NativeEvent<'_>) -> Vec<Value> {
        let mut out = Vec::new();
        match &event.payload {
            NativePayload::Update(update) => {
                if let SessionUpdate::AgentMessageChunk(chunk) = update {
                    let msg_id = if let Some(id) = &chunk.message_id {
                        id.to_string()
                    } else {
                        self.ensure_segment()
                    };
                    if let Ok(mut val) = serde_json::to_value(update) {
                        if let Some(obj) = val.as_object_mut() {
                            obj.insert("messageId".into(), json!(msg_id));
                        }
                        out.push(tagged_update(event.session_id, val));
                    }
                } else if let Ok(val) = serde_json::to_value(update) {
                    out.push(tagged_update(event.session_id, val));
                }
            }
            NativePayload::Tool(tool) => {
                if let Some(sealed) = self.seal_segment(event.session_id) {
                    out.push(sealed);
                }
                out.push(project_native_tool(event.session_id, tool));
            }
            NativePayload::Activity(SessionEvent::Notice(notice)) => {
                let debug = format!("{notice:?}");
                if debug == "Retry" {
                    // Do not seal the discarded draft; let `Reply` truncate it cleanly.
                    self.active_segment = None;
                    out.push(tagged_update(
                        event.session_id,
                        json!({
                            "sessionUpdate": "provider_notice",
                            "kind": "retry",
                            "retryAction": "reset_pending_message",
                        }),
                    ));
                } else if debug == "Quota" {
                    out.push(tagged_update(
                        event.session_id,
                        json!({
                            "sessionUpdate": "provider_notice",
                            "kind": "quota",
                        }),
                    ));
                }
            }
            NativePayload::CodexDetail(detail) => {
                if let codex::Detail::Summary { delta, .. } = detail.detail {
                    if !delta.is_empty() {
                        out.push(tagged_update(
                            event.session_id,
                            json!({
                                "sessionUpdate": "agent_thought_chunk",
                                "content": { "type": "text", "text": delta },
                            }),
                        ));
                    }
                }
            }
            NativePayload::Finished { result, .. } => {
                if let Some(sealed) = self.seal_segment(event.session_id) {
                    out.push(sealed);
                }
                if let Ok(report) = result {
                    if let Some(spend) = spend_notification(event.session_id, &report.usage) {
                        out.push(spend);
                    }
                }
            }
            _ => {}
        }
        out
    }

    fn ensure_segment(&mut self) -> String {
        if let Some(id) = &self.active_segment {
            return id.clone();
        }
        self.segment_seq += 1;
        let id = format!("msg-{}", self.segment_seq);
        self.active_segment = Some(id.clone());
        id
    }

    fn seal_segment(&mut self, session_id: &str) -> Option<Value> {
        let id = self.active_segment.take()?;
        Some(tagged_update(
            session_id,
            json!({
                "sessionUpdate": "agent_message_item",
                "messageId": id,
                "phase": "completed",
            }),
        ))
    }
}

fn project_native_tool(session_id: &str, tool: &NativeTool<'_>) -> Value {
    match &tool.source {
        ToolPayload::Acp(update) => {
            let val = serde_json::to_value(update).unwrap_or(Value::Null);
            tagged_update(session_id, val)
        }
        ToolPayload::Codex { event, item } => {
            let update_kind = if tool.start {
                "tool_call"
            } else {
                "tool_call_update"
            };
            let status = tool.status.map(tool_status_str).or(match &event.activity {
                codex::ToolActivity::Started(_) => Some("in_progress"),
                codex::ToolActivity::Completed(info) => match info.status.as_deref() {
                    Some("failed") => Some("failed"),
                    _ => Some("completed"),
                },
                _ => None,
            });
            let mut obj = Map::new();
            obj.insert("sessionUpdate".into(), json!(update_kind));
            obj.insert("toolCallId".into(), json!(tool.id));
            if let Some(name) = tool.name {
                obj.insert("title".into(), json!(name));
            }
            if let Some(kind) = tool.kind {
                obj.insert(
                    "kind".into(),
                    serde_json::to_value(kind).unwrap_or(json!("other")),
                );
            }
            if let Some(status) = status {
                obj.insert("status".into(), json!(status));
            }
            // Populate `rawInput` in the exact shape expected by `watched.rs` (`Calls::observe`)
            // and `updates.rs` (`safe_tool_input_summary`).
            if let Some(raw_item) = item {
                let mut raw = Map::new();
                if let Some(item_type) = raw_item.get("type").and_then(Value::as_str) {
                    raw.insert("type".into(), json!(item_type));
                }
                if let Some(server) = raw_item.get("server").and_then(Value::as_str) {
                    raw.insert("server".into(), json!(server));
                }
                if let Some(tool_name) = raw_item.get("tool").and_then(Value::as_str) {
                    raw.insert("tool".into(), json!(tool_name));
                }
                if let Some(args) = raw_item.get("arguments") {
                    raw.insert("arguments".into(), args.clone());
                }
                if !raw.is_empty() {
                    obj.insert("rawInput".into(), Value::Object(raw));
                }
            } else if let codex::ToolActivity::Started(info)
            | codex::ToolActivity::Completed(info) = &event.activity
            {
                let mut raw = Map::new();
                raw.insert("type".into(), json!(info.kind));
                if let Some(server) = &info.server {
                    raw.insert("server".into(), json!(server));
                }
                if let Some(tool_name) = &info.tool {
                    raw.insert("tool".into(), json!(tool_name));
                }
                obj.insert("rawInput".into(), Value::Object(raw));
            }
            tagged_update(session_id, Value::Object(obj))
        }
        ToolPayload::Claude { block, .. } => {
            let update_kind = if tool.start {
                "tool_call"
            } else {
                "tool_call_update"
            };
            let mut obj = Map::new();
            obj.insert("sessionUpdate".into(), json!(update_kind));
            obj.insert("toolCallId".into(), json!(tool.id));
            if let Some(name) = tool.name {
                obj.insert("title".into(), json!(name));
            }
            if let Some(status) = tool.status {
                obj.insert("status".into(), json!(tool_status_str(status)));
            }
            if let Some(input) = block.get("input") {
                obj.insert("rawInput".into(), input.clone());
            }
            tagged_update(session_id, Value::Object(obj))
        }
        _ => {
            let update_kind = if tool.start {
                "tool_call"
            } else {
                "tool_call_update"
            };
            let mut obj = Map::new();
            obj.insert("sessionUpdate".into(), json!(update_kind));
            obj.insert("toolCallId".into(), json!(tool.id));
            if let Some(name) = tool.name {
                obj.insert("title".into(), json!(name));
            }
            if let Some(status) = tool.status {
                obj.insert("status".into(), json!(tool_status_str(status)));
            }
            tagged_update(session_id, Value::Object(obj))
        }
    }
}

fn tool_status_str(status: impl serde::Serialize) -> &'static str {
    match serde_json::to_value(status)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .as_deref()
    {
        Some("pending") => "pending",
        Some("completed") => "completed",
        Some("failed") => "failed",
        _ => "in_progress",
    }
}

pub(super) fn tagged_update(session_id: &str, update: Value) -> Value {
    json!({
        "notification": "session/update",
        "params": {
            "sessionId": session_id,
            "update": update,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_default_effort_does_not_confirm_the_active_selection() {
        let models = [codex::Model {
            model: "m".into(),
            id: "m".into(),
            display_name: "Model".into(),
            hidden: false,
            efforts: vec!["low".into(), "high".into()],
            default_effort: Some("high".into()),
            modalities: Default::default(),
        }];
        for current in [None, Some("unknown"), Some("high")] {
            let options = codex_config_options(&models, "m", current);
            assert_eq!(options[1]["currentValue"], "high");
            assert_eq!(options[1]["_dawnsightInferred"], current != Some("high"));
        }
    }
}
