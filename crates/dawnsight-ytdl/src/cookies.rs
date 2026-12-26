//! Optional login cookies for online resolve. Preference only — never log cookie bodies.
//!
//! Multi-account on desktop browsers = **profiles** (Chrome/Edge Person 1/2…),
//! not accounts inside one profile. yt-dlp: `--cookies-from-browser chrome:Profile 1`.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

use serde::{Deserialize, Serialize};

use crate::error::YtdlError;
use crate::paths;
use dawnsight_media::process::command;

/// Tiny public clip used only to verify cookie DB decrypt + network auth path.
const COOKIE_TEST_URL: &str = "https://www.youtube.com/watch?v=jNQXAC9IVRw";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum CookieMode {
    #[default]
    None,
    Browser,
    File,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum CookieBrowser {
    #[default]
    Chrome,
    Edge,
    Firefox,
}

impl CookieBrowser {
    pub fn as_yt_dlp(self) -> &'static str {
        match self {
            Self::Chrome => "chrome",
            Self::Edge => "edge",
            Self::Firefox => "firefox",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Chrome => "Chrome",
            Self::Edge => "Edge",
            Self::Firefox => "Firefox",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CookieSettings {
    pub mode: CookieMode,
    #[serde(default)]
    pub browser: CookieBrowser,
    /// Chrome/Edge folder name (`Default`, `Profile 1`) or Firefox profile name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser_profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YtdlCookieStatus {
    pub mode: CookieMode,
    pub browser: CookieBrowser,
    pub browser_profile: Option<String>,
    pub file_path: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YtdlCookieConfigInput {
    pub mode: CookieMode,
    pub browser: Option<CookieBrowser>,
    pub browser_profile: Option<String>,
    pub file_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserProfileOption {
    /// Value passed to yt-dlp after `browser:` (e.g. `Default`, `Profile 1`).
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YtdlCookieTestResult {
    pub ok: bool,
    pub message: String,
}

fn settings_path() -> PathBuf {
    paths::install_root().join("cookies.json")
}

pub fn status() -> YtdlCookieStatus {
    let settings = load();
    let message = match settings.mode {
        CookieMode::None => "未使用登录态（公开视频通常可播）".into(),
        CookieMode::Browser => {
            let profile = settings
                .browser_profile
                .as_deref()
                .filter(|p| !p.is_empty())
                .unwrap_or("默认配置档案");
            format!(
                "解析时从 {}「{}」读取登录态（请先关闭该浏览器；仅本机，不进 AI）",
                settings.browser.label(),
                profile
            )
        }
        CookieMode::File => match settings.file_path.as_deref() {
            Some(path) if !path.trim().is_empty() => {
                let name = Path::new(path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("cookies.txt");
                format!("已配置登录态文件：{name}")
            }
            _ => "已选择文件模式，但尚未指定 Cookie 文件".into(),
        },
    };
    YtdlCookieStatus {
        mode: settings.mode,
        browser: settings.browser,
        browser_profile: settings.browser_profile.clone(),
        file_path: settings.file_path,
        message,
    }
}

pub fn load() -> CookieSettings {
    let path = settings_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return CookieSettings::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save(input: YtdlCookieConfigInput) -> Result<YtdlCookieStatus, YtdlError> {
    let mut settings = CookieSettings {
        mode: input.mode,
        browser: input.browser.unwrap_or_default(),
        browser_profile: input
            .browser_profile
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty()),
        file_path: input
            .file_path
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty()),
    };

    match settings.mode {
        CookieMode::None => {
            settings.browser_profile = None;
            settings.file_path = None;
        }
        CookieMode::Browser => {
            settings.file_path = None;
        }
        CookieMode::File => {
            settings.browser_profile = None;
            let path = settings
                .file_path
                .as_deref()
                .ok_or_else(|| YtdlError::invalid("请选择 Cookie 文件"))?;
            if !Path::new(path).is_file() {
                return Err(YtdlError::invalid("Cookie 文件不存在或不可读"));
            }
            let root = paths::install_root();
            let imported = CookieFile::copy(Path::new(path), &root)?;
            fs::rename(imported.path(), master_cookie_path()).map_err(|_| cookie_file_error())?;
        }
    }

    let root = paths::install_root();
    fs::create_dir_all(&root).map_err(|error| {
        YtdlError::internal(Some(&format!("create cookie settings dir: {error}")))
    })?;

    let json = serde_json::to_string_pretty(&settings).map_err(|error| {
        YtdlError::internal(Some(&format!("serialize cookie settings: {error}")))
    })?;
    fs::write(settings_path(), json)
        .map_err(|error| YtdlError::internal(Some(&format!("write cookie settings: {error}"))))?;

    tracing::info!(
        mode = ?settings.mode,
        browser = ?settings.browser,
        has_profile = settings.browser_profile.is_some(),
        has_file = settings.file_path.is_some(),
        "ytdl cookie settings saved"
    );
    Ok(status())
}

fn browser_cookie_spec(settings: &CookieSettings) -> String {
    match settings
        .browser_profile
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        Some(profile) => format!("{}:{profile}", settings.browser.as_yt_dlp()),
        None => settings.browser.as_yt_dlp().to_string(),
    }
}

/// Pristine imported cookies file (kept in app data, never mutated by yt-dlp).
pub fn master_cookie_path() -> PathBuf {
    paths::install_root().join("cookies.master.txt")
}

// Every resolver command may write its cookies back. Use a private file per
// consumer, never a shared jar or the mutable output of a previous command.
#[derive(Clone)]
pub(crate) struct CookieFile(Arc<TemporaryFile>);

struct TemporaryFile {
    path: PathBuf,
}

// Match the native player's limit, including files growing during the copy.
const MAX_COOKIE_BYTES: u64 = 4 << 20;

fn cookie_file_error() -> YtdlError {
    YtdlError::new(
        crate::YtdlErrorCode::LoginRequired,
        "无法读取登录态文件，请重新导入不超过 4 MiB 的有效 Cookie 文件",
        None,
    )
}

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_file(&self.path) {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!("could not remove temporary cookie file");
            }
        }
    }
}

impl CookieFile {
    pub(crate) fn path(&self) -> &Path {
        &self.0.path
    }

    fn copy(source: &Path, root: &Path) -> Result<Self, YtdlError> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let unavailable = |_| cookie_file_error();
        let source = fs::File::open(source).map_err(unavailable)?;
        let metadata = source.metadata().map_err(unavailable)?;
        if !metadata.is_file() || !(1..=MAX_COOKIE_BYTES).contains(&metadata.len()) {
            return Err(cookie_file_error());
        }
        fs::create_dir_all(root).map_err(unavailable)?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        loop {
            let serial = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = root.join(format!(".cookies-{}-{serial}.tmp", std::process::id()));
            let mut file = match options.open(&path) {
                Ok(file) => file,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(unavailable(e)),
            };
            let lease = Self(Arc::new(TemporaryFile { path }));
            let copied = std::io::copy(&mut source.take(MAX_COOKIE_BYTES + 1), &mut file);
            drop(file);
            if copied.map_err(unavailable)? != metadata.len() {
                return Err(cookie_file_error());
            }
            return Ok(lease);
        }
    }
}

fn imported_cookie_file(settings: &CookieSettings) -> Result<Option<CookieFile>, YtdlError> {
    if settings.mode != CookieMode::File {
        return Ok(None);
    }
    if settings
        .file_path
        .as_deref()
        .is_none_or(|path| path.trim().is_empty())
    {
        return Err(YtdlError::invalid("请选择 Cookie 文件"));
    }
    CookieFile::copy(&master_cookie_path(), &paths::install_root()).map(Some)
}

pub(crate) fn playback_cookie_file() -> Result<Option<CookieFile>, YtdlError> {
    imported_cookie_file(&load())
}

/// Keep the returned lease alive until the command exits. The browser API may
/// expose unrelated sites, so never ask the resolver to export a browser jar.
pub(crate) fn apply_to_command(
    cmd: &mut Command,
    settings: &CookieSettings,
) -> Result<Option<CookieFile>, YtdlError> {
    // An ambient configuration can silently export browser cookies or override
    // the user's selected credential source.
    cmd.arg("--ignore-config");
    crate::runtime::apply_to_command(cmd);
    let jar = imported_cookie_file(settings)?;
    if settings.mode == CookieMode::Browser {
        cmd.arg("--cookies-from-browser")
            .arg(browser_cookie_spec(settings));
    } else if let Some(file) = &jar {
        cmd.arg("--cookies").arg(file.path());
    }
    Ok(jar)
}

/// List local browser profiles for the given browser (Windows-first paths).
pub fn list_browser_profiles(
    browser: CookieBrowser,
) -> Result<Vec<BrowserProfileOption>, YtdlError> {
    match browser {
        CookieBrowser::Chrome | CookieBrowser::Edge => list_chromium_profiles(browser),
        CookieBrowser::Firefox => list_firefox_profiles(),
    }
}

fn list_chromium_profiles(browser: CookieBrowser) -> Result<Vec<BrowserProfileOption>, YtdlError> {
    let Some(user_data) = chromium_user_data_dir(browser) else {
        return Ok(Vec::new());
    };
    if !user_data.is_dir() {
        return Ok(Vec::new());
    }

    let mut name_by_id = std::collections::HashMap::new();
    let local_state = user_data.join("Local State");
    if let Ok(raw) = fs::read_to_string(&local_state) {
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(cache) = json
                .pointer("/profile/info_cache")
                .and_then(|v| v.as_object())
            {
                for (id, meta) in cache {
                    if let Some(name) = meta.get("name").and_then(|v| v.as_str()) {
                        name_by_id.insert(id.clone(), name.to_string());
                    }
                }
            }
        }
    }

    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(&user_data) else {
        return Ok(out);
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let Some(id) = name.to_str() else {
            continue;
        };
        if id != "Default" && !id.starts_with("Profile ") {
            continue;
        }
        // Cookie DB present ⇒ usable profile.
        if !entry.path().join("Network").join("Cookies").is_file()
            && !entry.path().join("Cookies").is_file()
        {
            continue;
        }
        let label = name_by_id
            .get(id)
            .cloned()
            .unwrap_or_else(|| id.to_string());
        out.push(BrowserProfileOption {
            id: id.to_string(),
            label: if label == *id {
                label
            } else {
                format!("{label}（{id}）")
            },
        });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

fn chromium_user_data_dir(browser: CookieBrowser) -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from)?;
    Some(match browser {
        CookieBrowser::Chrome => local.join("Google").join("Chrome").join("User Data"),
        CookieBrowser::Edge => local.join("Microsoft").join("Edge").join("User Data"),
        CookieBrowser::Firefox => return None,
    })
}

