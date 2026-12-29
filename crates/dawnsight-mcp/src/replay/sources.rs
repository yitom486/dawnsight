//! Only the host can issue references. Source selection is a closed list,
//! never a dispatch of arbitrary model-provided tool names or card properties.
use super::*;
use crate::{
    evidence,
    tools::{load_tool_transcript, media, transcript},
};
use dawnsight_library::{Database, LibraryIndex, StorySpoilerScope};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy)]
pub struct StorySource<'a> {
    pub database: &'a Database,
    pub index: &'a LibraryIndex,
}

#[derive(PartialEq, Eq)]
pub(super) struct StoryKey {
    series: String,
    claim_id: i64,
    source_agent: String,
    epistemic: String,
    subject: Option<String>,
    object: Option<String>,
    revealed: (u32, u32, u64),
    title: String,
    summary: String,
    status: String,
    predicate: Option<String>,
    start: u64,
    end: u64,
    quote: String,
}

impl ReplayTurn {
    pub(super) fn authorize(&self, tool: &str) -> Result<(), Reason> {
        let anchor = self.snapshot.anchor.as_ref().ok_or(Reason::Unauthorized)?;
        if !self.allowed.contains(&tool) || self.policy.check(&self.snapshot, tool).is_err() {
            return Err(Reason::Unauthorized);
        }
        if revision(Path::new(&anchor.media_path))? != self.revision {
            return Err(Reason::MediaChanged);
        }
        Ok(())
    }

    pub(super) fn cues(&self) -> Result<Vec<Cue>, Reason> {
        let anchor = self.snapshot.anchor.as_ref().ok_or(Reason::Unavailable)?;
        let choice = anchor
            .subtitle_choice_id
            .as_deref()
            .ok_or(Reason::Unavailable)?;
        let transcript = load_tool_transcript(Path::new(&anchor.media_path), choice)
            .map_err(|_| Reason::Unavailable)?;
        if transcript.choice_id != choice {
            return Err(Reason::Unavailable);
        }
        Ok(transcript.cues)
    }

    fn window_cues(&self, args: &Value) -> Result<impl DoubleEndedIterator<Item = Cue>, Reason> {
        let anchor = self.snapshot.anchor.as_ref().ok_or(Reason::Unavailable)?;
        let (center, before, after) = transcript::current_window(&self.snapshot, anchor, args);
        Ok(self.cues()?.into_iter().filter(transcript::in_window(
            anchor.evidence.raw_center(center),
            before,
            after,
        )))
    }

    fn eligible_dialogue(&self, cue: &Cue) -> bool {
        !cue.text.trim().is_empty() && self.cue_range(cue.start_ms, cue.end_ms).is_ok()
    }

    /// Limit the prompt before allocating any proof or turn-local handles.
    /// Keep the source order, including unsorted or overlapping subtitles.
    pub(super) fn recent_dialogue(
        &self,
        track: Option<&transcript::Track>,
    ) -> Result<Vec<Cue>, Reason> {
        let anchor = self.snapshot.anchor.as_ref().ok_or(Reason::Unavailable)?;
        let (center, before, after) = transcript::current_window(
            &self.snapshot,
            anchor,
            &serde_json::json!({"centerMs":self.clip_limit(), "afterSec":0}),
        );
        let center = anchor.evidence.raw_center(center);
        let raw;
        let candidates = if let Some(track) = track {
            track.window(center, before, after)
        } else {
            raw = self.cues()?;
            &raw
        };
        let includes = transcript::in_window(center, before, after);
        let cues = candidates
            .iter()
            .rev()
            .filter(|cue| {
                includes(cue) && self.eligible_dialogue(cue) && !evidence::preview(&cue.text).1
            })
            .take(32)
            .cloned()
            .collect();
        Ok(cues)
    }

