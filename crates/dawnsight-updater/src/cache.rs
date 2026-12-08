//! Version-keyed local baseline artifact cache for Windows & macOS,
//! and direct `$APPIMAGE` resolution on Linux.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

const CACHE_SUBDIR: &str = "updater-cache";

#[derive(Debug, Clone)]
pub struct CacheLayout {
    dir: PathBuf,
}

impl CacheLayout {
    pub fn new(app_cache_dir: impl AsRef<Path>) -> Self {
        Self {
            dir: app_cache_dir.as_ref().join(CACHE_SUBDIR),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn platform_ext() -> Option<&'static str> {
        if cfg!(target_os = "windows") {
            Some("exe")
        } else if cfg!(target_os = "macos") {
            Some("app.tar.gz")
        } else {
            None
        }
    }

    pub fn baseline_filename(version: &str) -> Option<String> {
        let ext = Self::platform_ext()?;
        let clean = sanitize_version(version);
        if clean.is_empty() {
            return None;
        }
        Some(format!("base-{clean}.{ext}"))
    }

    /// Resolve the local baseline artifact for `current_version`.
    /// On Linux this reads the running `$APPIMAGE` directly (zero cache disk cost).
    pub fn resolve_base_artifact(&self, current_version: &str) -> Option<PathBuf> {
        if cfg!(target_os = "linux") {
            return std::env::var_os("APPIMAGE")
                .map(PathBuf::from)
                .filter(|p| p.is_file());
        }
        let filename = Self::baseline_filename(current_version)?;
        let candidate = self.dir.join(filename);
        candidate.is_file().then_some(candidate)
    }

    /// Persist a verified artifact so the next update can run a delta against it.
    /// No-op on Linux where `$APPIMAGE` serves as the live baseline.
    pub fn store_verified_artifact(
        &self,
        version: &str,
        bytes: &[u8],
    ) -> Result<Option<PathBuf>, std::io::Error> {
        let Some(filename) = Self::baseline_filename(version) else {
            return Ok(None);
        };
        self.store_named_artifact(&filename, bytes).map(Some)
    }

    fn store_named_artifact(
        &self,
        filename: &str,
        bytes: &[u8],
    ) -> Result<PathBuf, std::io::Error> {
        fs::create_dir_all(&self.dir)?;
        let target = self.dir.join(filename);
        let tmp = self
            .dir
            .join(format!("{filename}.{}.tmp", std::process::id()));

        {
            let mut file = fs::File::create(&tmp)?;
            file.write_all(bytes)?;
            file.sync_all()?;
        }

        if target.exists() {
            let _ = fs::remove_file(&target);
        }
        if let Err(err) = fs::rename(&tmp, &target) {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
        Ok(target)
    }

    /// Remove stale `base-*` entries that do not match `current_version`, plus leftover `.tmp` files.
    pub fn prune_stale_entries(&self, current_version: &str) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        let keep_name = Self::baseline_filename(current_version);
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let is_stale_tmp = name.ends_with(".tmp");
            let is_stale_base = name.starts_with("base-") && (keep_name.as_deref() != Some(name));
            if is_stale_tmp || is_stale_base {
                let _ = fs::remove_file(&path);
            }
        }
    }
}

fn sanitize_version(version: &str) -> String {
    version
        .trim()
        .trim_start_matches('v')
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_and_prune_keeps_only_active_version_and_cleans_temps() {
        let dir = tempfile::tempdir().unwrap();
        let layout = CacheLayout::new(dir.path());
        fs::create_dir_all(layout.dir()).unwrap();

        fs::write(layout.dir().join("base-0.4.3.exe"), b"old-win").unwrap();
        fs::write(layout.dir().join("base-0.4.3.app.tar.gz"), b"old-mac").unwrap();
        fs::write(layout.dir().join("partial.tmp"), b"temp").unwrap();

        layout
            .store_named_artifact("base-0.4.5.exe", b"active-or-new")
            .unwrap();
        if let Some(expected) = CacheLayout::baseline_filename("0.4.5") {
            layout.store_verified_artifact("0.4.5", b"active").unwrap();
            assert!(layout.dir().join(&expected).is_file());
        }

        layout.prune_stale_entries("0.4.5");

        assert!(!layout.dir().join("base-0.4.3.exe").exists());
        assert!(!layout.dir().join("base-0.4.3.app.tar.gz").exists());
        assert!(!layout.dir().join("partial.tmp").exists());
    }
}
