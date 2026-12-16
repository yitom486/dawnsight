//! LibMpvPlayer — the only module that talks to libmpv.

pub(crate) mod episode;
use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use libmpv2::events::Event;
use libmpv2::Mpv;

use crate::error::{PlayerError, PlayerErrorCode};

pub struct LibMpvPlayer {
    mpv: Mpv,
    loaded: AtomicBool,
}

/// Network auth for remote CDN / page URLs (YouTube etc.). Never log cookie contents.
#[derive(Debug, Clone, Default)]
pub struct NetworkPlaybackOpts {
    pub referrer: Option<String>,
    pub cookies_file: Option<String>,
    /// Full path to yt-dlp.exe — when set, `path` should be the **page** URL.
    pub ytdl_cli: Option<String>,
    /// e.g. `18` or `137+bestaudio/best`
    pub ytdl_format: Option<String>,
    /// JS runtime name for the ytdl hook (`js-runtimes=`); injected by app.
    pub js_runtime: Option<String>,
}

impl LibMpvPlayer {
    /// Headless init for unit tests (`vo=null`).
    pub fn initialize() -> Result<Self, PlayerError> {
        tracing::info!("libmpv initializing (null vo)");
        let mpv = Mpv::with_initializer(|init| {
            init.set_option("vo", "null")?;
            init.set_option("keep-open", "yes")?;
            init.set_option("idle", "yes")?;
            init.set_option("terminal", "no")?;
            Ok(())
        })
        .map_err(map_init_error)?;
        enable_diagnostic_events(&mpv);
        log_version(&mpv);
        let player = Self {
            mpv,
            loaded: AtomicBool::new(false),
        };
        // Windowed default: lift subtitles above the HTML PlayerBar.
        if let Err(error) = player.apply_subtitle_margin(false) {
            tracing::warn!(%error, "apply windowed sub-margin-y failed");
        }
        Ok(player)
    }

    /// Embed into a native HWND via `wid` (Windows Phase 1 surface).
    /// Custom skin: stock OSC is off (`osc=no`, avoids a double layer) and
    /// `native/osc/dawnsight-osc.lua` is loaded via `scripts=<absolute path>`.
    /// `script_path` is resolved by the app (exe-dir/resource candidates);
    /// when `None`, fall back to the executable's own directory (dev runs).
    /// A missing skin only warns — playback still works without the skin.
    pub fn initialize_with_wid(wid: i64, script_path: Option<&str>) -> Result<Self, PlayerError> {
        tracing::info!(wid, "libmpv initializing with wid");
        let script = resolve_dawnsight_osc_script(script_path);
        let mpv = Mpv::with_initializer(|init| {
            init.set_option("wid", wid)?;
            #[cfg(test)]
            if std::env::var_os("DAWNSIGHT_REPLAY_EPISODES").is_some() {
                init.set_option("ao", "null")?;
            }
            // The Linux surface is an XID, including under XWayland. Auto
            // probing can pick a separate Wayland window or re-enter X11
            // after a failed Vulkan probe (libmpv 0.41 vo_x11_init abort).
            #[cfg(target_os = "linux")]
            init.set_option("gpu-context", "x11egl")?;
            init.set_option("idle", "yes")?;
            init.set_option("terminal", "no")?;
            init.set_option("keep-open", "yes")?;
            // Prefer hardware decode; mpv falls back to software if needed.
            init.set_option("hwdec", "auto")?;
            init.set_option("sub-visibility", "yes")?;
            // Custom skin replaces the stock OSC (avoids a double layer).
            init.set_option("osc", "no")?;
            if let Some(path) = script.as_deref() {
                init.set_option("scripts", path)?;
            }
            Ok(())
        })
        .map_err(map_init_error)?;
        enable_diagnostic_events(&mpv);
        log_version(&mpv);
        // Single/double-click arbitration and all native input forwarding are
        // owned by the Win32 surface. The OSC receives explicit script
        // messages, so the frontend never needs to know about mpv details.
        let player = Self {
            mpv,
            loaded: AtomicBool::new(false),
        };
        // Windowed default: lift subtitles above the HTML PlayerBar.
        if let Err(error) = player.apply_subtitle_margin(false) {
            tracing::warn!(%error, "apply windowed sub-margin-y failed");
        }
        Ok(player)
    }

