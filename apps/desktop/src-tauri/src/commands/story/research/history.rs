//! The webview selects an immutable snapshot and citation ordinal. Only the
//! host can mint report content, file bindings and replay ranges.
use super::{
    cues_hash, media_key, open_story_db, read_cues, report::Report, stale, version, AcpError,
    AppHandle, AppState, Current, Manager, Result, State,
};
use dawnsight_library::{ReportArchive, ReportVersion, SubtitleCueInput, WatchCoverage};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Document {
    pub media: String,
    pub track: String,
    pub cues: String,
    pub report: Report,
}

/// Keep the preceding draft until the UI accepts the replacement. A stop
/// request can arrive after publication but before the IPC response.
#[derive(Default)]
struct Drafts {
    sequence: u64,
    current: Option<Document>,
    previous: Option<Document>,
}

#[derive(Default)]
pub(crate) struct Workspace(Mutex<Drafts>);
impl Workspace {
    pub(super) fn publish(&self, mut doc: Document, expected: Option<u64>) -> Result<Report> {
        let mut drafts = self.0.lock().map_err(|_| AcpError::internal(None))?;
        if expected.is_some_and(|id| drafts.current.as_ref().map(|d| d.report.handle) != Some(id)) {
            return Err(stale());
        }
        drafts.sequence += 1;
        doc.report.handle = drafts.sequence;
        let report = doc.report.clone();
        drafts.previous = drafts.current.replace(doc);
        Ok(report)
    }
    fn close(&self, handle: u64) {
        if let Ok(mut drafts) = self.0.lock() {
            let matches = |d: &Document| d.report.handle == handle;
            if drafts.current.as_ref().is_some_and(matches) {
                drafts.current = drafts.previous.take();
            } else if drafts.previous.as_ref().is_some_and(matches) {
                drafts.previous = None;
            }
        }
    }
    pub(super) fn get(&self, handle: u64, scope: &Current) -> Result<Document> {
        let current = self.0.lock().map_err(|_| AcpError::internal(None))?;
        current
            .current
            .as_ref()
            .filter(|d| d.report.handle == handle && d.media == media_key(&scope.file))
            .cloned()
            .ok_or_else(stale)
    }
}
#[tauri::command]
pub(crate) fn research_close(workspace: State<'_, Workspace>, handle: u64) {
    workspace.close(handle);
}

fn storage() -> AcpError {
    AcpError::bad_request("无法读写本地报告，请检查存储空间后重试")
}
fn archive() -> Result<ReportArchive> {
    let dir = crate::commands::system::data_dir()
        .ok_or_else(storage)?
        .join("dawnsight");
    std::fs::create_dir_all(&dir).map_err(|_| storage())?;
    ReportArchive::open(&dir.join("reports.sqlite3")).map_err(|_| storage())
}
fn load(db: &ReportArchive, key: &str, id: i64) -> Result<Document> {
    let bytes = db.load(key, id).map_err(|_| storage())?.ok_or_else(stale)?;
    let doc: Document = serde_json::from_slice(&bytes).map_err(|_| storage())?;
    if doc.media != key {
        return Err(stale());
    }
    Ok(doc)
}

