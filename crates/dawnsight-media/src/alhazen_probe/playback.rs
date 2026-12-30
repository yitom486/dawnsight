//! Collect the raw ASS data alongside alhazen's lightweight fallback, in one
//! demux pass. Transcript callers keep using embedded_subtitle without this copy.
use super::{demux, open_file, subtitle_slots, MediaError, Path};
use alhazen_core::{
    demux::{Demuxer, Packet, StreamInfo, SubtitleCodec, SubtitleTrackInfo, TimedPacket},
    subtitle::{ass, SubtitleFormat, SubtitleTrack},
};
use std::time::Duration;

const SCRIPT_LIMIT: usize = 8 * 1024 * 1024;
const EVENT_LIMIT: usize = 50_000;

pub enum AssInput {
    Script(Vec<u8>),
    Matroska {
        header: Vec<u8>,
        packets: Vec<TimedPacket>,
    },
}

pub enum DisplaySubtitle {
    Text(SubtitleTrack),
    Styled {
        layout: ass::Track,
        raw: Option<AssInput>,
    },
}

impl DisplaySubtitle {
    pub fn sidecar(bytes: Vec<u8>) -> Self {
        let text = SubtitleTrack::parse_bytes(&bytes);
        if text.format() == Some(SubtitleFormat::Ass) && bytes.len() <= SCRIPT_LIMIT {
            let layout = ass::Track::parse_bytes(&bytes);
            // subrs accepts Unicode. For legacy encodings keep the core's
            // detected code page instead of replacing non-ASCII characters.
            let unicode = bytes.starts_with(&[0xff, 0xfe])
                || bytes.starts_with(&[0xfe, 0xff])
                || (!bytes.contains(&0) && std::str::from_utf8(&bytes).is_ok());
            return Self::Styled {
                layout,
                raw: unicode.then_some(AssInput::Script(bytes)),
            };
        }
        Self::Text(text)
    }
    pub fn text(&self) -> &SubtitleTrack {
        match self {
            Self::Text(t) => t,
            Self::Styled { layout, .. } => layout.text(),
        }
    }
}

// Tap only the selected stream, preserving original block timing and ReadOrder.
// Losing the optional copy must never truncate the text or trigger a second scan.
struct Capture {
    reader: Box<dyn Demuxer>,
    remaining: usize,
    raw: Option<AssInput>,
}

impl Demuxer for Capture {
    fn streams(&self) -> &[StreamInfo] {
        self.reader.streams()
    }
    fn subtitle_tracks(&self) -> &[SubtitleTrackInfo] {
        self.reader.subtitle_tracks()
    }
    fn seek(&mut self, t: Duration) -> alhazen_core::Result<Duration> {
        self.reader.seek(t)
    }
    fn next_packet(&mut self) -> alhazen_core::Result<Option<Packet>> {
        self.reader.next_packet()
    }
    fn next_packet_for(&mut self, id: u32) -> alhazen_core::Result<Option<TimedPacket>> {
        let next = self.reader.next_packet_for(id)?;
        if let (Some(AssInput::Matroska { packets, .. }), Some(sample)) = (&mut self.raw, &next) {
            let size = sample.packet.data.len();
            if size > self.remaining || packets.len() >= EVENT_LIMIT {
                self.raw = None;
            } else {
                self.remaining -= size;
                packets.push(sample.clone());
            }
        }
        Ok(next)
    }
}

pub fn display_subtitle(
    path: &Path,
    ordinal: usize,
) -> Result<Option<DisplaySubtitle>, MediaError> {
    let (format, mut reader) = open_file(path)?;
    let Some(info) = subtitle_slots(reader.as_ref())?
        .get(ordinal)
        .copied()
        .flatten()
    else {
        return Ok(None);
    };
    let id = info.id;
    if !info.is_text()
        || (format == demux::ContainerFormat::Mp4
            && super::scan_mp4_extras(path)
                .is_some_and(|extra| extra.chapter_track_ids.contains(&id)))
    {
        return Ok(None);
    }
    let error =
        |e: alhazen_core::Error| MediaError::probe_failed(Some(&format!("subtitle display: {e}")));
    if info.codec != SubtitleCodec::Ass || format != demux::ContainerFormat::Matroska {
        return Ok(alhazen_core::subtitle::extract_track(reader.as_mut(), id)
            .map_err(error)?
            .map(|item| DisplaySubtitle::Text(item.track)));
    }
    // Presentation order can differ from demux order. Match CodecPrivate
    // to the same container ID used for packets and the fallback layout.
    let header = reader
        .streams()
        .iter()
        .find(|s| s.id == id)
        .and_then(|s| s.extradata.as_deref())
        .unwrap_or_default();
    let remaining = SCRIPT_LIMIT.saturating_sub(header.len());
    let raw = (remaining > 0).then(|| AssInput::Matroska {
        header: header.to_vec(),
        packets: Vec::new(),
    });
    let mut capture = Capture {
        reader,
        remaining,
        raw,
    };
    Ok(ass::Track::extract(&mut capture, id)
        .map_err(error)?
        .map(|layout| DisplaySubtitle::Styled {
            layout,
            raw: capture.raw,
        }))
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
