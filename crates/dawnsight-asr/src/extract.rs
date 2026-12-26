//! Extract mono 16kHz wav for whisper using the native media decoder.

use std::path::{Path, PathBuf};

use crate::error::AsrError;

/// Optional half-open media window `[from_ms, to_ms)`.
pub fn extract_wav_16k_mono(
    media_path: &Path,
    out_wav: &Path,
    range: Option<(u64, u64)>,
) -> Result<(), AsrError> {
    if let Some((from_ms, to_ms)) = range {
        if to_ms <= from_ms {
            return Err(AsrError::invalid("转写时间范围无效"));
        }
    }

    if out_wav.exists() {
        let _ = std::fs::remove_file(out_wav);
    }

    if let Some(parent) = out_wav.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            tracing::warn!(%error, "ASR temp dir create failed");
            AsrError::extract_failed(Some(&format!("create temp audio dir: {error}")))
        })?;
    }

    dawnsight_media::alhazen_audio::extract_wav_16k_mono_file(media_path, out_wav, range)
        .map_err(|error| AsrError::extract_failed(error.details.as_deref()))
}

pub fn temp_job_dir(media_path: &Path) -> PathBuf {
    let stem = media_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("media");
    let safe: String = stem
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .take(40)
        .collect();
    std::env::temp_dir().join("dawnsight-asr").join(safe)
}
