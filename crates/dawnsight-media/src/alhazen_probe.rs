//! Pure-Rust media inspection built on `alhazen-core` demuxers plus lightweight
//! header-only Matroska/MP4 chapter and track-hint parsers (zero `ffprobe` spawn).

mod playback;
pub use playback::{display_subtitle, display_subtitle_cancellable, AssInput, DisplaySubtitle};
mod fonts;
pub use fonts::AttachmentFonts;

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use alhazen_core::backend::Registry;
use alhazen_core::demux::{
    self, Codec, ContainerFormat, PcmFormat, StreamInfo, StreamKind as CoreKind,
};
use alhazen_core::source::FileSource;

use crate::error::MediaError;
use crate::model::{MediaChapter, MediaInfo, MediaStream, StreamKind};

fn open_file(
    path: &Path,
    subtitles: bool,
) -> Result<(ContainerFormat, Box<dyn demux::Demuxer>), MediaError> {
    if !path.is_file() {
        return Err(MediaError::file_not_found(&path.to_string_lossy()));
    }

    let mut source = FileSource::open(path)
        .map_err(|error| MediaError::probe_failed(Some(&format!("alhazen open file: {error}"))))?;
    let format = demux::probe(&mut source)
        .map_err(|error| MediaError::probe_failed(Some(&format!("alhazen probe: {error}"))))?
        .ok_or_else(|| MediaError::invalid_media(Some("unsupported container format")))?;

    if subtitles && format == ContainerFormat::Matroska {
        let reader = demux::MatroskaDemuxer::open_for_subtitles(Box::new(source))
            .map_err(|e| MediaError::probe_failed(Some(&format!("subtitle reader: {e}"))))?;
        return Ok((format, Box::new(reader)));
    }
    let registry = Registry::empty_with_native();
    let demuxer = registry
        .open_demuxer(
            &alhazen_core::Source::File(path.to_path_buf()),
            format,
            Box::new(source),
            None,
        )
        .map_err(|error| MediaError::probe_failed(Some(&format!("alhazen demux: {error}"))))?;

    Ok((format, demuxer))
}

struct SelectedSubtitle {
    reader: Box<dyn demux::Demuxer>,
    format: ContainerFormat,
    info: demux::SubtitleTrackInfo,
}

// Playback, search and AI must interpret saved ordinals and chapter slots identically.
fn select_subtitle(path: &Path, ordinal: usize) -> Result<Option<SelectedSubtitle>, MediaError> {
    let (format, reader) = open_file(path, true)?;
    let Some(info) = subtitle_slots(reader.as_ref())?
        .get(ordinal)
        .copied()
        .flatten()
    else {
        return Ok(None);
    };
    // Old saved choices can address a chapter slot without listing tracks first.
    if format == ContainerFormat::Mp4
        && scan_mp4_extras(path).is_some_and(|extra| extra.chapter_track_ids.contains(&info.id))
    {
        return Ok(None);
    }
    Ok(Some(SelectedSubtitle {
        format,
        info: info.clone(),
        reader,
    }))
}

/// Extract a Dawnsight stream ordinal on its own cursor. No text is available
/// for bitmap tracks or non-subtitle streams.
pub fn embedded_text(
    path: &Path,
    ordinal: usize,
) -> Result<Option<alhazen_core::subtitle::SubtitleTrack>, MediaError> {
    Ok(embedded_subtitle(path, ordinal)?.and_then(|subtitle| subtitle.track))
}

/// The selected stream and its text come from the same reader. A listed
/// bitmap track has metadata but no text. An invalid ordinal has neither.
pub struct EmbeddedSubtitle {
    pub codec_name: String,
    pub language: Option<String>,
    pub track: Option<alhazen_core::subtitle::SubtitleTrack>,
}

pub fn embedded_subtitle(
    path: &Path,
    ordinal: usize,
) -> Result<Option<EmbeddedSubtitle>, MediaError> {
    let Some(SelectedSubtitle {
        mut reader, info, ..
    }) = select_subtitle(path, ordinal)?
    else {
        return Ok(None);
    };
    let mut selected = EmbeddedSubtitle {
        codec_name: subtitle_codec(&info).0,
        language: info.language.clone(),
        track: None,
    };
    if info.is_text() {
        let id = info.id;
        let item = alhazen_core::subtitle::extract_track(reader.as_mut(), id)
            .map_err(|error| MediaError::probe_failed(Some(&format!("alhazen subtitle: {error}"))))?
            .ok_or_else(|| MediaError::probe_failed(Some("missing selected subtitle")))?;
        selected.track = Some(item.track);
    }
    Ok(Some(selected))
}

/// Probe a local media file without touching the playback cursor.
pub fn probe_file(path: &Path) -> Result<MediaInfo, MediaError> {
    let (format, demuxer) = open_file(path, false)?;
    let size_bytes = std::fs::metadata(path).ok().map(|meta| meta.len());
    let core_streams = demuxer.streams();
    if core_streams.is_empty() {
        return Err(MediaError::invalid_media(Some(
            "no streams found in media file",
        )));
    }

    let extra = match format {
        ContainerFormat::Matroska => scan_matroska_extras(path).unwrap_or_default(),
        ContainerFormat::Mp4 => scan_mp4_extras(path).unwrap_or_default(),
        _ => ContainerExtras::default(),
    };

    let duration_ms = core_streams
        .iter()
        .filter_map(|stream| stream.duration.map(|d| d.as_millis() as u64))
        .max()
        .filter(|&ms| ms > 0)
        .or(extra.duration_ms);

    let bit_rate = match (size_bytes, duration_ms) {
        (Some(bytes), Some(ms)) if ms > 0 => Some(bytes.saturating_mul(8_000) / ms),
        _ => None,
    };

    let subtitles = subtitle_slots(demuxer.as_ref())?;
    let mut streams = Vec::with_capacity(core_streams.len());
    for (ordinal, stream) in core_streams.iter().enumerate() {
        let mapped = map_stream(ordinal as u32, stream, &extra);
        let mapped = with_subtitle_metadata(mapped, subtitles[ordinal], &extra);
        streams.push(mapped);
    }

    let mut chapters = extra.chapters;
    fill_chapter_ends(&mut chapters, duration_ms);

    let (format_name, format_long_name) = format_names(format);

    Ok(MediaInfo {
        path: path.to_string_lossy().to_string(),
        format_name: Some(format_name.to_string()),
        format_long_name: Some(format_long_name.to_string()),
        duration_ms,
        size_bytes,
        bit_rate,
        streams,
        chapters,
    })
}

