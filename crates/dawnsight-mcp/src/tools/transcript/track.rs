//! Immutable local subtitle data. No prompt, authority, playback window or
//! generated citation is stored here. Each owner has its own one-track slot.
use super::{window_bounds, Cue, Path, PromptAnchor};
use crate::tools::change;
use dawnsight_core::media_source::FileRevision;
use dawnsight_subtitle::{parse::parse_subtitle_text, SubtitleService};
use std::sync::{Arc, OnceLock};

#[derive(Clone, PartialEq)]
pub(crate) struct TrackSource {
    media_path: String,
    choice: String,
    media: FileRevision,
    sidecar: Option<FileRevision>,
    changed: Option<(i64, i64)>,
}

impl TrackSource {
    /// Only inspect the host selection. A tool-supplied alternate path must
    /// go through regular subtitle discovery without populating this cache.
    pub(crate) fn read(anchor: &PromptAnchor, media: &FileRevision) -> Option<Self> {
        let choice = anchor.subtitle_choice_id.as_deref()?;
        let sidecar = if let Some(path) = choice.strip_prefix("sidecar:") {
            Some(FileRevision::read(Path::new(path)).ok()?)
        } else if choice.starts_with("embedded:") {
            None
        } else {
            return None;
        };
        Some(Self {
            media_path: anchor.media_path.clone(),
            choice: choice.to_owned(),
            media: media.clone(),
            changed: change::stamp(&sidecar.as_ref().unwrap_or(media).canonical),
            sidecar,
        })
    }

    pub(super) fn track_current(&self) -> bool {
        let file = self.sidecar.as_ref().unwrap_or(&self.media);
        self.changed == change::stamp(&file.canonical)
            && self.sidecar.as_ref().is_none_or(|revision| {
                self.choice
                    .strip_prefix("sidecar:")
                    .and_then(|path| FileRevision::read(Path::new(path)).ok())
                    .as_ref()
                    == Some(revision)
            })
    }

    pub(crate) fn is_current(&self) -> bool {
        FileRevision::read(Path::new(&self.media_path)).is_ok_and(|rev| rev == self.media)
            && self.track_current()
    }

    fn compare_text(&self) -> bool {
        self.sidecar.is_some() || self.changed.is_none()
    }

    pub(crate) fn reusable(&self, track: &Track) -> bool {
        track.cacheable && (!self.compare_text() || track.source_text.is_some())
    }

    /// Callers only supply an earlier parse for an identical TrackSource.
    /// Embedded cues are tied to the video revision. For sidecars recheck
    /// directory membership and compare the exact text read for this turn.
    pub(crate) fn load(&self, previous: Option<Arc<Track>>) -> Result<Arc<Track>, String> {
        let path = Path::new(&self.media_path);
        if !self.compare_text() {
            if let Some(track) = previous {
                return Ok(track);
            }
            let transcript =
                SubtitleService::load_choice(path, &self.choice).map_err(|e| e.message)?;
            return Ok(Arc::new(Track::new(transcript.cues, None)));
        }
        let (choice, text) =
            SubtitleService::read_choice_text(path, &self.choice).map_err(|e| e.message)?;
        if choice.id != self.choice {
            return Err("当前字幕已变更，请重试".into());
        }
        if let Some(track) = previous {
            if track.source_text.as_ref() == Some(&text) {
                return Ok(track);
            }
        }
        let cues = parse_subtitle_text(&text).map_err(|e| e.message)?;
        Ok(Arc::new(Track::new(cues, Some(text))))
    }
}

const MAX_TRACK_BYTES: usize = 8 * 1024 * 1024;

pub(crate) struct Track {
    pub(crate) cues: Vec<Cue>,
    pub(crate) cacheable: bool,
    pub(crate) index_budget: usize,
    pub(crate) search: OnceLock<Option<crate::evidence::SearchIndex>>,
    source_text: Option<String>,
    // An earlier line may outlast later ones. Binary search the running
    // maximum, then apply the original exact overlap predicate to the slice.
    max_ends: Vec<u64>,
}

impl Track {
    fn new(cues: Vec<Cue>, source_text: Option<String>) -> Self {
        let mut max_ends = Vec::new();
        if cues.is_sorted_by_key(|cue| cue.start_ms) {
            max_ends.reserve_exact(cues.len());
            let mut end = 0;
            for cue in &cues {
                end = end.max(cue.end_ms);
                max_ends.push(end);
            }
        }
        let bytes = cues.capacity() * size_of::<Cue>()
            + max_ends.capacity() * size_of::<u64>()
            + cues.iter().map(|cue| cue.text.capacity()).sum::<usize>();
        // Exact sidecar comparison across turns also covers editors that
        // preserve both length and mtime. If the extra copy would exceed the
        // budget, this track can still be shared inside its original turn.
        let mut index_budget = MAX_TRACK_BYTES.saturating_sub(bytes);
        let source_text = source_text.filter(|text| text.capacity() <= index_budget);
        if let Some(text) = &source_text {
            index_budget -= text.capacity();
        }
        Self {
            cues,
            max_ends,
            search: OnceLock::new(),
            index_budget,
            source_text,
            cacheable: bytes <= MAX_TRACK_BYTES,
        }
    }