fn list_firefox_profiles() -> Result<Vec<BrowserProfileOption>, YtdlError> {
    let Some(ini_path) = firefox_profiles_ini() else {
        return Ok(Vec::new());
    };
    let Ok(raw) = fs::read_to_string(&ini_path) else {
        return Ok(Vec::new());
    };

    let mut out = Vec::new();
    let mut current_name: Option<String> = None;
    for line in raw.lines() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            current_name = None;
            continue;
        }
        if let Some(name) = line.strip_prefix("Name=") {
            current_name = Some(name.to_string());
        }
        if line.starts_with("Path=") {
            if let Some(name) = current_name.take() {
                out.push(BrowserProfileOption {
                    id: name.clone(),
                    label: name,
                });
            }
        }
    }
    out.sort_by(|a, b| a.label.cmp(&b.label));
    Ok(out)
}

fn firefox_profiles_ini() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let appdata = std::env::var_os("APPDATA").map(PathBuf::from)?;
        let path = appdata.join("Mozilla").join("Firefox").join("profiles.ini");
        return path.is_file().then_some(path);
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        let path = home.join("Library/Application Support/Firefox/profiles.ini");
        return path.is_file().then_some(path);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        let path = home.join(".mozilla/firefox/profiles.ini");
        return path.is_file().then_some(path);
    }
    #[allow(unreachable_code)]
    None
}