fn format_names(format: ContainerFormat) -> (&'static str, &'static str) {
    match format {
        ContainerFormat::Matroska => ("matroska,webm", "Matroska / WebM"),
        ContainerFormat::Mp4 => ("mov,mp4,m4a,3gp,3g2,mj2", "QuickTime / MOV"),
        ContainerFormat::MpegTs => ("mpegts", "MPEG-TS (MPEG-2 Transport Stream)"),
        ContainerFormat::Flac => ("flac", "raw FLAC"),
        ContainerFormat::Wav => ("wav", "WAV / WAVE (Waveform Audio)"),
        ContainerFormat::Ogg => ("ogg", "Ogg"),
        ContainerFormat::Mp3 => ("mp3", "MP2/3 (MPEG audio layer 2/3)"),
        ContainerFormat::Adts => ("aac", "raw ADTS AAC (Advanced Audio Coding)"),
    }
}

fn map_stream(index: u32, stream: &StreamInfo, extra: &ContainerExtras) -> MediaStream {
    let kind = map_kind(stream.kind);
    let (codec_name, codec_long_name) = map_codec(&stream.codec);

    let frame_rate = if kind == StreamKind::Video {
        extra.fps_by_track_id.get(&stream.id).copied()
    } else {
        None
    };

    MediaStream {
        index,
        kind,
        codec_name: Some(codec_name),
        codec_long_name: Some(codec_long_name),
        width: (stream.width > 0).then_some(stream.width),
        height: (stream.height > 0).then_some(stream.height),
        frame_rate,
        sample_rate: (stream.sample_rate > 0).then_some(stream.sample_rate),
        channels: (stream.channels > 0).then_some(u32::from(stream.channels)),
        bit_rate: None,
        language: stream.audio_language.clone(),
        subtitle_title: None,
        subtitle_forced: false,
        subtitle_text: false,
        subtitle_packets: None,
    }
}

/// Full-list ordinals are persisted in episode selections. Keep the player's
/// audio/video slots fixed and fill only the subtitle slots in container order.
/// MP4 stream IDs may sort differently from the file's subtitle order.
fn subtitle_slots(
    reader: &dyn demux::Demuxer,
) -> Result<Vec<Option<&alhazen_core::subtitle::SubtitleTrackInfo>>, MediaError> {
    let tracks = reader.subtitle_tracks();
    let mut seen: HashMap<_, _> = tracks.iter().map(|track| (track.id, false)).collect();
    if seen.len() != tracks.len() {
        return Err(MediaError::probe_failed(Some(
            "duplicate subtitle descriptor",
        )));
    }
    let mut ordered = tracks.iter();
    let mut slots = Vec::with_capacity(reader.streams().len());
    for stream in reader.streams() {
        if let Some(found) = seen.get_mut(&stream.id) {
            if *found || stream.kind != CoreKind::Other {
                return Err(MediaError::probe_failed(Some(
                    "conflicting subtitle stream ID",
                )));
            }
            *found = true;
            slots.push(ordered.next());
        } else {
            slots.push(None);
        }
    }
    if ordered.next().is_some() {
        return Err(MediaError::probe_failed(Some("missing subtitle stream")));
    }
    Ok(slots)
}

fn with_subtitle_metadata(
    mut stream: MediaStream,
    info: Option<&alhazen_core::subtitle::SubtitleTrackInfo>,
    extra: &ContainerExtras,
) -> MediaStream {
    let Some(info) = info else { return stream };
    // Use the descriptor ID after restoring container order. A chapter track
    // occupies a stream slot, but must never become dialogue for the player or AI.
    if extra.chapter_track_ids.contains(&info.id) {
        stream.kind = StreamKind::Data;
        stream.codec_name = Some("bin_data".into());
        stream.codec_long_name = Some("QuickTime chapter titles".into());
        return stream;
    }
    let (name, description) = subtitle_codec(info);
    stream.kind = StreamKind::Subtitle;
    stream.codec_name = Some(name);
    stream.codec_long_name = Some(description);
    stream.language.clone_from(&info.language);
    stream.subtitle_title.clone_from(&info.name);
    stream.subtitle_forced = info.forced;
    stream.subtitle_text = info.is_text();
    stream.subtitle_packets = extra.packets_by_track_id.get(&info.id).copied();
    stream
}

fn subtitle_codec(info: &alhazen_core::subtitle::SubtitleTrackInfo) -> (String, String) {
    use alhazen_core::subtitle::SubtitleCodec;
    let tag = match &info.codec {
        SubtitleCodec::SubRip => "S_TEXT/UTF8",
        SubtitleCodec::WebVtt | SubtitleCodec::Mp4WebVtt => "wvtt",
        SubtitleCodec::Ass => "S_TEXT/ASS",
        SubtitleCodec::Tx3g => "tx3g",
        SubtitleCodec::Pgs => "S_HDMV/PGS",
        SubtitleCodec::Other(raw) => raw.as_str(),
        _ => "unknown",
    };
    map_other_codec(tag)
}

fn map_kind(kind: CoreKind) -> StreamKind {
    match kind {
        CoreKind::Video => StreamKind::Video,
        CoreKind::Audio => StreamKind::Audio,
        CoreKind::Other => StreamKind::Unknown,
    }
}

