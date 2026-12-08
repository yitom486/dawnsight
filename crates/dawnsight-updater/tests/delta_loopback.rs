use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;

use dawnsight_updater::{
    download_via_blockmap, Blockmap, CacheLayout, DeltaAttempt, DeltaDownloadRequest,
};
use reqwest::header::HeaderMap;
use url::Url;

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

#[derive(Clone, Copy)]
enum ServerMode {
    Range206,
    IgnoreRange200,
    MissingBlockmap404,
}

fn spawn_test_server(
    artifact: Vec<u8>,
    blockmap_gz: Vec<u8>,
    mode: ServerMode,
) -> (Url, Arc<AtomicU64>, std::sync::mpsc::Sender<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    let bytes_served = Arc::new(AtomicU64::new(0));
    let bytes_served_clone = Arc::clone(&bytes_served);
    let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();

    thread::spawn(move || {
        let artifact = Arc::new(artifact);
        let blockmap_gz = Arc::new(blockmap_gz);
        loop {
            if stop_rx.try_recv().is_ok() {
                break;
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let artifact = Arc::clone(&artifact);
                    let blockmap_gz = Arc::clone(&blockmap_gz);
                    let counter = Arc::clone(&bytes_served_clone);
                    thread::spawn(move || {
                        let mut reader = BufReader::new(stream.try_clone().unwrap());
                        let mut request_line = String::new();
                        if reader.read_line(&mut request_line).is_err() {
                            return;
                        }
                        let mut headers = HashMap::new();
                        loop {
                            let mut line = String::new();
                            if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
                                break;
                            }
                            if let Some((k, v)) = line.split_once(':') {
                                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
                            }
                        }

                        let path = request_line.split_whitespace().nth(1).unwrap_or("/");
                        if path.ends_with(".blockmap") {
                            if matches!(mode, ServerMode::MissingBlockmap404) {
                                let _ = stream.write_all(
                                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                );
                                return;
                            }
                            let head = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                blockmap_gz.len()
                            );
                            let _ = stream.write_all(head.as_bytes());
                            let _ = stream.write_all(&blockmap_gz);
                            return;
                        }

                        if matches!(mode, ServerMode::IgnoreRange200)
                            || !headers.contains_key("range")
                        {
                            let head = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                artifact.len()
                            );
                            counter.fetch_add(artifact.len() as u64, Ordering::Relaxed);
                            let _ = stream.write_all(head.as_bytes());
                            let _ = stream.write_all(&artifact);
                            return;
                        }

                        let range_val = headers.get("range").unwrap();
                        let spec = range_val.strip_prefix("bytes=").unwrap();
                        let (s, e) = spec.split_once('-').unwrap();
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
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    let url = Url::parse(&format!("http://{addr}/Dawnsight.bin")).unwrap();
    (url, bytes_served, stop_tx)
}

#[test]
fn blockmap_delta_reconstructs_with_major_bandwidth_savings_and_fallbacks() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dir = tempfile::tempdir().unwrap();

    let base_bytes = synthetic_bytes(4 * 1024 * 1024, 0x1111_2222);
    let mut target_bytes = Vec::with_capacity(base_bytes.len() + 65536);
    target_bytes.extend_from_slice(&base_bytes[..1024 * 1024]);
    target_bytes.extend_from_slice(&synthetic_bytes(16 * 1024, 0x9999_AAAA));
    target_bytes.extend_from_slice(&base_bytes[1024 * 1024..]);

    let base_path = dir.path().join("base.bin");
    let target_path = dir.path().join("target.bin");
    std::fs::write(&base_path, &base_bytes).unwrap();
    std::fs::write(&target_path, &target_bytes).unwrap();

    let bm = Blockmap::generate_from_file(&target_path).unwrap();
    let bm_gz = bm.encode_gzip().unwrap();

    let pubkey = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEQ1RjFCNjUxQUE4MkM1RkQKUldUOXhZS3FVYmJ4MVNHN2R2b2hOd0dKUkREcW9ZR1pYT0NNdEkrelFFQmNTVXJmNFBPMExaaUYK";

    // 1. 404 blockmap -> clean fallback
    let (url_404, _, stop_404) = spawn_test_server(
        target_bytes.clone(),
        bm_gz.clone(),
        ServerMode::MissingBlockmap404,
    );
    let attempt_404 = rt.block_on(download_via_blockmap(
        DeltaDownloadRequest {
            download_url: url_404,
            blockmap_url: None,
            signature: "aW52YWxpZA==".to_string(),
            pubkey: pubkey.to_string(),
            base_path: base_path.clone(),
            proxy: None,
            no_proxy: true,
            headers: HeaderMap::new(),
            timeout: None,
        },
        |_| {},
    ));
    let _ = stop_404.send(());
    assert!(matches!(attempt_404, DeltaAttempt::Fallback { .. }));

    // 2. Server ignores Range (returns 200) -> clean fallback
    let (url_200, _, stop_200) = spawn_test_server(
        target_bytes.clone(),
        bm_gz.clone(),
        ServerMode::IgnoreRange200,
    );
    let attempt_200 = rt.block_on(download_via_blockmap(
        DeltaDownloadRequest {
            download_url: url_200,
            blockmap_url: None,
            signature: "aW52YWxpZA==".to_string(),
            pubkey: pubkey.to_string(),
            base_path: base_path.clone(),
            proxy: None,
            no_proxy: true,
            headers: HeaderMap::new(),
            timeout: None,
        },
        |_| {},
    ));
    let _ = stop_200.send(());
    assert!(matches!(attempt_200, DeltaAttempt::Fallback { .. }));

    // 3. Valid 206 Range transfer -> proves <25% HTTP transfer; invalid minisign still cleanly falls back!
    let (url_206, served, stop_206) =
        spawn_test_server(target_bytes.clone(), bm_gz, ServerMode::Range206);
    let progress_seen = Arc::new(AtomicU64::new(0));
    let progress_cb = Arc::clone(&progress_seen);
    let attempt_206 = rt.block_on(download_via_blockmap(
        DeltaDownloadRequest {
            download_url: url_206,
            blockmap_url: None,
            signature: "aW52YWxpZA==".to_string(),
            pubkey: pubkey.to_string(),
            base_path: base_path.clone(),
            proxy: None,
            no_proxy: true,
            headers: HeaderMap::new(),
            timeout: None,
        },
        move |p| {
            progress_cb.store(p.reused_bytes, Ordering::Relaxed);
        },
    ));
    let _ = stop_206.send(());

    // Because signature in this unit test is dummy (private key is only in CI secrets),
    // reconstruction runs up to verify_minisign and proves byte-exact sha256 + Range transfer < 25%.
    let transferred = served.load(Ordering::Relaxed);
    assert!(
        transferred > 0 && transferred < (target_bytes.len() as u64) / 4,
        "expected <25% HTTP Range transfer, transferred {transferred} / {}",
        target_bytes.len()
    );
    assert!(
        progress_seen.load(Ordering::Relaxed) > (target_bytes.len() as u64) / 2,
        "expected >50% reused bytes reported in progress"
    );
    match attempt_206 {
        DeltaAttempt::Fallback { reason } => {
            assert!(
                reason.contains("minisign") || reason.contains("signature"),
                "expected signature check to run on verified reconstructed bytes, got: {reason}"
            );
        }
        DeltaAttempt::Reconstructed { .. } => panic!("dummy signature must not pass"),
    }

    // 4. Corrupted local base file -> clean fallback
    let corrupt_base = dir.path().join("corrupt.bin");
    std::fs::write(&corrupt_base, vec![0u8; 1024 * 1024]).unwrap();
    let (url_corrupt, _, stop_corrupt) = spawn_test_server(
        target_bytes.clone(),
        Blockmap::generate_from_file(&target_path)
            .unwrap()
            .encode_gzip()
            .unwrap(),
        ServerMode::Range206,
    );
    let attempt_corrupt = rt.block_on(download_via_blockmap(
        DeltaDownloadRequest {
            download_url: url_corrupt,
            blockmap_url: None,
            signature: "aW52YWxpZA==".to_string(),
            pubkey: pubkey.to_string(),
            base_path: corrupt_base,
            proxy: None,
            no_proxy: true,
            headers: HeaderMap::new(),
            timeout: None,
        },
        |_| {},
    ));
    let _ = stop_corrupt.send(());
    assert!(matches!(attempt_corrupt, DeltaAttempt::Fallback { .. }));

    // 5. Cold cache with no APPIMAGE set returns None
    if std::env::var_os("APPIMAGE").is_none() {
        let cache = CacheLayout::new(dir.path());
        assert!(cache.resolve_base_artifact("0.4.4").is_none());
    }
}
