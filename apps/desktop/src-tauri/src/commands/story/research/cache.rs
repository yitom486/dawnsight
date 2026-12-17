//! Optional per-installation cache, separate from the user's library.
//! Only explicit model selections can reuse previous model observations.
use super::{AcpError, Result, Task};
use dawnsight_library::ReportCache;
use serde::{de::DeserializeOwned, Serialize};
use sha2::{Digest, Sha256};
use tauri::Manager;

pub(super) struct Cache(Option<ReportCache>);
fn failed() -> AcpError {
    AcpError::bad_request("无法读写报告缓存，请检查本机存储或关闭缓存重试")
}
pub(super) fn digest(value: impl Serialize) -> Result<String> {
    let mut canonical = serde_json::to_value(value).map_err(|_| failed())?;
    canonical.sort_all_objects();
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&canonical).map_err(|_| failed())?)
    ))
}
pub(super) fn analysis_key(
    task: &Task,
    index: &str,
    track: &str,
    hash: &str,
) -> Result<Option<String>> {
    if !task.cache || task.model_id.is_none() {
        return Ok(None);
    }
    digest((
        "report-stills.v2",
        index,
        track,
        hash,
        &task.profiles,
        &task.model_id,
        &task.focus,
        task.frames,
    ))
    .map(Some)
}
impl Cache {
    pub fn open(app: &tauri::AppHandle, enabled: bool) -> Result<Self> {
        if !enabled {
            return Ok(Self(None));
        }
        let dir = app.path().app_cache_dir().map_err(|_| failed())?;
        std::fs::create_dir_all(&dir).map_err(|_| failed())?;
        Ok(Self(Some(
            ReportCache::open(&dir.join("report-visual.sqlite3")).map_err(|_| failed())?,
        )))
    }
    pub fn read<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let Some(db) = &self.0 else { return Ok(None) };
        db.get(key)
            .map_err(|_| failed())?
            .map(|bytes| serde_json::from_slice(&bytes).map_err(|_| failed()))
            .transpose()
    }
    pub fn write(&mut self, key: &str, value: &impl Serialize) -> Result<()> {
        if let Some(db) = &mut self.0 {
            db.put(key, &serde_json::to_vec(value).map_err(|_| failed())?)
                .map_err(|_| failed())?;
        }
        Ok(())
    }
}

pub(super) struct Parts {
    db: ReportCache,
    namespace: String,
}

fn part_db(app: &tauri::AppHandle) -> Result<ReportCache> {
    let dir = app.path().app_cache_dir().map_err(|_| failed())?;
    std::fs::create_dir_all(&dir).map_err(|_| failed())?;
    ReportCache::open(&dir.join("report-parts.sqlite3")).map_err(|_| failed())
}

pub(super) fn clear_parts(app: &tauri::AppHandle) -> Result<usize> {
    part_db(app)?.clear().map_err(|_| failed())
}
fn namespace(task: &Task, media: &str, track: &str, cues: &str) -> Result<String> {
    digest((
        "report-parts.v1",
        media,
        track,
        cues,
        &task.profiles,
        &task.model_id,
        &task.focus,
        task.expand,
    ))
}

impl Parts {
    pub fn open(
        app: &tauri::AppHandle,
        task: &Task,
        media: &str,
        track: &str,
        cues: &str,
    ) -> Result<Self> {
        Ok(Self {
            db: part_db(app)?,
            namespace: namespace(task, media, track, cues)?,
        })
    }
    #[cfg(test)]
    pub fn fixture(path: &std::path::Path) -> Self {
        Self {
            db: ReportCache::open(path).unwrap(),
            namespace: "test".into(),
        }
    }
    /// Resolve one tool-free turn. Every hit goes through the same verifier
    /// as a new response, and failed turns never create checkpoints.
    pub fn step<T>(
        cache: Option<&mut Self>,
        prompt: String,
        ask: impl FnOnce(String) -> Result<String>,
        verify: impl FnOnce(&str) -> Result<T>,
    ) -> Result<T> {
        let Some(parts) = cache else {
            return verify(&ask(prompt)?);
        };
        let key = parts.key(&prompt)?;
        if let Some(raw) = parts.read(&key)? {
            return verify(&raw);
        }
        let raw = ask(prompt)?;
        let value = verify(&raw)?;
        parts.save(&key, &raw)?;
        Ok(value)
    }
    pub fn key(&self, prompt: &str) -> Result<String> {
        digest((&self.namespace, prompt))
    }
    pub fn read(&self, key: &str) -> Result<Option<String>> {
        let Some(bytes) = self.db.get(key).map_err(|_| failed())? else {
            return Ok(None);
        };
        let (checksum, raw): (String, String) =
            serde_json::from_slice(&bytes).map_err(|_| failed())?;
        if checksum != digest((key, &raw))? {
            return Err(failed());
        }
        Ok(Some(raw))
    }
    pub fn save(&mut self, key: &str, raw: &str) -> Result<()> {
        let bytes = serde_json::to_vec(&(digest((key, raw))?, raw)).map_err(|_| failed())?;
        self.db.put_part(key, &bytes).map_err(|_| failed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn revision_profile_focus_and_budget_bind_reuse() {
        let mut task:Task=serde_json::from_value(json!({"mediaPath":"video","choice":"embedded:1","requestId":"abc","focus":"课堂","expand":true,"cache":true,"frames":12,"modelId":"small","profiles":{"activeProfileId":"p","profiles":[]}})).unwrap();
        let key = |t: &Task| analysis_key(t, "video1", "track1", "cues1").unwrap();
        let first = key(&task);
        let part = namespace(&task, "m", "t", "c").unwrap();
        assert_ne!(part, namespace(&task, "m", "t", "changed").unwrap());
        assert_ne!(part, namespace(&task, "m", "other", "c").unwrap());
        task.model_id = Some("large".into());
        assert_ne!(part, namespace(&task, "m", "t", "c").unwrap());
        task.model_id = Some("small".into());
        assert!(first.is_some());
        assert_ne!(
            analysis_key(&task, "video2", "track1", "cues1").unwrap(),
            first
        );
        assert_ne!(
            analysis_key(&task, "video1", "track1", "other").unwrap(),
            first
        );
        task.frames = 8;
        assert_ne!(key(&task), first);
        task.frames = 12;
        task.focus = "其他".into();
        assert_ne!(key(&task), first);
        task.focus = "课堂".into();
        task.profiles.active_profile_id = "q".into();
        assert_ne!(key(&task), first);
        task.model_id = None;
        assert!(key(&task).is_none());
    }
}