fn map_codec(codec: &Codec) -> (String, String) {
    match codec {
        Codec::Av1 => ("av1".into(), "Alliance for Open Media AV1".into()),
        Codec::Vp9 => ("vp9".into(), "Google VP9".into()),
        Codec::Vp8 => ("vp8".into(), "On2 VP8".into()),
        Codec::H264 => ("h264".into(), "H.264 / AVC / MPEG-4 AVC".into()),
        Codec::Hevc => ("hevc".into(), "H.265 / HEVC".into()),
        Codec::ProRes => ("prores".into(), "Apple ProRes".into()),
        Codec::Opus => ("opus".into(), "Opus".into()),
        Codec::Vorbis => ("vorbis".into(), "Vorbis".into()),
        Codec::Aac => ("aac".into(), "AAC (Advanced Audio Coding)".into()),
        Codec::Mp3 => ("mp3".into(), "MP3 (MPEG audio layer 3)".into()),
        Codec::Ac3 => ("ac3".into(), "ATSC A/52A (AC-3)".into()),
        Codec::Eac3 => ("eac3".into(), "ATSC A/52 E-AC-3".into()),
        Codec::Flac => ("flac".into(), "FLAC (Free Lossless Audio Codec)".into()),
        Codec::TrueHd => ("truehd".into(), "Dolby TrueHD".into()),
        Codec::Dts => ("dts".into(), "DTS (Digital Theater Systems)".into()),
        Codec::Alac => ("alac".into(), "ALAC (Apple Lossless Audio Codec)".into()),
        Codec::Pcm(pcm) => {
            let name = pcm_codec_name(*pcm);
            (name.clone(), format!("PCM ({name})"))
        }
        Codec::Other(raw) => map_other_codec(raw),
    }
}

fn map_other_codec(raw: &str) -> (String, String) {
    match raw {
        "S_HDMV/PGS" => (
            "hdmv_pgs_subtitle".into(),
            "HDMV Presentation Graphic Stream".into(),
        ),
        "S_VOBSUB" => ("dvd_subtitle".into(), "DVD subtitles".into()),
        "S_DVBSUB" => ("dvb_subtitle".into(), "DVB subtitles".into()),
        "S_TEXT/UTF8" | "S_TEXT/ASCII" => ("subrip".into(), "SubRip subtitle".into()),
        "S_TEXT/WEBVTT" => ("webvtt".into(), "WebVTT subtitle".into()),
        "S_TEXT/ASS" | "S_TEXT/SSA" => ("ass".into(), "ASS (Advanced SSA) subtitle".into()),
        "tx3g" | "text" => ("mov_text".into(), "3GPP Timed Text subtitle".into()),
        "wvtt" => ("webvtt".into(), "WebVTT subtitle".into()),
        other => {
            let normalized = other.to_ascii_lowercase();
            (normalized, other.to_string())
        }
    }
}

fn pcm_codec_name(pcm: PcmFormat) -> String {
    let prefix = if pcm.float {
        "f"
    } else if pcm.signed {
        "s"
    } else {
        "u"
    };
    let bits = if pcm.bits == 0 { 16 } else { pcm.bits };
    if bits <= 8 {
        format!("pcm_{prefix}{bits}")
    } else {
        let endian = if pcm.big_endian { "be" } else { "le" };
        format!("pcm_{prefix}{bits}{endian}")
    }
}

fn fill_chapter_ends(chapters: &mut [MediaChapter], duration_ms: Option<u64>) {
    chapters.sort_by_key(|chapter| chapter.start_ms);
    for i in 0..chapters.len() {
        if chapters[i].end_ms.is_none() {
            let next_start = chapters.get(i + 1).map(|next| next.start_ms);
            chapters[i].end_ms = next_start
                .or(duration_ms)
                .filter(|&end| end > chapters[i].start_ms);
        }
    }
}

#[derive(Default)]
struct ContainerExtras {
    duration_ms: Option<u64>,
    fps_by_track_id: HashMap<u32, f64>,
    packets_by_track_id: HashMap<u32, u32>,
    chapter_track_ids: HashSet<u32>,
    chapters: Vec<MediaChapter>,
}

// ---------------------------------------------------------------------------
// Header-only Matroska EBML scanner (Tracks DefaultDuration, Chapters, Tags).
// Skips Cluster payloads so large MKV files complete in a few milliseconds.
// ---------------------------------------------------------------------------

mod mkv_id {
    pub const EBML: u32 = 0x1A45_DFA3;
    pub const SEGMENT: u32 = 0x1853_8067;
    pub const SEEK_HEAD: u32 = 0x114D_9B74;
    pub const SEEK: u32 = 0x4DBB;
    pub const SEEK_ID: u32 = 0x53AB;
    pub const SEEK_POSITION: u32 = 0x53AC;
    pub const TRACKS: u32 = 0x1654_AE6B;
    pub const TRACK_ENTRY: u32 = 0xAE;
    pub const TRACK_NUMBER: u32 = 0xD7;
    pub const TRACK_UID: u32 = 0x73C5;
    pub const DEFAULT_DURATION: u32 = 0x0023_E383;
    pub const CHAPTERS: u32 = 0x1043_A770;
    pub const EDITION_ENTRY: u32 = 0x45B9;
    pub const CHAPTER_ATOM: u32 = 0xB6;
    pub const CHAPTER_UID: u32 = 0x73C4;
    pub const CHAPTER_TIME_START: u32 = 0x91;
    pub const CHAPTER_TIME_END: u32 = 0x92;
    pub const CHAPTER_DISPLAY: u32 = 0x80;
    pub const CHAP_STRING: u32 = 0x85;
    pub const TAGS: u32 = 0x1254_C367;
    pub const TAG: u32 = 0x7373;
    pub const TARGETS: u32 = 0x63C0;
    pub const TAG_TRACK_UID: u32 = 0x63C5;
    pub const SIMPLE_TAG: u32 = 0x67C8;
    pub const TAG_NAME: u32 = 0x45A3;
    pub const TAG_STRING: u32 = 0x4487;
    pub const CLUSTER: u32 = 0x1F43_B675;
}

