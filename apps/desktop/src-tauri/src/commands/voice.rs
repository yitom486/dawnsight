//! A single user-initiated microphone recording. Each recording has its own
//! cancellation token; switching profiles never hands the next one the audio.
mod input;

use crate::asr::{AsrError, AsrService};
use crate::state::AppState;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
use tauri::State;
use tokio::sync::oneshot;

pub(crate) use input::validate_wav;

type Result<T> = std::result::Result<T, AsrError>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Mode {
    Local,
    Audio,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VoiceInput {
    duration_ms: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    audio_base64: Option<String>,
}

struct Finish {
    mode: Mode,
    model_id: Option<String>,
    reply: oneshot::Sender<Result<VoiceInput>>,
}

struct Active {
    id: String,
    finish: Option<mpsc::Sender<Finish>>,
    cancelled: Arc<AtomicBool>,
    finished: mpsc::Receiver<()>,
}

impl Active {
    fn cancel(self, wait: bool) {
        self.cancelled.store(true, Ordering::Release);
        // Disconnecting the channel wakes a waiting microphone worker.
        drop(self.finish);
        if wait {
            let _ = self.finished.recv_timeout(Duration::from_secs(1));
        }
    }
}

#[derive(Default)]
struct Registry {
    active: Option<Active>,
    closed: bool,
    // A tab can unmount before the async start command is first polled.
    cancellations: VecDeque<String>,
}

#[derive(Default)]
pub(crate) struct VoiceState(Arc<Mutex<Registry>>);

struct Lease {
    registry: Arc<Mutex<Registry>>,
    finish: mpsc::Receiver<Finish>,
    cancelled: Arc<AtomicBool>,
    _finished: mpsc::Sender<()>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut registry = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        if registry
            .active
            .as_ref()
            .is_some_and(|a| Arc::ptr_eq(&a.cancelled, &self.cancelled))
        {
            registry.active = None;
        }
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl VoiceState {
    fn begin(&self, id: String) -> Result<Lease> {
        if !valid_id(&id) {
            return Err(AsrError::invalid("录音请求无效，请重试"));
        }
        let mut registry = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if registry.closed || registry.cancellations.contains(&id) {
            return Err(AsrError::cancelled());
        }
        if registry.active.is_some() {
            return Err(AsrError::invalid("请先结束当前录音或转写"));
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        let (send, finish) = mpsc::channel();
        let (done, finished) = mpsc::channel();
        registry.active = Some(Active {
            id,
            finish: Some(send),
            cancelled: cancelled.clone(),
            finished,
        });
        Ok(Lease {
            registry: self.0.clone(),
            finish,
            cancelled,
            _finished: done,
        })
    }

    fn stop(&self, id: &str, finish: Finish) -> Result<()> {
        let sender = self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active
            .as_mut()
            .filter(|a| a.id == id)
            .and_then(|a| a.finish.take())
            .ok_or_else(|| AsrError::invalid("录音已结束，请重新录制"))?;
        sender.send(finish).map_err(|_| AsrError::cancelled())
    }

    fn cancel(&self, id: String) {
        if !valid_id(&id) {
            return;
        }
        let mut registry = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if registry.active.as_ref().is_some_and(|a| a.id == id) {
            if let Some(active) = registry.active.take() {
                active.cancel(false);
            }
        }
        if registry.cancellations.len() == 32 {
            registry.cancellations.pop_front();
        }
        registry.cancellations.push_back(id);
    }

    pub(crate) fn shutdown(&self) {
        let active = {
            let mut registry = self.0.lock().unwrap_or_else(|e| e.into_inner());
            registry.closed = true;
            registry.active.take()
        };
        if let Some(active) = active {
            active.cancel(true);
        }
    }
}

impl Drop for VoiceState {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn render(
    wav: Vec<u8>,
    request: &Finish,
    asr: &AsrService,
    cancelled: &AtomicBool,
) -> Result<VoiceInput> {
    if cancelled.load(Ordering::Acquire) {
        return Err(AsrError::cancelled());
    }
    if !validate_wav(&wav) {
        return Err(AsrError::invalid("录音长度或格式无效，请重新录制"));
    }
    let duration_ms = (wav.len() - 44) as u32 / 32;
    let (text, audio_base64) = match request.mode {
        Mode::Local => (
            Some(asr.transcribe_voice(&wav, request.model_id.as_deref(), cancelled)?),
            None,
        ),
        Mode::Audio => (None, Some(STANDARD.encode(wav))),
    };
    if cancelled.load(Ordering::Acquire) {
        return Err(AsrError::cancelled());
    }
    Ok(VoiceInput {
        duration_ms,
        text,
        audio_base64,
    })
}

fn record(lease: Lease, ready: oneshot::Sender<Result<()>>, asr: Arc<AsrService>) {
    let input = match input::Microphone::open(&lease.cancelled) {
        Ok(input) => input,
        Err(error) => {
            drop(lease);
            let _ = ready.send(Err(error));
            return;
        }
    };
    if ready.send(Ok(())).is_err() {
        return;
    }
    let Some((finish, wav)) = input.record(&lease.finish) else {
        return;
    };
    let result = wav.and_then(|wav| render(wav, &finish, &asr, &lease.cancelled));
    drop(lease);
    let _ = finish.reply.send(result);
}

#[tauri::command]
pub(crate) async fn voice_start(
    voice: State<'_, VoiceState>,
    state: State<'_, AppState>,
    request_id: String,
) -> Result<()> {
    let lease = voice.begin(request_id)?;
    let asr = state.asr.clone();
    let (ready, opened) = oneshot::channel();
    tauri::async_runtime::spawn_blocking(move || record(lease, ready, asr));
    opened
        .await
        .map_err(|_| AsrError::internal(Some("microphone worker unavailable")))?
}

#[tauri::command]
pub(crate) async fn voice_stop(
    voice: State<'_, VoiceState>,
    request_id: String,
    mode: Mode,
    model_id: Option<String>,
) -> Result<VoiceInput> {
    let (reply, result) = oneshot::channel();
    voice.stop(
        &request_id,
        Finish {
            mode,
            model_id,
            reply,
        },
    )?;
    result.await.map_err(|_| AsrError::cancelled())?
}

#[tauri::command]
pub(crate) fn voice_cancel(voice: State<'_, VoiceState>, request_id: String) {
    voice.cancel(request_id);
}

#[cfg(test)]
mod tests;