    pub fn open(&self, path: &str) -> Result<(), PlayerError> {
        self.open_media(path, None, NetworkPlaybackOpts::default())
    }

    /// Load a media URL/path, optionally attaching a separate audio stream (DASH pair).
    pub fn open_media(
        &self,
        path: &str,
        audio_url: Option<&str>,
        network: NetworkPlaybackOpts,
    ) -> Result<(), PlayerError> {
        self.apply_network_opts(&network)?;
        tracing::info!(
            has_audio_url = audio_url.is_some(),
            has_ytdl = network.ytdl_cli.is_some(),
            has_cookies_file = network.cookies_file.is_some(),
            has_referrer = network.referrer.is_some(),
            "libmpv loadfile"
        );
        self.mpv
            .command("loadfile", &[path, "replace"])
            .map_err(map_load_error)?;
        if let Some(audio) = audio_url {
            if let Err(error) = self.mpv.command("audio-add", &[audio, "select"]) {
                tracing::warn!(%error, "audio-add failed; continuing with video-only");
            }
        }
        self.mpv
            .set_property("pause", false)
            .map_err(map_playback_error)?;
        Ok(())
    }

    fn apply_network_opts(&self, network: &NetworkPlaybackOpts) -> Result<(), PlayerError> {
        const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
        if let Err(error) = self.mpv.set_property("user-agent", UA) {
            tracing::warn!(%error, "set user-agent failed");
        }
        if let Some(referrer) = network
            .referrer
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            self.mpv
                .set_property("referrer", referrer)
                .map_err(|error| map_network_property_error("referrer", error))?;
        }