/// Probe whether the current cookie settings can be read (and used for a short public URL).
pub fn test_cookies(settings: &CookieSettings) -> Result<YtdlCookieTestResult, YtdlError> {
    if matches!(settings.mode, CookieMode::None) {
        return Ok(YtdlCookieTestResult {
            ok: false,
            message: "尚未选择登录态来源，请先选浏览器配置档案或导入 Cookie 文件".into(),
        });
    }

    let cli = paths::require_cli()?;
    let mut cmd = command(&cli);
    cmd.args([
        "--skip-download",
        "--no-playlist",
        "--no-warnings",
        "--print",
        "%(id)s",
    ]);
    let _jar = apply_to_command(&mut cmd, settings)?;
    cmd.arg(COOKIE_TEST_URL);

    let output = cmd.output().map_err(|error| {
        tracing::warn!(%error, "cookie test spawn failed");
        YtdlError::resolve_failed(Some(&error.to_string()))
    })?;

    if output.status.success() {
        let id = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let ok = !id.is_empty();
        return Ok(YtdlCookieTestResult {
            ok,
            message: if ok {
                match settings.mode {
                    CookieMode::Browser => format!(
                        "可以读取 {} 登录态（配置档案：{}）",
                        settings.browser.label(),
                        settings
                            .browser_profile
                            .as_deref()
                            .filter(|p| !p.is_empty())
                            .unwrap_or("默认")
                    ),
                    CookieMode::File => "可以读取 Cookie 文件登录态".into(),
                    CookieMode::None => "未使用登录态".into(),
                }
            } else {
                "登录态读取结果异常，请关闭浏览器后重试".into()
            },
        });
    }

    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    tracing::warn!(mode = ?settings.mode, "cookie test failed");
    let mut classified = classify_resolve_stderr(&if stderr.is_empty() {
        "cookie test failed".into()
    } else {
        stderr
    });
    if matches!(settings.mode, CookieMode::Browser)
        && browser_process_running(settings.browser)
        && classified.code == crate::YtdlErrorCode::LoginRequired
    {
        classified.message = format!(
            "{}（检测到 {} 仍在后台运行，请在任务管理器结束进程）",
            classified.message,
            settings.browser.label()
        );
    }
    Ok(YtdlCookieTestResult {
        ok: false,
        message: classified.message,
    })
}

