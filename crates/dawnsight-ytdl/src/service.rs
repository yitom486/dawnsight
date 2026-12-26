//! YtdlService — busy lock around install / resolve; caches last resolve for play.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use crate::download;
use crate::error::YtdlError;
use crate::model::{YtdlInstallEvent, YtdlResolveResult, YtdlStatus};
use crate::paths;
use crate::playback::{self, PlaybackFormatsResponse, YtdlPlayTarget};
use crate::resolve;
use dawnsight_subtitle::{SubtitleChoice, SubtitleError, Transcript};

struct CachedResolve {
    page_url: String,
    resolved: YtdlResolveResult,
}

pub struct YtdlService {
    busy: AtomicBool,
    cache: Mutex<Option<CachedResolve>>,
}

impl YtdlService {
    pub fn new() -> Self {
        Self {
            busy: AtomicBool::new(false),
            cache: Mutex::new(None),
        }
    }

    pub fn status(&self) -> YtdlStatus {
        paths::status()
    }

    pub fn cookie_status(&self) -> crate::YtdlCookieStatus {
        crate::cookies::status()
    }

    pub fn set_cookies(
        &self,
        input: crate::YtdlCookieConfigInput,
    ) -> Result<crate::YtdlCookieStatus, YtdlError> {
        // Changing cookies invalidates prior resolve cache (signed URLs / auth).
        self.with_busy(|| {
            self.clear_cache()?;
            crate::cookies::save(input)
        })
    }

    pub fn list_browser_profiles(
        &self,
        browser: crate::CookieBrowser,
    ) -> Result<Vec<crate::BrowserProfileOption>, YtdlError> {
        crate::cookies::list_browser_profiles(browser)
    }

    pub fn test_cookies(&self) -> Result<crate::YtdlCookieTestResult, YtdlError> {
        self.with_busy(|| crate::cookies::test_cookies(&crate::cookies::load()))
    }

    pub fn install<F>(&self, on_event: F) -> Result<YtdlStatus, YtdlError>
    where
        F: FnMut(YtdlInstallEvent),
    {
        self.with_busy(|| download::install_cli(on_event))
    }

    /// Resolve metadata; caches full result (with stream URLs) in-process.
    pub fn resolve(&self, url: &str) -> Result<YtdlResolveResult, YtdlError> {
        self.with_busy(|| {
            let resolved = resolve::resolve_url(url)?;
            self.store_cache(url, resolved.clone())?;
            Ok(resolved.sanitized_for_ipc())
        })
    }

    /// Build a playable stream target from cache or a fresh resolve.
    pub fn play_target(
        &self,
        url: &str,
        format_id: Option<&str>,
    ) -> Result<YtdlPlayTarget, YtdlError> {
        let page = url.trim();
        if page.is_empty() {
            return Err(YtdlError::invalid("请提供在线视频链接"));
        }

        self.with_busy(|| {
            if let Some(target) = self.try_play_from_cache(page, format_id)? {
                return Ok(target);
            }
            let resolved = resolve::resolve_url(page)?;
            let mut target = playback::play_target(&resolved, page, format_id)?;
            target.cookies = crate::cookies::playback_cookie_file()?;
            self.store_cache(page, resolved)?;
            Ok(target)
        })
    }

    /// Switch quality using the cached resolve for the given page URL.
    pub fn play_target_cached(
        &self,
        page_url: &str,
        format_id: &str,
    ) -> Result<YtdlPlayTarget, YtdlError> {
        let page = page_url.trim();
        if page.is_empty() {
            return Err(YtdlError::invalid("当前没有可切换清晰度的在线视频"));
        }
        self.with_busy(|| {
            self.try_play_from_cache(page, Some(format_id))?
                .ok_or_else(|| YtdlError::invalid("请先解析该在线视频后再切换清晰度"))
        })
    }

    pub fn list_formats(
        &self,
        page_url: &str,
        current: Option<&str>,
    ) -> Result<PlaybackFormatsResponse, YtdlError> {
        let guard = self
            .cache
            .lock()
            .map_err(|_| YtdlError::internal(Some("ytdl cache mutex poisoned")))?;
        let Some(cached) = guard.as_ref().filter(|c| c.page_url == page_url.trim()) else {
            return Ok(PlaybackFormatsResponse {
                formats: Vec::new(),
                current_format_id: None,
            });
        };
        Ok(PlaybackFormatsResponse {
            formats: playback::progressive_options(&cached.resolved.formats),
            current_format_id: current.map(str::to_owned),
        })
    }