        let cookies = network
            .cookies_file
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if let Some(cli) = network
            .ytdl_cli
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            // Prefer yt-dlp hook for page URLs: it applies cookies/PO token; bare CDN often 403s.
            self.mpv
                .set_property("ytdl", "yes")
                .map_err(|error| map_network_property_error("ytdl", error))?;
            // The executable path belongs to the ytdl_hook script. `ytdl-path`
            // is not an mpv property and returns MPV_ERROR_PROPERTY_NOT_FOUND.
            let normalized_cli = cli.replace('\\', "/").replace(',', "\\,");
            let script_opts = format!("ytdl_hook-ytdl_path={normalized_cli}");
            self.mpv
                .set_property("script-opts", script_opts.as_str())
                .map_err(|error| map_network_property_error("script-opts", error))?;
            if let Some(fmt) = network
                .ytdl_format
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                self.mpv
                    .set_property("ytdl-format", fmt)
                    .map_err(|error| map_network_property_error("ytdl-format", error))?;
            }
            let mut raw_opts = Vec::new();
            if let Some(cookies_path) = cookies {
                // ytdl-raw-options is key=value; normalize slashes for Windows paths.
                let normalized = cookies_path.replace('\\', "/");
                raw_opts.push(format!("cookies={normalized}"));
            }
            if let Some(js_runtime) = network.js_runtime.as_deref() {
                raw_opts.push(format!("js-runtimes={js_runtime}"));
            }
            if !raw_opts.is_empty() {
                let raw = raw_opts.join(",");
                if let Err(error) = self.mpv.set_property("ytdl-raw-options", raw.as_str()) {
                    tracing::warn!(%error, "set ytdl-raw-options failed");
                }
            }
            tracing::info!(
                format = network.ytdl_format.as_deref().unwrap_or(""),
                has_cookies = cookies.is_some(),
                "libmpv ytdl hook configured for remote page"
            );
        } else {
            let _ = self.mpv.set_property("ytdl", "no");
            if let Some(cookies_path) = cookies {
                self.mpv
                    .set_property("cookies", "yes")
                    .map_err(|error| map_network_property_error("cookies", error))?;
                self.mpv
                    .set_property("cookies-file", cookies_path)
                    .map_err(|error| map_network_property_error("cookies-file", error))?;
                tracing::info!("libmpv cookies-file configured for remote stream");
            } else {
                let _ = self.mpv.set_property("cookies", "no");
            }
        }
        Ok(())
    }

    pub fn play(&self) -> Result<(), PlayerError> {
        self.mpv
            .set_property("pause", false)
            .map_err(map_playback_error)
    }

    pub fn pause(&self) -> Result<(), PlayerError> {
        self.mpv
            .set_property("pause", true)
            .map_err(map_playback_error)
    }

    pub fn stop(&self) -> Result<(), PlayerError> {
        self.mpv.command("stop", &[]).map_err(map_playback_error)
    }

    /// Wait for the video output thread before GTK can destroy its X11 parent.
    #[cfg(target_os = "linux")]
    pub(crate) fn terminate(self) {
        // SAFETY: shutdown consumes the only player under the service lock.
        // No wakeup callbacks are registered. mpv_terminate_destroy frees the
        // handle itself, so Mpv::drop must not also call mpv_destroy on it.
        let mpv = std::mem::ManuallyDrop::new(self.mpv);
        unsafe { libmpv2_sys::mpv_terminate_destroy(mpv.ctx.as_ptr()) };
    }

    pub fn quit(&self) {
        let _ = self.mpv.command("quit", &[]);
    }

    pub(crate) fn seek_exact_ms(&self, position_ms: u64) -> Result<(), PlayerError> {
        let seconds = position_ms as f64 / 1000.0;
        self.mpv
            .command("seek", &[&seconds.to_string(), "absolute+exact"])
            .map_err(map_playback_error)
    }

    pub(crate) fn waiting(&self) -> Result<bool, PlayerError> {
        let seeking: bool = self
            .mpv
            .get_property("seeking")
            .map_err(map_playback_error)?;
        let buffering: bool = self
            .mpv
            .get_property("paused-for-cache")
            .map_err(map_playback_error)?;
        Ok(seeking || buffering)
    }

    pub(crate) fn playback_rate(&self) -> Result<f64, PlayerError> {
        self.mpv.get_property("speed").map_err(map_playback_error)
    }

    pub(crate) fn paused(&self) -> Result<bool, PlayerError> {
        self.mpv.get_property("pause").map_err(map_playback_error)
    }

    pub fn seek_ms(&self, position_ms: u64) -> Result<(), PlayerError> {
        let seconds = position_ms as f64 / 1000.0;
        self.mpv
            .command("seek", &[&seconds.to_string(), "absolute"])
            .map_err(map_playback_error)
    }

    pub fn set_volume(&self, volume: f64) -> Result<(), PlayerError> {
        // mpv accepts 0–100+ soft volume; prefer f64, fall back to int property.
        match self.mpv.set_property("volume", volume) {
            Ok(()) => Ok(()),
            Err(first) => {
                tracing::warn!(%first, volume, "set volume f64 failed; retry as i64");
                self.mpv
                    .set_property("volume", volume.round() as i64)
                    .map_err(map_playback_error)
            }
        }
    }

    pub fn set_rate(&self, rate: f64) -> Result<(), PlayerError> {
        self.mpv
            .set_property("speed", rate)
            .map_err(map_playback_error)
    }

    /// Send one explicit native-surface event to the custom OSC script.
    /// The Win32 surface is the sole input owner; no mpv keymap is involved.
    pub fn forward_surface_event(&self, phase: &str, x: i32, y: i32) -> Result<(), PlayerError> {
        let x_text = x.to_string();
        let y_text = y.to_string();
        let args = surface_mouse_message_args(phase, &x_text, &y_text);
        // Use the broadcast form deliberately. The OSC script is the only
        // bundled script registering this private message name, while the
        // targeted form can silently drop the event if mpv normalizes or
        // disambiguates the script client name differently across builds.
        self.mpv
            .command("script-message", &args)
            .map_err(map_playback_error)
    }

    /// Tell the custom OSC whether the app is in cinema fullscreen mode.
    /// Windowed mode owns its controls in the HTML PlayerBar, so the native
    /// OSC stays hidden there. Also lifts/restores `sub-margin-y` so windowed
    /// subtitles clear the HTML bar while fullscreen restores cinema default.
    pub fn set_surface_mode(&self, fullscreen: bool) -> Result<(), PlayerError> {
        let mode = if fullscreen { "fullscreen" } else { "windowed" };
        self.mpv
            .command("script-message", &[DAWNSIGHT_OSC_MODE_MESSAGE, mode])
            .map_err(map_playback_error)?;
        if let Err(error) = self.apply_subtitle_margin(fullscreen) {
            tracing::warn!(%error, fullscreen, "apply sub-margin-y after mode change failed");
        }
        Ok(())
    }

    /// Lift subtitles above the windowed HTML bar, restore cinema default in
    /// fullscreen. Best-effort is handled by callers; this returns the mpv
    /// error so bounds/mode paths can warn without failing the command.
    pub fn apply_subtitle_margin(&self, fullscreen: bool) -> Result<(), PlayerError> {
        let margin = subtitle_margin_y(fullscreen);
        self.mpv
            .set_property("sub-margin-y", margin)
            .map_err(map_playback_error)?;
        tracing::info!(margin, fullscreen, "sub-margin-y applied");
        Ok(())
    }

    pub fn duration_ms(&self) -> Result<u64, PlayerError> {
        let duration: f64 = self
            .mpv
            .get_property("duration")
            .map_err(map_playback_error)?;
        Ok((duration.max(0.0) * 1000.0) as u64)
    }

    pub fn position_ms(&self) -> Result<u64, PlayerError> {
        let position: f64 = self
            .mpv
            .get_property("time-pos")
            .map_err(map_playback_error)?;
        Ok((position.max(0.0) * 1000.0) as u64)
    }

    pub fn eof_reached(&self) -> Result<bool, PlayerError> {
        self.mpv
            .get_property("eof-reached")
            .map_err(map_playback_error)
    }

    /// Best-effort hardware decode for headless baselines (`initialize()` leaves
    /// mpv default `hwdec=no`; product uses `hwdec=auto` with a wid).
    pub fn enable_hwdec(&self) -> Result<(), PlayerError> {
        self.mpv
            .set_property("hwdec", "auto")
            .map_err(map_playback_error)
    }

    /// Read-only counters for baselines/diagnostics. Missing values are `None`/zero.
    pub fn hwdec_current(&self) -> Option<String> {
        self.mpv.get_property("hwdec-current").ok()
    }

    pub fn frame_drop_counts(&self) -> (i64, i64) {
        let decoder = self
            .mpv
            .get_property("decoder-frame-drop-count")
            .unwrap_or(0);
        let vo = self.mpv.get_property("frame-drop-count").unwrap_or(0);
        (decoder, vo)
    }

    pub fn avsync_last(&self) -> Option<f64> {
        self.mpv.get_property("avsync").ok()
    }

    /// Drain diagnostics. Return true when playback continuity is uncertain.
    /// `loadfile` only confirms that the command was accepted; remote extractor and
    /// network failures arrive later through this queue.
    pub fn drain_diagnostic_events(&self) -> bool {
        let mut interrupted = false;
        const MAX_EVENTS_PER_TICK: usize = 256;

        for _ in 0..MAX_EVENTS_PER_TICK {
            let Some(event) = self.mpv.wait_event(0.0) else {
                return interrupted;
            };
            if matches!(
                event,
                Ok(Event::StartFile
                    | Event::FileLoaded
                    | Event::Seek
                    | Event::PlaybackRestart
                    | Event::EndFile(_)
                    | Event::QueueOverflow)
                    | Err(_)
            ) {
                interrupted = true;
            }
            match event {
                Ok(Event::StartFile) => {
                    self.loaded.store(false, Ordering::Relaxed);
                    tracing::info!("libmpv start-file");
                }
                Ok(Event::FileLoaded) => {
                    self.loaded.store(true, Ordering::Relaxed);
                    tracing::info!("libmpv file-loaded");
                }
                Ok(Event::PlaybackRestart) => tracing::info!("libmpv playback-restart"),
                Ok(Event::EndFile(reason)) => {
                    tracing::warn!(?reason, "libmpv end-file");
                }
                Ok(Event::LogMessage {
                    prefix,
                    level,
                    text,
                    ..
                }) => {
                    let text = sanitize_mpv_log(text);
                    match level {
                        "fatal" | "error" | "warn" => {
                            tracing::warn!(target: "dawnsight::mpv", prefix, level, message = %text);
                        }
                        _ => {
                            tracing::info!(target: "dawnsight::mpv", prefix, level, message = %text);
                        }
                    }
                }
                Ok(Event::QueueOverflow) => {
                    tracing::warn!("libmpv event queue overflow");
                }
                Ok(_) => {}
                Err(error) => {
                    // libmpv2 reports an END_FILE error here before exposing its reason.
                    tracing::error!(%error, "libmpv asynchronous event failed");
                }
            }
        }

        tracing::warn!(
            limit = MAX_EVENTS_PER_TICK,
            "libmpv event drain limit reached"
        );
        true
    }

    /// Select embedded subtitle by FFmpeg/ffprobe stream index.
    pub fn set_embedded_subtitle(&self, ff_stream_index: i64) -> Result<(), PlayerError> {
        tracing::info!(ff_stream_index, "set embedded subtitle");
        set_sub_visibility(&self.mpv, true)?;

        if let Some(sid) = find_sid_by_ff_index(&self.mpv, ff_stream_index)? {
            tracing::info!(sid, ff_stream_index, "matched mpv sid via track-list");
            return self
                .mpv
                .set_property("sid", sid)
                .map_err(map_playback_error);
        }

        // Fallback: Nth subtitle track (0-based among sub tracks → mpv sid).
        if let Some(sid) = find_sid_by_subtitle_ordinal(&self.mpv, ff_stream_index)? {
            tracing::info!(
                sid,
                ff_stream_index,
                "matched mpv sid via subtitle ordinal fallback"
            );
            return self
                .mpv
                .set_property("sid", sid)
                .map_err(map_playback_error);
        }

        Err(PlayerError::playback(Some(&format!(
            "no matching subtitle track (ff-index {ff_stream_index})"
        ))))
    }

    /// Load and select an external subtitle file.
    pub fn set_external_subtitle(&self, path: &str) -> Result<(), PlayerError> {
        tracing::info!("set external subtitle (sub-add)");
        set_sub_visibility(&self.mpv, true)?;
        self.mpv
            .command("sub-add", &[path, "select"])
            .map_err(map_playback_error)?;
        Ok(())
    }

    pub fn clear_subtitle(&self) -> Result<(), PlayerError> {
        tracing::info!("clear subtitle");
        set_sub_visibility(&self.mpv, false)?;
        self.mpv
            .set_property("sid", "no")
            .map_err(map_playback_error)?;
        Ok(())
    }

    /// Select embedded audio by FFmpeg/ffprobe stream index.
    pub fn set_embedded_audio(&self, ff_stream_index: i64) -> Result<(), PlayerError> {
        tracing::info!(ff_stream_index, "set embedded audio");
        if let Some(aid) = find_aid_by_ff_index(&self.mpv, ff_stream_index)? {
            tracing::info!(aid, ff_stream_index, "matched mpv aid via track-list");
            return self
                .mpv
                .set_property("aid", aid)
                .map_err(map_playback_error);
        }
        if let Some(aid) = find_aid_by_audio_ordinal(&self.mpv, ff_stream_index)? {
            tracing::info!(
                aid,
                ff_stream_index,
                "matched mpv aid via audio ordinal fallback"
            );
            return self
                .mpv
                .set_property("aid", aid)
                .map_err(map_playback_error);
        }
        Err(PlayerError::playback(Some(&format!(
            "no matching audio track (ff-index {ff_stream_index})"
        ))))
    }
}

