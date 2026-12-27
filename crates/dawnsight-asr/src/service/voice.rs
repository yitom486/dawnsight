//! Short dictation shares the ASR busy gate with movie transcription and
//! installation, but never imports a recording or exports a subtitle.

use super::AsrService;
use crate::paths::{resolve_asr_paths, AsrPaths};
use crate::AsrError;
use dawnsight_media::process::command;
use std::io::Read;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

impl AsrService {
    /// Transcribe an already normalized clip in a private, temporary directory.
    pub fn transcribe_voice(
        &self,
        wav: &[u8],
        model_id: Option<&str>,
        cancelled: &AtomicBool,
    ) -> Result<String, AsrError> {
        if cancelled.load(Ordering::Acquire) {
            return Err(AsrError::cancelled());
        }
        if self.busy.swap(true, Ordering::SeqCst) {
            return Err(AsrError::busy());
        }
        let result = resolve_asr_paths(model_id).and_then(|paths| dictate(&paths, wav, cancelled));
        self.busy.store(false, Ordering::SeqCst);
        result
    }
}

fn failed(error: std::io::Error) -> AsrError {
    tracing::warn!(%error, "local dictation failed");
    AsrError::transcribe_failed(Some(&error.to_string()))
}

fn dictate(paths: &AsrPaths, wav: &[u8], cancelled: &AtomicBool) -> Result<String, AsrError> {
    let mut temp = tempfile::Builder::new();
    temp.prefix("dawnsight-voice-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let work = temp.tempdir().map_err(failed)?;
    let audio = work.path().join("input.wav");
    std::fs::write(&audio, wav).map_err(failed)?;
    if cancelled.load(Ordering::Acquire) {
        return Err(AsrError::cancelled());
    }
    // No audio, transcription or CLI output belongs in the application log.
    let mut child = command(&paths.cli)
        .arg("-m")
        .arg(&paths.model)
        .arg("-f")
        .arg(&audio)
        .args(["-l", "auto", "-np", "-otxt", "-of"])
        .arg(work.path().join("dictation"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(failed)?;
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let error = if cancelled.load(Ordering::Acquire) {
            AsrError::cancelled()
        } else if Instant::now() >= deadline {
            AsrError::transcribe_failed(Some("dictation timed out"))
        } else {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => break,
                Ok(Some(status)) => {
                    tracing::warn!(%status, "dictation process exited unsuccessfully");
                    return Err(AsrError::transcribe_failed(Some(&status.to_string())));
                }
                Ok(None) => {
                    std::thread::sleep(Duration::from_millis(40));
                    continue;
                }
                Err(error) => failed(error),
            }
        };
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }

    const LIMIT: u64 = 16 * 1024;
    let mut text = String::new();
    std::fs::File::open(work.path().join("dictation.txt"))
        .map_err(failed)?
        .take(LIMIT + 1)
        .read_to_string(&mut text)
        .map_err(failed)?;
    if cancelled.load(Ordering::Acquire) {
        return Err(AsrError::cancelled());
    }
    if text.len() as u64 > LIMIT {
        return Err(AsrError::transcribe_failed(Some("dictation too long")));
    }
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return Err(AsrError::invalid("没有识别到语音，请重新录制"));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AsrErrorCode;

    #[test]
    fn voice_never_steals_another_jobs_asr_slot() {
        let asr = AsrService::new();
        asr.busy.store(true, Ordering::SeqCst);
        let cancel = AtomicBool::new(false);
        assert_eq!(
            asr.transcribe_voice(&[], None, &cancel).unwrap_err().code,
            AsrErrorCode::Busy
        );
        cancel.store(true, Ordering::Release);
        assert_eq!(
            asr.transcribe_voice(&[], None, &cancel).unwrap_err().code,
            AsrErrorCode::Cancelled
        );
        assert!(asr.is_busy());
        asr.busy.store(false, Ordering::SeqCst);
        cancel.store(false, Ordering::Release);
        assert!(asr
            .transcribe_voice(&[], Some("not-an-installed-voice-model"), &cancel)
            .is_err());
        assert!(!asr.is_busy());
    }

    #[cfg(unix)]
    #[test]
    fn local_cli_cleans_its_wav_and_transcript_on_success_and_cancellation() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let paths = AsrPaths {
            cli: dir.path().join("test cli"),
            model: dir.path().join("test model"),
        };
        std::fs::write(
            &paths.cli,
            r#"#!/bin/sh
set -eu
test "$1" = "-m"
test "$3" = "-f"
test "$(cat "$4")" = 'test audio'
test "$5" = "-l" && test "$6" = "auto"
test "$8" = "-otxt" && test "$9" = "-of"
printf '%s' "$4" > "$2"
printf '  你好\n世界\n' > "${10}.txt"
if test -f "$2.wait"; then exec sleep 10; fi
"#,
        )
        .unwrap();
        std::fs::set_permissions(&paths.cli, std::fs::Permissions::from_mode(0o700)).unwrap();
        let cancelled = AtomicBool::new(false);
        assert_eq!(
            dictate(&paths, b"test audio", &cancelled).unwrap(),
            "你好 世界"
        );
        let private_dir =
            || std::path::PathBuf::from(std::fs::read_to_string(&paths.model).unwrap());
        assert!(!private_dir().parent().unwrap().exists());
        std::fs::remove_file(&paths.model).unwrap();
        std::fs::write(paths.model.with_extension("wait"), []).unwrap();
        std::thread::scope(|scope| {
            let job = scope.spawn(|| dictate(&paths, b"test audio", &cancelled));
            let start = Instant::now();
            while !paths.model.exists() && start.elapsed() < Duration::from_secs(3) {
                std::thread::sleep(Duration::from_millis(5));
            }
            cancelled.store(true, Ordering::Release);
            assert_eq!(
                job.join().unwrap().unwrap_err().code,
                AsrErrorCode::Cancelled
            );
            assert!(start.elapsed() < Duration::from_secs(5));
            assert!(!private_dir().parent().unwrap().exists());
        });
    }
}
