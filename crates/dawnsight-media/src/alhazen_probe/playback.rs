//! Playback requests renderer input only for Matroska ASS/SSA. Text-only
//! callers use the same selection policy without retaining timed packets.
use super::{demux, select_subtitle, AttachmentFonts, MediaError, Path, SelectedSubtitle};
use alhazen_core::{
    demux::SubtitleCodec,
    subtitle::{ass, decode_text, ScanProgress, SubtitleFormat, SubtitleScan, SubtitleTrack},
};
use std::time::Duration;

pub enum AssInput {
    Script(Vec<u8>),
    Matroska(ass::RawTrack),
}

pub enum DisplaySubtitle {
    Text(SubtitleTrack),
    Styled {
        layout: ass::Track,
        raw: Option<AssInput>,
        fonts: Option<AttachmentFonts>,
    },
}

impl DisplaySubtitle {
    pub fn sidecar(bytes: Vec<u8>) -> Self {
        let decoded = decode_text(&bytes);
        if bytes.len() <= ass::RawLimits::default().max_bytes
            && SubtitleFormat::detect(&decoded) == Some(SubtitleFormat::Ass)
        {
            let layout = ass::Track::parse(&decoded);
            // subrs accepts Unicode. For legacy encodings keep the core's
            // detected code page instead of replacing non-ASCII characters.
            let unicode = bytes.starts_with(&[0xff, 0xfe])
                || bytes.starts_with(&[0xfe, 0xff])
                || (!bytes.contains(&0) && std::str::from_utf8(&bytes).is_ok());
            return Self::Styled {
                layout,
                raw: unicode.then_some(AssInput::Script(bytes)),
                fonts: None,
            };
        }
        Self::Text(SubtitleTrack::parse(&decoded))
    }
    pub fn text(&self) -> &SubtitleTrack {
        match self {
            Self::Text(t) => t,
            Self::Styled { layout, .. } => layout.text(),
        }
    }
}

pub fn display_subtitle(
    path: &Path,
    ordinal: usize,
) -> Result<Option<DisplaySubtitle>, MediaError> {
    display_subtitle_cancellable(path, ordinal, || false)
}

/// The caller owns selection identity. Obsolete scans never publish a partial track.
pub fn display_subtitle_cancellable(
    path: &Path,
    ordinal: usize,
    cancelled: impl Fn() -> bool,
) -> Result<Option<DisplaySubtitle>, MediaError> {
    if cancelled() {
        return Ok(None);
    }
    let Some(SelectedSubtitle {
        format,
        mut reader,
        info,
    }) = select_subtitle(path, ordinal)?
    else {
        return Ok(None);
    };
    if !info.is_text() || cancelled() {
        return Ok(None);
    }
    let error =
        |e: alhazen_core::Error| MediaError::probe_failed(Some(&format!("subtitle display: {e}")));
    if info.codec == SubtitleCodec::Ass && format == demux::ContainerFormat::Matroska {
        let result = ass::Track::extract_with_raw(
            reader.as_mut(),
            info.id,
            ass::RawLimits::default(),
            &cancelled,
        );
        if cancelled() {
            return Ok(None);
        }
        return Ok(result.map_err(error)?.map(|out| {
            // A full scan can discover unindexed fonts far past the probe window.
            // Keep that cursor only when a renderer can actually use its directory.
            let fonts = out
                .raw
                .as_ref()
                .and_then(|_| AttachmentFonts::from_scan(reader));
            DisplaySubtitle::Styled {
                layout: out.track,
                raw: out.raw.map(AssInput::Matroska),
                fonts,
            }
        }));
    }

    let mut scan = SubtitleScan::new(reader.as_mut(), |t| t.id == info.id).map_err(error)?;
    loop {
        match scan
            .advance_for(4096, Duration::from_millis(20), &cancelled)
            .map_err(error)?
        {
            ScanProgress::More => continue,
            ScanProgress::Cancelled => return Ok(None),
            ScanProgress::Complete => break,
        }
    }
    let selected = scan.finish().map_err(error)?.into_iter().next();
    if cancelled() {
        return Ok(None);
    }
    Ok(selected.map(|s| DisplaySubtitle::Text(s.track)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_and_legacy_sidecars_use_the_same_canonical_dialogue() {
        let style="[Script Info]\r\nScriptType: v4.00+\r\n[Events]\r\nDialogue: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,";
        let raw = format!("{style}東京, station");
        let le: Vec<_> = raw.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let be: Vec<_> = raw.encode_utf16().flat_map(u16::to_be_bytes).collect();
        for (data, native) in [
            (raw.as_bytes().to_vec(), true),
            ([vec![255, 254], le.clone()].concat(), true),
            ([vec![254, 255], be.clone()].concat(), true),
            (le, false),
            (be, false),
        ] {
            let track = DisplaySubtitle::sidecar(data);
            assert_eq!(track.text().cues()[0].plain_text(), "東京, station");
            assert_eq!(
                matches!(track, DisplaySubtitle::Styled { raw: Some(_), .. }),
                native
            );
        }
        let bytes = [style.as_bytes(), b"caf\xe9"].concat();
        let track = DisplaySubtitle::sidecar(bytes);
        assert!(matches!(track, DisplaySubtitle::Styled { raw: None, .. }));
        assert!(!track.text().cues().is_empty());
    }

    #[test]
    fn legacy_ssa_and_unstyled_formats_keep_text() {
        let data=b"[Script Info]\nScriptType: v4.00\n[Events]\nFormat: Marked, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: Marked=0,0:00:00.10,0:00:00.90,Default,,0,0,0,,Test";
        let track = DisplaySubtitle::sidecar(data.to_vec());
        assert_eq!(track.text().cues()[0].plain_text(), "Test");
        let track = DisplaySubtitle::sidecar(b"WEBVTT\n\n00:00.000 --> 00:01.000\nabc\n".to_vec());
        assert!(matches!(track, DisplaySubtitle::Text(_)));
    }
}
