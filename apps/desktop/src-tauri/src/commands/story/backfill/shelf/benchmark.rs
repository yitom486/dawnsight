//! Reproducible, synthetic SQLite workload. Excludes media inspection and UI.
use super::*;
use std::time::Instant;

const SERIES: &str = "synthetic:harbor";
const CURRENT: Episode = (1, 49);

fn build(db: &mut Database) {
    for episode in 1..=48 {
        let cues: Vec<_> = (0..720)
            .map(|i| {
                let text = match i {
                    42 => format!("第{episode}天，周禾到了码头。"),
                    181 => "阿禾把铜钥匙交给了".into(),
                    182 => "灯塔的守门人。".into(),
                    510 if episode % 6 == 0 => "你把那张蓝色车票放在哪里？".into(),
                    _ => format!("今天是第{episode}天，海边的人还在等第{i}班船。"),
                };
                let start_ms = u64::from(i) * 2500;
                SubtitleCueInput {
                    cue_index: i,
                    start_ms,
                    end_ms: start_ms + 1800,
                    text,
                }
            })
            .collect();
        let hash = cues_hash(&cues).unwrap();
        db.import_subtitle_memory(SubtitleImport {
            series: SERIES,
            season: 1,
            episode,
            choice: "embedded:1",
            version: &hash,
            hash: &hash,
            cues: &cues,
            model: None,
            claims: &[],
        })
        .unwrap();
    }
}

fn scan(db: &Database, words: &[String]) -> Vec<(u32, usize, usize)> {
    let repo = db.repository();
    let mut hits = vec![];
    for asset in repo.earlier_subtitles(SERIES, CURRENT).unwrap() {
        let cues = repo.saved_cues(SERIES, &asset).unwrap();
        assert_eq!(cues_hash(&cues).unwrap(), asset.hash);
        matches(&cues, words, |i, n| hits.push((asset.episode, i, n)));
    }
    hits
}

#[test]
#[ignore = "synthetic 48 x 720 SQLite benchmark"]
fn shelf_long_series() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Database::open(dir.path().join("sample.sqlite3")).unwrap();
    build(&mut db);
    let cache = Cache::default();
    for (query, n) in [
        ("周禾", 48),
        ("周禾 钥匙", 0),
        ("铜钥匙 灯塔", 48),
        ("蓝色车票", 8),
        ("班船", 48 * 717 - 8),
        ("不存在", 0),
    ] {
        let words = terms(query).unwrap();
        let start = Instant::now();
        let hits = scan(&db, &words);
        eprintln!(
            "baseline {query:?} hits={} ms={:.2}",
            hits.len(),
            start.elapsed().as_secs_f64() * 1000.
        );
        assert_eq!(hits.len(), n);
        for pass in 1..=2 {
            let start = Instant::now();
            let mut actual = vec![];
            let assets = db.repository().earlier_subtitles(SERIES, CURRENT).unwrap();
            cache
                .retain(assets.iter().map(|asset| asset.version.as_str()))
                .unwrap();
            for asset in &assets {
                let index = cache.load(&db, SERIES, asset, &asset.version).unwrap();
                index.find(
                    |text| words.iter().all(|w| text.contains(w)),
                    |i, n| actual.push((asset.episode, i, n)),
                );
            }
            eprintln!(
                "pass {pass} {query:?} ms={:.2}",
                start.elapsed().as_secs_f64() * 1000.
            );
            assert_eq!(actual, hits);
        }
    }
}

// A wrapped sentence may occupy two adjacent cues. Don't duplicate a hit
// already contained in either half or bridge a long pause, track or episode.
fn matches(cues: &[SubtitleCueInput], words: &[String], mut emit: impl FnMut(usize, usize)) {
    if words.is_empty() {
        for i in 0..cues.len() {
            emit(i, 1);
        }
        return;
    }
    let contains = |text: &str| words.iter().all(|term| text.contains(term));
    let mut prev = String::new();
    let mut previous_hit = false;
    for (i, line) in cues.iter().enumerate() {
        let current = normalize(&line.text);
        let hit = contains(&current);
        if hit {
            emit(i, 1);
        } else if i > 0 && !previous_hit && line.start_ms.saturating_sub(cues[i - 1].end_ms) <= 2000
        {
            prev.push_str(&current);
            if contains(&prev) {
                emit(i - 1, 2);
            }
        }
        prev = current;
        previous_hit = hit;
    }
}
