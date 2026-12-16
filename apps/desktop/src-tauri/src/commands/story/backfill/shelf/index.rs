//! Bounded, disposable projection of immutable SQLite subtitle versions.
//! Never cache query results, viewing permission, entity data or corrections.
use super::*;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

const BUDGET: usize = 16 * 1024 * 1024;

pub(super) struct Prepared {
    pub cues: Vec<SubtitleCueInput>,
    text: String,
    offsets: Vec<usize>,
}

impl Prepared {
    pub fn new(cues: Vec<SubtitleCueInput>) -> Self {
        // Adjacent lines are slices of the same string, so searching across
        // a subtitle break never requires allocating a joined string.
        let mut text = String::new();
        let mut offsets = Vec::with_capacity(cues.len() + 1);
        offsets.push(0);
        for line in &cues {
            text.extend(normalized(&line.text));
            offsets.push(text.len());
        }
        Self {
            cues,
            text,
            offsets,
        }
    }
    fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.text.capacity()
            + self.offsets.capacity() * std::mem::size_of::<usize>()
            + self.cues.capacity() * std::mem::size_of::<SubtitleCueInput>()
            + self.cues.iter().map(|c| c.text.capacity()).sum::<usize>()
    }
    pub fn slice(&self, i: usize, span: usize) -> &str {
        &self.text[self.offsets[i]..self.offsets[i + span]]
    }
    pub fn find(&self, contains: impl Fn(&str) -> bool, mut emit: impl FnMut(usize, usize)) {
        let mut previous_hit = false;
        for (i, line) in self.cues.iter().enumerate() {
            let hit = contains(self.slice(i, 1));
            if hit {
                emit(i, 1);
            } else if i > 0
                && !previous_hit
                && line.start_ms.saturating_sub(self.cues[i - 1].end_ms) <= 2000
                && contains(self.slice(i - 1, 2))
            {
                emit(i - 1, 2);
            }
            previous_hit = hit;
        }
    }
}

#[derive(Default)]
struct Entries {
    used: usize,
    data: HashMap<String, (usize, Arc<Prepared>)>,
}

#[derive(Default)]
pub(crate) struct Cache(Mutex<Entries>);

impl Cache {
    pub(super) fn retain<'a>(&self, tokens: impl Iterator<Item = &'a str>) -> Result<()> {
        let active: HashSet<_> = tokens.collect();
        let mut store = self.0.lock().map_err(|_| storage())?;
        store.data.retain(|k, _| active.contains(k.as_str()));
        store.used = store.data.values().map(|v| v.0).sum();
        Ok(())
    }

    pub(super) fn load(
        &self,
        db: &Database,
        series: &str,
        asset: &SavedSubtitle,
        token: &str,
    ) -> Result<Arc<Prepared>> {
        // Token binds series, media epoch, coordinates, file revision, track
        // and content digest. The caller revalidates these on every page.
        if let Some((_, value)) = self.0.lock().map_err(|_| storage())?.data.get(token) {
            return Ok(value.clone());
        }
        let cues = db
            .repository()
            .saved_cues(series, asset)
            .map_err(|_| storage())?;
        if cues.len() != asset.lines || cues_hash(&cues)? != asset.hash {
            return Err(stale());
        }
        let prepared = Arc::new(Prepared::new(cues));
        let size = prepared.bytes() + token.len() + 128;
        let mut store = self.0.lock().map_err(|_| storage())?;
        // Avoid eviction churn on sequential scans of series larger than the
        // budget. Overflow tracks are still searched in full, one at a time.
        if store.used + size <= BUDGET && !store.data.contains_key(token) {
            store.used += size;
            store
                .data
                .insert(token.to_owned(), (size, prepared.clone()));
        }
        Ok(prepared)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backfill_cache_releases_inactive_tracks_and_requires_valid_content() {
        let mut db = Database::open_in_memory().unwrap();
        let cues = vec![SubtitleCueInput {
            cue_index: 0,
            start_ms: 5,
            end_ms: 10,
            text: "阿禾".into(),
        }];
        let hash = cues_hash(&cues).unwrap();
        for (version, digest) in [("one", hash.as_str()), ("two", "wrong")] {
            db.import_subtitle_memory(SubtitleImport {
                series: "s",
                season: 1,
                episode: 1,
                version,
                choice: version,
                hash: digest,
                cues: &cues,
                model: None,
                claims: &[],
            })
            .unwrap();
        }
        let assets = db.repository().earlier_subtitles("s", (1, 2)).unwrap();
        let cache = Cache::default();
        let prepared = cache.load(&db, "s", &assets[0], "one").unwrap();
        assert!(Arc::ptr_eq(
            &prepared,
            &cache.load(&db, "s", &assets[0], "one").unwrap()
        ));
        assert!(cache.load(&db, "s", &assets[1], "two").is_err());
        cache.retain(["two"].into_iter()).unwrap();
        assert_eq!(Arc::strong_count(&prepared), 1);
        assert_eq!(cache.0.lock().unwrap().used, 0);
    }
}