fn enable_diagnostic_events(mpv: &Mpv) {
    // libmpv2 exposes LogMessage events but not mpv_request_log_messages(), so
    // request them through the matching sys crate. The Mpv context is public.
    let Ok(level) = CString::new("info") else {
        tracing::warn!("failed to construct libmpv log level");
        return;
    };
    let result = unsafe { libmpv2_sys::mpv_request_log_messages(mpv.ctx.as_ptr(), level.as_ptr()) };
    if result < 0 {
        tracing::warn!(result, "failed to enable libmpv diagnostic messages");
    } else {
        tracing::info!(level = "info", "libmpv diagnostic messages enabled");
    }
}

/// Avoid persisting signed CDN URLs/tokens emitted by ffmpeg/mpv/ytdl_hook.
fn sanitize_mpv_log(message: &str) -> String {
    message
        .split_whitespace()
        .map(|part| {
            let trimmed = part.trim_start_matches(['(', '[', '{', '\'', '"']);
            if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                "<url-redacted>"
            } else {
                part
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_string()
}

#[cfg(not(target_os = "linux"))]
impl Drop for LibMpvPlayer {
    fn drop(&mut self) {
        tracing::info!("libmpv shutting down");
    }
}

/// File name of the custom OSC Lua skin. The app build script stages the
/// tracked source (`native/osc/dawnsight-osc.lua`) next to the executable, so
/// only this name is needed to reassemble the absolute path at runtime.
const DAWNSIGHT_OSC_SCRIPT_NAME: &str = "dawnsight-osc.lua";
const DAWNSIGHT_OSC_SCRIPT_MESSAGE: &str = "dawnsight-surface-mouse";
const DAWNSIGHT_OSC_MODE_MESSAGE: &str = "dawnsight-surface-mode";

/// Windowed HTML PlayerBar reserve: lift subtitles above the bar so the last
/// line is never covered. Keep in sync with `OSC_DEMO_BAR_HEIGHT_PX` (56px)
/// plus the hint line in `PlayerBar.tsx`.
pub const WINDOWED_SUB_MARGIN_Y: i64 = 64;
/// Fullscreen cinema restores mpv default breathing room.
pub const FULLSCREEN_SUB_MARGIN_Y: i64 = 22;

/// Map surface mode to the mpv `sub-margin-y` value. Pure for unit tests.
pub fn subtitle_margin_y(fullscreen: bool) -> i64 {
    if fullscreen {
        FULLSCREEN_SUB_MARGIN_Y
    } else {
        WINDOWED_SUB_MARGIN_Y
    }
}

fn surface_mouse_message_args<'a>(phase: &'a str, x: &'a str, y: &'a str) -> [&'a str; 4] {
    [DAWNSIGHT_OSC_SCRIPT_MESSAGE, phase, x, y]
}

/// Strip Windows verbatim (`\\?\`) prefix for mpv option parsing.
/// `\\?\UNC\server\share\...` maps back to `\\server\share\...`;
/// other inputs pass through unchanged. String-prefix only, no FS access.
fn mpv_path_string(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        return rest.to_owned();
    }
    raw.into_owned()
}