const MAX_META_ELEMENT_BYTES: u64 = 16 * 1024 * 1024;

struct EbmlHeader {
    id: u32,
    data_start: u64,
    size: Option<u64>,
}

fn read_ebml_id(file: &mut File, limit: u64) -> Option<u32> {
    let pos = file.stream_position().ok()?;
    if pos >= limit {
        return None;
    }
    let mut first = [0u8; 1];
    if file.read(&mut first).ok()? == 0 {
        return None;
    }
    let len = first[0].leading_zeros() as usize + 1;
    if len == 0 || len > 4 || pos + len as u64 > limit {
        return None;
    }
    let mut val = u32::from(first[0]);
    for _ in 1..len {
        let mut b = [0u8; 1];
        file.read_exact(&mut b).ok()?;
        val = (val << 8) | u32::from(b[0]);
    }
    Some(val)
}

fn read_ebml_size(file: &mut File, limit: u64) -> Option<Option<u64>> {
    let pos = file.stream_position().ok()?;
    if pos >= limit {
        return None;
    }
    let mut first = [0u8; 1];
    file.read_exact(&mut first).ok()?;
    let len = first[0].leading_zeros() as usize + 1;
    if len == 0 || len > 8 || pos + len as u64 > limit {
        return None;
    }
    let mask = if len == 8 { 0 } else { (1u8 << (8 - len)) - 1 };
    let mut val = u64::from(first[0] & mask);
    let mut all_ones = (first[0] & mask) == mask;
    for _ in 1..len {
        let mut b = [0u8; 1];
        file.read_exact(&mut b).ok()?;
        if b[0] != 0xFF {
            all_ones = false;
        }
        val = (val << 8) | u64::from(b[0]);
    }
    Some(if all_ones { None } else { Some(val) })
}

fn read_ebml_header(file: &mut File, limit: u64) -> Option<EbmlHeader> {
    let id = read_ebml_id(file, limit)?;
    let size = read_ebml_size(file, limit)?;
    let data_start = file.stream_position().ok()?;
    Some(EbmlHeader {
        id,
        data_start,
        size,
    })
}

fn read_uint(file: &mut File, size: u64) -> Option<u64> {
    if size > 8 {
        return None;
    }
    let mut buf = [0u8; 8];
    let n = size as usize;
    file.read_exact(&mut buf[8 - n..]).ok()?;
    Some(u64::from_be_bytes(buf))
}

fn read_utf8(file: &mut File, size: u64) -> Option<String> {
    if size > 64 * 1024 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    file.read_exact(&mut buf).ok()?;
    let s = String::from_utf8_lossy(&buf)
        .trim_end_matches('\0')
        .to_string();
    Some(s)
}

fn scan_matroska_extras(path: &Path) -> Option<ContainerExtras> {
    let mut file = File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();

    let ebml = read_ebml_header(&mut file, file_len)?;
    if ebml.id != mkv_id::EBML {
        return None;
    }
    file.seek(SeekFrom::Start(ebml.data_start + ebml.size?))
        .ok()?;

    let seg = read_ebml_header(&mut file, file_len)?;
    if seg.id != mkv_id::SEGMENT {
        return None;
    }
    let seg_start = seg.data_start;
    let seg_end = seg
        .size
        .map(|s| seg_start.saturating_add(s).min(file_len))
        .unwrap_or(file_len);

    let mut extras = ContainerExtras::default();
    let mut uid_to_track_num: HashMap<u64, u32> = HashMap::new();
    let mut seek_targets: Vec<(u32, u64)> = Vec::new();
    let mut saw_tracks = false;
    let mut saw_chapters = false;
    let mut saw_tags = false;

    // Walk top-level children before the first Cluster.
    while let Some(h) = read_ebml_header(&mut file, seg_end) {
        if h.id == mkv_id::CLUSTER {
            break;
        }
        let Some(size) = h.size else {
            break;
        };
        let end = h.data_start.saturating_add(size).min(seg_end);
        match h.id {
            mkv_id::SEEK_HEAD if size <= MAX_META_ELEMENT_BYTES => {
                parse_mkv_seek_head(&mut file, end, &mut seek_targets);
            }
            mkv_id::TRACKS if size <= MAX_META_ELEMENT_BYTES => {
                saw_tracks = true;
                parse_mkv_tracks(&mut file, end, &mut extras, &mut uid_to_track_num);
            }
            mkv_id::CHAPTERS if size <= MAX_META_ELEMENT_BYTES => {
                saw_chapters = true;
                parse_mkv_chapters(&mut file, end, &mut extras.chapters);
            }
            mkv_id::TAGS if size <= MAX_META_ELEMENT_BYTES => {
                saw_tags = true;
                parse_mkv_tags(&mut file, end, &uid_to_track_num, &mut extras);
            }
            _ => {}
        }
        file.seek(SeekFrom::Start(end)).ok()?;
    }

    // Follow SeekHead pointers for Tracks / Chapters / Tags stored after Clusters (common in mkvmerge).
    for (want_id, rel_pos) in seek_targets {
        let already = match want_id {
            mkv_id::TRACKS => saw_tracks,
            mkv_id::CHAPTERS => saw_chapters,
            mkv_id::TAGS => saw_tags,
            _ => true,
        };
        if already {
            continue;
        }
        let abs = seg_start.saturating_add(rel_pos);
        if abs >= seg_end || file.seek(SeekFrom::Start(abs)).is_err() {
            continue;
        }
        let Some(h) = read_ebml_header(&mut file, seg_end) else {
            continue;
        };
        let Some(size) = h.size.filter(|&s| s <= MAX_META_ELEMENT_BYTES) else {
            continue;
        };
        let end = h.data_start.saturating_add(size).min(seg_end);
        match h.id {
            mkv_id::TRACKS => {
                saw_tracks = true;
                parse_mkv_tracks(&mut file, end, &mut extras, &mut uid_to_track_num);
            }
            mkv_id::CHAPTERS => {
                saw_chapters = true;
                parse_mkv_chapters(&mut file, end, &mut extras.chapters);
            }
            mkv_id::TAGS => {
                saw_tags = true;
                parse_mkv_tags(&mut file, end, &uid_to_track_num, &mut extras);
            }
            _ => {}
        }
    }

    Some(extras)
}