/// Only keep the category. Diagnostics from external tools may echo headers or URLs.
pub fn classify_resolve_stderr(stderr: &str) -> YtdlError {
    let lower = stderr.to_ascii_lowercase();

    // Chrome/Edge App-Bound Encryption — closing the window is not enough.
    if lower.contains("dpapi")
        || lower.contains("failed to decrypt")
        || lower.contains("app-bound")
        || lower.contains("app bound")
    {
        return YtdlError::cookie_encrypted(None);
    }

    let cookie_locked = lower.contains("could not copy")
        || lower.contains("browser is open")
        || (lower.contains("database is locked"));
    if cookie_locked {
        return YtdlError::cookie_unavailable(None);
    }

    let cookie_read = lower.contains("failed to load cookies")
        || lower.contains("unable to load cookies")
        || (lower.contains("could not find") && lower.contains("cookie"));
    if cookie_read {
        return YtdlError::cookie_unavailable(None);
    }

    let members_only = lower.contains("members-only")
        || lower.contains("members only")
        || lower.contains("join this channel")
        || lower.contains("exclusive perks");
    if members_only {
        return YtdlError::members_only(None);
    }

    let login = lower.contains("sign in")
        || lower.contains("login required")
        || lower.contains("please log in")
        || lower.contains("private video")
        || lower.contains("confirm your age")
        || lower.contains("cookies are needed")
        || lower.contains("use --cookies");
    if login {
        return YtdlError::login_required(None);
    }

    let js_needed = lower.contains("the page needs to be reloaded")
        || lower.contains("n challenge solving failed")
        || lower.contains("no supported javascript runtime");
    if js_needed {
        return YtdlError::js_runtime_required(None);
    }

    YtdlError::resolve_failed(None)
}

/// Best-effort: Chromium often keeps background processes after the window closes.
pub fn browser_process_running(browser: CookieBrowser) -> bool {
    let names: &[&str] = match browser {
        CookieBrowser::Chrome => &["chrome.exe"],
        CookieBrowser::Edge => &["msedge.exe"],
        CookieBrowser::Firefox => &["firefox.exe"],
    };
    names.iter().any(|name| process_running(name))
}