/// Resolve the custom OSC script to an absolute path for `scripts=<abs path>`.
/// `explicit` (assembled by the app from exe-dir/resource candidates) wins;
/// otherwise fall back to the executable's own directory, which covers dev
/// runs where the build script staged the skin next to the binary.
/// Paths are used as-is (no canonicalization: Windows `\\?\` prefixes would
/// only confuse mpv). Missing files only warn — never fail init.
fn resolve_dawnsight_osc_script(explicit: Option<&str>) -> Option<String> {
    if let Some(path) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        let candidate = PathBuf::from(path);
        if candidate.is_file() {
            tracing::info!("custom OSC script resolved");
            let mpv_path = mpv_path_string(&candidate);
            tracing::debug!(mpv_path, "demo diagnosis: OSC script path for mpv");
            return Some(mpv_path);
        }
        tracing::warn!("custom OSC script missing; continuing without skin");
        return None;
    }
    exe_sibling_script().map(|path| {
        let mpv_path = mpv_path_string(&path);
        tracing::debug!(mpv_path, "demo diagnosis: OSC script path for mpv");
        mpv_path
    })
}

fn exe_sibling_script() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let candidate = exe.parent()?.join(DAWNSIGHT_OSC_SCRIPT_NAME);
    if candidate.is_file() {
        tracing::info!("custom OSC script resolved");
        return Some(candidate);
    }
    tracing::warn!("custom OSC script missing; continuing without skin");
    None
}

