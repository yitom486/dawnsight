//! Opt-in incremental analysis. Never trust a playhead alone, or append a
//! transcript to the user's subtitle shelf on their behalf.
use super::*;
use dawnsight_library::WatchCoverage;
use std::collections::HashSet;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Task {
    request_id: String,
    media_path: String,
    series: String,
    choice: Option<String>,
    profiles: AgentProfilesHint,
    model_id: Option<String>,
}

#[derive(Default, Serialize)]
pub(crate) struct Outcome {
    #[serde(skip_serializing_if = "Option::is_none")]
    spend: Option<crate::acp::Spend>,
    lines: usize,
    memories: usize,
    protected: usize,
}

#[tauri::command]
pub(crate) fn story_auto_cancel(state: State<'_, AppState>, request_id: String) {
    state.story_auto.cancel(&request_id);
}

fn pending(
    cues: &[SubtitleCueInput],
    coverage: &WatchCoverage,
    anchor: u64,
    done: &HashSet<usize>,
) -> Vec<usize> {
    if done.contains(&0) {
        return vec![];
    }
    cues.iter()
        .enumerate()
        .filter_map(|(i, c)| {
            (c.start_ms < c.end_ms
                && c.end_ms <= anchor
                && !done.contains(&(i + 1))
                && coverage.covers(c.start_ms, c.end_ms))
            .then_some(i + 1)
        })
        .collect()
}

#[tauri::command]
pub(crate) async fn story_auto_run(app: AppHandle, task: Task) -> Result<Outcome> {
    if task.request_id.trim().is_empty()
        || task.request_id.len() > 128
        || task
            .model_id
            .as_ref()
            .is_some_and(|m| m.trim().is_empty() || m.len() > 512)
        || !task
            .profiles
            .profiles
            .iter()
            .any(|p| p.id == task.profiles.active_profile_id)
    {
        return Err(AcpError::bad_request("请检查自动整理的助手和模型配置"));
    }
    let lease = app.state::<AppState>().story_auto.begin(task.request_id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let path = &task.media_path;
        let mut db = open_story_db().map_err(|_| storage())?;
        let (epoch, file, anchor) = watched::active(&state, path).map_err(|_| stale())?;
        let scope = Scope::open(&state, path, &db)?;
        let ep = scope.series.current;
        if epoch != scope.epoch || task.series != scope.series.id || ep.0 == 0 || ep.1 == 0 {
            return Err(stale());
        }
        lease.check()?;
        state.flush_watched().map_err(|_| storage())?;
        let coverage = db.watched(&media_key(&file)).map_err(|_| storage())?;
        if coverage.intervals().is_empty() {
            return Ok(Outcome::default());
        }
        let choices = choices_for(&app, &file)?;
        let choice = match (task.choice, choices.as_slice()) {
            (Some(id), list) if list.iter().any(|(k, _)| k == &id) => id,
            (None, [(id, _)]) => id.clone(),
            _ => {
                return Err(AcpError::bad_request(
                    "请在文稿中选择当前集的文本字幕，再重试整理",
                ))
            }
        };
        let version_key = version(&file, &choice).ok_or_else(stale)?;
        let cues = read_cues(&file, &choice)?;
        let hash = cues_hash(&cues)?;
        let track = AnalysisTrack {
            series: &task.series,
            season: ep.0,
            episode: ep.1,
            version: &version_key,
            hash: &hash,
        };
        let done = db
            .repository()
            .analyzed_lines(&track)
            .map_err(|_| storage())?;
        let indices = pending(&cues, &coverage, anchor, &done);
        let selected: Vec<_> = indices.iter().map(|&i| cues[i - 1].clone()).collect();
        let blocks = analysis::chunks(&selected)?;
        let mut result = Outcome::default();
        for (i, block) in blocks.iter().enumerate() {
            let end = block.iter().map(|c| c.end_ms).max().ok_or_else(stale)?;
            let check = |db: &Database| -> Result<()> {
                lease.check()?;
                let live = Scope::open(&state, path, db)?;
                let (now, _, position) = watched::active(&state, path).map_err(|_| stale())?;
                if live.epoch != epoch
                    || now != epoch
                    || live.series.current != ep
                    || live.series.id != task.series
                    || position < end
                    || version(&file, &choice).as_ref() != Some(&version_key)
                {
                    return Err(stale());
                }
                lease.check()
            };
            check(&db)?;
            let prompt = analysis::prompt(
                analysis::Purpose::Watched,
                ep.0,
                ep.1,
                i + 1,
                blocks.len(),
                block,
            );
            let output =
                lease.analyze_subtitles(&task.profiles, task.model_id.as_deref(), prompt)?;
            check(&db)?;
            let mut claims = analysis::verify(ep.0, ep.1, block, &output)?;
            for claim in &mut claims {
                if claim.source_agent == "subtitle-import" {
                    claim.source_agent = "watched-subtitle".into();
                }
            }
            let batch = &indices[result.lines..result.lines + block.len()];
            lease.check()?;
            let written = db
                .record_analysis(&track, batch, &claims)
                .map_err(|_| storage())?
                .ok_or_else(stale)?;
            result.lines += block.len();
            result.memories += written.claims_upserted;
            result.protected += written.claims_protected;
        }
        result.spend = lease.spend();
        Ok(result)
    })
    .await
    .map_err(|_| AcpError::internal(None))?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_needs_normal_watch_credit_and_respects_holes_anchor_and_receipts() {
        let cues: Vec<_> = (0..6)
            .map(|i| SubtitleCueInput {
                cue_index: i,
                start_ms: i as u64 * 1000,
                end_ms: i as u64 * 1000 + 800,
                text: format!("line {i}"),
            })
            .collect();
        let mut db = Database::open_in_memory().unwrap();
        db.record_playback([
            ("m", true, 0, 6000),
            ("m", false, 100, 1810),
            ("m", false, 3000, 6000),
        ])
        .unwrap();
        let cov = db.watched("m").unwrap();
        assert_eq!(pending(&cues, &cov, 4800, &HashSet::new()), [2, 4, 5]);
        assert_eq!(pending(&cues, &cov, 4700, &HashSet::from([2])), [4]);
        assert!(pending(&cues, &cov, 6000, &HashSet::from([0])).is_empty());
    }
}
