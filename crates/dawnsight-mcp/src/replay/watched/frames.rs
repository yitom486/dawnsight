//! Private, single-question frame requests. The MCP process only knows a
//! dialogue reference. Paths, timestamps and live authorization stay in the host.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use std::{
    fs, io,
    path::PathBuf,
    time::{Duration, Instant},
};

const UNAVAILABLE: &str = "无法核实或读取这句台词的画面";
const EXPIRED: &str = "本轮画面查询已结束";
const LIMIT: &[u8] = b"limit";
const MAX_BYTES: u64 = 1024 * 1024;
const MAX_REQUESTS: usize = 6;

pub(super) struct Sample {
    key: String,
    at: u64,
    jpeg: Vec<u8>,
}

#[derive(Default, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Position {
    Early,
    #[default]
    Middle,
    Late,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameRequest {
    #[serde(rename = "ref")]
    pub(super) key: String,
    #[serde(default)]
    position: Position,
}

impl FrameRequest {
    pub fn reference(&self) -> &str {
        &self.key
    }
}

struct Exchange {
    pending: PathBuf,
    result: PathBuf,
    staging: PathBuf,
}

impl Exchange {
    fn new(dir: &Path, id: &str) -> Self {
        Self {
            pending: dir.join(format!("ask-{id}")),
            result: dir.join(format!("answer-{id}")),
            staging: dir.join(format!("writing-{id}")),
        }
    }
}

impl Drop for Exchange {
    fn drop(&mut self) {
        for path in [&self.pending, &self.result, &self.staging] {
            let _ = fs::remove_file(path);
        }
    }
}