fn set_sub_visibility(mpv: &Mpv, visible: bool) -> Result<(), PlayerError> {
    let value = if visible { "yes" } else { "no" };
    mpv.set_property("sub-visibility", value)
        .map_err(map_playback_error)
}

fn track_list_count(mpv: &Mpv) -> Result<i64, PlayerError> {
    mpv.get_property("track-list/count")
        .map_err(map_playback_error)
}

fn find_sid_by_ff_index(mpv: &Mpv, ff_stream_index: i64) -> Result<Option<i64>, PlayerError> {
    find_track_id_by_ff_index(mpv, "sub", ff_stream_index)
}

fn find_aid_by_ff_index(mpv: &Mpv, ff_stream_index: i64) -> Result<Option<i64>, PlayerError> {
    find_track_id_by_ff_index(mpv, "audio", ff_stream_index)
}

fn find_track_id_by_ff_index(
    mpv: &Mpv,
    track_type: &str,
    ff_stream_index: i64,
) -> Result<Option<i64>, PlayerError> {
    let count = track_list_count(mpv)?;
    for i in 0..count {
        let typ: String = mpv
            .get_property(&format!("track-list/{i}/type"))
            .map_err(map_playback_error)?;
        if typ != track_type {
            continue;
        }
        let ff_index: i64 = mpv
            .get_property(&format!("track-list/{i}/ff-index"))
            .map_err(map_playback_error)?;
        if ff_index == ff_stream_index {
            let id: i64 = mpv
                .get_property(&format!("track-list/{i}/id"))
                .map_err(map_playback_error)?;
            return Ok(Some(id));
        }
    }
    Ok(None)
}

