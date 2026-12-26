//! Pick stream URLs for a format_id (progressive or video + paired audio).

use serde::{Deserialize, Serialize};

use crate::error::YtdlError;
use crate::model::{YtdlFormat, YtdlResolveResult};

#[derive(Clone)]
pub struct YtdlPlayTarget {
    pub headers: crate::PlaybackHeaders,
    pub audio_headers: crate::PlaybackHeaders,
    pub(crate) cookies: Option<crate::cookies::CookieFile>,
    pub page_url: String,
    pub media_id: String,
    pub format_id: String,
    pub stream_url: String,
    pub audio_url: Option<String>,
    /// Resolver duration hint, until the player reads the media index.
    pub duration_ms: Option<u64>,
}

impl std::fmt::Debug for YtdlPlayTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("YtdlPlayTarget { .. }")
    }
}

impl YtdlPlayTarget {
    pub fn cookies_file(&self) -> Option<&std::path::Path> {
        self.cookies.as_ref().map(crate::cookies::CookieFile::path)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackFormatOption {
    pub format_id: String,
    pub label: String,
    pub height: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackFormatsResponse {
    pub formats: Vec<PlaybackFormatOption>,
    pub current_format_id: Option<String>,
}

impl YtdlResolveResult {
    /// Strip signed CDN URLs before crossing to WebView / Agent.
    pub fn sanitized_for_ipc(&self) -> Self {
        let mut clone = self.clone();
        clone.recommended_url = None;
        for format in &mut clone.formats {
            format.url = None;
            format.headers = Default::default();
        }
        for subtitle in &mut clone.subtitles {
            subtitle.url = None;
        }
        clone
    }
}

pub fn play_target(
    resolved: &YtdlResolveResult,
    page_url: &str,
    format_id: Option<&str>,
) -> Result<YtdlPlayTarget, YtdlError> {
    let chosen_id = format_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .or_else(|| resolved.recommended_format_id.clone())
        .ok_or_else(|| YtdlError::invalid("没有可用的播放清晰度"))?;

    let format = resolved
        .formats
        .iter()
        .find(|f| f.format_id == chosen_id)
        .ok_or_else(|| YtdlError::invalid("所选清晰度不可用"))?;

    let candidate = candidate(format, best_audio(&resolved.formats))
        .ok_or_else(|| YtdlError::invalid("该清晰度缺少可播放的音视频，请选择其他清晰度"))?;
    let stream_url = candidate.url.to_string();
    let audio_url = candidate.audio.map(|(_, url)| url.to_string());

    Ok(YtdlPlayTarget {
        headers: format.headers.for_page(page_url),
        audio_headers: candidate
            .audio
            .map(|(track, _)| track.headers.for_page(page_url))
            .unwrap_or_default(),
        cookies: None,
        page_url: page_url.to_string(),
        media_id: resolved.media_id.clone(),
        format_id: chosen_id,
        stream_url,
        audio_url,
        duration_ms: resolved.duration_ms,
    })
}

/// Progressive or video-only (pairable) options with a URL, highest first, one per height.
pub fn progressive_options(formats: &[YtdlFormat]) -> Vec<PlaybackFormatOption> {
    let audio = best_audio(formats);
    let mut candidates: Vec<&YtdlFormat> = formats
        .iter()
        .filter(|f| candidate(f, audio).is_some_and(|c| c.kind != Kind::Hls))
        .collect();

    candidates.sort_by(|a, b| {
        b.height
            .unwrap_or(0)
            .cmp(&a.height.unwrap_or(0))
            .then_with(|| has_audio(b).cmp(&has_audio(a)))
            .then_with(|| {
                b.tbr
                    .unwrap_or(0.0)
                    .partial_cmp(&a.tbr.unwrap_or(0.0))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });

    let mut seen_heights = std::collections::HashSet::new();
    let mut out = Vec::new();
    for f in candidates {
        let height = f.height.unwrap_or(0);
        if height > 0 && !seen_heights.insert(height) {
            continue;
        }
        out.push(PlaybackFormatOption {
            format_id: f.format_id.clone(),
            label: format_label(f),
            height: f.height,
        });
    }
    out
}

fn format_label(f: &YtdlFormat) -> String {
    let height = f
        .height
        .map(|h| format!("{h}p"))
        .or_else(|| f.format_note.clone())
        .unwrap_or_else(|| f.format_id.clone());
    match f.ext.as_deref() {
        Some(ext) if !ext.is_empty() => format!("{height} · {ext}"),
        _ => height,
    }
}

fn has_audio(format: &YtdlFormat) -> bool {
    match format.acodec.as_deref() {
        None | Some("none") => false,
        Some(_) => true,
    }
}

fn has_video(format: &YtdlFormat) -> bool {
    match format.vcodec.as_deref() {
        None | Some("none") => false,
        Some(_) => true,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Muxed,
    Split,
    Hls,
    Unspecified,
}

struct Candidate<'a> {
    kind: Kind,
    url: &'a str,
    audio: Option<(&'a YtdlFormat, &'a str)>,
}

// Signed query parameters are opaque. Test the path alone for playlist suffixes.
fn resource(format: &YtdlFormat) -> Option<(&str, bool)> {
    let url = format.url.as_deref()?.trim();
    let uri = url.parse::<ureq::http::Uri>().ok()?;
    if !matches!(uri.scheme_str(), Some("http" | "https"))
        || uri.authority()?.as_str().contains('@')
        || uri.host()?.is_empty()
    {
        return None;
    }
    let path = uri.path().to_ascii_lowercase();
    let ext = format.ext.as_deref().unwrap_or_default();
    if path.ends_with(".mpd") || path.contains("/manifest/dash") || ext.eq_ignore_ascii_case("mpd")
    {
        return None;
    }
    let hls = path.ends_with(".m3u8");
    if !hls && (path.contains("/manifest/hls") || ext.eq_ignore_ascii_case("m3u8")) {
        return None;
    }
    Some((url, hls))
}

fn best_audio(formats: &[YtdlFormat]) -> Option<(&YtdlFormat, &str)> {
    formats
        .iter()
        .filter(|f| has_audio(f) && !has_video(f))
        .filter_map(|f| {
            let (url, hls) = resource(f)?;
            (!hls).then_some((f, url))
        })
        .max_by(|a, b| {
            a.0.tbr
                .unwrap_or_default()
                .total_cmp(&b.0.tbr.unwrap_or_default())
        })
}

fn candidate<'a>(
    format: &'a YtdlFormat,
    audio: Option<(&'a YtdlFormat, &'a str)>,
) -> Option<Candidate<'a>> {
    let (url, hls) = resource(format)?;
    let (kind, audio) = match (has_video(format), has_audio(format), hls) {
        (true, true, false) => (Kind::Muxed, None),
        (true, true, true) => (Kind::Hls, None),
        (true, false, false) if format.acodec.as_deref() == Some("none") => {
            (Kind::Split, Some(audio.filter(|&(_, a)| a != url)?))
        }
        // Generic direct files can have no codec metadata until native probing.
        _ if format.acodec.is_none() && format.vcodec.as_deref() != Some("none") => {
            (if hls { Kind::Hls } else { Kind::Unspecified }, None)
        }
        _ => return None,
    };
    Some(Candidate { kind, url, audio })
}

pub(crate) fn recommended(formats: &[YtdlFormat]) -> Option<&YtdlFormat> {
    let audio = best_audio(formats);
    formats
        .iter()
        .filter_map(|f| candidate(f, audio).map(|c| (f, c.kind)))
        .min_by_key(|(f, kind)| {
            let height = f.height.unwrap_or_default();
            (*kind, height > 720, std::cmp::Reverse(height))
        })
        .map(|(f, _)| f)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(
        id: &str,
        height: Option<u32>,
        vcodec: &str,
        acodec: &str,
        url: &str,
        tbr: Option<f64>,
    ) -> YtdlFormat {
        YtdlFormat {
            headers: Default::default(),
            format_id: id.into(),
            ext: Some("mp4".into()),
            height,
            width: None,
            fps: None,
            vcodec: Some(vcodec.into()),
            acodec: Some(acodec.into()),
            tbr,
            format_note: None,
            url: Some(url.into()),
        }
    }

    #[test]
    fn progressive_needs_no_audio_pair() {
        let resolved = YtdlResolveResult {
            media_id: "youtube:x".into(),
            title: None,
            duration_ms: None,
            webpage_url: Some("https://www.youtube.com/watch?v=x".into()),
            extractor: None,
            chapters: vec![],
            formats: vec![fmt(
                "22",
                Some(720),
                "avc1",
                "mp4a",
                "https://cdn/v.mp4",
                Some(1000.0),
            )],
            subtitles: vec![],
            recommended_url: Some("https://cdn/v.mp4".into()),
            recommended_format_id: Some("22".into()),
        };
        let target = play_target(&resolved, "https://www.youtube.com/watch?v=x", None).unwrap();
        assert_eq!(target.format_id, "22");
        assert!(target.audio_url.is_none());
        assert_eq!(target.stream_url, "https://cdn/v.mp4");
    }

    #[test]
    fn video_only_pairs_best_audio() {
        let resolved = YtdlResolveResult {
            media_id: "youtube:x".into(),
            title: None,
            duration_ms: None,
            webpage_url: None,
            extractor: None,
            chapters: vec![],
            formats: vec![
                fmt(
                    "137",
                    Some(1080),
                    "avc1",
                    "none",
                    "https://cdn/v.mp4",
                    Some(4000.0),
                ),
                fmt(
                    "140",
                    None,
                    "none",
                    "mp4a",
                    "https://cdn/a-lo.m4a",
                    Some(128.0),
                ),
                fmt(
                    "251",
                    None,
                    "none",
                    "opus",
                    "https://cdn/a-hi.webm",
                    Some(160.0),
                ),
            ],
            subtitles: vec![],
            recommended_url: None,
            recommended_format_id: Some("137".into()),
        };
        let target = play_target(&resolved, "https://yt/x", Some("137")).unwrap();
        assert_eq!(target.audio_url.as_deref(), Some("https://cdn/a-hi.webm"));
    }

    #[test]
    fn sanitized_strips_urls() {
        let resolved = YtdlResolveResult {
            media_id: "youtube:x".into(),
            title: None,
            duration_ms: None,
            webpage_url: None,
            extractor: None,
            chapters: vec![],
            formats: vec![fmt("22", Some(720), "avc1", "mp4a", "https://secret", None)],
            subtitles: vec![crate::YtdlSubtitleTrack {
                language: "en".into(),
                ext: Some("vtt".into()),
                name: None,
                url: Some("https://secret/subtitle".into()),
            }],
            recommended_url: Some("https://secret".into()),
            recommended_format_id: Some("22".into()),
        };
        let clean = resolved.sanitized_for_ipc();
        assert!(clean.recommended_url.is_none());
        assert!(clean.formats[0].url.is_none());
        assert!(clean.subtitles[0].url.is_none());
    }

    #[test]
    fn sanitized_keeps_page_url_chapters_and_format_ids() {
        use dawnsight_media::model::MediaChapter;
        let resolved = YtdlResolveResult {
            media_id: "youtube:abc".into(),
            title: Some("Demo".into()),
            duration_ms: Some(60_000),
            webpage_url: Some("https://www.youtube.com/watch?v=abc".into()),
            extractor: Some("youtube".into()),
            chapters: vec![MediaChapter {
                id: 0,
                start_ms: 0,
                end_ms: Some(10_000),
                title: Some("Intro".into()),
            }],
            formats: vec![fmt("22", Some(720), "avc1", "mp4a", "https://secret", None)],
            subtitles: vec![crate::YtdlSubtitleTrack {
                language: "en".into(),
                ext: Some("vtt".into()),
                name: Some("English".into()),
                url: Some("https://secret/sub?sig=abc".into()),
            }],
            recommended_url: Some("https://secret".into()),
            recommended_format_id: Some("22".into()),
        };
        let clean = resolved.sanitized_for_ipc();
        // Functional fields survive; only signed resource URLs are stripped.
        assert_eq!(
            clean.webpage_url.as_deref(),
            Some("https://www.youtube.com/watch?v=abc")
        );
        assert_eq!(clean.title.as_deref(), Some("Demo"));
        assert_eq!(clean.chapters.len(), 1);
        assert_eq!(clean.chapters[0].title.as_deref(), Some("Intro"));
        assert_eq!(clean.formats[0].format_id, "22");
        assert_eq!(clean.subtitles[0].language, "en");
        let text = serde_json::to_value(&clean)
            .expect("serialize")
            .to_string()
            .to_lowercase();
        assert!(!text.contains("secret"), "no signed URL: {text}");
        assert!(!text.contains("sig="), "no signature: {text}");
        assert!(!text.contains("cookie"), "no cookie: {text}");
    }

    #[test]
    fn progressive_dedupes_by_height() {
        let formats = vec![
            fmt(
                "18",
                Some(360),
                "avc1",
                "mp4a",
                "https://a/360.mp4",
                Some(360.0),
            ),
            fmt(
                "22",
                Some(720),
                "avc1",
                "mp4a",
                "https://a/720.mp4",
                Some(720.0),
            ),
            fmt(
                "22b",
                Some(720),
                "avc1",
                "mp4a",
                "https://a/720b.mp4",
                Some(700.0),
            ),
            fmt(
                "137",
                Some(1080),
                "avc1",
                "none",
                "https://a/v-only.mp4",
                None,
            ),
            fmt(
                "140",
                None,
                "none",
                "mp4a",
                "https://a/audio.m4a",
                Some(128.0),
            ),
        ];
        let opts = progressive_options(&formats);
        assert_eq!(opts.len(), 3);
        assert_eq!(opts[0].format_id, "137");
        assert_eq!(opts[1].format_id, "22");
        assert_eq!(opts[1].label, "720p · mp4");
        assert_eq!(opts[2].format_id, "18");
    }

    #[test]
    fn progressive_options_skips_hls_manifest() {
        let formats = vec![
            fmt(
                "95",
                Some(720),
                "avc1",
                "mp4a",
                "https://manifest.googlevideo.com/api/manifest/hls_playlist/x/playlist/index.m3u8",
                Some(2000.0),
            ),
            fmt(
                "22",
                Some(720),
                "avc1",
                "mp4a",
                "https://cdn/v.mp4",
                Some(1000.0),
            ),
        ];
        let opts = progressive_options(&formats);
        assert_eq!(opts.len(), 1);
        assert_eq!(opts[0].format_id, "22");
    }
}
