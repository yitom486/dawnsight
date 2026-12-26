//! Run yt-dlp `-J` and map JSON into domain types.

use std::path::Path;

use serde::Deserialize;

use crate::error::YtdlError;
use crate::model::{YtdlFormat, YtdlResolveResult, YtdlSubtitleTrack};
use crate::paths::require_cli;
use dawnsight_core::MediaSource;
use dawnsight_media::model::MediaChapter;
use dawnsight_media::process::command;

#[derive(Deserialize)]
struct YtdlJson {
    http_headers: Option<serde_json::Value>,
    id: Option<String>,
    title: Option<String>,
    duration: Option<f64>,
    webpage_url: Option<String>,
    original_url: Option<String>,
    extractor: Option<String>,
    extractor_key: Option<String>,
    chapters: Option<Vec<YtdlJsonChapter>>,
    formats: Option<Vec<YtdlJsonFormat>>,
    subtitles: Option<serde_json::Map<String, serde_json::Value>>,
    automatic_captions: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Deserialize)]
struct YtdlJsonChapter {
    start_time: Option<f64>,
    end_time: Option<f64>,
    title: Option<String>,
}

#[derive(Deserialize)]
struct YtdlJsonFormat {
    http_headers: Option<serde_json::Value>,
    format_id: Option<String>,
    protocol: Option<String>,
    has_drm: Option<serde_json::Value>,
    ext: Option<String>,
    height: Option<u32>,
    width: Option<u32>,
    fps: Option<f64>,
    vcodec: Option<String>,
    acodec: Option<String>,
    tbr: Option<f64>,
    format_note: Option<String>,
    url: Option<String>,
}

/// Resolve metadata + formats for a remote page URL (does not open the player).
pub fn resolve_url(page_url: &str) -> Result<YtdlResolveResult, YtdlError> {
    let source = MediaSource::parse(page_url).map_err(|e| YtdlError::invalid(e.message()))?;
    if source.kind() != dawnsight_core::MediaSourceKind::Remote {
        return Err(YtdlError::invalid("请提供 http(s) 在线视频链接"));
    }
    source
        .validate()
        .map_err(|e| YtdlError::invalid(e.message()))?;

    let cli = require_cli()?;
    let cookies = crate::cookies::load();
    let raw = run_dump_json(&cli, source.playback_target(), &cookies)?;
    let parsed: YtdlJson = serde_json::from_str(&raw).map_err(|error| {
        tracing::warn!(
            line = error.line(),
            column = error.column(),
            "resolver response invalid"
        );
        YtdlError::resolve_failed(Some("invalid resolver response"))
    })?;

    Ok(map_result(parsed, &source.media_id()))
}

fn run_dump_json(
    cli: &Path,
    url: &str,
    cookies: &crate::cookies::CookieSettings,
) -> Result<String, YtdlError> {
    let mut cmd = command(cli);
    cmd.args(["-J", "--no-playlist", "--no-warnings", "--skip-download"]);
    let _jar = crate::cookies::apply_to_command(&mut cmd, cookies)?;
    cmd.arg(url);

    let output = cmd.output().map_err(|error| {
        tracing::warn!(%error, "yt-dlp spawn failed");
        YtdlError::resolve_failed(Some(&error.to_string()))
    })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        // Classify locally. The original stderr can contain credentials or signed URLs.
        tracing::warn!("yt-dlp non-zero exit");
        return Err(crate::cookies::classify_resolve_stderr(
            &if stderr.is_empty() {
                "yt-dlp non-zero exit".into()
            } else {
                stderr
            },
        ));
    }

    String::from_utf8(output.stdout)
        .map_err(|error| YtdlError::resolve_failed(Some(&format!("stdout utf8: {error}"))))
}