    pub(crate) fn window(&self, center: u64, before: u32, after: u32) -> &[Cue] {
        if self.max_ends.is_empty() {
            // Unsorted subtitles must keep their original order.
            return &self.cues;
        }
        let (start, end) = window_bounds(center, before, after);
        let hi = self.cues.partition_point(|cue| cue.start_ms < end);
        let lo = self.max_ends[..hi].partition_point(|&max_end| max_end <= start);
        &self.cues[lo..hi]
    }

    // An interval requires a cue to start inside it, unlike a window which
    // includes overlapping lines. The caller still checks the end cutoff.
    pub(crate) fn starts_in(&self, start: u64, end: u64) -> &[Cue] {
        if self.max_ends.is_empty() {
            return &self.cues;
        }
        let hi = self.cues.partition_point(|cue| cue.start_ms < end);
        let lo = self.cues[..hi].partition_point(|cue| cue.start_ms < start);
        &self.cues[lo..hi]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::transcript::in_window;

    #[test]
    fn embedded_track_checks_change_time_and_falls_back_to_comparing_extracted_text() {
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tracks.mkv");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../dawnsight-player/tests/fixtures/tracks.mkv");
        fs::copy(fixture, &path).unwrap();
        let anchor = serde_json::from_value(serde_json::json!({
            "mediaPath": path, "positionMs": 0, "sentAtMs": 1, "subtitleChoiceId": "embedded:1"
        }))
        .unwrap();
        let media = FileRevision::read(&path).unwrap();
        let mut source = TrackSource::read(&anchor, &media).unwrap();
        let first = source.load(None).unwrap();
        assert_eq!(first.cues[0].text, "First");
        assert!(source.is_current());
        assert!(Arc::ptr_eq(
            &first,
            &source.load(Some(first.clone())).unwrap()
        ));
        // Simulate a changed OS stamp independently of filesystem clock resolution.
        source.changed = Some((-1, -1));
        assert!(!source.is_current());

        source.changed = None;
        let without_text = Track::new(first.cues.clone(), None);
        assert!(!source.reusable(&without_text));
        let original = source.load(None).unwrap();
        assert!(source.reusable(&original));
        let mut bytes = fs::read(&path).unwrap();
        let at = bytes.windows(5).position(|v| v == b"First").unwrap();
        bytes[at..at + 5].copy_from_slice(b"After");
        fs::write(&path, bytes).unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(media.modified)
            .unwrap();
        assert_eq!(FileRevision::read(&path).unwrap(), media);
        let edited = source.load(Some(original)).unwrap();
        assert_eq!(edited.cues[0].text, "After");
    }

    #[test]
    fn window_matches_full_scan_for_overlaps_boundaries_and_unsorted_tracks() {
        let mut cues: Vec<_> = [
            (0, 200),
            (100, 7000),
            (100, 150),
            (100, 100),
            (5100, 5200),
            (6000, 8900),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (start_ms, end_ms))| Cue {
            index: i as u32,
            start_ms,
            end_ms,
            text: i.to_string(),
        })
        .collect();
        for sorted in [true, false] {
            let track = Track::new(cues.clone(), None);
            assert_eq!(!track.max_ends.is_empty(), sorted);
            for center in [0, 1000, 5000, 6000, 8000, u64::MAX] {
                let hits = |slice: &[Cue]| {
                    let includes = in_window(center, 1, 1);
                    slice
                        .iter()
                        .filter(|c| includes(c))
                        .map(|c| c.index)
                        .collect::<Vec<_>>()
                };
                assert_eq!(hits(track.window(center, 1, 1)), hits(&cues));
            }
            for (start, end) in [
                (0, 100),
                (100, 100),
                (100, 151),
                (5100, 6000),
                (6000, u64::MAX),
            ] {
                let within = |slice: &[Cue]| {
                    slice
                        .iter()
                        .filter(|c| c.start_ms >= start && c.start_ms < end && c.end_ms <= end)
                        .map(|c| c.index)
                        .collect::<Vec<_>>()
                };
                assert_eq!(within(track.starts_in(start, end)), within(&cues));
            }
            cues.reverse();
        }
    }

    #[test]
    fn oversized_track_is_still_readable_but_not_retained() {
        let track = Track::new(
            vec![Cue {
                index: 1,
                start_ms: 0,
                end_ms: 100,
                text: String::with_capacity(MAX_TRACK_BYTES),
            }],
            None,
        );
        assert_eq!(track.window(0, 1, 1).len(), 1);
        assert!(!track.cacheable);
        assert_eq!(track.index_budget, 0);
    }

    #[test]
    fn original_text_and_search_share_the_track_budget() {
        let cues = vec![Cue {
            index: 1,
            start_ms: 0,
            end_ms: 1,
            text: "ok".into(),
        }];
        let parsed = Track::new(cues.clone(), None);
        let small = Track::new(cues.clone(), Some(String::with_capacity(16)));
        assert_eq!(
            small.index_budget + small.source_text.unwrap().capacity(),
            parsed.index_budget
        );
        let large = Track::new(cues, Some(String::with_capacity(MAX_TRACK_BYTES)));
        assert!(large.cacheable);
        assert!(large.source_text.is_none());
        assert_eq!(large.index_budget, parsed.index_budget);
    }
}