fn parse_mkv_seek_head(file: &mut File, end: u64, out: &mut Vec<(u32, u64)>) {
    while let Some(h) = read_ebml_header(file, end) {
        let Some(size) = h.size else { break };
        let child_end = h.data_start.saturating_add(size).min(end);
        if h.id == mkv_id::SEEK {
            let mut target_id = None;
            let mut target_pos = None;
            while let Some(c) = read_ebml_header(file, child_end) {
                let Some(csize) = c.size else { break };
                let cend = c.data_start.saturating_add(csize).min(child_end);
                match c.id {
                    mkv_id::SEEK_ID if csize <= 4 => {
                        target_id = read_uint(file, csize).map(|v| v as u32);
                    }
                    mkv_id::SEEK_POSITION if csize <= 8 => {
                        target_pos = read_uint(file, csize);
                    }
                    _ => {}
                }
                if file.seek(SeekFrom::Start(cend)).is_err() {
                    break;
                }
            }
            if let (Some(id), Some(pos)) = (target_id, target_pos) {
                if matches!(id, mkv_id::TRACKS | mkv_id::CHAPTERS | mkv_id::TAGS) {
                    out.push((id, pos));
                }
            }
        }
        if file.seek(SeekFrom::Start(child_end)).is_err() {
            break;
        }
    }
}

fn parse_mkv_tracks(
    file: &mut File,
    end: u64,
    extras: &mut ContainerExtras,
    uid_to_track_num: &mut HashMap<u64, u32>,
) {
    while let Some(h) = read_ebml_header(file, end) {
        let Some(size) = h.size else { break };
        let child_end = h.data_start.saturating_add(size).min(end);
        if h.id == mkv_id::TRACK_ENTRY {
            let mut track_num = None;
            let mut track_uid = None;
            let mut default_duration_ns = None;
            while let Some(c) = read_ebml_header(file, child_end) {
                let Some(csize) = c.size else { break };
                let cend = c.data_start.saturating_add(csize).min(child_end);
                match c.id {
                    mkv_id::TRACK_NUMBER => {
                        track_num = read_uint(file, csize).and_then(|v| u32::try_from(v).ok());
                    }
                    mkv_id::TRACK_UID => {
                        track_uid = read_uint(file, csize);
                    }
                    mkv_id::DEFAULT_DURATION => {
                        default_duration_ns = read_uint(file, csize).filter(|&ns| ns > 0);
                    }
                    _ => {}
                }
                if file.seek(SeekFrom::Start(cend)).is_err() {
                    break;
                }
            }
            if let Some(num) = track_num {
                if let Some(uid) = track_uid {
                    uid_to_track_num.insert(uid, num);
                }
                if let Some(ns) = default_duration_ns {
                    let fps = 1_000_000_000.0 / ns as f64;
                    if fps.is_finite() && fps > 0.0 && fps <= 1000.0 {
                        extras.fps_by_track_id.insert(num, fps);
                    }
                }
            }
        }
        if file.seek(SeekFrom::Start(child_end)).is_err() {
            break;
        }
    }
}

fn parse_mkv_chapters(file: &mut File, end: u64, chapters: &mut Vec<MediaChapter>) {
    while let Some(h) = read_ebml_header(file, end) {
        let Some(size) = h.size else { break };
        let child_end = h.data_start.saturating_add(size).min(end);
        if h.id == mkv_id::EDITION_ENTRY {
            // Read the first edition only (avoids mixing alternate ordered editions).
            if chapters.is_empty() {
                parse_mkv_edition(file, child_end, chapters);
            }
        }
        if file.seek(SeekFrom::Start(child_end)).is_err() {
            break;
        }
    }
}

fn parse_mkv_edition(file: &mut File, end: u64, chapters: &mut Vec<MediaChapter>) {
    while let Some(h) = read_ebml_header(file, end) {
        let Some(size) = h.size else { break };
        let child_end = h.data_start.saturating_add(size).min(end);
        if h.id == mkv_id::CHAPTER_ATOM {
            let mut uid = None;
            let mut start_ms = None;
            let mut end_ms = None;
            let mut title = None;
            while let Some(c) = read_ebml_header(file, child_end) {
                let Some(csize) = c.size else { break };
                let cend = c.data_start.saturating_add(csize).min(child_end);
                match c.id {
                    mkv_id::CHAPTER_UID => {
                        uid = read_uint(file, csize).and_then(|v| u32::try_from(v).ok());
                    }
                    mkv_id::CHAPTER_TIME_START => {
                        start_ms = read_uint(file, csize).map(|ns| ns / 1_000_000);
                    }
                    mkv_id::CHAPTER_TIME_END => {
                        end_ms = read_uint(file, csize).map(|ns| ns / 1_000_000);
                    }
                    mkv_id::CHAPTER_DISPLAY if title.is_none() => {
                        title = parse_mkv_chapter_display(file, cend);
                    }
                    _ => {}
                }
                if file.seek(SeekFrom::Start(cend)).is_err() {
                    break;
                }
            }
            if let Some(start) = start_ms {
                let fallback_id = chapters.len() as u32;
                chapters.push(MediaChapter {
                    id: uid.unwrap_or(fallback_id),
                    start_ms: start,
                    end_ms: end_ms.filter(|&e| e > start),
                    title,
                });
            }
        }
        if file.seek(SeekFrom::Start(child_end)).is_err() {
            break;
        }
    }
}