    /// Return the sanitized in-memory resolve for the currently opened page.
    pub fn cached_resolve(&self, page_url: &str) -> Result<Option<YtdlResolveResult>, YtdlError> {
        Ok(self
            .cached_full_resolve(page_url)?
            .map(|resolved| resolved.sanitized_for_ipc()))
    }

    fn cached_full_resolve(&self, page_url: &str) -> Result<Option<YtdlResolveResult>, YtdlError> {
        let guard = self
            .cache
            .lock()
            .map_err(|_| YtdlError::internal(Some("ytdl cache mutex poisoned")))?;
        Ok(guard
            .as_ref()
            .filter(|cached| cache_matches(cached, page_url))
            .map(|cached| cached.resolved.clone()))
    }

    pub fn list_subtitle_choices(
        &self,
        page_url: &str,
    ) -> Result<Vec<SubtitleChoice>, SubtitleError> {
        let resolved = self
            .cached_full_resolve(page_url)
            .map_err(|error| SubtitleError::extract_failed(error.details.as_deref()))?;
        let resolved = resolved.ok_or_else(|| {
            SubtitleError::extract_failed(Some("online resolve cache unavailable"))
        })?;
        Ok(crate::subtitle::list_choices(&resolved))
    }

    pub fn load_subtitle_choice(
        &self,
        page_url: &str,
        choice_id: &str,
    ) -> Result<Transcript, SubtitleError> {
        // Reuse the full in-process resolve (with signed subtitle URLs);
        // `cached_resolve` is sanitized for IPC and would drop the fast path.
        let resolved = self
            .cached_full_resolve(page_url)
            .map_err(|error| SubtitleError::extract_failed(error.details.as_deref()))?;
        let resolved = resolved.ok_or_else(|| {
            SubtitleError::extract_failed(Some("online resolve cache unavailable"))
        })?;
        crate::subtitle::load_choice(page_url, &resolved, choice_id)
    }

    fn try_play_from_cache(
        &self,
        page_url: &str,
        format_id: Option<&str>,
    ) -> Result<Option<YtdlPlayTarget>, YtdlError> {
        let guard = self
            .cache
            .lock()
            .map_err(|_| YtdlError::internal(Some("ytdl cache mutex poisoned")))?;
        let Some(cached) = guard.as_ref() else {
            return Ok(None);
        };
        // A stable media ID intentionally ignores queries. Do not use that
        // looser identity for signed streams, request headers or cookie scope.
        if cached.page_url.trim() != page_url {
            return Ok(None);
        }
        let mut target = playback::play_target(&cached.resolved, page_url, format_id)?;
        target.cookies = crate::cookies::playback_cookie_file()?;
        Ok(Some(target))
    }

    fn store_cache(&self, page_url: &str, resolved: YtdlResolveResult) -> Result<(), YtdlError> {
        let mut guard = self
            .cache
            .lock()
            .map_err(|_| YtdlError::internal(Some("ytdl cache mutex poisoned")))?;
        *guard = Some(CachedResolve {
            page_url: page_url.trim().to_string(),
            resolved,
        });
        Ok(())
    }

    fn clear_cache(&self) -> Result<(), YtdlError> {
        let mut guard = self
            .cache
            .lock()
            .map_err(|_| YtdlError::internal(Some("ytdl cache mutex poisoned")))?;
        *guard = None;
        Ok(())
    }

    fn with_busy<R, F>(&self, work: F) -> Result<R, YtdlError>
    where
        F: FnOnce() -> Result<R, YtdlError>,
    {
        if self
            .busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(YtdlError::busy());
        }
        let result = work();
        self.busy.store(false, Ordering::SeqCst);
        result
    }
}

