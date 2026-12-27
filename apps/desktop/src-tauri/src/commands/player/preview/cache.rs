//! One active local file, most recently used JPEG first. No player lock,
//! filesystem access or decoding is needed while this cache is locked.
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use super::{SeekPreview, Source};

const MAX_FRAMES: usize = 128;
const MAX_BYTES: usize = 4 * 1024 * 1024;

struct Entry {
    target_ms: u64,
    limit_ms: u64,
    frame: Arc<SeekPreview>,
}

#[derive(Default)]
struct Frames {
    source: Option<Source>,
    entries: VecDeque<Entry>,
    bytes: usize,
}

#[derive(Default)]
pub(crate) struct PreviewCache(Mutex<Frames>);

impl PreviewCache {
    pub(crate) fn clear(&self) {
        if let Ok(mut frames) = self.0.lock() {
            *frames = Frames::default();
        }
    }

    pub(super) fn get(
        &self,
        source: &Source,
        target_ms: u64,
        limit_ms: u64,
    ) -> Option<Arc<SeekPreview>> {
        let mut frames = self.0.lock().ok()?;
        if frames.source.as_ref() != Some(source) {
            *frames = Frames {
                source: Some(source.clone()),
                ..Frames::default()
            };
            return None;
        }
        // The decoder compares unrounded PTS, e.g. 33.333 ms > 33 ms even
        // though pts_ms reads 33. A tighter limit needs a fresh decode.
        let index = frames
            .entries
            .iter()
            .position(|entry| entry.target_ms == target_ms && entry.limit_ms <= limit_ms)?;
        let entry = frames.entries.remove(index)?;
        let frame = Arc::clone(&entry.frame);
        frames.entries.push_front(entry);
        Some(frame)
    }

    pub(super) fn insert(
        &self,
        source: &Source,
        target_ms: u64,
        limit_ms: u64,
        frame: Arc<SeekPreview>,
    ) {
        let Ok(mut frames) = self.0.lock() else {
            return;
        };
        // A stop or new load may have cleared the cache during this decode.
        let bytes = frame.jpeg.capacity();
        if frames.source.as_ref() != Some(source) || bytes > MAX_BYTES {
            return;
        }
        let previous = frames.entries.iter().position(|e| e.target_ms == target_ms);
        if let Some(old) = previous.and_then(|index| frames.entries.remove(index)) {
            frames.bytes -= old.frame.jpeg.capacity();
        }
        while frames.entries.len() >= MAX_FRAMES || frames.bytes + bytes > MAX_BYTES {
            let Some(old) = frames.entries.pop_back() else {
                return;
            };
            frames.bytes -= old.frame.jpeg.capacity();
        }
        frames.bytes += bytes;
        frames.entries.push_front(Entry {
            target_ms,
            limit_ms,
            frame,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dawnsight_core::media_source::FileRevision;
    use std::path::Path;

    fn source() -> Source {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
        Source {
            epoch: 1,
            file: Arc::new(FileRevision::read(Path::new(path)).unwrap()),
            path: path.into(),
        }
    }

    fn image(pts_ms: u64, bytes: usize) -> Arc<SeekPreview> {
        Arc::new(SeekPreview {
            pts_ms,
            jpeg: vec![0; bytes],
        })
    }

    #[test]
    fn tighter_end_requires_fresh_capture_even_when_rounded_pts_fits() {
        let cache = PreviewCache::default();
        let source = source();
        assert!(cache.get(&source, 1, 34).is_none());
        cache.insert(&source, 1, 34, image(33, 10));
        assert!(cache.get(&source, 1, 33).is_none());
        assert!(cache.get(&source, 1, 35).is_some());
        assert!(cache.get(&source, 2, 35).is_none());
        cache.insert(&source, 1, 33, image(33, 8));
        assert_eq!(cache.0.lock().unwrap().bytes, 8);
    }

    #[test]
    fn file_version_reopen_and_stop_discard_old_frames() {
        let cache = PreviewCache::default();
        let first = source();
        let mut reopened = first.clone();
        reopened.epoch += 1;
        let mut replaced = reopened.clone();
        Arc::make_mut(&mut replaced.file).len += 1;
        for file in [&first, &reopened, &replaced] {
            assert!(cache.get(file, 100, 200).is_none());
            cache.insert(file, 100, 200, image(120, 10));
            assert!(cache.get(file, 100, 200).is_some());
        }
        cache.clear();
        cache.insert(&replaced, 100, 200, image(120, 10));
        assert!(cache.get(&replaced, 100, 200).is_none());
    }

    #[test]
    fn both_limits_evict_the_least_recently_used_frame() {
        let source = source();
        for (count, size) in [(MAX_FRAMES, 1024), (32, MAX_BYTES / 32)] {
            let cache = PreviewCache::default();
            assert!(cache.get(&source, 0, 0).is_none());
            for ms in 0..count as u64 {
                cache.insert(&source, ms, ms, image(ms, size));
            }
            assert!(cache.get(&source, 0, 0).is_some());
            cache.insert(&source, 500, 500, image(500, size));
            assert!(cache.get(&source, 0, 0).is_some());
            assert!(cache.get(&source, 1, 1).is_none());
            assert!(cache.get(&source, 500, 500).is_some());
            let frames = cache.0.lock().unwrap();
            assert_eq!(frames.entries.len(), count);
            assert_eq!(frames.bytes, count * size);
        }
    }
}