fn parse_mkv_chapter_display(file: &mut File, end: u64) -> Option<String> {
    let mut found = None;
    while let Some(h) = read_ebml_header(file, end) {
        let Some(size) = h.size else { break };
        let child_end = h.data_start.saturating_add(size).min(end);
        if h.id == mkv_id::CHAP_STRING && found.is_none() {
            found = read_utf8(file, size).filter(|s| !s.trim().is_empty());
        }
        if file.seek(SeekFrom::Start(child_end)).is_err() {
            break;
        }
    }
    found
}

fn parse_mkv_tags(
    file: &mut File,
    end: u64,
    uid_to_track_num: &HashMap<u64, u32>,
    extras: &mut ContainerExtras,
) {
    while let Some(h) = read_ebml_header(file, end) {
        let Some(size) = h.size else { break };
        let child_end = h.data_start.saturating_add(size).min(end);
        if h.id == mkv_id::TAG {
            let mut target_uids = Vec::new();
            let mut frames_count: Option<u32> = None;
            while let Some(c) = read_ebml_header(file, child_end) {
                let Some(csize) = c.size else { break };
                let cend = c.data_start.saturating_add(csize).min(child_end);
                match c.id {
                    mkv_id::TARGETS => {
                        while let Some(t) = read_ebml_header(file, cend) {
                            let Some(tsize) = t.size else { break };
                            let tend = t.data_start.saturating_add(tsize).min(cend);
                            if t.id == mkv_id::TAG_TRACK_UID {
                                if let Some(uid) = read_uint(file, tsize) {
                                    target_uids.push(uid);
                                }
                            }
                            if file.seek(SeekFrom::Start(tend)).is_err() {
                                break;
                            }
                        }
                    }
                    mkv_id::SIMPLE_TAG => {
                        let mut name = None;
                        let mut value = None;
                        while let Some(s) = read_ebml_header(file, cend) {
                            let Some(ssize) = s.size else { break };
                            let send = s.data_start.saturating_add(ssize).min(cend);
                            match s.id {
                                mkv_id::TAG_NAME => name = read_utf8(file, ssize),
                                mkv_id::TAG_STRING => value = read_utf8(file, ssize),
                                _ => {}
                            }
                            if file.seek(SeekFrom::Start(send)).is_err() {
                                break;
                            }
                        }
                        if matches!(
                            name.as_deref(),
                            Some("NUMBER_OF_FRAMES" | "NUMBER_OF_FRAMES-eng")
                        ) {
                            if let Some(count) = value.and_then(|v| v.trim().parse::<u32>().ok()) {
                                frames_count = Some(count);
                            }
                        }
                    }
                    _ => {}
                }
                if file.seek(SeekFrom::Start(cend)).is_err() {
                    break;
                }
            }
            if let Some(count) = frames_count {
                for uid in target_uids {
                    if let Some(&track_num) = uid_to_track_num.get(&uid) {
                        extras.packets_by_track_id.entry(track_num).or_insert(count);
                    }
                }
            }
        }
        if file.seek(SeekFrom::Start(child_end)).is_err() {
            break;
        }
    }
}

// ---------------------------------------------------------------------------
// Header-only MP4 box scanner (`moov/udta/chpl` Nero chapters + track fps/sample counts).
// ---------------------------------------------------------------------------

/// Each header consumes at least eight bytes. A zero-length payload (for
/// example a muxer's empty free box before mdat) still advances the cursor.
fn read_mp4_box_header(file: &mut File, limit: u64) -> Option<([u8; 4], u64, u64)> {
    let start = file.stream_position().ok()?;
    if start + 8 > limit {
        return None;
    }
    let mut head = [0u8; 8];
    file.read_exact(&mut head).ok()?;
    let size32 = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
    let fourcc = [head[4], head[5], head[6], head[7]];
    let (data_start, box_end) = match size32 {
        0 => (start + 8, limit),
        1 => {
            if start + 16 > limit {
                return None;
            }
            let mut ext = [0u8; 8];
            file.read_exact(&mut ext).ok()?;
            let size64 = u64::from_be_bytes(ext);
            if size64 < 16 {
                return None;
            }
            (start + 16, start.saturating_add(size64).min(limit))
        }
        n if n >= 8 => (start + 8, start.saturating_add(u64::from(n)).min(limit)),
        _ => return None,
    };
    Some((fourcc, data_start, box_end))
}

fn scan_mp4_extras(path: &Path) -> Option<ContainerExtras> {
    let mut file = File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    let mut extras = ContainerExtras::default();

    while let Some((fourcc, data_start, box_end)) = read_mp4_box_header(&mut file, file_len) {
        if &fourcc == b"moov" {
            parse_mp4_moov(&mut file, data_start, box_end, &mut extras);
            break;
        }
        if file.seek(SeekFrom::Start(box_end)).is_err() {
            break;
        }
    }

    Some(extras)
}

fn parse_mp4_moov(file: &mut File, start: u64, end: u64, extras: &mut ContainerExtras) {
    if file.seek(SeekFrom::Start(start)).is_err() {
        return;
    }
    while let Some((fourcc, data_start, box_end)) = read_mp4_box_header(file, end) {
        match &fourcc {
            b"udta" => parse_mp4_udta(file, data_start, box_end, &mut extras.chapters),
            b"trak" => parse_mp4_trak(file, data_start, box_end, extras),
            _ => {}
        }
        if file.seek(SeekFrom::Start(box_end)).is_err() {
            break;
        }
    }
}

