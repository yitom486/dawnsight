//! Turn-local dialogue selection. Prose and playback proof stay separate.
pub(crate) mod catalog;
pub use catalog::WatchedCatalog;
mod frames;
pub use frames::{FrameInbox, FrameRequest};
mod pages;
mod query;
mod rank;
mod response;
pub use response::{WatchedPreview, MAX_WATCHED_RESPONSE_BYTES};
mod series;
use super::*;
use dawnsight_library::WatchCoverage;
pub use query::WatchedQuery;
use serde_json::json;
pub use series::{SeriesOffer, SeriesPlan};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HintRef {
    Witness(i64),
    Claim(i64),
    Alias(i64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AliasHint<'a> {
    pub id: i64,
    pub term: &'a str,
}

/// Per-selected-track priorities. The caller verifies the archive and track.
/// The replay boundary independently checks each complete live cue.
#[derive(Default)]
pub struct DialogueHints<'a> {
    pub cues: HashMap<(u64, u64, &'a str), HintRef>,
    pub aliases: Vec<AliasHint<'a>>,
}

pub const LOCAL_PAGE_SIZE: usize = 6;
const MAX_SELECTION: usize = LOCAL_PAGE_SIZE;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WatchMode {
    Strict,
    Rewatch,
}

pub struct WatchedOffer {
    turn: ReplayTurn,
    query: WatchedQuery,
    has_visible: bool,
    sampled: HashSet<String>,
    samples: Vec<frames::Sample>,
    hint_ids: Vec<HintRef>,
    local: Vec<Cue>,
    // Only AI turns can publish a filtered, private lookup catalog.
    visible: Option<Vec<Cue>>,
    extra: HashMap<String, Cue>,
    // Priority order for cross-episode quotas. Serialize chronologically.
    refs: Vec<String>,
}

impl WatchedOffer {
    pub fn prepare(
        snapshot: &DawnsightMcpSnapshot,
        active: &MediaSource,
        file: &FileRevision,
        mode: WatchMode,
        coverage: WatchCoverage,
        query: &WatchedQuery,
        hints: &DialogueHints<'_>,
    ) -> Result<Self, Reason> {
        let mut turn = ReplayTurn::freeze(snapshot, active, ToolPolicy::new(McpToolProfile::Chat))?;
        if &turn.revision != file {
            return Err(Reason::MediaChanged);
        }
        turn.authorize(TOOL_TRANSCRIPT_WINDOW)?;
        turn.watched = Some((mode, coverage));
        let mut cues = turn.cues()?;
        cues.retain(|c| {
            turn.range(c.start_ms, c.end_ms).is_ok()
                && !c.text.trim().is_empty()
                && !crate::evidence::preview(&c.text).1
        });
        // Bound both context and retained proof. Filter before ranking, so
        // unseen dialogue cannot displace visible cues or affect their IDs.
        let (_, coverage) = turn.watched.as_ref().ok_or(Reason::Unauthorized)?;
        let has_visible = !cues.is_empty();
        let visible = (!query.is_local()).then(|| cues.clone());
        let (candidates, hint_ids) = query.candidates(cues, turn.anchor_ms, coverage, hints);
        // Local matches live only until the page is chosen. Register proof
        // for the requested page, never for the rest of the transcript.
        let (local, refs) = if query.is_local() {
            (candidates, Vec::new())
        } else {
            (
                Vec::new(),
                register_lines(&mut turn, candidates.into_iter()),
            )
        };
        turn.check_media(active)?;
        Ok(Self {
            turn,
            refs,
            query: query.clone(),
            has_visible,
            sampled: HashSet::new(),
            samples: Vec::new(),
            hint_ids,
            local,
            visible,
            extra: HashMap::new(),
        })
    }

    pub fn hint_ids(&self) -> impl Iterator<Item = HintRef> + '_ {
        self.hint_ids.iter().copied()
    }

    pub fn has_visible_dialogue(&self) -> bool {
        self.has_visible
    }

    fn chronological(&self) -> Vec<&String> {
        let mut refs = self.refs.iter().collect::<Vec<_>>();
        refs.sort_by_key(|key| self.turn.entries[*key].citation.start_ms);
        refs
    }

    pub fn prompt(&self) -> String {
        self.question_prompt(false)
    }

    pub fn question_prompt(&self, frames: bool) -> String {
        let cues: Vec<_> = self
            .chronological()
            .into_iter()
            .map(|key| {
                let source = &self.turn.entries[key].citation;
                json!({
                    "ref": key,
                    "quote":source.quote,
                    "afterAnchor":source.end_ms > self.turn.anchor_ms
                })
            })
            .collect();
        let input = json!({"question":self.query.question,"cues":cues});
        response::prompt(input, frames)
    }

    pub fn select(
        self,
        active: &MediaSource,
        response: &str,
    ) -> Result<Option<(WatchedPreview, ReplayPlan)>, Reason> {
        if self.query.is_local() {
            return Err(Reason::Unauthorized);
        }
        response::bind(response, |refs| self.select_refs(active, refs))
    }

    fn select_refs(
        mut self,
        active: &MediaSource,
        refs: Vec<String>,
    ) -> Result<Option<(ReplayPreview, ReplayPlan)>, Reason> {
        self.turn.check_media(active)?;
        if refs.is_empty() {
            return Ok(None);
        }
        let sampled: Vec<_> = refs.iter().map(|k| self.sampled.contains(k)).collect();
        let mut candidates = Vec::new();
        for key in refs {
            // Register only selected supplemental proof, never the entire catalog.
            let key = if let Some(cue) = self.extra.remove(&key) {
                self.turn
                    .register(
                        TOOL_TRANSCRIPT_WINDOW,
                        cue.start_ms,
                        cue.end_ms,
                        Proof::Dialogue(cue),
                    )
                    .source_ref
            } else if self.refs.contains(&key) {
                key
            } else {
                return Err(Reason::Unauthorized);
            };
            let c = &self
                .turn
                .entries
                .get(&key)
                .ok_or(Reason::Unauthorized)?
                .citation;
            candidates.push(
                json!({"mediaId":c.media_id,"sourceRef":key,"startMs":c.start_ms,
                "endMs":c.end_ms,"claim":"dialogue","explanation":c.quote}),
            );
        }
        let (mut preview, plan) = self
            .turn
            .finish(active, candidates)
            .ok_or(Reason::Unavailable)?;
        if !preview.omissions.is_empty() {
            return Err(Reason::Unavailable);
        }
        for (segment, seen) in preview.segments.iter_mut().zip(sampled) {
            segment.visual = seen.then_some(true);
        }
        Ok(Some((preview, plan.ok_or(Reason::Unavailable)?)))
    }
}

fn register_lines(turn: &mut ReplayTurn, lines: impl Iterator<Item = Cue>) -> Vec<String> {
    lines
        .map(|c| {
            turn.register(
                TOOL_TRANSCRIPT_WINDOW,
                c.start_ms,
                c.end_ms,
                Proof::Dialogue(c),
            )
            .source_ref
        })
        .collect()
}