    /// Read only current-episode hits, never neighbouring context, suggested
    /// frames, chapter envelopes or timestamps parsed out of prose.
    pub fn collect(&mut self, tool: &str, args: &Value) -> Result<Vec<Citation>, Reason> {
        self.authorize(tool)?;
        let mut hits = Vec::new();
        let tool = match tool {
            TOOL_SEARCH_TRANSCRIPT => {
                evidence::search_transcript_with_hits(&self.snapshot, args, None, |cue| {
                    hits.push(cue.clone())
                })
                .map_err(|_| Reason::Unavailable)?;
                TOOL_SEARCH_TRANSCRIPT
            }
            TOOL_COLLECT_CHAPTER_EVIDENCE => {
                evidence::collect_chapter_evidence_with_hits(&self.snapshot, args, None, |cue| {
                    hits.push(cue.clone())
                })
                .map_err(|_| Reason::Unavailable)?;
                TOOL_COLLECT_CHAPTER_EVIDENCE
            }
            TOOL_TRANSCRIPT_WINDOW if args.get("subtitleChoiceId").is_none() => {
                hits = self.window_cues(args)?.collect();
                TOOL_TRANSCRIPT_WINDOW
            }
            _ => return Err(Reason::Unauthorized),
        };
        let mut citations = Vec::new();
        for cue in hits {
            if !self.eligible_dialogue(&cue) {
                continue;
            }
            citations.push(self.register(tool, cue.start_ms, cue.end_ms, Proof::Dialogue(cue)));
        }
        Ok(citations)
    }

    /// Explicit host request only. A successful bounded MP4 capture provides
    /// visual evidence. A still, a frame suggestion or a subtitle cannot.
    pub fn capture_video(
        &mut self,
        start_ms: u64,
        end_ms: u64,
    ) -> Result<(Citation, Value), Reason> {
        self.capture_video_cancellable(start_ms, end_ms, &AtomicBool::new(false))
    }

    pub(super) fn sample_video_native_cancellable(
        &mut self,
        start_ms: u64,
        end_ms: u64,
        cancel: &AtomicBool,
        presented: impl FnOnce(u64, u64) -> Option<dawnsight_media::frame_capture::VisualSample>,
    ) -> Result<Option<(Citation, dawnsight_media::frame_capture::VisualSample)>, Reason> {
        self.authorize(TOOL_CAPTURE_VIDEO_CLIP)?;
        self.range(start_ms, end_ms)?;
        #[cfg(feature = "test-support")]
        if std::env::var_os("DAWNSIGHT_MCP_TEST_CAPTURE_FIXTURE_DIR").is_some() {
            return Ok(None);
        }
        let anchor = self.snapshot.anchor.as_ref().ok_or(Reason::Unavailable)?;
        let sample = match presented(start_ms, end_ms).filter(|sample| {
            sample
                .frames
                .iter()
                .all(|frame| frame.offset_ms < end_ms - start_ms)
                && sample
                    .frames
                    .windows(2)
                    .all(|pair| pair[0].offset_ms < pair[1].offset_ms)
        }) {
            Some(sample) => Some(sample),
            None => {
                if cancel.load(Ordering::Relaxed) {
                    return Err(Reason::VisualSearchCancelled);
                }
                self.authorize(TOOL_CAPTURE_VIDEO_CLIP)?;
                dawnsight_media::frame_capture::sample_for_search_range(
                    Path::new(&anchor.media_path),
                    start_ms,
                    end_ms,
                    cancel,
                )
            }
        };
        if cancel.load(Ordering::Relaxed) {
            return Err(Reason::VisualSearchCancelled);
        }
        self.authorize(TOOL_CAPTURE_VIDEO_CLIP)?;
        Ok(sample.map(|sample| {
            (
                self.register(TOOL_CAPTURE_VIDEO_CLIP, start_ms, end_ms, Proof::Video),
                sample,
            )
        }))
    }

