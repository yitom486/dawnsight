//! HTTP Range blockmap delta download, byte-exact reconstruction, and verification.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::stream::{self, StreamExt};
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT, RANGE};
use reqwest::{Client, ClientBuilder, StatusCode};
use url::Url;

use crate::blockmap::Blockmap;
use crate::fastcdc::sha256_hex;
use crate::planner::{plan_delta, ChunkSource, DeltaPlan, DeltaPlanDecision, FetchRange};
use crate::signature::verify_minisign;

const MAX_REMOTE_BLOCKMAP_BYTES: usize = 16 * 1024 * 1024;
const RANGE_CONCURRENCY: usize = 4;
const RANGE_MAX_ATTEMPTS: usize = 3;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const USER_AGENT: &str = concat!("dawnsight-updater/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone)]
pub struct DeltaDownloadRequest {
    pub download_url: Url,
    pub blockmap_url: Option<Url>,
    pub signature: String,
    pub pubkey: String,
    pub base_path: PathBuf,
    pub proxy: Option<Url>,
    pub no_proxy: bool,
    pub headers: HeaderMap,
    pub timeout: Option<Duration>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeltaProgress {
    pub downloaded_bytes: u64,
    pub total_download_bytes: u64,
    pub reused_bytes: u64,
    pub total_artifact_bytes: u64,
}

#[derive(Debug)]
pub enum DeltaAttempt {
    Reconstructed {
        bytes: Vec<u8>,
        downloaded_bytes: u64,
        reused_bytes: u64,
        total_bytes: u64,
    },
    Fallback {
        reason: String,
    },
}

pub fn default_blockmap_url(download_url: &Url) -> Result<Url, String> {
    let mut url = download_url.clone();
    let new_path = format!("{}.blockmap", url.path());
    url.set_path(&new_path);
    Ok(url)
}

fn build_client(req: &DeltaDownloadRequest) -> Result<Client, String> {
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut builder = ClientBuilder::new()
        .user_agent(USER_AGENT)
        .timeout(req.timeout.unwrap_or(REQUEST_TIMEOUT));
    if req.no_proxy {
        builder = builder.no_proxy();
    } else if let Some(ref proxy_url) = req.proxy {
        let proxy =
            reqwest::Proxy::all(proxy_url.as_str()).map_err(|e| format!("configure proxy: {e}"))?;
        builder = builder.proxy(proxy);
    }
    builder
        .build()
        .map_err(|e| format!("build http client: {e}"))
}

async fn fetch_blockmap(
    client: &Client,
    url: &Url,
    base_headers: &HeaderMap,
) -> Result<Blockmap, String> {
    let mut headers = base_headers.clone();
    if !headers.contains_key(ACCEPT) {
        headers.insert(ACCEPT, HeaderValue::from_static("application/octet-stream"));
    }
    let response = client
        .get(url.clone())
        .headers(headers)
        .send()
        .await
        .map_err(|e| format!("fetch blockmap {url}: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("blockmap HTTP {}", response.status()));
    }
    if let Some(len) = response.content_length() {
        if len > MAX_REMOTE_BLOCKMAP_BYTES as u64 {
            return Err(format!("blockmap too large: {len} bytes"));
        }
    }
    let mut bytes = Vec::new();
    let mut body = response.bytes_stream();
    while let Some(chunk_res) = body.next().await {
        let chunk = chunk_res.map_err(|e| format!("read blockmap body: {e}"))?;
        if bytes.len().saturating_add(chunk.len()) > MAX_REMOTE_BLOCKMAP_BYTES {
            return Err("remote blockmap exceeded max download size".to_string());
        }
        bytes.extend_from_slice(&chunk);
    }
    Blockmap::decode_gzip(&bytes)
}

async fn fetch_range_with_retry(
    client: &Client,
    url: &Url,
    base_headers: &HeaderMap,
    range: FetchRange,
    progress_counter: &AtomicU64,
    emit: &(dyn Fn(u64) + Send + Sync),
) -> Result<Vec<u8>, String> {
    let expected_len =
        usize::try_from(range.len()).map_err(|_| "range length overflows usize".to_string())?;
    let range_header = format!("bytes={}-{}", range.start, range.end_inclusive);
    let mut last_err = String::new();

    for attempt in 0..RANGE_MAX_ATTEMPTS {
        let mut headers = base_headers.clone();
        if !headers.contains_key(ACCEPT) {
            headers.insert(ACCEPT, HeaderValue::from_static("application/octet-stream"));
        }
        let header_val = HeaderValue::from_str(&range_header)
            .map_err(|e| format!("invalid range header: {e}"))?;
        headers.insert(RANGE, header_val);

        let resp = match client.get(url.clone()).headers(headers).send().await {
            Ok(r) => r,
            Err(e) => {
                last_err = format!("range {range_header} request failed: {e}");
                if attempt + 1 < RANGE_MAX_ATTEMPTS {
                    tokio::time::sleep(Duration::from_millis(250 * ((attempt + 1) as u64))).await;
                }
                continue;
            }
        };

        if resp.status() != StatusCode::PARTIAL_CONTENT {
            return Err(format!(
                "server did not honor HTTP Range (status {})",
                resp.status()
            ));
        }

        let mut buf = Vec::with_capacity(expected_len);
        let mut stream = resp.bytes_stream();
        let mut read_err: Option<String> = None;
        let mut counted_this_attempt: u64 = 0;

        while let Some(chunk_res) = stream.next().await {
            match chunk_res {
                Ok(chunk) => {
                    if buf.len().saturating_add(chunk.len()) > expected_len {
                        read_err = Some(format!(
                            "range {range_header} exceeded expected {expected_len} bytes"
                        ));
                        break;
                    }
                    buf.extend_from_slice(&chunk);
                    let delta = chunk.len() as u64;
                    counted_this_attempt = counted_this_attempt.saturating_add(delta);
                    let total_so_far = progress_counter.fetch_add(delta, Ordering::Relaxed) + delta;
                    emit(total_so_far);
                }
                Err(e) => {
                    read_err = Some(format!("range {range_header} stream error: {e}"));
                    break;
                }
            }
        }

        if let Some(err) = read_err {
            progress_counter.fetch_sub(counted_this_attempt, Ordering::Relaxed);
            last_err = err;
            if attempt + 1 < RANGE_MAX_ATTEMPTS {
                tokio::time::sleep(Duration::from_millis(250 * ((attempt + 1) as u64))).await;
            }
            continue;
        }

        if buf.len() != expected_len {
            progress_counter.fetch_sub(counted_this_attempt, Ordering::Relaxed);
            last_err = format!(
                "range {range_header} truncated: expected {expected_len} bytes, got {}",
                buf.len()
            );
            if attempt + 1 < RANGE_MAX_ATTEMPTS {
                tokio::time::sleep(Duration::from_millis(250 * ((attempt + 1) as u64))).await;
            }
            continue;
        }

        return Ok(buf);
    }

    Err(last_err)
}

fn assemble_artifact(
    base_path: &std::path::Path,
    target: &Blockmap,
    plan: &DeltaPlan,
    fetched_ranges: &[Vec<u8>],
) -> Result<Vec<u8>, String> {
    let total_usize = usize::try_from(target.file_size)
        .map_err(|_| "target artifact size overflows memory capacity".to_string())?;
    let mut output = Vec::with_capacity(total_usize);
    let mut base_file = File::open(base_path)
        .map_err(|e| format!("open base artifact {}: {e}", base_path.display()))?;
    let mut scratch = vec![0u8; target.max_chunk];

    for chunk in &plan.chunks {
        let len = chunk.len as usize;
        match chunk.source {
            ChunkSource::Local(local_ref) => {
                base_file
                    .seek(SeekFrom::Start(local_ref.base_offset))
                    .map_err(|e| format!("seek base artifact: {e}"))?;
                base_file
                    .read_exact(&mut scratch[..len])
                    .map_err(|e| format!("read base chunk: {e}"))?;
                let slice = &scratch[..len];
                if sha256_hex(slice) != chunk.sha256 {
                    return Err(format!(
                        "local base chunk digest mismatch at offset {}",
                        local_ref.base_offset
                    ));
                }
                output.extend_from_slice(slice);
            }
            ChunkSource::Remote {
                range_index,
                offset_in_range,
            } => {
                let range_buf = fetched_ranges
                    .get(range_index)
                    .ok_or_else(|| format!("missing fetched range {range_index}"))?;
                let end = offset_in_range
                    .checked_add(len)
                    .ok_or_else(|| "chunk range slice overflow".to_string())?;
                let slice = range_buf
                    .get(offset_in_range..end)
                    .ok_or_else(|| format!("fetched range {range_index} slice out of bounds"))?;
                if sha256_hex(slice) != chunk.sha256 {
                    return Err(format!(
                        "downloaded chunk digest mismatch at target offset {}",
                        chunk.target_offset
                    ));
                }
                output.extend_from_slice(slice);
            }
        }
    }

    if (output.len() as u64) != target.file_size {
        return Err(format!(
            "reconstructed length {} does not match expected {}",
            output.len(),
            target.file_size
        ));
    }
    let full_sha = sha256_hex(&output);
    if full_sha != target.file_sha256 {
        return Err(format!(
            "reconstructed file sha256 {full_sha} does not match {}",
            target.file_sha256
        ));
    }

    Ok(output)
}

/// Attempt incremental download + local reconstruction + minisign verification.
/// Any failure returns `DeltaAttempt::Fallback` so the caller can fall back to
/// `tauri_plugin_updater::Update::download`.
pub async fn download_via_blockmap<F>(request: DeltaDownloadRequest, on_progress: F) -> DeltaAttempt
where
    F: Fn(DeltaProgress) + Send + Sync + 'static,
{
    let client = match build_client(&request) {
        Ok(c) => c,
        Err(reason) => return DeltaAttempt::Fallback { reason },
    };

    let blockmap_url = match request.blockmap_url.clone() {
        Some(url) => url,
        None => match default_blockmap_url(&request.download_url) {
            Ok(url) => url,
            Err(reason) => return DeltaAttempt::Fallback { reason },
        },
    };

    let target = match fetch_blockmap(&client, &blockmap_url, &request.headers).await {
        Ok(bm) => bm,
        Err(reason) => return DeltaAttempt::Fallback { reason },
    };

    let base_path = request.base_path.clone();
    let target_for_plan = target.clone();
    let decision =
        match tokio::task::spawn_blocking(move || plan_delta(&base_path, &target_for_plan)).await {
            Ok(Ok(d)) => d,
            Ok(Err(reason)) => return DeltaAttempt::Fallback { reason },
            Err(err) => {
                return DeltaAttempt::Fallback {
                    reason: format!("delta planning task join failed: {err}"),
                }
            }
        };

    let plan = match decision {
        DeltaPlanDecision::Delta(p) => p,
        DeltaPlanDecision::UseFull { reason } => return DeltaAttempt::Fallback { reason },
    };

    let total_download_bytes = plan.download_bytes;
    let reused_bytes = plan.reused_bytes;
    let total_artifact_bytes = plan.total_bytes;

    on_progress(DeltaProgress {
        downloaded_bytes: 0,
        total_download_bytes,
        reused_bytes,
        total_artifact_bytes,
    });

    let progress_counter = Arc::new(AtomicU64::new(0));
    let on_progress = Arc::new(on_progress);
    let download_url = &request.download_url;
    let headers = &request.headers;

    let mut fetched_slots: Vec<Option<Vec<u8>>> = vec![None; plan.ranges.len()];
    let ranges_to_fetch: Vec<(usize, FetchRange)> =
        plan.ranges.iter().copied().enumerate().collect();
    let mut results = stream::iter(ranges_to_fetch)
        .map(|(idx, range)| {
            let client = &client;
            let counter = Arc::clone(&progress_counter);
            let cb = Arc::clone(&on_progress);
            async move {
                let emit = move |downloaded_bytes: u64| {
                    cb(DeltaProgress {
                        downloaded_bytes,
                        total_download_bytes,
                        reused_bytes,
                        total_artifact_bytes,
                    });
                };
                let bytes =
                    fetch_range_with_retry(client, download_url, headers, range, &counter, &emit)
                        .await?;
                Ok::<(usize, Vec<u8>), String>((idx, bytes))
            }
        })
        .buffer_unordered(RANGE_CONCURRENCY);

    while let Some(item) = results.next().await {
        match item {
            Ok((idx, bytes)) => {
                if let Some(slot) = fetched_slots.get_mut(idx) {
                    *slot = Some(bytes);
                }
            }
            Err(reason) => return DeltaAttempt::Fallback { reason },
        }
    }

    let mut fetched_ranges = Vec::with_capacity(fetched_slots.len());
    for slot in fetched_slots {
        match slot {
            Some(buf) => fetched_ranges.push(buf),
            None => {
                return DeltaAttempt::Fallback {
                    reason: "missing downloaded range buffer".to_string(),
                }
            }
        }
    }

    let base_path = request.base_path.clone();
    let signature = request.signature.clone();
    let pubkey = request.pubkey.clone();
    let target_for_assemble = target;

    let assembled = tokio::task::spawn_blocking(move || {
        let bytes = assemble_artifact(&base_path, &target_for_assemble, &plan, &fetched_ranges)?;
        verify_minisign(&bytes, &signature, &pubkey)?;
        Ok::<Vec<u8>, String>(bytes)
    })
    .await;

    match assembled {
        Ok(Ok(bytes)) => DeltaAttempt::Reconstructed {
            bytes,
            downloaded_bytes: total_download_bytes,
            reused_bytes,
            total_bytes: total_artifact_bytes,
        },
        Ok(Err(reason)) => DeltaAttempt::Fallback { reason },
        Err(err) => DeltaAttempt::Fallback {
            reason: format!("delta assembly task join failed: {err}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use std::thread;

    use super::*;

    fn synthetic_bytes(len: usize, seed: u64) -> Vec<u8> {
        let mut out = Vec::with_capacity(len);
        let mut x = seed;
        while out.len() < len {
            x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
            x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            x ^= x >> 31;
            out.extend_from_slice(&x.to_le_bytes());
        }
        out.truncate(len);
        out
    }

    #[test]
    fn assemble_after_http_206_range_fetch_is_byte_identical() {
        let dir = tempfile::tempdir().unwrap();
        let base_bytes = synthetic_bytes(4 * 1024 * 1024, 0xCAFE_BABE);
        let mut target_bytes = Vec::with_capacity(base_bytes.len() + 32 * 1024);
        target_bytes.extend_from_slice(&base_bytes[..1024 * 1024]);
        target_bytes.extend_from_slice(&synthetic_bytes(16 * 1024, 0x1234_5678));
        target_bytes.extend_from_slice(&base_bytes[1024 * 1024..]);

        let base_path = dir.path().join("base.bin");
        let target_path = dir.path().join("target.bin");
        std::fs::write(&base_path, &base_bytes).unwrap();
        std::fs::write(&target_path, &target_bytes).unwrap();

        let target_bm = Blockmap::generate_from_file(&target_path).unwrap();
        let plan = match plan_delta(&base_path, &target_bm).unwrap() {
            DeltaPlanDecision::Delta(p) => p,
            DeltaPlanDecision::UseFull { reason } => panic!("expected delta plan: {reason}"),
        };
        assert!(
            plan.download_bytes < (target_bytes.len() as u64) / 4,
            "expected <25% range download, got {}",
            plan.download_bytes
        );

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let served = Arc::new(AtomicU64::new(0));
        let served_clone = Arc::clone(&served);
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let artifact = Arc::new(target_bytes.clone());

        let server = thread::spawn(move || loop {
            if stop_rx.try_recv().is_ok() {
                break;
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let artifact = Arc::clone(&artifact);
                    let counter = Arc::clone(&served_clone);
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut req_line = String::new();
                    let _ = reader.read_line(&mut req_line);
                    let mut range_val = None;
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
                            break;
                        }
                        if let Some((k, v)) = line.split_once(':') {
                            if k.eq_ignore_ascii_case("range") {
                                range_val = Some(v.trim().to_string());
                            }
                        }
                    }
                    let spec = range_val.unwrap();
                    let (s, e) = spec
                        .strip_prefix("bytes=")
                        .unwrap()
                        .split_once('-')
                        .unwrap();
                    let start: usize = s.parse().unwrap();
                    let end: usize = e.parse().unwrap();
                    let slice = &artifact[start..=end];
                    counter.fetch_add(slice.len() as u64, Ordering::Relaxed);
                    let head = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        artifact.len(),
                        slice.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(slice);
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(_) => break,
            }
        });

        let rt = tokio::runtime::Runtime::new().unwrap();
        let url = Url::parse(&format!("http://{addr}/artifact.bin")).unwrap();
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = Client::new();
        let fetched = rt.block_on(async {
            let mut out = Vec::with_capacity(plan.ranges.len());
            let counter = AtomicU64::new(0);
            for &range in &plan.ranges {
                let buf = fetch_range_with_retry(
                    &client,
                    &url,
                    &HeaderMap::new(),
                    range,
                    &counter,
                    &|_| {},
                )
                .await
                .unwrap();
                out.push(buf);
            }
            out
        });
        let _ = stop_tx.send(());
        let _ = server.join();

        let assembled = assemble_artifact(&base_path, &target_bm, &plan, &fetched).unwrap();
        assert_eq!(assembled, target_bytes);
        assert!(served.load(Ordering::Relaxed) < (target_bytes.len() as u64) / 4);
    }
}
