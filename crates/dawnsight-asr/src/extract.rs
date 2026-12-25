//! Extract mono 16kHz wav for whisper using project-local ffmpeg.

use std::path::{Path, PathBuf};

use crate::error::AsrError;
use dawnsight_media::process::command;
use dawnsight_media::tools::resolve_ffmpeg;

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

    match dawnsight_media::alhazen_audio::extract_wav_16k_mono_file(media_path, out_wav, range) {
        Ok(()) => {
            tracing::info!(
                media = %media_path.display(),
                out = %out_wav.display(),
                ?range,
                "extracted 16kHz mono WAV for ASR natively via alhazen-core"
            );
            return Ok(());
        }
        Err(native_error) => {
            tracing::debug!(
                media = %media_path.display(),
                details = ?native_error.details,
                "native ASR WAV extraction declined; trying external ffmpeg fallback"
            );
        }
    }

    let ffmpeg = resolve_ffmpeg().map_err(|error| {
        tracing::warn!(%error, "ffmpeg missing for ASR extract");
        AsrError::extract_failed(Some(&format!("ffmpeg not found: {error}")))
    })?;

    if let Some(parent) = out_wav.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            tracing::warn!(%error, "ASR temp dir create failed");
            AsrError::extract_failed(Some(&format!("create temp audio dir: {error}")))
        })?;
    }

    tracing::info!(
        ffmpeg = %ffmpeg.display(),
        media = %media_path.display(),
        out = %out_wav.display(),
        ?range,
        "extracting audio for ASR via external ffmpeg"
    );

    let mut cmd = command(&ffmpeg);
    cmd.arg("-y");
    if let Some((from_ms, to_ms)) = range {
        let start_sec = from_ms as f64 / 1000.0;
        let duration_sec = (to_ms - from_ms) as f64 / 1000.0;
        cmd.args(["-ss", &format!("{start_sec:.3}")]);
        cmd.arg("-i").arg(media_path);
        cmd.args(["-t", &format!("{duration_sec:.3}")]);
    } else {
        cmd.arg("-i").arg(media_path);
    }
    cmd.args(["-vn", "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le"]);
    cmd.arg(out_wav);

    let output = cmd.output().map_err(|error| {
        tracing::warn!(%error, "ffmpeg spawn failed for ASR");
        AsrError::extract_failed(Some(&format!("ffmpeg spawn: {error}")))
    })?;

    if !output.status.success() || !out_wav.is_file() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        tracing::warn!(%stderr, "ffmpeg ASR extract failed");
        return Err(AsrError::extract_failed(Some(stderr.trim())));
    }

    Ok(())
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
