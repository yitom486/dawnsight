//! One live answer owns one set of references. Chat history is display only.
mod visual;
use super::*;
use crate::{
    tools::transcript::{Track, TrackSource},
    PromptSnapshotState,
};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

/// Desktop-only. Keep one parsed track, never the turn, its permissions,
/// selected quotes, references or a cache shared with the MCP subprocess.
#[derive(Clone, Default)]
pub(crate) struct DialogueCache {
    generation: Arc<()>,
    saved: Option<SavedTrack>,
}

#[derive(Clone)]
struct SavedTrack {
    epoch: u64,
    profile: String,
    workspace: PathBuf,
    source: TrackSource,
    track: Arc<Track>,
}

impl std::fmt::Debug for DialogueCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DialogueCache")
            .field("loaded", &self.saved.is_some())
            .finish()
    }
}

#[cfg(test)]
impl DialogueCache {
    pub(super) fn parsed(&self) -> Option<Arc<Track>> {
        self.saved.as_ref().map(|saved| saved.track.clone())
    }
}

pub struct ReplayOffer {
    turn: ReplayTurn,
    pub hint: String,
    visual: Vec<Citation>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) visual: Option<bool>,
}

pub struct ReplayPlan {
    turn: ReplayTurn,
    candidates: Vec<Value>,
}

fn policy() -> ToolPolicy {
    ToolPolicy::new(McpToolProfile::Chat)
}

fn visual_hint(
    start: u64,
    end: u64,
    frames: &[dawnsight_media::frame_capture::ClipFrame; 4],
) -> String {
    let times = frames
        .each_ref()
        .map(|frame| (start + frame.offset_ms).to_string())
        .join("、");
    let changes = frames
        .iter()
        .enumerate()
        .skip(1)
        .filter(|(_, frame)| frame.abrupt_change)
        .map(|(i, _)| format!("第{i}和第{}张", i + 1))
        .collect::<Vec<_>>();
    let mut hint = format!("｜附图按时间顺序取自本集 {start}–{end} 毫秒的同一片段，4 张图的取样位置约为 {times} 毫秒。");
    if !changes.is_empty() {
        hint.push_str(&format!("{}之间检测到大范围画面变化，可能是切镜、遮挡或光照变化，人物或物件是否相同需另行核对。",changes.join("、")));
    }
    let comparisons = frames
        .iter()
        .enumerate()
        .filter_map(|(i, frame)| {
            let cue = frame.comparison?;
            let [x, y] = cue.earlier_xy;
            let [u, v] = cue.later_xy;
            Some(format!(
                "第{}张（{x}%,{y}%）与第{}张（{u}%,{v}%）",
                cue.earlier_index + 1,
                i + 1
            ))
        })
        .collect::<Vec<_>>();
    if !comparisons.is_empty() {
        hint.push_str("可对照这些局部纹理（从左上角量起，横向、纵向百分比）");
        hint.push_str(&comparisons.join("、"));
        hint.push_str("。相似处也可能是背景或重复图案，不能单凭相似认定身份或连续动作。");
    }
    hint.push_str(
        "请区分可见细节和推测，取样间隔不固定，帧间的动作未必完整。若无法读取图片，请明确说明。",
    );
    hint
}

impl ReplayOffer {
    pub fn prepare(snapshot: &DawnsightMcpSnapshot, active: &MediaSource) -> Result<Self, Reason> {
        Self::from_dialogue(Self::begin_dialogue(snapshot, active)?, None)
    }

    /// The chat service serializes prompts. Take the previous track out before
    /// doing I/O so a reset can proceed and failed loads cannot leave stale data.
    pub fn prepare_for_chat(
        snapshots: &Mutex<PromptSnapshotState>,
        snapshot: &DawnsightMcpSnapshot,
        active: &MediaSource,
        epoch: u64,
        profile: &str,
        workspace: &Path,
        live: impl FnOnce() -> bool,
    ) -> Result<Self, Reason> {
        let (number, generation, previous) = {
            let mut state = snapshots.lock().map_err(|_| Reason::Unavailable)?;
            if snapshot
                .session
                .as_ref()
                .is_some_and(|s| s.turn != state.turn)
            {
                return Err(Reason::Unavailable);
            }
            (
                state.turn,
                state.dialogue.generation.clone(),
                state.dialogue.saved.take(),
            )
        };
        let turn = Self::begin_dialogue(snapshot, active)?;
        let anchor = snapshot.anchor.as_ref().ok_or(Reason::Unavailable)?;
        let source = TrackSource::read(anchor, &turn.revision);
        let saved = if let Some(source) = source {
            let previous = previous.filter(|old| {
                old.epoch == epoch
                    && old.profile == profile
                    && old.workspace == workspace
                    && old.source == source
            });
            let track = source
                .load(previous.map(|old| old.track))
                .map_err(|_| Reason::Unavailable)?;
            Some(SavedTrack {
                epoch,
                profile: profile.to_owned(),
                workspace: workspace.to_owned(),
                source,
                track,
            })
        } else {
            None
        };
        let offer = Self::from_dialogue(turn, saved.as_ref().map(|s| s.track.as_ref()))?;
        if saved.as_ref().is_some_and(|s| !s.source.is_current()) || !live() {
            return Err(Reason::MediaChanged);
        }
        let mut state = snapshots.lock().map_err(|_| Reason::Unavailable)?;
        if state.turn != number || !Arc::ptr_eq(&generation, &state.dialogue.generation) {
            return Err(Reason::Unavailable);
        }
        state.dialogue.saved = saved.filter(|s| s.source.reusable(&s.track));
        Ok(offer)
    }

