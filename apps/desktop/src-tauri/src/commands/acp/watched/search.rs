//! A continuation consumes the current preview. The client cannot choose
//! an offset, increase a quota, or replace the search inputs between pages.
use super::{series::Source, AcpError, Question, WatchMode, WatchedAnswer};
use crate::{
    commands::story::knowledge::replay::track, mcp::replay::LOCAL_PAGE_SIZE,
    player::service::replay::Subtitle,
};
use dawnsight_core::media_source::FileRevision;
use dawnsight_library::WatchCoverage;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Step {
    pub from: String,
    direction: Direction,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Direction {
    Previous,
    Next,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Page {
    number: usize,
    pages: usize,
    total: usize,
    pub(super) anchor_ms: u64,
}

#[derive(Clone)]
pub(crate) struct SearchCursor {
    text: String,
    mode: WatchMode,
    choice: String,
    subtitle: Subtitle,
    sources: Vec<Source>,
    ranges: HashMap<FileRevision, WatchCoverage>,
    pub(super) page: Page,
}

pub(super) fn expired() -> AcpError {
    AcpError::bad_request("搜索结果已失效，请重新搜索")
}

impl SearchCursor {
    pub(super) fn open(
        q: &Question,
        previous: Option<&WatchedAnswer>,
        epoch: u64,
        now: u64,
    ) -> Result<Self, AcpError> {
        if let Some(step) = &q.page {
            let answer = previous
                .filter(|a| a.id == step.from && a.epoch == epoch && a.request != q.request_id)
                .ok_or_else(expired)?;
            let cursor = answer.search.as_ref().ok_or_else(expired)?;
            return cursor.advance(q, step, now);
        }
        Ok(Self {
            text: q.text.clone(),
            mode: q.mode,
            choice: q.subtitle_choice_id.clone(),
            subtitle: track(&q.subtitle_choice_id).ok_or_else(expired)?,
            sources: q.sources.clone(),
            ranges: HashMap::new(),
            page: Page {
                number: 1,
                pages: 0,
                total: 0,
                anchor_ms: now.min(q.position_ms),
            },
        })
    }

    fn advance(&self, q: &Question, step: &Step, now: u64) -> Result<Self, AcpError> {
        if self.text != q.text
            || self.mode != q.mode
            || self.choice != q.subtitle_choice_id
            || self.sources != q.sources
            || self.page.anchor_ms != q.position_ms
            || (self.mode == WatchMode::Strict && now < self.page.anchor_ms)
            || !self.current_track()
        {
            return Err(expired());
        }
        let mut next = self.clone();
        next.page.number = match step.direction {
            Direction::Previous if self.page.number > 1 => self.page.number - 1,
            Direction::Next if self.page.number < self.page.pages => self.page.number + 1,
            _ => return Err(expired()),
        };
        Ok(next)
    }

    pub(crate) fn current_track(&self) -> bool {
        track(&self.choice).as_ref() == Some(&self.subtitle)
    }

    // Forward playback may add credit during a search. Reuse only the first
    // page's proof so it cannot reorder earlier pages, and reject lost credit.
    pub(super) fn coverage(
        &mut self,
        file: &FileRevision,
        live: WatchCoverage,
    ) -> Result<WatchCoverage, AcpError> {
        if self.page.pages == 0 {
            self.ranges.insert(file.clone(), live.clone());
            return Ok(live);
        }
        let frozen = self.ranges.get(file).ok_or_else(expired)?;
        if !frozen.intervals().iter().all(|&(a, b)| live.covers(a, b)) {
            return Err(expired());
        }
        Ok(frozen.clone())
    }

    pub(super) fn index(&mut self, count: usize) -> Result<usize, AcpError> {
        if self.page.pages != 0 && count != self.page.total {
            return Err(expired());
        }
        self.page.total = count;
        self.page.pages = count.div_ceil(LOCAL_PAGE_SIZE);
        Ok(self.page.number - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dawnsight_library::Database;
    use serde_json::json;

    fn question() -> Question {
        serde_json::from_value(json!({
            "requestId":"first","mediaPath":"clip.mp4","positionMs":9500,"revision":4,
            "mode":"strict","text":"原句","subtitleChoiceId":"embedded:1",
            "sources":[{"season":1,"episode":2,"token":"selected"}]
        }))
        .unwrap()
    }

    #[test]
    fn continuation_requires_identical_scope_and_a_valid_adjacent_page() {
        let mut q = question();
        let mut cursor = SearchCursor::open(&q, None, 1, 9000).unwrap();
        assert_eq!(cursor.index(12).unwrap(), 0);
        assert_eq!(cursor.page.pages, 2);
        let forward = Step {
            from: "a".into(),
            direction: Direction::Next,
        };
        let back = Step {
            from: "b".into(),
            direction: Direction::Previous,
        };
        q.position_ms = 9000;
        assert!(cursor.advance(&q, &back, 9000).is_err());
        assert!(cursor.advance(&q, &forward, 8999).is_err());
        let mut next = cursor.advance(&q, &forward, 11000).unwrap();
        assert_eq!(next.index(12).unwrap(), 1);
        assert!(next.index(13).is_err());
        assert!(next.advance(&q, &forward, 11000).is_err());
        assert_eq!(next.advance(&q, &back, 11000).unwrap().page.number, 1);
        for mutate in [
            (|q: &mut Question| q.mode = WatchMode::Rewatch) as fn(&mut Question),
            |q| q.sources.clear(),
            |q| q.text.push('a'),
            |q| q.position_ms += 1,
            |q| q.subtitle_choice_id = "embedded:2".into(),
        ] {
            let mut changed = question();
            changed.position_ms = 9000;
            mutate(&mut changed);
            assert!(cursor.advance(&changed, &forward, 9001).is_err());
        }
        q.page = Some(forward);
        assert!(SearchCursor::open(&q, None, 1, 9000).is_err());
    }

    #[test]
    fn page_freezes_credit_but_rejects_loss_replacement_and_edited_subtitles() {
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("clip.mp4");
        let sidecar = dir.path().join("clip.srt");
        std::fs::write(&video, b"media").unwrap();
        std::fs::write(&sidecar, b"original").unwrap();
        let file = FileRevision::read(&video).unwrap();
        let mut q = question();
        q.subtitle_choice_id = format!("sidecar:{}", sidecar.display());
        q.mode = WatchMode::Rewatch;
        let mut cursor = SearchCursor::open(&q, None, 1, 9500).unwrap();
        let mut db = Database::open_in_memory().unwrap();
        db.record_playback([("v", false, 0, 8000), ("loss", false, 0, 7999)])
            .unwrap();
        cursor.coverage(&file, db.watched("v").unwrap()).unwrap();
        cursor.index(7).unwrap();
        let step = Step {
            from: "a".into(),
            direction: Direction::Next,
        };
        let mut next = cursor.advance(&q, &step, 1000).unwrap();
        assert_eq!(next.page.anchor_ms, 9500);
        db.record_playback([("v", false, 8000, 12000)]).unwrap();
        assert_eq!(
            next.coverage(&file, db.watched("v").unwrap())
                .unwrap()
                .intervals(),
            [(0, 8000)]
        );
        assert!(next.coverage(&file, db.watched("loss").unwrap()).is_err());
        std::fs::write(&video, b"new media").unwrap();
        assert!(next
            .coverage(
                &FileRevision::read(&video).unwrap(),
                db.watched("v").unwrap()
            )
            .is_err());
        std::fs::write(&sidecar, b"edited").unwrap();
        assert!(!cursor.current_track());
        assert!(cursor.advance(&q, &step, 9500).is_err());
    }
}