fn process_running(exe_name: &str) -> bool {
    #[cfg(windows)]
    {
        let Ok(output) = command("tasklist")
            .args(["/FI", &format!("IMAGENAME eq {exe_name}"), "/NH"])
            .output()
        else {
            return false;
        };
        let stdout = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();
        stdout.contains(&exe_name.to_ascii_lowercase())
    }
    #[cfg(not(windows))]
    {
        let _ = exe_name;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_arg_names() {
        assert_eq!(CookieBrowser::Chrome.as_yt_dlp(), "chrome");
        assert_eq!(CookieBrowser::Edge.as_yt_dlp(), "edge");
        assert_eq!(CookieBrowser::Firefox.as_yt_dlp(), "firefox");
    }

    #[test]
    fn browser_spec_includes_profile() {
        let settings = CookieSettings {
            mode: CookieMode::Browser,
            browser: CookieBrowser::Chrome,
            browser_profile: Some("Profile 1".into()),
            file_path: None,
        };
        assert_eq!(browser_cookie_spec(&settings), "chrome:Profile 1");
        let mut cmd = Command::new("yt-dlp");
        assert!(apply_to_command(&mut cmd, &settings).unwrap().is_none());
        assert!(!cmd.get_args().any(|arg| arg == "--cookies"));
        assert!(cmd.get_args().any(|arg| arg == "--ignore-config"));
        let debug = format!("{cmd:?}");
        assert!(debug.contains("chrome:Profile 1"));
    }

    #[test]
    fn private_copies_are_isolated_and_only_removed_after_last_use() {
        let dir = std::env::temp_dir().join(format!(
            "dawnsight-cookies-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let source = dir.join("master.txt");
        let legacy = dir.join("cookies.runtime.txt");
        fs::write(&legacy, b"old").unwrap();
        assert!(CookieFile::copy(&source, &dir).is_err());
        fs::write(&source, b"").unwrap();
        assert!(CookieFile::copy(&source, &dir).is_err());
        fs::File::create(&source)
            .unwrap()
            .set_len(MAX_COOKIE_BYTES + 1)
            .unwrap();
        assert!(CookieFile::copy(&source, &dir).is_err());

        fs::write(&source, b"original").unwrap();
        let resolver = CookieFile::copy(&source, &dir).unwrap();
        fs::write(resolver.path(), b"changed").unwrap();
        let player = CookieFile::copy(&source, &dir).unwrap();
        assert_ne!(resolver.path(), player.path());
        assert_eq!(fs::read(player.path()).unwrap(), b"original");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(player.path()).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let path = player.path().to_owned();
        let clone = player.clone();
        drop(player);
        assert!(path.exists());
        drop(clone);
        assert!(!path.exists());
        drop(resolver);
        assert_eq!(fs::read(&source).unwrap(), b"original");
        assert_eq!(fs::read(&legacy).unwrap(), b"old");
        fs::remove_file(source).unwrap();
        fs::remove_file(legacy).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn resolver_errors_discard_signed_urls_and_request_headers() {
        for category in [
            "Sign in",
            "could not copy",
            "unknown failure",
            "members-only",
        ] {
            let error = classify_resolve_stderr(&format!(
                "{category} https://example.com/?sig=private-signature Cookie: private-jar"
            ));
            assert!(error.details.is_none());
            assert!(!serde_json::to_string(&error).unwrap().contains("private-"));
        }
    }

    #[test]
    fn classify_login_and_cookie_errors() {
        let login = classify_resolve_stderr("ERROR: Sign in to confirm you're not a bot");
        assert_eq!(login.code, crate::YtdlErrorCode::LoginRequired);
        assert!(!login.message.to_ascii_lowercase().contains("yt-dlp"));
        assert!(login
            .message
            .chars()
            .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)));

        let cookie = classify_resolve_stderr("ERROR: Could not copy cookies from chrome");
        assert_eq!(cookie.code, crate::YtdlErrorCode::LoginRequired);
        assert!(
            cookie.message.contains("浏览器")
                || cookie.message.contains("登录")
                || cookie.message.contains("任务管理器")
        );

        let encrypted =
            classify_resolve_stderr("ERROR: Failed to decrypt with DPAPI. See issues/10927");
        assert_eq!(encrypted.code, crate::YtdlErrorCode::LoginRequired);
        assert!(encrypted.message.contains("加密") || encrypted.message.contains("Cookie"));

        let js = classify_resolve_stderr("ERROR: [youtube] The page needs to be reloaded.");
        assert_eq!(js.code, crate::YtdlErrorCode::ResolveFailed);
        assert!(js.message.contains("JavaScript"));

        let members = classify_resolve_stderr("ERROR: [youtube] uSu6-6ldPhA: Join this channel to get access to members-only content like this video, and other exclusive perks.");
        assert_eq!(members.code, crate::YtdlErrorCode::LoginRequired);
        assert!(members.message.contains("会员专享"));
    }

    #[test]
    fn apply_browser_args() {
        let mut cmd = Command::new("yt-dlp");
        let settings = CookieSettings {
            mode: CookieMode::Browser,
            browser: CookieBrowser::Edge,
            browser_profile: None,
            file_path: None,
        };
        assert!(apply_to_command(&mut cmd, &settings).unwrap().is_none());
        assert!(!cmd.get_args().any(|arg| arg == "--cookies"));
        assert!(cmd.get_args().any(|arg| arg == "--ignore-config"));
        let debug = format!("{cmd:?}");
        assert!(debug.contains("cookies-from-browser"));
        assert!(debug.contains("edge"));
    }
}