fn map_result(json: YtdlJson, fallback_media_id: &str) -> YtdlResolveResult {
    let webpage = json.webpage_url.clone().or(json.original_url.clone());
    let media_id = webpage
        .as_deref()
        .and_then(|u| MediaSource::parse(u).ok().map(|s| s.media_id()))
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| {
            json.id
                .as_ref()
                .map(|id| {
                    let key = json
                        .extractor_key
                        .as_deref()
                        .or(json.extractor.as_deref())
                        .unwrap_or("remote");
                    format!("{key}:{id}")
                })
                .unwrap_or_else(|| fallback_media_id.to_string())
        });

    let chapters = map_chapters(json.chapters.unwrap_or_default());
    let defaults = crate::PlaybackHeaders::from_json(json.http_headers.as_ref());
    let formats = map_formats(json.formats.unwrap_or_default(), &defaults);
    let mut subtitles = map_subtitle_langs(json.subtitles.as_ref());
    for track in map_subtitle_langs(json.automatic_captions.as_ref()) {
        if !subtitles
            .iter()
            .any(|existing| existing.language.eq_ignore_ascii_case(&track.language))
        {
            subtitles.push(track);
        }
    }

    let (recommended_format_id, recommended_url) = pick_recommended(&formats);

    YtdlResolveResult {
        media_id,
        title: json.title,
        duration_ms: json.duration.map(|s| (s * 1000.0).round() as u64),
        webpage_url: webpage,
        extractor: json.extractor.or(json.extractor_key),
        chapters,
        formats,
        subtitles,
        recommended_url,
        recommended_format_id,
    }
}

fn map_chapters(raw: Vec<YtdlJsonChapter>) -> Vec<MediaChapter> {
    raw.into_iter()
        .enumerate()
        .filter_map(|(i, ch)| {
            let start = ch.start_time?;
            Some(MediaChapter {
                id: i as u32,
                start_ms: (start * 1000.0).round() as u64,
                end_ms: ch.end_time.map(|t| (t * 1000.0).round() as u64),
                title: ch.title,
            })
        })
        .collect()
}

fn map_formats(raw: Vec<YtdlJsonFormat>, defaults: &crate::PlaybackHeaders) -> Vec<YtdlFormat> {
    raw.into_iter()
        .filter_map(|f| {
            let format_id = f.format_id?;
            // Segment descriptors are not complete streams even when their base URL is HTTPS.
            if f.has_drm.as_ref().is_some_and(|value| value != false)
                || !matches!(
                    f.protocol.as_deref(),
                    None | Some("http" | "https" | "m3u8" | "m3u8_native")
                )
            {
                return None;
            }
            Some(YtdlFormat {
                headers: crate::PlaybackHeaders::from_json(f.http_headers.as_ref())
                    .inherit(defaults),
                format_id,
                ext: f.ext,
                height: f.height,
                width: f.width,
                fps: f.fps,
                vcodec: f.vcodec,
                acodec: f.acodec,
                tbr: f.tbr,
                format_note: f.format_note,
                url: f.url,
            })
        })
        .collect()
}

fn map_subtitle_langs(
    map: Option<&serde_json::Map<String, serde_json::Value>>,
) -> Vec<YtdlSubtitleTrack> {
    let Some(map) = map else {
        return Vec::new();
    };
    map.iter()
        .map(|(lang, value)| {
            let (ext, name, url) = match value {
                serde_json::Value::Array(arr) => {
                    let first = arr
                        .iter()
                        .filter_map(|value| value.as_object())
                        .find(|item| {
                            item.get("ext").and_then(|value| value.as_str()) == Some("vtt")
                        })
                        .or_else(|| arr.first().and_then(|value| value.as_object()));
                    (
                        first
                            .and_then(|o| o.get("ext"))
                            .and_then(|v| v.as_str())
                            .map(str::to_string),
                        first
                            .and_then(|o| o.get("name"))
                            .and_then(|v| v.as_str())
                            .map(str::to_string),
                        first
                            .and_then(|o| o.get("url"))
                            .and_then(|v| v.as_str())
                            .map(str::to_string),
                    )
                }
                _ => (None, None, None),
            };
            YtdlSubtitleTrack {
                language: lang.clone(),
                ext,
                name,
                url,
            }
        })
        .collect()
}