fn parse_mp4_udta(file: &mut File, start: u64, end: u64, chapters: &mut Vec<MediaChapter>) {
    if file.seek(SeekFrom::Start(start)).is_err() {
        return;
    }
    while let Some((fourcc, data_start, box_end)) = read_mp4_box_header(file, end) {
        if &fourcc == b"chpl" && chapters.is_empty() {
            parse_mp4_chpl(file, data_start, box_end, chapters);
        }
        if file.seek(SeekFrom::Start(box_end)).is_err() {
            break;
        }
    }
}

/// Nero `chpl` box: version(1) + flags(3) + [reserved(4) if version==1] + count(1 or 4) +
/// repeated (start_100ns: u64 BE, title_len: u8, title_utf8: [u8; title_len]).
fn parse_mp4_chpl(file: &mut File, start: u64, end: u64, chapters: &mut Vec<MediaChapter>) {
    let len = end.saturating_sub(start);
    if !(8..=MAX_META_ELEMENT_BYTES).contains(&len) {
        return;
    }
    let mut buf = vec![0u8; len as usize];
    if file.seek(SeekFrom::Start(start)).is_err() || file.read_exact(&mut buf).is_err() {
        return;
    }
    let version = buf[0];
    let (count, mut pos) = if version == 1 {
        if buf.len() < 9 {
            return;
        }
        (buf[8] as usize, 9usize)
    } else {
        if buf.len() < 5 {
            return;
        }
        (buf[4] as usize, 5usize)
    };
    for i in 0..count {
        if pos + 9 > buf.len() {
            break;
        }
        let start_100ns = u64::from_be_bytes([
            buf[pos],
            buf[pos + 1],
            buf[pos + 2],
            buf[pos + 3],
            buf[pos + 4],
            buf[pos + 5],
            buf[pos + 6],
            buf[pos + 7],
        ]);
        let title_len = buf[pos + 8] as usize;
        pos += 9;
        if pos + title_len > buf.len() {
            break;
        }
        let title_raw = String::from_utf8_lossy(&buf[pos..pos + title_len])
            .trim()
            .to_string();
        pos += title_len;
        chapters.push(MediaChapter {
            id: i as u32,
            start_ms: start_100ns / 10_000,
            end_ms: None,
            title: (!title_raw.is_empty()).then_some(title_raw),
        });
    }
}

fn parse_mp4_trak(file: &mut File, start: u64, end: u64, extras: &mut ContainerExtras) {
    if file.seek(SeekFrom::Start(start)).is_err() {
        return;
    }
    let mut track_id: Option<u32> = None;
    let mut timescale: Option<u32> = None;
    let mut duration: Option<u64> = None;
    let mut sample_count: Option<u32> = None;

    while let Some((fourcc, data_start, box_end)) = read_mp4_box_header(file, end) {
        match &fourcc {
            b"tkhd" => {
                track_id = parse_mp4_tkhd_id(file, data_start, box_end);
            }
            b"tref" => parse_mp4_track_references(file, box_end, &mut extras.chapter_track_ids),
            b"mdia" => {
                parse_mp4_mdia(
                    file,
                    data_start,
                    box_end,
                    &mut timescale,
                    &mut duration,
                    &mut sample_count,
                );
            }
            _ => {}
        }
        if file.seek(SeekFrom::Start(box_end)).is_err() {
            break;
        }
    }

    if let Some(id) = track_id {
        if let Some(count) = sample_count.filter(|&c| c > 0) {
            extras.packets_by_track_id.insert(id, count);
            if let (Some(ts), Some(dur)) =
                (timescale.filter(|&t| t > 0), duration.filter(|&d| d > 0))
            {
                let secs = dur as f64 / ts as f64;
                if secs > 0.0 {
                    let fps = count as f64 / secs;
                    if fps.is_finite() && fps > 0.0 && fps <= 1000.0 {
                        extras.fps_by_track_id.insert(id, fps);
                    }
                }
            }
        }
    }
}

/// QuickTime chapter titles use an ordinary timed text codec. Only the
/// referring track's tref/chap box identifies their role, independently of chpl.
fn parse_mp4_track_references(file: &mut File, end: u64, chapters: &mut HashSet<u32>) {
    const MAX_REFS: usize = 4096;
    while let Some((kind, start, next)) = read_mp4_box_header(file, end) {
        let len = next.saturating_sub(start);
        if &kind == b"chap"
            && len.is_multiple_of(4)
            && len / 4 <= (MAX_REFS - chapters.len()) as u64
        {
            let mut ids = vec![0; len as usize];
            if file.read_exact(&mut ids).is_err() {
                return;
            }
            for &id in ids.as_chunks::<4>().0 {
                chapters.insert(u32::from_be_bytes(id));
            }
        }
        if file.seek(SeekFrom::Start(next)).is_err() {
            return;
        }
    }
}

fn parse_mp4_tkhd_id(file: &mut File, start: u64, end: u64) -> Option<u32> {
    let len = end.saturating_sub(start).min(32) as usize;
    if len < 16 {
        return None;
    }
    let mut buf = vec![0u8; len];
    file.seek(SeekFrom::Start(start)).ok()?;
    file.read_exact(&mut buf).ok()?;
    let version = buf[0];
    let offset = if version == 1 { 20 } else { 12 };
    if offset + 4 > buf.len() {
        return None;
    }
    Some(u32::from_be_bytes([
        buf[offset],
        buf[offset + 1],
        buf[offset + 2],
        buf[offset + 3],
    ]))
}