#[tauri::command]
pub(crate) async fn research_save(app: AppHandle, media_path: String, handle: u64) -> Result<i64> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let scope = Current::open(&state, &media_path)?;
        let doc = app.state::<Workspace>().get(handle, &scope)?;
        let bytes = serde_json::to_vec(&doc).map_err(|_| storage())?;
        let db = archive()?;
        scope.check(&state, &media_path)?;
        db.save(
            &doc.media,
            &doc.report.title,
            crate::state::workshop_now_ms() as i64,
            &bytes,
        )
        .map_err(|_| storage())
    })
    .await
    .map_err(|_| AcpError::internal(None))?
}
#[tauri::command]
pub(crate) async fn research_versions(
    app: AppHandle,
    media_path: String,
) -> Result<Vec<ReportVersion>> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let scope = Current::open(&state, &media_path)?;
        let list = archive()?
            .versions(&media_key(&scope.file))
            .map_err(|_| storage())?;
        scope.check(&state, &media_path)?;
        Ok(list)
    })
    .await
    .map_err(|_| AcpError::internal(None))?
}
#[tauri::command]
pub(crate) async fn research_open(app: AppHandle, media_path: String, id: i64) -> Result<Report> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let scope = Current::open(&state, &media_path)?;
        let doc = load(&archive()?, &media_key(&scope.file), id)?;
        scope.check(&state, &media_path)?;
        app.state::<Workspace>().publish(doc, None)
    })
    .await
    .map_err(|_| AcpError::internal(None))?
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Citation {
    Quote {
        section: usize,
        point: usize,
        quote: usize,
    },
    Sample {
        index: usize,
    },
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Replay {
    media_path: String,
    choice: String,
    id: i64,
    revision: u64,
    citation: Citation,
}
fn denied() -> AcpError {
    AcpError::bad_request("仅支持回看当前位置之前已完整看过的片段")
}
fn range(
    doc: &Document,
    citation: Citation,
    cues: &[SubtitleCueInput],
    coverage: &WatchCoverage,
    anchor: u64,
) -> Result<(u64, u64)> {
    let (start, end) = match citation {
        Citation::Quote {
            section,
            point,
            quote,
        } => {
            let q = doc
                .report
                .sections
                .get(section)
                .and_then(|s| s.points.get(point))
                .and_then(|p| p.evidence.get(quote))
                .ok_or_else(stale)?;
            if !cues
                .iter()
                .any(|c| c.start_ms == q.start_ms && c.end_ms == q.end_ms && c.text == q.text)
            {
                return Err(stale());
            }
            (q.start_ms, q.end_ms)
        }
        Citation::Sample { index } => {
            let window = doc.report.visual.get(index).ok_or_else(stale)?.window;
            let (start, end) = (window.start_ms, window.end_ms);
            if start >= end || end > anchor {
                return Err(denied());
            }
            let &(lo, hi) = coverage
                .intervals()
                .iter()
                .find(|&&(a, b)| a <= start && end <= b)
                .ok_or_else(denied)?;
            (
                lo.max(start.saturating_sub(1500)),
                hi.min(anchor).min(end.saturating_add(1500)),
            )
        }
    };
    if start >= end || end > anchor || !coverage.covers(start, end) {
        return Err(denied());
    }
    Ok((start, end))
}
#[tauri::command]
pub(crate) async fn research_replay(app: AppHandle, input: Replay) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let path = &input.media_path;
        let scope = Current::open(&state, path)?;
        let (ticket, anchor) = state
            .with_player(|p| {
                let (ticket, _) = p.replay_ticket(scope.epoch)?;
                Ok((ticket, p.snapshot().current_time_ms))
            })
            .map_err(|_| stale())?;
        let key = media_key(&scope.file);
        let doc = load(&archive()?, &key, input.id)?;
        let validate = || {
            scope.check(&state, path)?;
            if !doc.track.is_empty()
                && version(&scope.file, &input.choice).as_ref() != Some(&doc.track)
            {
                return Err(AcpError::bad_request(
                    "请切换回生成报告时的原始字幕轨，或检查字幕是否已修改",
                ));
            }
            Ok(())
        };
        validate()?;
        let cues = if doc.track.is_empty() {
            vec![]
        } else {
            read_cues(&scope.file, &input.choice)?
        };
        if cues_hash(&cues)? != doc.cues {
            return Err(stale());
        }
        state.flush_watched().map_err(|_| denied())?;
        let coverage = open_story_db()
            .map_err(|_| denied())?
            .watched(&key)
            .map_err(|_| denied())?;
        let clip = range(&doc, input.citation, &cues, &coverage, anchor)?;
        validate()?;
        state
            .with_player(|p| {
                if p.snapshot().revision != input.revision {
                    return Ok(false);
                }
                let event = p.start_replay(ticket, anchor, vec![clip])?;
                let started = p
                    .snapshot()
                    .replay
                    .is_some_and(|r| !r.returning && !r.restore_failed);
                state.emit(event);
                Ok(started)
            })
            .map_err(|_| stale())?
            .then_some(())
            .ok_or_else(stale)
    })
    .await
    .map_err(|_| AcpError::internal(None))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use dawnsight_library::Database;
    use serde_json::json;
    fn sample() -> (Document, Vec<SubtitleCueInput>) {
        let cues = vec![SubtitleCueInput {
            cue_index: 1,
            start_ms: 1000,
            end_ms: 2000,
            text: "原句".into(),
        }];
        let visual = vec![super::super::visual::Sample {
            window: super::super::selection::Window {
                start_ms: 1500,
                end_ms: 1800,
                line: Some(1),
                change: true,
            },
            observation: "画面".into(),
            follow_up: false,
        }];
        let report = super::super::report::generate(&cues, false, "", visual, None, |p, _| {
            let output = if p.stage == "read" {
                json!({"title":"讲解","summary":"摘要","points":[{"idea":"要点","lines":[1],"expansion":null}]})
            } else {
                json!({"title":"全片","summary":"概述"})
            };
            Ok(output.to_string())
        }).unwrap();
        (
            Document {
                media: "a".repeat(64),
                track: "bound".into(),
                cues: cues_hash(&cues).unwrap(),
                report,
            },
            cues,
        )
    }
    #[test]
    fn archive_and_handle_do_not_accept_another_document() {
        let (doc, _) = sample();
        let archive = ReportArchive::open(std::path::Path::new(":memory:")).unwrap();
        let id = archive
            .save(&doc.media, "报告", 10, &serde_json::to_vec(&doc).unwrap())
            .unwrap();
        let copy = load(&archive, &doc.media, id).unwrap();
        assert_eq!(copy.report.visual[0].window.start_ms, 1500);
        assert!(load(&archive, &"b".repeat(64), id).is_err());
        let w = Workspace::default();
        let first = w.publish(copy, None).unwrap();
        let late = w.publish(doc.clone(), None).unwrap();
        assert!(w.publish(doc.clone(), Some(first.handle)).is_err());
        w.close(late.handle);
        let accepted = w.publish(doc.clone(), Some(first.handle)).unwrap();
        w.close(first.handle);
        w.close(accepted.handle);
        assert!(w.publish(doc, Some(first.handle)).is_err());
    }
    #[test]
    fn replay_requires_exact_current_quote_and_continuous_coverage() {
        let (doc, mut cues) = sample();
        let quote = || Citation::Quote {
            section: 0,
            point: 0,
            quote: 0,
        };
        let mut db = Database::open_in_memory().unwrap();
        db.record_playback([("m", false, 800, 1600), ("m", false, 1700, 2900)])
            .unwrap();
        let partial = db.watched("m").unwrap();
        assert!(range(&doc, quote(), &cues, &partial, 3000).is_err());
        assert!(range(&doc, Citation::Sample { index: 0 }, &cues, &partial, 3000).is_err());
        db.record_playback([("m", false, 1600, 1700)]).unwrap();
        let all = db.watched("m").unwrap();
        assert_eq!(
            range(&doc, quote(), &cues, &all, 3000).unwrap(),
            (1000, 2000)
        );
        assert_eq!(
            range(&doc, Citation::Sample { index: 0 }, &cues, &all, 2300).unwrap(),
            (800, 2300)
        );
        assert!(range(&doc, quote(), &cues, &all, 1900).is_err());
        assert!(range(&doc, Citation::Sample { index: 1 }, &cues, &all, 3000).is_err());
        cues[0].text = "替换".into();
        assert!(range(&doc, quote(), &cues, &all, 3000).is_err());
        assert!(
            serde_json::from_value::<Citation>(json!({"kind":"sample","index":0,"startMs":1}))
                .is_err()
        );
    }
}
