//! One live answer owns one set of references. Chat history is display only.
use super::*;
use serde_json::json;

pub struct ReplayOffer {
    turn: ReplayTurn,
    pub hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayPreview {
    pub id: String,
    pub segments: Vec<DialoguePreview>,
    pub total_ms: u64,
    pub omissions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DialoguePreview {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) episode: Option<(u32, u32)>,
    start_ms: u64,
    end_ms: u64,
    quote: String,
}

pub struct ReplayPlan {
    turn: ReplayTurn,
    candidates: Vec<Value>,
}

fn policy() -> ToolPolicy {
    ToolPolicy::new(McpToolProfile::Chat)
}

impl ReplayOffer {
    pub fn prepare(snapshot: &DawnsightMcpSnapshot, active: &MediaSource) -> Result<Self, Reason> {
        let mut turn = ReplayTurn::freeze(snapshot, active, policy())?;
        let cues = turn.collect(TOOL_TRANSCRIPT_WINDOW, &json!({"afterSec":0}))?;
        // The prompt carries references only. Do not add transcript text or paths.
        let offered = cues
            .into_iter()
            .rev()
            .filter(|item| item.quote.is_some())
            .take(32)
            .collect::<Vec<_>>();
        turn.entries
            .retain(|key, _| offered.iter().any(|item| &item.source_ref == key));
        let mut refs = offered
            .into_iter()
            .map(|item| format!("{}={}", item.start_ms, item.source_ref))
            .collect::<Vec<_>>();
        if refs.is_empty() {
            return Err(Reason::Unavailable);
        }
        refs.reverse();
        let hint = format!("｜本轮台词引用(startMs=sourceRef) {}", refs.join(" "));
        Ok(Self { turn, hint })
    }

    pub fn bind(
        self,
        active: &MediaSource,
        text: &str,
    ) -> Option<(ReplayPreview, Option<ReplayPlan>)> {
        let mut candidates = Vec::new();
        for item in references(text) {
            let Some(key) = item["sourceRef"].as_str() else {
                continue;
            };
            let candidate = self
                .turn
                .entries
                .get(key)
                .map(|entry| &entry.citation)
                .filter(|source| {
                    source.quote.is_some()
                        && item["quote"].as_str() == source.quote.as_deref()
                        && item["startMs"] == source.start_ms
                        && item.get("endMs").is_none_or(|v| v == source.end_ms)
                        && item.get("mediaId").is_none_or(|v| v == &source.media_id)
                        && item.get("claim").is_none_or(|v| v == "dialogue")
                        && item.get("path").is_none()
                        && item.get("mediaPath").is_none()
                })
                .map(|source| {
                    json!({"mediaId":source.media_id,"sourceRef":key,"startMs":source.start_ms,
                    "endMs":source.end_ms,"claim":"dialogue","explanation":source.quote})
                });
            candidates.push(candidate.unwrap_or(Value::Null));
        }
        self.turn.finish(active, candidates)
    }
}

impl ReplayTurn {
    pub(super) fn finish(
        self,
        active: &MediaSource,
        mut candidates: Vec<Value>,
    ) -> Option<(ReplayPreview, Option<ReplayPlan>)> {
        if candidates.is_empty() {
            return None;
        }
        let answer = self.resolve(active, policy(), None, "", &candidates);
        let preview = ReplayPreview {
            id: self.media_id.clone(),
            total_ms: answer.total_ms,
            segments: answer
                .segments
                .into_iter()
                .map(|segment| DialoguePreview {
                    episode: None,
                    start_ms: segment.source.start_ms,
                    end_ms: segment.source.end_ms,
                    quote: segment.explanation,
                })
                .collect(),
            omissions: answer
                .omitted
                .iter()
                .map(|o| o.message.to_owned())
                .collect(),
        };
        let omitted = answer
            .omitted
            .iter()
            .map(|o| o.index)
            .collect::<HashSet<_>>();
        let mut index = 0;
        candidates.retain(|_| {
            let keep = !omitted.contains(&index);
            index += 1;
            keep
        });
        let plan = (!candidates.is_empty()).then_some(ReplayPlan {
            turn: self,
            candidates,
        });
        Some((preview, plan))
    }
}

impl ReplayPlan {
    pub fn watch_scope(&self) -> Option<(WatchMode, &FileRevision)> {
        self.turn
            .watched
            .as_ref()
            .map(|(mode, _)| (*mode, &self.turn.revision))
    }

    pub fn id(&self) -> &str {
        &self.turn.media_id
    }
    pub fn anchor_ms(&self) -> u64 {
        self.turn.anchor_ms
    }

    /// Never silently play a different selection than the one clicked.
    pub fn recheck(
        &self,
        active: &MediaSource,
        index: Option<usize>,
    ) -> Result<Vec<(u64, u64)>, Reason> {
        let selected = match index {
            Some(i) => std::slice::from_ref(self.candidates.get(i).ok_or(Reason::InvalidRange)?),
            None => self.candidates.as_slice(),
        };
        let answer = self.turn.resolve(active, policy(), None, "", selected);
        if let Some(o) = answer.omitted.first() {
            return Err(o.reason);
        }
        Ok(answer
            .segments
            .into_iter()
            .map(|s| (s.source.start_ms, s.source.end_ms))
            .collect())
    }
}

// Only a complete root card can opt into replay. Plain timestamps, intermediate
// stream fragments and orphan nodes never become playback controls.
fn references(text: &str) -> Vec<Value> {
    let mut lines = text.lines().map(str::trim);
    let mut refs = vec![];
    while let Some(line) = lines.next() {
        if !line.starts_with("```") {
            continue;
        }
        let mut closed = false;
        let mut body = lines.by_ref().take_while(|s| {
            closed = *s == "```";
            !closed
        });
        if line != "```gen-ui" {
            body.for_each(drop);
            continue;
        }
        let Some(meta) = body
            .next()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
        else {
            body.for_each(drop);
            continue;
        };
        let Some(card) = body
            .next()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
        else {
            body.for_each(drop);
            continue;
        };
        if body.next().is_some() {
            body.for_each(drop);
            continue;
        }
        if !closed
            || meta["meta"]["root"].as_str().is_none_or(str::is_empty)
            || meta["meta"]["root"] != card["id"]
        {
            continue;
        }
        let props = &card["props"];
        match card["type"].as_str() {
            Some("VideoMoment") => refs.push(props.clone()),
            Some("FrameStrip") => {
                if let Some(frames) = props["frames"].as_array() {
                    refs.extend(frames.iter().cloned())
                }
            }
            _ => {}
        }
    }
    refs
}