    pub(super) fn capture_video_cancellable(
        &mut self,
        start_ms: u64,
        end_ms: u64,
        cancel: &AtomicBool,
    ) -> Result<(Citation, Value), Reason> {
        self.authorize(TOOL_CAPTURE_VIDEO_CLIP)?;
        self.range(start_ms, end_ms)?;
        let args = serde_json::json!({"startMs": start_ms, "endMs": end_ms});
        let result = media::capture_video_clip_cancellable(&self.snapshot, &args, cancel);
        if cancel.load(Ordering::Relaxed) {
            return Err(Reason::VisualSearchCancelled);
        }
        let result = result.map_err(|_| Reason::Unavailable)?;
        self.authorize(TOOL_CAPTURE_VIDEO_CLIP)?;
        let resource = &result["content"][1]["resource"];
        let anchor = self.snapshot.anchor.as_ref().ok_or(Reason::Unavailable)?;
        if resource["mimeType"] != "video/mp4"
            || resource["blob"].as_str().is_none_or(str::is_empty)
            || resource["uri"]
                != format!(
                    "dawnsight://clip/{}/{start_ms}-{end_ms}.mp4",
                    anchor.sent_at_ms
                )
        {
            return Err(Reason::Unavailable);
        }
        Ok((
            self.register(TOOL_CAPTURE_VIDEO_CLIP, start_ms, end_ms, Proof::Video),
            result,
        ))
    }

    pub(super) fn story_keys(&self, source: StorySource<'_>) -> Result<Vec<StoryKey>, Reason> {
        let anchor = self.snapshot.anchor.as_ref().ok_or(Reason::Unavailable)?;
        let (Some(season), Some(episode)) = (anchor.season, anchor.episode) else {
            return Err(Reason::Unavailable);
        };
        let (series, key) = source
            .database
            .episode_identity_for_media(source.index, Path::new(&anchor.media_path))
            .ok()
            .flatten()
            .ok_or(Reason::Unavailable)?;
        if key != format!("s{season:02}e{episode:02}") {
            return Err(Reason::MediaChanged);
        }
        let scope = StorySpoilerScope::UpToAnchor {
            season,
            episode,
            position_ms: self.anchor_ms,
        };
        let archive = source
            .database
            .repository()
            .load_story_archive(&series, scope)
            .map_err(|_| Reason::Unavailable)?;
        let mut keys = Vec::new();
        for claim in archive.claims {
            if !claim.supports_replay()
                || (
                    claim.revealed_season,
                    claim.revealed_episode,
                    claim.revealed_ms,
                ) > (season, episode, self.anchor_ms)
            {
                continue;
            }
            for ev in claim.evidence {
                let (Some(quote), Some(end)) = (ev.quote, ev.end_ms) else {
                    continue;
                };
                if ev.media_type != "subtitle"
                    || (ev.season, ev.episode) != (season, episode)
                    || self.range(ev.start_ms, end).is_err()
                {
                    continue;
                }
                keys.push(StoryKey {
                    series: series.clone(),
                    claim_id: claim.id,
                    source_agent: claim.source_agent.clone(),
                    epistemic: claim.epistemic.clone(),
                    subject: claim.subject_name.clone(),
                    object: claim.object_name.clone(),
                    revealed: (
                        claim.revealed_season,
                        claim.revealed_episode,
                        claim.revealed_ms,
                    ),
                    title: claim.title.clone(),
                    summary: claim.summary.clone(),
                    status: claim.status.clone(),
                    predicate: claim.predicate.clone(),
                    start: ev.start_ms,
                    end,
                    quote,
                });
            }
        }
        Ok(keys)
    }

    /// A story annotation alone is not a proof. Reconcile its exact quote
    /// and both endpoints with the selected local track. No seeding or writes.
    pub fn collect_story(&mut self, source: StorySource<'_>) -> Result<Vec<Citation>, Reason> {
        self.authorize(TOOL_QUERY_STORY)?;
        let keys = self.story_keys(source)?;
        let cues = self.cues()?;
        let by_range: HashMap<_, _> = cues
            .iter()
            .map(|cue| ((cue.start_ms, cue.end_ms, cue.text.as_str()), cue))
            .collect();
        let mut citations = Vec::new();
        for key in keys {
            if let Some(&cue) = by_range.get(&(key.start, key.end, key.quote.as_str())) {
                citations.push(self.register(
                    TOOL_QUERY_STORY,
                    key.start,
                    key.end,
                    Proof::Story(cue.clone(), Box::new(key)),
                ));
            }
        }
        Ok(citations)
    }
}