fn parse_mp4_mdia(
    file: &mut File,
    start: u64,
    end: u64,
    timescale: &mut Option<u32>,
    duration: &mut Option<u64>,
    sample_count: &mut Option<u32>,
) {
    if file.seek(SeekFrom::Start(start)).is_err() {
        return;
    }
    while let Some((fourcc, data_start, box_end)) = read_mp4_box_header(file, end) {
        match &fourcc {
            b"mdhd" => {
                let len = box_end.saturating_sub(data_start).min(32) as usize;
                if len >= 20 {
                    let mut buf = vec![0u8; len];
                    if file.seek(SeekFrom::Start(data_start)).is_ok()
                        && file.read_exact(&mut buf).is_ok()
                    {
                        if buf[0] == 1 && len >= 32 {
                            *timescale =
                                Some(u32::from_be_bytes([buf[20], buf[21], buf[22], buf[23]]));
                            *duration = Some(u64::from_be_bytes([
                                buf[24], buf[25], buf[26], buf[27], buf[28], buf[29], buf[30],
                                buf[31],
                            ]));
                        } else {
                            *timescale =
                                Some(u32::from_be_bytes([buf[12], buf[13], buf[14], buf[15]]));
                            *duration = Some(u64::from(u32::from_be_bytes([
                                buf[16], buf[17], buf[18], buf[19],
                            ])));
                        }
                    }
                }
            }
            b"minf" | b"stbl" => {
                parse_mp4_mdia(file, data_start, box_end, timescale, duration, sample_count);
            }
            b"stsz" => {
                let len = box_end.saturating_sub(data_start).min(12) as usize;
                if len >= 12 {
                    let mut buf = [0u8; 12];
                    if file.seek(SeekFrom::Start(data_start)).is_ok()
                        && file.read_exact(&mut buf).is_ok()
                    {
                        *sample_count =
                            Some(u32::from_be_bytes([buf[8], buf[9], buf[10], buf[11]]));
                    }
                }
            }
            _ => {}
        }
        if file.seek(SeekFrom::Start(box_end)).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ebml_vint_size(n: usize) -> Vec<u8> {
        if n < 0x7F {
            vec![0x80 | (n as u8)]
        } else {
            let v = 0x4000u16 | (n as u16);
            v.to_be_bytes().to_vec()
        }
    }

    fn ebml_elem(id: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(id.len() + 2 + payload.len());
        out.extend_from_slice(id);
        out.extend_from_slice(&ebml_vint_size(payload.len()));
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn parses_synthetic_matroska_chapters_and_fills_open_end_time() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("chapters.mkv");

        let disp1 = ebml_elem(&[0x80], &ebml_elem(&[0x85], b"Opening"));
        let atom1 = ebml_elem(
            &[0xB6],
            &[
                ebml_elem(&[0x73, 0xC4], &1u64.to_be_bytes()[7..]),
                ebml_elem(&[0x91], &0u64.to_be_bytes()),
                disp1,
            ]
            .concat(),
        );
        let disp2 = ebml_elem(&[0x80], &ebml_elem(&[0x85], b"Finale"));
        let atom2 = ebml_elem(
            &[0xB6],
            &[
                ebml_elem(&[0x73, 0xC4], &2u64.to_be_bytes()[7..]),
                ebml_elem(&[0x91], &(60_000_000_000u64).to_be_bytes()),
                ebml_elem(&[0x92], &(120_000_000_000u64).to_be_bytes()),
                disp2,
            ]
            .concat(),
        );
        let edition = ebml_elem(&[0x45, 0xB9], &[atom1, atom2].concat());
        let chapters = ebml_elem(&[0x10, 0x43, 0xA7, 0x70], &edition);
        let ebml = ebml_elem(&[0x1A, 0x45, 0xDF, 0xA3], &[]);
        let segment = ebml_elem(&[0x18, 0x53, 0x80, 0x67], &chapters);

        std::fs::write(&path, [ebml, segment].concat()).expect("write mkv");
        let mut extras = scan_matroska_extras(&path).expect("scan");
        fill_chapter_ends(&mut extras.chapters, Some(120_000));
        assert_eq!(extras.chapters.len(), 2);
        assert_eq!(extras.chapters[0].start_ms, 0);
        assert_eq!(extras.chapters[0].end_ms, Some(60_000));
        assert_eq!(extras.chapters[0].title.as_deref(), Some("Opening"));
        assert_eq!(extras.chapters[1].start_ms, 60_000);
        assert_eq!(extras.chapters[1].end_ms, Some(120_000));
        assert_eq!(extras.chapters[1].title.as_deref(), Some("Finale"));
    }

    #[test]
    fn parses_synthetic_mp4_chpl_chapters() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("chapters.mp4");

        let mut chpl_body = vec![1, 0, 0, 0, 0, 0, 0, 0, 2];
        chpl_body.extend_from_slice(&0u64.to_be_bytes());
        chpl_body.push(5);
        chpl_body.extend_from_slice(b"Intro");
        chpl_body.extend_from_slice(&(300_000_000u64).to_be_bytes()); // 30s in 100ns units
        chpl_body.push(4);
        chpl_body.extend_from_slice(b"Main");

        let box_bytes = |fourcc: &[u8; 4], payload: &[u8]| -> Vec<u8> {
            let mut out = ((8 + payload.len()) as u32).to_be_bytes().to_vec();
            out.extend_from_slice(fourcc);
            out.extend_from_slice(payload);
            out
        };
        let udta = box_bytes(b"udta", &box_bytes(b"chpl", &chpl_body));
        let moov = box_bytes(b"moov", &udta);
        std::fs::write(&path, moov).expect("write mp4");

        let mut extras = scan_mp4_extras(&path).expect("scan mp4");
        fill_chapter_ends(&mut extras.chapters, Some(90_000));
        assert_eq!(extras.chapters.len(), 2);
        assert_eq!(extras.chapters[0].start_ms, 0);
        assert_eq!(extras.chapters[0].end_ms, Some(30_000));
        assert_eq!(extras.chapters[0].title.as_deref(), Some("Intro"));
        assert_eq!(extras.chapters[1].start_ms, 30_000);
        assert_eq!(extras.chapters[1].end_ms, Some(90_000));
        assert_eq!(extras.chapters[1].title.as_deref(), Some("Main"));
    }
}
