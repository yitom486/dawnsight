//! Search explicitly saved earlier transcripts. Neither the active player track
//! nor a background library rescan can silently substitute a different text.
mod index;
mod links;
use super::*;
use crate::{
    commands::story::knowledge::replay::track,
    media::MediaInspector,
    player::service::replay::{EpisodeAnchor, EpisodeClip},
};
use dawnsight_library::SavedSubtitle;
pub(crate) use index::Cache;

const PAGE: usize = 20;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Query {
    media_path: String,
    text: String,
    #[serde(default)]
    related: bool,
    source: Option<String>,
    offset: usize,
    snapshot: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Page {
    snapshot: String,
    sources: Vec<Source>,
    unavailable: usize,
    total: usize,
    hits: Vec<Hit>,
    previous: usize,
}

#[derive(Serialize)]
struct Source {
    token: String,
    season: u32,
    episode: u32,
    label: String,
    analyzed: bool,
    matches: Option<usize>,
    lines: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Hit {
    source: String,
    ordinal: usize,
    span: usize,
    start_ms: u64,
    end_ms: u64,
    quote: String,
    before: Vec<String>,
    after: Vec<String>,
    playable: bool,
    aliases: Vec<String>,
    titles: Vec<links::Title>,
}

fn normalized(s: &str) -> impl Iterator<Item = char> + '_ {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
}

fn normalize(s: &str) -> String {
    normalized(s).collect()
}

fn terms(text: &str) -> Result<Vec<String>> {
    if text.len() > 512 {
        return Err(AcpError::bad_request("搜索文字过长，请缩短关键词"));
    }
    let words: Vec<_> = text
        .split_whitespace()
        .map(normalize)
        .filter(|s| !s.is_empty())
        .collect();
    if words.len() > 12 || (!text.trim().is_empty() && words.is_empty()) {
        return Err(AcpError::bad_request(
            "请输入台词或人名，最多使用 12 个关键词",
        ));
    }
    Ok(words)
}

fn source(scope: &Scope, asset: &SavedSubtitle) -> Option<Source> {
    let ep = (asset.season, asset.episode);
    let file = scope.file(ep).ok()?;
    if version(file, &asset.choice)? != asset.version {
        return None;
    }
    let label = if let Some(path) = asset.choice.strip_prefix("sidecar:") {
        format!("外挂 · {}", Path::new(path).file_name()?.to_str()?)
    } else if let Some(index) = asset.choice.strip_prefix("embedded:") {
        format!("内嵌 · 轨道 {index}")
    } else {
        "缓存字幕".into()
    };
    Some(Source {
        season: ep.0,
        episode: ep.1,
        label,
        analyzed: asset.analyzed,
        matches: None,
        lines: asset.lines,
        token: scope.key(ep, &format!("{}:{}", asset.version, asset.hash)),
    })
}

fn catalog(db: &Database, scope: &Scope) -> Result<Vec<SavedSubtitle>> {
    db.repository()
        .earlier_subtitles(&scope.series.id, scope.series.current)
        .map_err(|_| storage())
}

#[tauri::command]
pub(crate) async fn story_subtitle_search(app: AppHandle, input: Query) -> Result<Page> {
    tauri::async_runtime::spawn_blocking(move || {
        let words = terms(&input.text)?;
        let state = app.state::<AppState>();
        state.flush_watched().map_err(|_| storage())?;
        let db = open_story_db().map_err(|_| storage())?;
        let scope = Scope::open(&state, &input.media_path, &db)?;
        let assets = catalog(&db, &scope)?;
        let available: Vec<_> = assets
            .iter()
            .filter_map(|a| source(&scope, a).map(|s| (a, s)))
            .collect();
        state
            .subtitle_search
            .retain(available.iter().map(|(_, s)| s.token.as_str()))?;
        let read_links = || {
            if input.related {
                db.repository()
                    .earlier_subtitle_links(&scope.series.id, scope.series.current)
                    .map_err(|_| storage())
            } else {
                Ok(dawnsight_library::SubtitleLinks::default())
            }
        };
        let records = read_links()?;
        let mut digest = Sha256::new();
        digest.update(
            serde_json::to_vec(&(&words, &input.source, input.related, &records))
                .map_err(|_| storage())?,
        );
        for (_, s) in &available {
            digest.update(&s.token);
        }
        let snapshot = format!("{:x}", digest.finalize());
        if input.snapshot.as_ref().is_some_and(|v| *v != snapshot)
            || input
                .source
                .as_ref()
                .is_some_and(|v| !available.iter().any(|(_, s)| s.token == *v))
        {
            return Err(stale());
        }
        let load =
            |a: &SavedSubtitle, t: &str| state.subtitle_search.load(&db, &scope.series.id, a, t);
        let links = links::Links::build(&records, &words, &available, load)?;
        let mut page = Page {
            snapshot,
            sources: vec![],
            unavailable: assets.len() - available.len(),
            total: 0,
            hits: vec![],
            previous: input.offset.saturating_sub(PAGE),
        };
        for (asset, mut s) in available {
            let previous = page.total;
            if input.source.as_ref().is_none_or(|v| *v == s.token) {
                // For unfiltered browsing, SQLite can count each track without
                // materializing every other episode in Rust on each page turn.
                if words.is_empty()
                    && (page.total.saturating_add(s.lines) <= input.offset
                        || page.hits.len() >= PAGE)
                {
                    page.total += s.lines;
                    s.matches = Some(s.lines);
                    page.sources.push(s);
                    continue;
                }
                let prepared = load(asset, &s.token)?;
                let cues = &prepared.cues;
                let file = scope.file((s.season, s.episode))?;
                let coverage = db.watched(&media_key(file)).map_err(|_| storage())?;
                let can_play = track(&asset.choice).is_some();
                links.find(&prepared, &s.token, &words, |i, span| {
                    page.total += 1;
                    if page.total <= input.offset || page.hits.len() >= PAGE {
                        return;
                    }
                    let lines = &cues[i..i + span];
                    let start_ms = lines[0].start_ms;
                    let end_ms = lines.iter().fold(start_ms, |at, l| at.max(l.end_ms));
                    let texts = |slice: &[SubtitleCueInput]| {
                        slice.iter().map(|c| c.text.clone()).collect::<Vec<_>>()
                    };
                    page.hits.push(Hit {
                        source: s.token.clone(),
                        ordinal: i,
                        span,
                        start_ms,
                        end_ms,
                        aliases: links.aliases(&words, prepared.slice(i, span)),
                        titles: links.labels(&s.token, i, span),
                        quote: texts(lines).join("\n"),
                        before: texts(&cues[i.saturating_sub(2)..i]),
                        after: texts(&cues[i + span..(i + span + 2).min(cues.len())]),
                        playable: can_play && coverage.covers(start_ms, end_ms),
                    });
                });
                s.matches = Some(page.total - previous);
            }
            page.sources.push(s);
        }
        let live = Scope::open(&state, &input.media_path, &db)?;
        if records != read_links()?
            || live.epoch != scope.epoch
            || live.series.id != scope.series.id
            || live.series.current != scope.series.current
            || assets
                .iter()
                .filter_map(|asset| source(&live, asset))
                .map(|s| s.token)
                .ne(page.sources.iter().map(|s| s.token.clone()))
        {
            return Err(stale());
        }
        Ok(page)
    })
    .await
    .map_err(|_| AcpError::internal(None))?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Replay {
    media_path: String,
    revision: u64,
    source: String,
    ordinal: usize,
    span: usize,
}

#[tauri::command]
pub(crate) async fn story_subtitle_replay(app: AppHandle, input: Replay) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        state.flush_watched().map_err(|_| storage())?;
        let db = open_story_db().map_err(|_| storage())?;
        let scope = Scope::open(&state, &input.media_path, &db)?;
        let not_ready = || AcpError::bad_request("播放状态已变化，请等画面稳定后再点回看");
        let ticket = state
            .with_player(|p| p.replay_ticket(scope.epoch).map(|t| t.0))
            .map_err(|_| not_ready())?;
        let asset = catalog(&db, &scope)?
            .into_iter()
            .find(|a| source(&scope, a).is_some_and(|s| s.token == input.source))
            .ok_or_else(stale)?;
        let ep = (asset.season, asset.episode);
        let file = scope.file(ep)?;
        let subtitle = track(&asset.choice).ok_or_else(stale)?;
        let cues = read_cues(file, &asset.choice)?;
        if !(1..=2).contains(&input.span) || cues_hash(&cues)? != asset.hash {
            return Err(stale());
        }
        let lines = cues
            .get(input.ordinal..input.ordinal.saturating_add(input.span))
            .ok_or_else(stale)?;
        let first = lines.first().ok_or_else(stale)?;
        if lines.len() == 2 && lines[1].start_ms.saturating_sub(first.end_ms) > 2000 {
            return Err(stale());
        }
        let start_ms = first.start_ms;
        let end_ms = lines.iter().fold(first.end_ms, |at, l| at.max(l.end_ms));
        let duration =
            MediaInspector::inspect_with(&file.canonical, app.path().resource_dir().ok().as_ref())
                .map_err(|_| stale())?
                .duration_ms
                .ok_or_else(stale)?;
        if end_ms > duration
            || !db
                .watched(&media_key(file))
                .map_err(|_| storage())?
                .covers(start_ms, end_ms)
        {
            return Err(AcpError::bad_request("本机没有这段原片的完整观看记录"));
        }
        let live = Scope::open(&state, &input.media_path, &db)?;
        if source(&live, &asset).is_none_or(|s| s.token != input.source) {
            return Err(stale());
        }
        let clip = EpisodeClip {
            file: file.clone(),
            season: ep.0,
            episode: ep.1,
            start_ms,
            end_ms,
            subtitle,
        };
        state
            .with_player(|p| {
                let snapshot = p.snapshot();
                if snapshot.revision != input.revision {
                    return Ok(false);
                }
                let event = p.start_episode_replay(
                    ticket,
                    EpisodeAnchor::Archive(snapshot.current_time_ms),
                    vec![clip],
                )?;
                state.emit(event);
                Ok(true)
            })
            .map_err(|_| not_ready())?
            .then_some(())
            .ok_or_else(not_ready)
    })
    .await
    .map_err(|_| AcpError::internal(None))?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backfill_shelf_handles_short_terms_punctuation_and_adjacent_lines() {
        let lines: Vec<_> = [
            "小林，去过",
            "Blue Station 吗？",
            "小林，去过",
            "车站",
            "车站",
        ]
        .into_iter()
        .enumerate()
        .map(|(i, text)| {
            let start_ms = i as u64 * 1000 + if i >= 3 { 3000 } else { 0 };
            SubtitleCueInput {
                cue_index: i as u32,
                start_ms,
                end_ms: start_ms + 800,
                text: text.into(),
            }
        })
        .collect();
        let find = |q: &str| {
            let mut hits = vec![];
            let words = terms(q).unwrap();
            index::Prepared::new(lines.clone()).find(
                |text| words.iter().all(|term| text.contains(term)),
                |i, n| hits.push((i, n)),
            );
            hits
        };
        assert_eq!(find("林"), [(0, 1), (2, 1)]);
        assert_eq!(find("小林去过blue"), [(0, 2)]);
        assert_eq!(find("STATION blue"), [(1, 1)]);
        assert_eq!(find("车站"), [(3, 1), (4, 1)]);
        assert!(find("去过车站").is_empty());
        assert_eq!(find("").len(), 5);
        assert!(terms("？！").is_err());
    }
}

#[cfg(test)]
mod benchmark;