    fn begin_dialogue(
        snapshot: &DawnsightMcpSnapshot,
        active: &MediaSource,
    ) -> Result<ReplayTurn, Reason> {
        if snapshot
            .anchor
            .as_ref()
            .is_some_and(|anchor| anchor.subtitle_choice_id.is_none())
        {
            return Err(Reason::Unavailable);
        }
        let turn = ReplayTurn::freeze(snapshot, active, policy())?;
        turn.authorize(TOOL_TRANSCRIPT_WINDOW)?;
        Ok(turn)
    }

    fn from_dialogue(mut turn: ReplayTurn, track: Option<&Track>) -> Result<Self, Reason> {
        // The prompt carries references only. Do not add transcript text or paths.
        let cues = turn.recent_dialogue(track)?;
        if cues.is_empty() {
            return Err(Reason::Unavailable);
        }
        let mut refs = Vec::with_capacity(cues.len());
        for cue in cues.into_iter().rev() {
            let source = turn.register(
                TOOL_TRANSCRIPT_WINDOW,
                cue.start_ms,
                cue.end_ms,
                Proof::Dialogue(cue),
            );
            refs.push(format!("{}={}", source.start_ms, source.source_ref));
        }
        let hint = format!("｜本轮台词引用(startMs=sourceRef) {}", refs.join(" "));
        Ok(Self {
            turn,
            hint,
            visual: vec![],
        })
    }

    pub fn bind(
        self,
        active: &MediaSource,
        text: &str,
    ) -> Option<(ReplayPreview, Option<ReplayPlan>)> {
        if !self.visual.is_empty() {
            if text.trim().is_empty() {
                return None;
            }
            // Only the exported clips may be replayed, in their original order.
            let candidates = self
                .visual
                .iter()
                .enumerate()
                .map(|(i, source)| {
                    let label = match (self.visual.len(), i) {
                        (1, _) => "本次发送的 4 张画面",
                        (_, 0) => "较早画面 · 第 1、2 张",
                        _ => "刚才画面 · 第 3、4 张",
                    };
                    json!({
                        "mediaId":source.media_id, "sourceRef":source.source_ref,
                        "startMs":source.start_ms, "endMs":source.end_ms,
                        "claim":"visual", "explanation":label
                    })
                })
                .collect();
            return self.turn.finish(active, candidates);
        }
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
        let answer = self.resolve(active, self.policy, None, "", &candidates);
        let preview = ReplayPreview {
            id: self.media_id.clone(),
            total_ms: answer.total_ms,
            segments: answer
                .segments
                .into_iter()
                .map(|segment| DialoguePreview {
                    episode: None,
                    visual: (segment.source.claim == Claim::Visual).then_some(true),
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
    pub fn visual_file(&self) -> Option<&FileRevision> {
        self.turn
            .entries
            .values()
            .any(|entry| matches!(entry.proof, Proof::Video))
            .then_some(&self.turn.revision)
    }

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
        let answer = self
            .turn
            .resolve(active, self.turn.policy, None, "", selected);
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

// Allow a small delay for the latest player tick, never fill holes in coverage.
pub(super) fn recent_interval(
    coverage: &dawnsight_library::WatchCoverage,
    anchor: u64,
) -> Result<(u64, u64), Reason> {
    let &(left, right) = coverage
        .intervals()
        .iter()
        .rev()
        .find(|&&(a, _)| a < anchor)
        .ok_or(Reason::InsufficientViewing)?;
    let end = right.min(anchor);
    let start = left.max(end.saturating_sub(4000));
    if anchor - end > 750 || end - start < 1000 {
        return Err(Reason::InsufficientViewing);
    }
    Ok((start, end))
}

#[cfg(test)]
mod visual_tests {
    use super::visual_hint;
    use dawnsight_media::frame_capture::{ClipFrame, VisualLink};

    #[test]
    fn visual_hint_labels_actual_image_ordinals_and_never_invents_missing_matches() {
        let mut frames = std::array::from_fn(|i| ClipFrame {
            offset_ms: i as u64 * 500,
            jpeg: Vec::new(),
            abrupt_change: i == 1 || i == 3,
            comparison: None,
        });
        let no_match = visual_hint(2000, 4000, &frames);
        assert!(no_match.contains("大范围画面变化"));
        assert!(!no_match.contains("局部纹理"));
        frames[3].comparison = Some(VisualLink {
            earlier_index: 0,
            earlier_xy: [25, 31],
            later_xy: [69, 52],
        });
        let hint = visual_hint(2000, 4000, &frames);
        assert!(hint.contains("第1张（25%,31%）与第4张（69%,52%）"));
        assert!(hint.contains("不能单凭相似认定身份或连续动作"));
        assert!(hint.contains("2000、2500、3000、3500"));
    }
}
