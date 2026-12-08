//! In-app auto-updater commands with FastCDC `.blockmap` delta downloads
//! and transparent fallback to official `tauri-plugin-updater` full downloads.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dawnsight_updater::{
    download_via_blockmap, CacheLayout, DeltaAttempt, DeltaDownloadRequest, UpdateAvailableInfo,
    UpdateCheckResult, UpdateInstallOutcome, UpdateTransferMode, UpdaterError, UpdaterEvent,
};
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager};
use tauri_plugin_updater::UpdaterExt;

use crate::state::AppState;

const CHECK_TIMEOUT: Duration = Duration::from_secs(20);
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(80);

pub(crate) fn prune_cache_on_startup(app: AppHandle) {
    let Ok(cache_dir) = app.path().app_cache_dir() else {
        return;
    };
    let current_version = app.package_info().version.to_string();
    CacheLayout::new(cache_dir).prune_stale_entries(&current_version);
}

fn configured_pubkey(app: &AppHandle) -> Option<String> {
    app.config()
        .plugins
        .0
        .get("updater")
        .and_then(|v| v.get("pubkey"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn build_updater(app: &AppHandle) -> Result<tauri_plugin_updater::Updater, UpdaterError> {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut builder = app.updater_builder().timeout(CHECK_TIMEOUT);
    #[cfg(windows)]
    {
        let app_for_exit = app.clone();
        builder = builder.on_before_exit(move || {
            crate::shutdown_backend_for_update(&app_for_exit);
            app_for_exit.cleanup_before_exit();
        });
    }
    #[cfg(not(windows))]
    let _ = app;

    builder
        .build()
        .map_err(|err| map_updater_config_error(&err))
}

fn map_updater_config_error(err: &tauri_plugin_updater::Error) -> UpdaterError {
    let msg = err.to_string();
    tracing::warn!(error = %msg, "updater builder failed");
    if matches!(
        err,
        tauri_plugin_updater::Error::UnsupportedArch | tauri_plugin_updater::Error::UnsupportedOs
    ) {
        return UpdaterError::not_supported(Some(&msg));
    }
    UpdaterError::check_failed(Some(&msg))
}

fn available_info(update: &tauri_plugin_updater::Update) -> UpdateAvailableInfo {
    let pub_date = update
        .raw_json
        .get("pub_date")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned)
        .or_else(|| update.date.map(|d| d.to_string()));
    UpdateAvailableInfo {
        version: update.version.clone(),
        notes: update.body.clone(),
        pub_date,
    }
}

#[tauri::command]
pub async fn updater_check(app: AppHandle) -> Result<UpdateCheckResult, UpdaterError> {
    let current_version = app.package_info().version.to_string();
    let updater = build_updater(&app)?;

    let found = updater.check().await.map_err(|err| {
        let msg = err.to_string();
        tracing::warn!(error = %msg, "updater check failed");
        UpdaterError::check_failed(Some(&msg))
    })?;

    let state = app.try_state::<AppState>();
    let available = match found {
        Some(update) => {
            let info = available_info(&update);
            if let Some(ref st) = state {
                st.set_pending_update(Some(update));
            }
            Some(info)
        }
        None => {
            if let Some(ref st) = state {
                st.set_pending_update(None);
            }
            None
        }
    };

    Ok(UpdateCheckResult {
        current_version,
        available,
    })
}

#[tauri::command]
pub async fn updater_download_and_install(
    app: AppHandle,
    expected_version: Option<String>,
    on_event: Channel<UpdaterEvent>,
) -> Result<UpdateInstallOutcome, UpdaterError> {
    let Some(state) = app.try_state::<AppState>() else {
        return Err(UpdaterError::internal(Some("app state unavailable")));
    };
    let _busy_guard = state
        .try_begin_updater_op()
        .ok_or_else(UpdaterError::busy)?;

    let mut candidate = state.clone_pending_update();
    let needs_refresh = match (&candidate, &expected_version) {
        (None, _) => true,
        (Some(u), Some(exp)) => u.version != *exp,
        (Some(_), None) => false,
    };

    if needs_refresh {
        let updater = build_updater(&app)?;
        candidate = updater.check().await.map_err(|err| {
            let msg = err.to_string();
            tracing::warn!(error = %msg, "updater refresh check failed");
            UpdaterError::check_failed(Some(&msg))
        })?;
        state.set_pending_update(candidate.clone());
    }

    let Some(update) = candidate else {
        return Err(UpdaterError::no_update_available());
    };

    if let Some(ref expected) = expected_version {
        if update.version != *expected {
            return Err(UpdaterError::no_update_available());
        }
    }

    let _ = on_event.send(UpdaterEvent::Planning);

    let cache_layout = app.path().app_cache_dir().ok().map(CacheLayout::new);

    let mut transfer_mode = UpdateTransferMode::Full;
    let mut downloaded_bytes: u64 = 0;
    let mut reused_bytes: u64 = 0;
    let mut total_artifact_bytes: u64 = 0;
    let mut verified_bytes: Option<Vec<u8>> = None;

    if let (Some(ref layout), Some(pubkey)) = (&cache_layout, configured_pubkey(&app)) {
        if let Some(base_path) = layout.resolve_base_artifact(&update.current_version) {
            tracing::info!(
                current_version = %update.current_version,
                target_version = %update.version,
                base_path = %base_path.display(),
                "attempting blockmap incremental update"
            );
            let last_emit = Arc::new(Mutex::new(
                Instant::now()
                    .checked_sub(PROGRESS_EMIT_INTERVAL)
                    .unwrap_or_else(Instant::now),
            ));
            let channel = on_event.clone();
            let attempt = download_via_blockmap(
                DeltaDownloadRequest {
                    download_url: update.download_url.clone(),
                    blockmap_url: None,
                    signature: update.signature.clone(),
                    pubkey,
                    base_path,
                    proxy: update.proxy.clone(),
                    no_proxy: update.no_proxy,
                    headers: update.headers.clone(),
                    timeout: update.timeout,
                },
                move |progress| {
                    let should_emit = match last_emit.lock() {
                        Ok(mut guard) => {
                            if progress.downloaded_bytes == 0
                                || progress.downloaded_bytes >= progress.total_download_bytes
                                || guard.elapsed() >= PROGRESS_EMIT_INTERVAL
                            {
                                *guard = Instant::now();
                                true
                            } else {
                                false
                            }
                        }
                        Err(_) => true,
                    };
                    if should_emit {
                        let _ = channel.send(UpdaterEvent::Downloading {
                            mode: UpdateTransferMode::Delta,
                            downloaded_bytes: progress.downloaded_bytes,
                            total_download_bytes: Some(progress.total_download_bytes),
                            reused_bytes: progress.reused_bytes,
                            total_artifact_bytes: Some(progress.total_artifact_bytes),
                        });
                    }
                },
            )
            .await;

            match attempt {
                DeltaAttempt::Reconstructed {
                    bytes,
                    downloaded_bytes: dl,
                    reused_bytes: reused,
                    total_bytes,
                } => {
                    tracing::info!(
                        version = %update.version,
                        downloaded_bytes = dl,
                        reused_bytes = reused,
                        total_bytes,
                        "incremental update reconstructed and verified"
                    );
                    transfer_mode = UpdateTransferMode::Delta;
                    downloaded_bytes = dl;
                    reused_bytes = reused;
                    total_artifact_bytes = total_bytes;
                    verified_bytes = Some(bytes);
                }
                DeltaAttempt::Fallback { reason } => {
                    tracing::info!(%reason, "falling back to full updater download");
                }
            }
        } else {
            tracing::info!(
                current_version = %update.current_version,
                "no local baseline artifact found; using full updater download"
            );
        }
    }

    let bytes = match verified_bytes {
        Some(bytes) => bytes,
        None => {
            let mut full_downloaded: u64 = 0;
            let mut last_emit = Instant::now()
                .checked_sub(PROGRESS_EMIT_INTERVAL)
                .unwrap_or_else(Instant::now);

            let _ = on_event.send(UpdaterEvent::Downloading {
                mode: UpdateTransferMode::Full,
                downloaded_bytes: 0,
                total_download_bytes: None,
                reused_bytes: 0,
                total_artifact_bytes: None,
            });

            let bytes = update
                .download(
                    |chunk_len, content_len| {
                        full_downloaded = full_downloaded.saturating_add(chunk_len as u64);
                        if last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL
                            || content_len.is_some_and(|total| full_downloaded >= total)
                        {
                            last_emit = Instant::now();
                            let _ = on_event.send(UpdaterEvent::Downloading {
                                mode: UpdateTransferMode::Full,
                                downloaded_bytes: full_downloaded,
                                total_download_bytes: content_len,
                                reused_bytes: 0,
                                total_artifact_bytes: content_len,
                            });
                        }
                    },
                    || {},
                )
                .await
                .map_err(|err| {
                    let msg = err.to_string();
                    tracing::warn!(error = %msg, "full updater download failed");
                    if msg.to_ascii_lowercase().contains("signature") {
                        UpdaterError::verification_failed(Some(&msg))
                    } else {
                        UpdaterError::download_failed(Some(&msg))
                    }
                })?;

            let total_len = bytes.len() as u64;
            let _ = on_event.send(UpdaterEvent::Downloading {
                mode: UpdateTransferMode::Full,
                downloaded_bytes: total_len,
                total_download_bytes: Some(total_len),
                reused_bytes: 0,
                total_artifact_bytes: Some(total_len),
            });
            downloaded_bytes = total_len;
            reused_bytes = 0;
            total_artifact_bytes = total_len;
            bytes
        }
    };

    let _ = on_event.send(UpdaterEvent::Verifying);

    // Best-effort baseline caching for the next incremental update. Never fail an
    // update because of a cache write error.
    if let Some(ref layout) = cache_layout {
        let layout_clone = layout.clone();
        let version_clone = update.version.clone();
        let bytes_for_cache = bytes.clone();
        if let Err(err) = tauri::async_runtime::spawn_blocking(move || {
            if let Err(io_err) =
                layout_clone.store_verified_artifact(&version_clone, &bytes_for_cache)
            {
                tracing::warn!(error = %io_err, "failed to store baseline update artifact cache");
            }
        })
        .await
        {
            tracing::warn!(error = %err, "baseline cache task join failed");
        }
    }

    let _ = on_event.send(UpdaterEvent::Installing);
    let version = update.version.clone();
    let install_result = tauri::async_runtime::spawn_blocking(move || update.install(bytes))
        .await
        .map_err(|err| UpdaterError::install_failed(Some(&format!("install task join: {err}"))))?;

    install_result.map_err(|err| {
        let msg = err.to_string();
        tracing::warn!(error = %msg, "updater install failed");
        UpdaterError::install_failed(Some(&msg))
    })?;

    // On Windows, `update.install` invokes `on_before_exit` and terminates the
    // process after launching the NSIS installer. Reaching this line means we
    // are on macOS / Linux (or a non-exiting installer) and need a restart.
    state.set_installed_update_version(Some(version.clone()));
    state.set_pending_update(None);
    let _ = on_event.send(UpdaterEvent::ReadyToRestart {
        version: version.clone(),
    });

    Ok(UpdateInstallOutcome {
        version,
        transfer_mode,
        downloaded_bytes,
        reused_bytes,
        total_artifact_bytes,
        needs_restart: true,
    })
}

#[tauri::command]
pub async fn updater_restart(app: AppHandle) -> Result<(), UpdaterError> {
    let Some(state) = app.try_state::<AppState>() else {
        return Err(UpdaterError::internal(Some("app state unavailable")));
    };
    if let Some(installed) = state.installed_update_version() {
        tracing::info!(version = %installed, "restarting to apply installed update");
    }
    let app_for_shutdown = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::shutdown_backend_for_update(&app_for_shutdown);
    })
    .await
    .map_err(|err| UpdaterError::internal(Some(&format!("shutdown task join: {err}"))))?;

    app.restart();
}
