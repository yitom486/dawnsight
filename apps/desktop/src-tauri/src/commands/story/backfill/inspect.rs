//! Optional local-only sample, resolved from the scoped token, never from a UI path.
use super::*;

pub(super) fn sparse(count: usize, span: Option<u64>, duration: Option<u64>) -> bool {
    duration.is_some_and(|ms| {
        ms >= 600_000 && ((count as u64) < ms / 60_000 || span.is_some_and(|s| s < ms / 3))
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Sample {
    hash: String,
    count: usize,
    first_ms: u64,
    last_ms: u64,
    sparse: bool,
    examples: Vec<(u64, String)>,
}

pub(super) fn span(cues: &[SubtitleCueInput]) -> (u64, u64) {
    (
        cues.first().map_or(0, |c| c.start_ms),
        cues.iter().map(|c| c.end_ms).max().unwrap_or(0),
    )
}

#[tauri::command]
pub(crate) async fn story_backfill_inspect(
    app: AppHandle,
    media_path: String,
    selection: Selection,
) -> Result<Sample> {
    tauri::async_runtime::spawn_blocking(move || {
        let db = open_story_db().map_err(|_| storage())?;
        let state = app.state::<AppState>();
        let scope = Scope::open(&state, &media_path, &db)?;
        let ep = (selection.season, selection.episode);
        let track = tracks(&app, &scope, ep, &db)?
            .into_iter()
            .find(|t| t.token == selection.token)
            .ok_or_else(stale)?;
        let file = scope.file(ep)?;
        let cues = read_cues(file, &track.id)?;
        let current = Scope::open(&state, &media_path, &db)?;
        if current.file(ep)? != file
            || current.key(ep, &track.version) != track.token
            || version(file, &track.id).as_ref() != Some(&track.version)
        {
            return Err(stale());
        }
        let (first_ms, last_ms) = span(&cues);
        let count = cues.len();
        let examples = BTreeSet::from([0, count / 2, count - 1])
            .into_iter()
            .map(|i| (cues[i].start_ms, cues[i].text.chars().take(120).collect()))
            .collect();
        Ok(Sample {
            hash: cues_hash(&cues)?,
            count,
            first_ms,
            last_ms,
            examples,
            sparse: track.suspect
                || sparse(
                    count,
                    Some(last_ms.saturating_sub(first_ms)),
                    track.duration_ms,
                ),
        })
    })
    .await
    .map_err(|_| AcpError::internal(None))?
}

#[test]
fn sparse_uses_duration_not_language() {
    assert!(sparse(24, None, Some(3950038)));
    assert!(sparse(896, Some(500000), Some(3950038)));
    assert!(!sparse(896, Some(3800000), Some(3950038)));
    assert!(!sparse(2, Some(3000), Some(30000)));
}
