//! Host-only, turn-local evidence for original-footage answers. No IPC,
//! persistence or player access. Run collection and resolution on a worker.
//! Only the candidates are model input. Neither the frozen host state nor
//! the evidence registry can be deserialized from a chat message.

mod chat;
mod watched;
pub(crate) use chat::DialogueCache;
pub use chat::{ReplayOffer, ReplayPlan, ReplayPreview};
pub(crate) use watched::catalog;
pub use watched::{
    AliasHint, DialogueHints, FrameInbox, FrameRequest, HintRef, SeriesOffer, SeriesPlan,
    WatchMode, WatchedCatalog, WatchedOffer, WatchedPreview, WatchedQuery, LOCAL_PAGE_SIZE,
    MAX_WATCHED_RESPONSE_BYTES,
};
mod sources;
#[cfg(test)]
mod tests;

use std::{
    cell::OnceCell,
    collections::{HashMap, HashSet},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use dawnsight_core::{media_source::FileRevision, tool_contract::*, MediaSource};
use dawnsight_subtitle::model::Cue;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{DawnsightMcpSnapshot, McpToolProfile, ToolPolicy};
pub use sources::StorySource;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Reason {
    Unauthorized,
    InsufficientViewing,
    CaptureFailed,
    NoEarlierViewing,
    NoVisualMatch,
    VisualSearchTimeout,
    VisualSearchCancelled,
    MediaChanged,
    Unavailable,
    InvalidRange,
    BeyondAnchor,
    Malformed,
    Mismatch,
    WrongEvidence,
    Duplicate,
}

impl Reason {
    pub fn message(self) -> &'static str {
        match self {
            Self::InsufficientViewing => "请先连续播放几秒正片，再分析刚才的画面",
            Self::NoEarlierViewing => "前两分钟内没有足够的较早已看画面，请多播放一段正片再试",
            Self::NoVisualMatch => "在前两分钟的已看取样中没有找到可核实的相似画面",
            Self::VisualSearchTimeout => "查找较早画面超时，请稍后重试",
            Self::VisualSearchCancelled => "已取消画面查找",
            Self::CaptureFailed => "无法完整提取四张画面，请换个位置重试",
            Self::Unauthorized => "当前未获准使用这段证据",
            Self::MediaChanged => "视频已切换或文件已变化",
            Self::Unavailable => "原始证据已失效或无法核实",
            Self::InvalidRange => "片段时间不在视频有效范围内",
            Self::BeyondAnchor => "片段超出提问时的观看位置",
            Self::Malformed => "片段引用格式不正确",
            Self::Mismatch => "片段时间与原始证据不符",
            Self::WrongEvidence => "证据类型与说明不符",
            Self::Duplicate => "已保留相同的片段",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Claim {
    Dialogue,
    Visual,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Candidate<'a> {
    media_id: &'a str,
    source_ref: &'a str,
    start_ms: u64,
    end_ms: u64,
    claim: Claim,
    explanation: &'a str,
}

/// Opaque IDs have meaning only inside the issuing turn. Never expose paths,
/// subtitle choice IDs, database IDs or media bytes as citation identifiers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Citation {
    pub media_id: String,
    pub source_ref: String,
    pub tool: &'static str,
    pub start_ms: u64,
    pub end_ms: u64,
    pub claim: Claim,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Segment {
    pub source: Citation,
    pub explanation: String,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Omission {
    pub index: usize,
    pub reason: Reason,
    pub message: &'static str,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    pub text: String,
    pub segments: Vec<Segment>,
    pub total_ms: u64,
    pub omitted: Vec<Omission>,
}

fn revision(path: &Path) -> Result<FileRevision, Reason> {
    FileRevision::read(path).map_err(|_| Reason::MediaChanged)
}

enum Proof {
    Dialogue(Cue),
    Story(Cue, Box<sources::StoryKey>),
    Video,
}

struct Entry {
    citation: Citation,
    proof: Proof,
}

pub struct ReplayTurn {
    policy: ToolPolicy,
    snapshot: DawnsightMcpSnapshot,
    allowed: Vec<&'static str>,
    revision: FileRevision,
    media_id: String,
    duration_ms: u64,
    anchor_ms: u64,
    entries: HashMap<String, Entry>,
    watched: Option<(WatchMode, dawnsight_library::WatchCoverage)>,
}

fn chat_only(policy: ToolPolicy) -> Result<(), Reason> {
    if policy.profile != McpToolProfile::Chat || policy.chapter_task_enabled {
        return Err(Reason::Unauthorized);
    }
    Ok(())
}

impl ReplayTurn {
    /// The desktop host supplies the independently selected local source and
    /// the same immutable prompt snapshot used for this turn's tool calls.
    pub fn freeze(
        snapshot: &DawnsightMcpSnapshot,
        active: &MediaSource,
        policy: ToolPolicy,
    ) -> Result<Self, Reason> {
        chat_only(policy)?;
        let anchor = snapshot.anchor.as_ref().ok_or(Reason::Unauthorized)?;
        let path = Path::new(&anchor.media_path);
        if !anchor.media_matches() {
            return Err(Reason::MediaChanged);
        }
        if snapshot.online.is_some()
            || !path.is_absolute()
            || !matches!(active, MediaSource::Local {path} if path == &anchor.media_path)
            || snapshot
                .session
                .as_ref()
                .and_then(|s| s.media_path.as_ref())
                != Some(&anchor.media_path)
        {
            return Err(Reason::Unauthorized);
        }
        let duration_ms = anchor
            .duration_ms
            .filter(|v| *v > 0)
            .ok_or(Reason::InvalidRange)?;
        if anchor.position_ms > duration_ms {
            return Err(Reason::InvalidRange);
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Ok(Self {
            revision: revision(path)?,
            snapshot: snapshot.clone(),
            policy,
            allowed: policy.tools(snapshot),
            media_id: format!(
                "{}-{}",
                anchor.sent_at_ms,
                NEXT.fetch_add(1, Ordering::Relaxed)
            ),
            duration_ms,
            anchor_ms: anchor.position_ms,
            entries: HashMap::new(),
            watched: None,
        })
    }

    fn check_media(&self, active: &MediaSource) -> Result<(), Reason> {
        let MediaSource::Local { path } = active else {
            return Err(Reason::MediaChanged);
        };
        if self
            .snapshot
            .anchor
            .as_ref()
            .is_none_or(|a| a.media_path != *path)
            || revision(Path::new(path))? != self.revision
        {
            return Err(Reason::MediaChanged);
        }
        Ok(())
    }

    fn clip_limit(&self) -> u64 {
        if self.watched.is_some() {
            return self.anchor_ms;
        }
        self.snapshot
            .anchor
            .as_ref()
            .map_or(self.anchor_ms, |a| a.clip_through_ms())
    }

    fn cue_after_focus(&self, end: u64) -> bool {
        let delay = self
            .snapshot
            .anchor
            .as_ref()
            .map_or(0, |a| a.evidence.subtitle_delay_ms);
        end.saturating_add(delay.max(0) as u64) > self.anchor_ms
    }

    fn cue_range(&self, start: u64, end: u64) -> Result<(), Reason> {
        let scope = &self
            .snapshot
            .anchor
            .as_ref()
            .ok_or(Reason::Unauthorized)?
            .evidence;
        if self.watched.is_some() {
            let (left, right) = scope.watched_span(start, end).ok_or(Reason::InvalidRange)?;
            self.range(left, right)?;
        }
        self.range(start, end)
    }

    fn range(&self, start: u64, end: u64) -> Result<(), Reason> {
        if start >= end || end > self.duration_ms {
            Err(Reason::InvalidRange)
        } else if self
            .watched
            .as_ref()
            .is_some_and(|(_, coverage)| !coverage.covers(start, end))
        {
            Err(Reason::Unauthorized)
        } else if !matches!(self.watched, Some((WatchMode::Rewatch, _))) && end > self.clip_limit()
        {
            Err(Reason::BeyondAnchor)
        } else {
            Ok(())
        }
    }

    fn register(
        &mut self,
        tool: &'static str,
        start_ms: u64,
        end_ms: u64,
        proof: Proof,
    ) -> Citation {
        let citation = Citation {
            media_id: self.media_id.clone(),
            source_ref: format!("{}:{}", self.media_id, self.entries.len()),
            tool,
            start_ms,
            end_ms,
            quote: match &proof {
                Proof::Dialogue(cue) | Proof::Story(cue, _) => {
                    let (text, truncated) = crate::evidence::preview(&cue.text);
                    (!truncated).then(|| text.to_owned())
                }
                Proof::Video => None,
            },
            claim: if matches!(proof, Proof::Video) {
                Claim::Visual
            } else {
                Claim::Dialogue
            },
        };
        self.entries.insert(
            citation.source_ref.clone(),
            Entry {
                citation: citation.clone(),
                proof,
            },
        );
        citation
    }

    /// Re-read the selected track and archive at most once per answer.
    /// Candidate times must agree exactly. Never clamp, interpolate, or sort.
    pub fn resolve(
        &self,
        active: &MediaSource,
        policy: ToolPolicy,
        story: Option<StorySource<'_>>,
        text: &str,
        candidates: &[Value],
    ) -> Answer {
        let mut answer = Answer {
            text: text.to_owned(),
            segments: vec![],
            total_ms: 0,
            omitted: vec![],
        };
        let check = Verification {
            turn: self,
            authority: chat_only(policy).and_then(|_| self.check_media(active)),
            allowed: policy.tools(&self.snapshot),
            story,
            archive: OnceCell::new(),
            cues: OnceCell::new(),
        };
        let mut seen = HashSet::new();
        for (index, value) in candidates.iter().enumerate() {
            let result = check.verify(value).and_then(|segment| {
                let interval = (segment.source.start_ms, segment.source.end_ms);
                if !seen.insert(interval) {
                    return Err(Reason::Duplicate);
                }
                answer.total_ms = answer
                    .total_ms
                    .checked_add(interval.1 - interval.0)
                    .ok_or(Reason::InvalidRange)?;
                Ok(segment)
            });
            match result {
                Ok(segment) => answer.segments.push(segment),
                Err(reason) => answer.omitted.push(Omission {
                    index,
                    reason,
                    message: reason.message(),
                }),
            }
        }
        answer
    }
}

// Cache only for one verification pass. A second resolve must observe edits,
// deleted evidence and revoked permissions even for the same answer.
struct Verification<'a> {
    turn: &'a ReplayTurn,
    authority: Result<(), Reason>,
    allowed: Vec<&'static str>,
    story: Option<StorySource<'a>>,
    cues: OnceCell<Result<Vec<Cue>, Reason>>,
    archive: OnceCell<Result<Vec<sources::StoryKey>, Reason>>,
}

impl Verification<'_> {
    fn verify(&self, value: &Value) -> Result<Segment, Reason> {
        self.authority?;
        let item = Candidate::deserialize(value).map_err(|_| Reason::Malformed)?;
        if item.explanation.trim().is_empty() {
            return Err(Reason::Malformed);
        }
        if item.media_id != self.turn.media_id {
            return Err(Reason::MediaChanged);
        }
        self.turn.range(item.start_ms, item.end_ms)?;
        let entry = self
            .turn
            .entries
            .get(item.source_ref)
            .ok_or(Reason::Unavailable)?;
        let source = &entry.citation;
        if !self.allowed.contains(&source.tool) {
            return Err(Reason::Unauthorized);
        }
        if item.claim != source.claim {
            return Err(Reason::WrongEvidence);
        }
        if (item.start_ms, item.end_ms) != (source.start_ms, source.end_ms) {
            return Err(Reason::Mismatch);
        }
        if let Proof::Story(_, key) = &entry.proof {
            let story = self.story.ok_or(Reason::Unavailable)?;
            let keys = self
                .archive
                .get_or_init(|| self.turn.story_keys(story))
                .as_ref()
                .map_err(|e| *e)?;
            if !keys.contains(key) {
                return Err(Reason::Unavailable);
            }
        }
        if let Proof::Dialogue(cue) | Proof::Story(cue, _) = &entry.proof {
            let current = self
                .cues
                .get_or_init(|| self.turn.cues())
                .as_ref()
                .map_err(|e| *e)?;
            // The subtitle parser sorts by start time and renumbers every cue.
            // An unrelated edit can change the index without changing evidence.
            let first = current.partition_point(|c| c.start_ms < cue.start_ms);
            if !current[first..]
                .iter()
                .take_while(|c| c.start_ms == cue.start_ms)
                .any(|c| c.end_ms == cue.end_ms && c.text == cue.text)
            {
                return Err(Reason::Unavailable);
            }
        }
        Ok(Segment {
            source: source.clone(),
            explanation: item.explanation.trim().to_owned(),
        })
    }
}