fn pick_recommended(formats: &[YtdlFormat]) -> (Option<String>, Option<String>) {
    if let Some(f) = crate::playback::recommended(formats) {
        return (Some(f.format_id.clone()), f.url.clone());
    }
    (None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_fixture_chapters_and_formats() {
        let raw = r#"{
            "id": "abc",
            "title": "Demo",
            "duration": 125.5,
            "webpage_url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "extractor_key": "Youtube",
            "chapters": [
                {"start_time": 0, "end_time": 10.5, "title": "Intro"},
                {"start_time": 10.5, "title": "Main"}
            ],
            "formats": [
                {
                    "format_id": "18",
                    "ext": "mp4",
                    "height": 360,
                    "vcodec": "avc1",
                    "acodec": "mp4a",
                    "url": "https://example.com/a.mp4"
                },
                {
                    "format_id": "22",
                    "ext": "mp4",
                    "height": 720,
                    "vcodec": "avc1",
                    "acodec": "mp4a",
                    "url": "https://example.com/b.mp4"
                }
            ],
            "subtitles": {
                "en": [{"ext": "vtt", "name": "English"}]
            }
        }"#;
        let parsed: YtdlJson = serde_json::from_str(raw).unwrap();
        let result = map_result(parsed, "fallback");
        assert_eq!(result.media_id, "youtube:dQw4w9WgXcQ");
        assert_eq!(result.duration_ms, Some(125_500));
        assert_eq!(result.chapters.len(), 2);
        assert_eq!(result.chapters[0].title.as_deref(), Some("Intro"));
        assert_eq!(result.chapters[0].end_ms, Some(10_500));
        assert_eq!(result.recommended_format_id.as_deref(), Some("22"));
        assert_eq!(result.subtitles.len(), 1);
    }

    #[test]
    fn pick_recommended_skips_hls_when_progressive_exists() {
        let formats = vec![
            YtdlFormat {
                headers: Default::default(),
                format_id: "95".into(),
                ext: Some("mp4".into()),
                height: Some(720),
                width: None,
                fps: None,
                vcodec: Some("avc1".into()),
                acodec: Some("mp4a".into()),
                tbr: Some(2000.0),
                format_note: None,
                url: Some(
                    "https://manifest.googlevideo.com/api/manifest/hls_playlist/x/index.m3u8"
                        .into(),
                ),
            },
            YtdlFormat {
                headers: Default::default(),
                format_id: "22".into(),
                ext: Some("mp4".into()),
                height: Some(720),
                width: None,
                fps: None,
                vcodec: Some("avc1".into()),
                acodec: Some("mp4a".into()),
                tbr: Some(1000.0),
                format_note: None,
                url: Some("https://cdn/v.mp4".into()),
            },
        ];
        let (id, url) = pick_recommended(&formats);
        assert_eq!(id.as_deref(), Some("22"));
        assert_eq!(url.as_deref(), Some("https://cdn/v.mp4"));
    }

    fn resolve_formats(json: &str) -> YtdlResolveResult {
        map_result(serde_json::from_str(json).unwrap(), "sample")
    }

    #[test]
    fn only_selected_tracks_receive_their_own_private_headers() {
        let result = resolve_formats(
            r#"{
          "http_headers":{"User-Agent":"private-default","Referer":"https://private-default.example/","Authorization":"private-token","Cookie":"private-jar"},
          "formats":[
            {"format_id":"combined","height":360,"vcodec":"vp9","acodec":"opus","url":"https://cdn/combined?sig=private-1",
                "http_headers":{"User-Agent":"\r\nCookie: private-injected"}},
            {"format_id":"video","height":1080,"vcodec":"vp9","acodec":"none","url":"https://cdn/video?sig=private-2",
                "http_headers":{"USER-AGENT":"private-video","Origin":"private-origin"}},
            {"format_id":"low","vcodec":"none","acodec":"opus","tbr":48,"url":"https://cdn/audio?sig=private-3",
                "http_headers":{"User-Agent":"private-not-selected"}},
            {"format_id":"high","vcodec":"none","acodec":"opus","tbr":128,"url":"https://cdn/audio?sig=private-3",
                "http_headers":{"user-agent":"private-audio","referer":"https://private-audio.example/"}}
          ],
          "subtitles":{"en":[{"ext":"vtt","url":"https://cdn/sub?sig=private-4"}]}
        }"#,
        );
        let page = "https://example.org/watch?sig=private-query";
        let first = crate::playback::play_target(&result, page, None).unwrap();
        assert_eq!(first.format_id, "combined");
        assert_eq!(first.headers.user_agent.as_deref(), Some("private-default"));
        assert_eq!(
            first.headers.referrer.as_deref(),
            Some("https://private-default.example/")
        );
        assert!(first.audio_headers.referrer.is_none());
        assert!(first.audio_headers.user_agent.is_none());

        // Two audio IDs share a URL. Use the headers of the best bitrate track.
        let switched = crate::playback::play_target(&result, page, Some("video")).unwrap();
        assert_eq!(
            switched.headers.user_agent.as_deref(),
            Some("private-video")
        );
        assert_eq!(
            switched.headers.referrer.as_deref(),
            Some("https://private-default.example/")
        );
        assert_eq!(
            switched.audio_headers.user_agent.as_deref(),
            Some("private-audio")
        );
        assert_eq!(
            switched.audio_headers.referrer.as_deref(),
            Some("https://private-audio.example/")
        );

        let sanitized = result.sanitized_for_ipc();
        assert!(sanitized
            .formats
            .iter()
            .all(|f| f.headers.user_agent.is_none()
                && f.headers.referrer.is_none()
                && f.url.is_none()));
        for text in [
            serde_json::to_string(&result).unwrap(),
            serde_json::to_string(&sanitized).unwrap(),
            format!(
                "{result:?} {:?} {:?} {first:?} {switched:?} {:?}",
                result.formats, result.subtitles, switched.audio_headers
            ),
        ] {
            assert!(!text.contains("private-"));
        }
    }

    #[test]
    fn only_playable_direct_streams_are_paired_even_above_720p() {
        let result = resolve_formats(
            r#"{"formats":[
            {"format_id":"video","height":1080,"acodec":"none","vcodec":"vp9","url":"https://cdn/v?sig=secret.mpd"},
            {"format_id":"drm","height":720,"acodec":"mp4a","vcodec":"avc1","has_drm":true,"url":"https://cdn/d"},
            {"format_id":"segments","vcodec":"none","acodec":"opus","tbr":300,"protocol":"http_dash_segments","url":"https://cdn/frag"},
            {"format_id":"manifest","vcodec":"none","acodec":"opus","tbr":280,"url":"https://cdn/dash.MPD?sig=secret"},
            {"format_id":"hls","vcodec":"none","acodec":"opus","tbr":250,"url":"https://cdn/audio.m3u8"},
            {"format_id":"audio","vcodec":"none","acodec":"opus","tbr":128,"url":"https://cdn/a.webm"}
        ]}"#,
        );
        assert_eq!(result.recommended_format_id.as_deref(), Some("video"));
        let target =
            crate::playback::play_target(&result, "https://example.invalid", None).unwrap();
        assert_eq!(target.audio_url.as_deref(), Some("https://cdn/a.webm"));
        assert_eq!(
            crate::playback::progressive_options(&result.formats).len(),
            1
        );
        assert!(!serde_json::to_string(&result.sanitized_for_ipc())
            .unwrap()
            .contains("secret"));
    }

    #[test]
    fn no_silent_or_local_fallback_even_for_an_explicit_quality() {
        let result = resolve_formats(
            r#"{"formats":[
            {"format_id":"video","height":720,"acodec":"none","vcodec":"vp9","url":"https://cdn/v"},
            {"format_id":"audio","vcodec":"none","acodec":"opus","url":"file:///private/a"},
            {"format_id":"credential","vcodec":"none","acodec":"opus","url":"https://u:secret@cdn/a"},
            {"format_id":"missing","vcodec":"none","acodec":"opus","url":""}
        ]}"#,
        );
        assert!(result.recommended_format_id.is_none());
        assert!(result.recommended_url.is_none());
        assert!(crate::playback::progressive_options(&result.formats).is_empty());
        for id in ["video", "audio", "credential", "missing"] {
            let error = crate::playback::play_target(&result, "https://example.invalid", Some(id))
                .unwrap_err();
            assert!(!error.message.contains("secret"));
        }
    }

    #[test]
    fn combining_tracks_keeps_muxed_default_and_manual_split_selection() {
        let result = resolve_formats(
            r#"{"formats":[
            {"format_id":"video","height":1080,"acodec":"none","vcodec":"vp9","url":"https://cdn/v"},
            {"format_id":"audio","vcodec":"none","acodec":"opus","url":"https://cdn/a"},
            {"format_id":"combined","height":360,"vcodec":"vp9","acodec":"opus","url":"https://cdn/both"}
        ]}"#,
        );
        assert_eq!(result.recommended_format_id.as_deref(), Some("combined"));
        let target =
            crate::playback::play_target(&result, "https://example.invalid", Some("video"))
                .unwrap();
        assert_eq!(target.audio_url.as_deref(), Some("https://cdn/a"));
        assert_eq!(
            crate::playback::progressive_options(&result.formats).len(),
            2
        );
    }

    #[test]
    fn generic_direct_file_without_codec_metadata_still_reaches_native_probe() {
        let result = resolve_formats(
            r#"{"formats":[
            {"format_id":"direct","ext":"mp4","protocol":"https","url":"https://cdn/video.mp4"}
        ]}"#,
        );
        assert_eq!(result.recommended_format_id.as_deref(), Some("direct"));
        let target =
            crate::playback::play_target(&result, "https://example.invalid", None).unwrap();
        assert!(target.audio_url.is_none());
    }
}