fn cache_matches(cached: &CachedResolve, page_url: &str) -> bool {
    if urls_match(&cached.page_url, page_url) {
        return true;
    }
    if cached
        .resolved
        .webpage_url
        .as_deref()
        .is_some_and(|w| urls_match(w, page_url))
    {
        return true;
    }
    dawnsight_core::MediaSource::parse(page_url)
        .map(|s| s.media_id() == cached.resolved.media_id)
        .unwrap_or(false)
}

fn urls_match(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

impl Default for YtdlService {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_uses_the_player_selection_and_only_the_active_page() {
        let service = YtdlService::new();
        let page = "https://example.invalid/watch?part=one";
        let resolved = serde_json::from_value(serde_json::json!({
            "mediaId":"sample", "chapters":[], "subtitles":[], "recommendedFormatId":"low",
            "formats":[{"formatId":"low", "height":480, "acodec":"aac", "vcodec":"vp9", "url":"https://cdn.invalid/low"},
                       {"formatId":"hd", "height":720, "acodec":"aac", "vcodec":"vp9", "url":"https://cdn.invalid/hd"}]
        })).unwrap();
        service.store_cache(page, resolved).unwrap();
        let selected = service.list_formats(page, Some("hd")).unwrap();
        assert_eq!(selected.current_format_id.as_deref(), Some("hd"));
        assert_eq!(selected.formats.len(), 2);
        let other = service
            .list_formats("https://example.invalid/watch?part=two", Some("hd"))
            .unwrap();
        assert!(other.formats.is_empty() && other.current_format_id.is_none());
    }

    #[test]
    fn switching_never_reuses_a_resolve_for_a_different_signed_page() {
        let service = YtdlService::new();
        let page = "https://www.youtube.com/watch?v=abc&sig=Private";
        let resolved = serde_json::from_value(serde_json::json!({
            "mediaId":"youtube:abc", "formats":[], "chapters":[], "subtitles":[]
        }))
        .unwrap();
        service.store_cache(page, resolved).unwrap();
        for other in [
            "https://www.youtube.com/watch?v=abc&sig=private",
            "https://www.youtube.com/watch?v=abc&sig=different",
        ] {
            let err = service.play_target_cached(other, "12").unwrap_err();
            assert_eq!(err.message, "请先解析该在线视频后再切换清晰度");
        }
    }

    #[test]
    fn subtitle_list_without_cache_is_business_error_without_network() {
        let service = YtdlService::new();
        let err = service
            .list_subtitle_choices("https://www.youtube.com/watch?v=uncached")
            .expect_err("cache miss must not trigger resolve");
        assert_eq!(err.message, "无法提取字幕");
    }

    #[test]
    fn subtitle_load_without_cache_is_business_error_without_network() {
        let service = YtdlService::new();
        let err = service
            .load_subtitle_choice("https://www.youtube.com/watch?v=uncached", "online:en")
            .expect_err("cache miss must not trigger download");
        assert_eq!(err.message, "无法提取字幕");
    }

    #[test]
    fn subtitle_load_with_unknown_choice_is_business_error() {
        use crate::model::{YtdlResolveResult, YtdlSubtitleTrack};

        let service = YtdlService::new();
        let resolved = YtdlResolveResult {
            media_id: "youtube:abc".into(),
            title: None,
            duration_ms: None,
            webpage_url: Some("https://www.youtube.com/watch?v=abc".into()),
            extractor: None,
            chapters: vec![],
            formats: vec![],
            subtitles: vec![YtdlSubtitleTrack {
                language: "en".into(),
                ext: Some("vtt".into()),
                name: None,
                url: None,
            }],
            recommended_url: None,
            recommended_format_id: None,
        };
        service
            .store_cache("https://www.youtube.com/watch?v=abc", resolved)
            .expect("store cache");
        // Cached resolve exists, but the requested language is absent:
        // must fail before any download attempt.
        let err = service
            .load_subtitle_choice("https://www.youtube.com/watch?v=abc", "online:xx")
            .expect_err("unknown language");
        assert_eq!(err.message, "无法提取字幕");
        // List path reuses the same cache and keeps the online:<lang> id.
        let choices = service
            .list_subtitle_choices("https://www.youtube.com/watch?v=abc")
            .expect("list from cache");
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].id, "online:en");
        assert!(choices[0].external_path.is_none());
    }
}