// Use the existing private evidence directory and atomic publication. The
// per-call nonce is generated here, never constructed from model arguments.
pub(super) fn request(frame: FrameRequest, cancelled: impl Fn() -> bool) -> Result<Value, String> {
    let catalog = PathBuf::from(std::env::var_os(crate::CONTEXT_FILE_ENV).ok_or(EXPIRED)?);
    let dir = catalog.parent().ok_or(EXPIRED)?;
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| UNAVAILABLE)?;
    let paths = Exchange::new(dir, &format!("{:032x}", u128::from_le_bytes(bytes)));
    if cancelled() {
        return Err(EXPIRED.into());
    }
    fs::write(
        &paths.staging,
        serde_json::to_vec(&frame).map_err(|_| UNAVAILABLE)?,
    )
    .and_then(|_| fs::rename(&paths.staging, &paths.pending))
    .map_err(|_| EXPIRED)?;
    let started = Instant::now();
    loop {
        if cancelled() || !catalog.is_file() || started.elapsed() >= Duration::from_secs(30) {
            return Err(EXPIRED.into());
        }
        if paths.result.is_file() {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    if fs::metadata(&paths.result).map_err(|_| EXPIRED)?.len() > MAX_BYTES {
        return Err(UNAVAILABLE.into());
    }
    let jpeg = fs::read(&paths.result).map_err(|_| EXPIRED)?;
    if jpeg == LIMIT {
        return Err("本轮已达到 6 次画面查询上限".into());
    }
    if !jpeg.starts_with(&[0xff, 0xd8]) || !jpeg.ends_with(&[0xff, 0xd9]) || !catalog.is_file() {
        return Err(UNAVAILABLE.into());
    }
    Ok(
        json!({"content":[{"type":"text","text":json!(frame).to_string()},
        {"type":"image","mimeType":"image/jpeg","data":STANDARD.encode(jpeg)}]}),
    )
}

/// One host-owned budget shared by all MCP children in this turn.
#[derive(Default)]
pub struct FrameInbox {
    count: usize,
}

impl FrameInbox {
    /// Process at most one request per pump so turn cancellation, deadline
    /// checks and ACP notifications are not starved by concurrent tool calls.
    pub fn poll(
        &mut self,
        catalog: &Path,
        mut capture: impl FnMut(&FrameRequest) -> Option<Vec<u8>>,
    ) -> io::Result<()> {
        self.poll_cancellable(catalog, |frame, _| capture(frame))
    }

    pub fn poll_cancellable(
        &mut self,
        catalog: &Path,
        mut capture: impl FnMut(&FrameRequest, &dyn Fn() -> bool) -> Option<Vec<u8>>,
    ) -> io::Result<()> {
        if !catalog.is_file() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let dir = catalog.parent().ok_or(io::ErrorKind::NotFound)?;
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(id) = name.to_str().and_then(|s| s.strip_prefix("ask-")) else {
                continue;
            };
            if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            // A child retracts its own ask file on cancellation. Keep it
            // during capture so the host decoder can stop mid-request too.
            let pending = entry.path();
            let meta = match entry.metadata() {
                Ok(meta) if meta.is_file() => meta,
                Ok(_) => continue,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            if meta.len() > 1024 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let data = match fs::read(&pending) {
                Ok(data) => data,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            let cancelled = || !pending.is_file() || !catalog.is_file();
            let answer = if self.count >= MAX_REQUESTS {
                LIMIT.to_vec()
            } else {
                let frame: FrameRequest = serde_json::from_slice(&data)?;
                self.count += 1;
                capture(&frame, &cancelled)
                    .filter(|v| v.len() as u64 <= MAX_BYTES)
                    .unwrap_or_default()
            };
            if cancelled() {
                break;
            }
            // Use a host-owned staging name so a concurrent client cleanup
            // cannot remove the file between write and atomic publication.
            let staging = dir.join(format!("replying-{id}"));
            let result = dir.join(format!("answer-{id}"));
            fs::write(&staging, answer)?;
            fs::rename(&staging, &result)?;
            if let Err(error) = fs::remove_file(&pending) {
                if error.kind() != io::ErrorKind::NotFound {
                    return Err(error);
                }
                // The client finished or cancelled during publication.
                let _ = fs::remove_file(result);
            }
            break;
        }
        Ok(())
    }
}

impl WatchedOffer {
    pub fn frame(
        &mut self,
        request: &FrameRequest,
        live: impl Fn(&FileRevision, u64, u64) -> bool,
        cancelled: impl Fn() -> bool,
    ) -> Option<Vec<u8>> {
        self.frame_with(request, live, &cancelled, |path, at, end| {
            dawnsight_media::frame_capture::stills::watched_frame(path, at, end, &cancelled)
        })
    }

    pub(in crate::replay) fn frame_with(
        &mut self,
        request: &FrameRequest,
        live: impl Fn(&FileRevision, u64, u64) -> bool,
        cancelled: impl Fn() -> bool,
        decode: impl FnOnce(&std::path::Path, u64, u64) -> Option<Vec<u8>>,
    ) -> Option<Vec<u8>> {
        if self.query.is_local() || cancelled() {
            return None;
        }
        let turn = &self.turn;
        let cue = if let Some(cue) = self.extra.get(&request.key) {
            cue
        } else {
            let Proof::Dialogue(cue) = &turn.entries.get(&request.key)?.proof else {
                return None;
            };
            cue
        };
        let (start, end) = (cue.start_ms, cue.end_ms);
        let (left, right) = turn
            .snapshot
            .anchor
            .as_ref()?
            .evidence
            .watched_span(start, end)?;
        let validate = || {
            !cancelled()
                && turn.authorize(TOOL_TRANSCRIPT_WINDOW).is_ok()
                && turn.cue_range(start, end).is_ok()
                && live(&turn.revision, left, right)
                && turn.cues().is_ok_and(|cues| {
                    cues.iter()
                        .any(|c| c.start_ms == start && c.end_ms == end && c.text == cue.text)
                })
        };
        if !validate() {
            self.samples.clear();
            return None;
        }
        let length = end - start;
        let offset = match request.position {
            Position::Early => length / 8,
            Position::Middle => length / 2,
            Position::Late => length - 1 - length / 8,
        };
        let at = start + offset;
        // References, track and file are frozen for this offer. The inbox still
        // charges each request, and a hit must pass both live authorization checks.
        let cached = self
            .samples
            .iter()
            .find(|s| s.key == request.key && s.at == at);
        let jpeg = match cached {
            Some(sample) => sample.jpeg.clone(),
            None => decode(&turn.revision.canonical, at, end)?,
        };
        if !validate() || cancelled() {
            self.samples.clear();
            return None;
        }
        if jpeg.is_empty() || jpeg.len() as u64 > MAX_BYTES {
            return None;
        }
        if cached.is_none() && self.samples.len() < MAX_REQUESTS {
            self.samples.push(Sample {
                key: request.key.clone(),
                at,
                jpeg: jpeg.clone(),
            });
        }
        self.sampled.insert(request.key.clone());
        Some(jpeg)
    }
}