fn find_aid_by_audio_ordinal(mpv: &Mpv, ff_stream_index: i64) -> Result<Option<i64>, PlayerError> {
    let count = track_list_count(mpv)?;
    let mut aids: Vec<i64> = Vec::new();
    for i in 0..count {
        let typ: String = match mpv.get_property(&format!("track-list/{i}/type")) {
            Ok(value) => value,
            Err(_) => continue,
        };
        if typ != "audio" {
            continue;
        }
        let id: i64 = match mpv.get_property(&format!("track-list/{i}/id")) {
            Ok(value) => value,
            Err(_) => continue,
        };
        aids.push(id);
    }
    if aids.is_empty() {
        return Ok(None);
    }
    if ff_stream_index >= 1 {
        let idx = (ff_stream_index as usize).saturating_sub(1);
        if let Some(aid) = aids.get(idx) {
            return Ok(Some(*aid));
        }
        if aids.contains(&ff_stream_index) {
            return Ok(Some(ff_stream_index));
        }
    }
    Ok(aids.first().copied())
}

fn find_sid_by_subtitle_ordinal(
    mpv: &Mpv,
    ff_stream_index: i64,
) -> Result<Option<i64>, PlayerError> {
    let count = track_list_count(mpv)?;
    let mut sub_sids: Vec<i64> = Vec::new();
    for i in 0..count {
        let typ: String = match mpv.get_property(&format!("track-list/{i}/type")) {
            Ok(value) => value,
            Err(_) => continue,
        };
        if typ != "sub" {
            continue;
        }
        let sid: i64 = match mpv.get_property(&format!("track-list/{i}/id")) {
            Ok(value) => value,
            Err(_) => continue,
        };
        sub_sids.push(sid);
    }
    if sub_sids.is_empty() {
        return Ok(None);
    }
    // If caller passed a 1-based subtitle ordinal (or mpv sid), try it.
    if ff_stream_index >= 1 {
        let idx = (ff_stream_index as usize).saturating_sub(1);
        if let Some(sid) = sub_sids.get(idx) {
            return Ok(Some(*sid));
        }
        if sub_sids.contains(&ff_stream_index) {
            return Ok(Some(ff_stream_index));
        }
    }
    // Last resort: first subtitle track.
    Ok(sub_sids.first().copied())
}

fn log_version(mpv: &Mpv) {
    match mpv.get_property::<String>("mpv-version") {
        Ok(version) => tracing::info!(%version, "libmpv initialized"),
        Err(error) => tracing::info!(%error, "libmpv initialized"),
    }
}

fn mpv_error_string_text(code: libmpv2::MpvError) -> String {
    unsafe {
        let ptr = libmpv2_sys::mpv_error_string(code);
        if ptr.is_null() {
            return "unknown error".to_owned();
        }
        std::ffi::CStr::from_ptr(ptr).to_string_lossy().into_owned()
    }
}

fn describe_init_error(error: &libmpv2::Error) -> String {
    match error {
        libmpv2::Error::Raw(code) => {
            format!(
                "{} (mpv_error_string({}): {})",
                error,
                code,
                mpv_error_string_text(*code)
            )
        }
        _ => error.to_string(),
    }
}

fn map_init_error(error: libmpv2::Error) -> PlayerError {
    let details = describe_init_error(&error);
    tracing::error!(details = %details, "libmpv init failed");
    PlayerError::initialization(Some(&details))
}

fn map_load_error(error: libmpv2::Error) -> PlayerError {
    let details = error.to_string();
    let lower = details.to_ascii_lowercase();
    if lower.contains("unsupported")
        || lower.contains("codec")
        || lower.contains("no demuxer")
        || lower.contains("unrecognized")
    {
        return PlayerError::unsupported(Some(&details));
    }
    PlayerError::load(Some(&details))
}

fn map_playback_error(error: libmpv2::Error) -> PlayerError {
    let details = error.to_string();
    let lower = details.to_ascii_lowercase();
    let message = if lower.contains("seek") {
        "跳转失败，请稍后再试"
    } else if lower.contains("property") {
        "播放属性设置失败"
    } else {
        "播放操作失败，请重试"
    };
    PlayerError::new(PlayerErrorCode::PlaybackError, message, Some(details))
}

fn map_network_property_error(property: &str, error: libmpv2::Error) -> PlayerError {
    tracing::warn!(property, %error, "failed to configure libmpv network property");
    PlayerError::playback(Some(&format!(
        "set libmpv network property {property}: {error}"
    )))
}

#[cfg(test)]
mod tests {
    #[test]
    fn initialize_and_shutdown() {
        let player = super::LibMpvPlayer::initialize().expect("libmpv should initialize");
        drop(player);
    }

    #[test]
    fn map_playback_error_is_chinese() {
        // Construct via Display-like string path used in production mapping.
        let err = super::map_playback_error(libmpv2::Error::Raw(1));
        assert!(
            err.message
                .chars()
                .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
            "message should be Chinese: {}",
            err.message
        );
        assert!(err.details.is_some());
    }

    #[test]
    fn ytdl_runtime_options_are_accepted() {
        let player = super::LibMpvPlayer::initialize().expect("libmpv should initialize");
        player
            .apply_network_opts(&super::NetworkPlaybackOpts {
                ytdl_cli: Some("C:/diagnostic/yt-dlp.exe".into()),
                ytdl_format: Some("18".into()),
                ..Default::default()
            })
            .expect("libmpv should accept ytdl runtime options");
    }

    #[test]
    fn diagnostic_log_redacts_signed_urls() {
        let message =
            "Failed to open https://googlevideo.example/videoplayback?sig=secret (HTTP 403)";
        let clean = super::sanitize_mpv_log(message);
        assert_eq!(clean, "Failed to open <url-redacted> (HTTP 403)");
        assert!(!clean.contains("secret"));
    }

    #[test]
    fn mpv_path_string_strips_verbatim_prefix() {
        use std::path::PathBuf;
        assert_eq!(
            super::mpv_path_string(&PathBuf::from(r"\\?\D:\project\dawnsight-osc.lua")),
            r"D:\project\dawnsight-osc.lua"
        );
        assert_eq!(
            super::mpv_path_string(&PathBuf::from(r"D:\project\dawnsight-osc.lua")),
            r"D:\project\dawnsight-osc.lua"
        );
        assert_eq!(
            super::mpv_path_string(&PathBuf::from(r"\\?\UNC\server\share\dawnsight-osc.lua")),
            r"\\server\share\dawnsight-osc.lua"
        );
    }

    #[test]
    fn surface_mouse_protocol_uses_private_message_name() {
        let args = super::surface_mouse_message_args("drag", "12", "34");
        assert_eq!(args, ["dawnsight-surface-mouse", "drag", "12", "34"]);
    }

    #[test]
    fn subtitle_margin_mapping_lifts_windowed_and_restores_fullscreen() {
        assert_eq!(
            super::subtitle_margin_y(false),
            super::WINDOWED_SUB_MARGIN_Y
        );
        assert_eq!(
            super::subtitle_margin_y(true),
            super::FULLSCREEN_SUB_MARGIN_Y
        );
        assert!(
            super::subtitle_margin_y(false) > super::subtitle_margin_y(true),
            "windowed must lift above the HTML bar"
        );
    }

    #[test]
    fn subtitle_margin_y_is_applied_to_mpv() {
        let player = super::LibMpvPlayer::initialize().expect("libmpv should initialize");
        player
            .apply_subtitle_margin(false)
            .expect("windowed margin should apply");
        let windowed: i64 = player
            .mpv
            .get_property("sub-margin-y")
            .expect("sub-margin-y should be readable");
        assert_eq!(windowed, super::WINDOWED_SUB_MARGIN_Y);

        player
            .apply_subtitle_margin(true)
            .expect("fullscreen margin should apply");
        let fullscreen: i64 = player
            .mpv
            .get_property("sub-margin-y")
            .expect("sub-margin-y should be readable");
        assert_eq!(fullscreen, super::FULLSCREEN_SUB_MARGIN_Y);
    }
}
