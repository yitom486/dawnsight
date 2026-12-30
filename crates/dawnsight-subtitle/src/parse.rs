//! Parse SRT / WebVTT / ASS dialogue into cues.

use alhazen_core::subtitle::{SubtitleFormat, SubtitleTrack};
use std::borrow::Cow;

use crate::error::SubtitleError;
use crate::model::Cue;

/// Remove `[...]` sound-tag segments (`[Music]`, `[Laughs]`) from cue text.
/// Unclosed brackets are kept verbatim; surrounding whitespace is collapsed.
pub fn strip_bracketed_sound_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('[') {
        match rest[start..].find(']') {
            Some(end) => {
                out.push_str(&rest[..start]);
                rest = &rest[start + end + 1..];
            }
            None => break,
        }
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn parse_subtitle_text(content: &str) -> Result<Vec<Cue>, SubtitleError> {
    let trimmed = content.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err(SubtitleError::parse_failed(Some("empty subtitle content")));
    }

    // An ASS dialogue can itself contain an arrow, e.g. a translated sign.
    if SubtitleFormat::detect(trimmed) == Some(SubtitleFormat::Ass) {
        return parse_ass(trimmed);
    }
    if trimmed.starts_with("WEBVTT") || looks_like_vtt(trimmed) {
        return parse_vtt(trimmed);
    }

    if trimmed.contains("[Script Info]") || trimmed.contains("Dialogue:") {
        return parse_ass(trimmed);
    }

    parse_srt(trimmed)
}

fn looks_like_vtt(content: &str) -> bool {
    content.contains('.')
        && content
            .lines()
            .any(|line| line.contains('.') && !line.contains(',') && line.contains("-->"))
}

pub fn parse_srt(content: &str) -> Result<Vec<Cue>, SubtitleError> {
    let mut cues = Vec::new();
    let mut lines = content.lines();
    while let Some(line) = lines.next() {
        let mut timing = line.trim();
        if timing.is_empty() {
            continue;
        }
        if timing.as_bytes().iter().all(u8::is_ascii_digit) {
            timing = lines.next().unwrap_or("").trim();
            if timing.is_empty() {
                continue;
            }
        }
        // Consume one block at a time. An invalid header skips its whole block,
        // even if a later line in that block looks like a timestamp.
        let body = lines.by_ref().take_while(|line| !line.trim().is_empty());
        let Some(range) = timing.split_once("-->") else {
            body.for_each(drop);
            continue;
        };
        push_timed_cue(&mut cues, range, Clock::Srt, body)?;
    }
    finish(cues, "no valid SRT cues found")
}

pub fn parse_vtt(content: &str) -> Result<Vec<Cue>, SubtitleError> {
    let mut cues = Vec::new();
    let mut lines = content.lines().peekable();
    while let Some(line) = lines.next() {
        let line = line.trim();
        if line.starts_with("WEBVTT") || line.starts_with("NOTE") || line.is_empty() {
            continue;
        }
        let range = if let Some(range) = line.split_once("-->") {
            range
        } else if let Some(range) = lines.peek().and_then(|next| next.split_once("-->")) {
            // The current line is the optional WebVTT cue identifier.
            lines.next();
            range
        } else {
            continue;
        };
        // WebVTT may put a second timing line directly after a cue.
        let body = std::iter::from_fn(|| {
            lines.next_if(|line| !line.trim().is_empty() && !line.contains("-->"))
        });
        push_timed_cue(&mut cues, range, Clock::Vtt, body)?;
    }
    finish(cues, "no valid WebVTT cues found")
}

fn push_timed_cue<'a>(
    cues: &mut Vec<Cue>,
    (start, rest): (&str, &str),
    clock: Clock,
    body: impl Iterator<Item = &'a str>,
) -> Result<(), SubtitleError> {
    let start_ms = clock.parse(start.trim())?;
    // VTT settings such as position: and align: follow the end time.
    let end_ms = clock.parse(rest.split_whitespace().next().unwrap_or(""))?;
    if let Some(text) = srt_body(body) {
        cues.push(Cue {
            index: 0,
            start_ms,
            end_ms,
            text,
        });
    }
    Ok(())
}

pub fn parse_ass(content: &str) -> Result<Vec<Cue>, SubtitleError> {
    // The native parser owns ASS/SSA field order, drawings and timing. Never
    // turn a drawing-only track back into dialogue on an empty result.
    if content
        .split(['\r', '\n'])
        .any(|s| s.trim().eq_ignore_ascii_case("[events]"))
    {
        return ass_cues(&SubtitleTrack::from_ass(content));
    }
    parse_dialogue_fragment(content)
}

// Both embedded and external ASS are already decoded by the core. Running
// them through the SRT tag stripper again loses literal text such as "-->".
pub(crate) fn ass_cues(track: &SubtitleTrack) -> Result<Vec<Cue>, SubtitleError> {
    let ms = |time: std::time::Duration| {
        u64::try_from(time.as_millis()).map_err(|_| {
            SubtitleError::parse_failed(Some("ASS timestamp exceeds milliseconds range"))
        })
    };
    let mut cues = Vec::with_capacity(track.cues().len());
    for cue in track.cues() {
        cues.push(Cue {
            index: 0,
            start_ms: ms(cue.start)?,
            end_ms: ms(cue.end)?,
            text: trimmed_lines(&cue.plain_text()),
        });
    }
    finish(cues, "no ASS Dialogue entries found")
}

// Compatibility with pasted dialogue fragments lacking an [Events] section.
// These historically use fixed columns and truncate fractions to centiseconds.
fn parse_dialogue_fragment(content: &str) -> Result<Vec<Cue>, SubtitleError> {
    let mut cues = Vec::new();
    for line in content.lines() {
        let line = line.trim();
        if !line.starts_with("Dialogue:") {
            continue;
        }
        // Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text.
        // Only the first nine commas are separators.
        let mut fields = line.trim_start_matches("Dialogue:").trim().splitn(10, ',');
        let (Some(start), Some(end), Some(text)) = (fields.nth(1), fields.next(), fields.nth(6))
        else {
            continue;
        };
        let start_ms = Clock::Ass.parse(start.trim())?;
        let end_ms = Clock::Ass.parse(end.trim())?;
        let mut text = strip_ass_overrides(text.trim());
        if text.is_empty() {
            continue;
        }
        // Preserve the old order for mixed markup. Removing tags may expose
        // an escape (for example a backslash followed by a tag and then N).
        if text.contains('<') || text.contains('>') || text.contains('\\') {
            text = strip_ass_overrides(&strip_tags(&text));
        }
        cues.push(Cue {
            index: 0,
            start_ms,
            end_ms,
            text,
        });
    }
    finish(cues, "no ASS Dialogue entries found")
}

#[derive(Clone, Copy)]
enum Clock {
    Srt,
    Vtt,
    Ass,
}

impl Clock {
    fn parse(self, value: &str) -> Result<u64, SubtitleError> {
        self.fixed_milliseconds(value)
            .or_else(|| self.milliseconds(value))
            .ok_or_else(|| SubtitleError::parse_failed(Some(value)))
    }

    // Common SRT/WebVTT form HH:MM:SS,mmm or HH:MM:SS.mmm.
    // Noncanonical widths and fractional precision use the general parser.
    fn fixed_milliseconds(self, value: &str) -> Option<u64> {
        let [h, hh, b':', m, mm, b':', s, ss, sep, x, y, z] = *value.as_bytes() else {
            return None;
        };
        if !matches!((self, sep), (Self::Srt, b',' | b'.') | (Self::Vtt, b'.'))
            || !z.is_ascii_digit()
        {
            return None;
        }
        let pair = |a: u8, b: u8| {
            (a.is_ascii_digit() && b.is_ascii_digit())
                .then(|| u64::from((a - b'0') * 10 + (b - b'0')))
        };
        let seconds = (pair(h, hh)? * 60 + pair(m, mm)?) * 60 + pair(s, ss)?;
        Some(seconds * 1000 + pair(x, y)? * 10 + u64::from(z - b'0'))
    }

    fn milliseconds(self, value: &str) -> Option<u64> {
        let (whole, fraction) = match self {
            Self::Srt => value.split_once([',', '.'])?,
            Self::Vtt | Self::Ass => value.split_once('.')?,
        };
        let mut parts = whole.split(':');
        let first: u64 = parts.next()?.parse().ok()?;
        let second: u64 = parts.next()?.parse().ok()?;
        let (hours, minutes, seconds) = match (self, parts.next()) {
            (Self::Vtt, None) => (0, first, second),
            (Self::Vtt, Some(_)) if parts.next().is_some() => return None,
            (_, Some(third)) => (first, second, third.parse().ok()?),
            (_, None) => return None,
        };

        // ASS keeps centiseconds. All three formats truncate extra digits
        // and right-pad shorter fractions with zeroes.
        let precision = if matches!(self, Self::Ass) { 2 } else { 3 };
        let n = fraction.len().min(precision);
        let mut digits = [b'0'; 3];
        digits[..n].copy_from_slice(&fraction.as_bytes()[..n]);
        let ms = std::str::from_utf8(&digits).ok()?.parse().ok()?;
        let minutes = hours.checked_mul(60)?.checked_add(minutes)?;
        let seconds = minutes.checked_mul(60)?.checked_add(seconds)?;
        seconds.checked_mul(1000)?.checked_add(ms)
    }
}

fn strip_ass_overrides(text: &str) -> String {
    if !text.contains('{') && !text.contains('\\') {
        return trimmed_lines(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '{' {
            for n in chars.by_ref() {
                if n == '}' {
                    break;
                }
            }
            continue;
        }
        if c == '\\' && matches!(chars.peek(), Some('N' | 'n' | 'h')) {
            chars.next();
            out.push('\n');
            continue;
        }
        out.push(c);
    }
    // An override may split an escaped newline.
    if out.contains('\\') {
        out = out.replace("\\N", "\n").replace("\\n", "\n");
    }
    trimmed_lines(&out)
}

fn trimmed_lines(text: &str) -> String {
    if !text.contains('\n') {
        return text.trim().to_owned();
    }
    let mut out = String::with_capacity(text.len());
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line);
    }
    out
}

fn strip_tags(line: &str) -> Cow<'_, str> {
    if !line.contains('<') && !line.contains('>') {
        return Cow::Borrowed(line);
    }
    let mut out = String::with_capacity(line.len());
    let mut in_tag = false;
    for c in line.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    Cow::Owned(out)
}

fn srt_body<'a>(mut lines: impl Iterator<Item = &'a str>) -> Option<String> {
    // Strip tags per line so an unmatched '<' never swallows the next line.
    // Ordinary single-line cues copy their text exactly once.
    let mut text = strip_tags(lines.next()?);
    for line in lines {
        let out = text.to_mut();
        out.push('\n');
        out.push_str(&strip_tags(line));
    }
    let body = text.trim();
    if body.is_empty() {
        return None;
    }
    if body.len() == text.len()
        && !body.contains('{')
        && !body.contains('\\')
        && !body.contains('\n')
    {
        return Some(text.into_owned());
    }
    Some(strip_ass_overrides(body))
}

pub(crate) fn clean_srt_text(text: &str) -> String {
    srt_body(text.lines()).unwrap_or_default()
}

fn finish(mut cues: Vec<Cue>, empty: &str) -> Result<Vec<Cue>, SubtitleError> {
    if cues.is_empty() {
        return Err(SubtitleError::parse_failed(Some(empty)));
    }
    cues.retain(|cue| !cue.text.is_empty());
    if cues.is_empty() {
        return Err(SubtitleError::parse_failed(Some(
            "no cues left after cleanup",
        )));
    }
    sort_and_number(&mut cues);
    Ok(cues)
}

pub(crate) fn sort_and_number(cues: &mut [Cue]) {
    cues.sort_by_key(|cue| cue.start_ms);
    for (i, cue) in cues.iter_mut().enumerate() {
        cue.index = i as u32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_simple_srt() {
        let raw = "1\n00:00:01,000 --> 00:00:02,500\nHello world\n\n2\n00:00:03,000 --> 00:00:04,000\nSecond\n";
        let cues = parse_srt(raw).expect("srt");
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].start_ms, 1000);
        assert_eq!(cues[0].end_ms, 2500);
        assert_eq!(cues[0].text, "Hello world");
    }

    #[test]
    fn parse_ass_dialogue() {
        let raw = "[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:01.00,0:00:02.50,Default,,0,0,0,,Hello {\\i1}world{\\i0}\n";
        let cues = parse_ass(raw).expect("ass");
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].start_ms, 1000);
        assert_eq!(cues[0].text, "Hello world");
    }

    #[test]
    fn empty_content_is_chinese_parse_error() {
        let err = parse_subtitle_text("").expect_err("empty");
        assert_eq!(err.code, crate::error::SubtitleErrorCode::ParseFailed);
        assert!(err
            .message
            .chars()
            .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)));
    }

    #[test]
    fn parse_simple_vtt() {
        let raw = "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nHi\n";
        let cues = parse_subtitle_text(raw).expect("vtt");
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].start_ms, 1000);
        assert_eq!(cues[0].text, "Hi");
    }

    #[test]
    fn sound_tags_strip_but_unclosed_brackets_stay() {
        assert_eq!(
            strip_bracketed_sound_tags("[Music] Hello [Applause]"),
            "Hello"
        );
        assert_eq!(
            strip_bracketed_sound_tags("Wait [to be continued"),
            "Wait [to be continued"
        );
        assert_eq!(strip_bracketed_sound_tags("干净台词"), "干净台词");
        assert_eq!(strip_bracketed_sound_tags("[Intro]"), "");
    }

    #[test]
    fn invalid_srt_body_is_parse_failed() {
        let err = parse_srt("not a subtitle").expect_err("bad");
        assert_eq!(err.message, "无法解析字幕");
        assert!(err
            .details
            .as_deref()
            .is_some_and(|d| d.contains("SRT") || d.contains("cue")));
    }

    #[test]
    fn srt_handles_bom_crlf_missing_indices_and_stable_ties() {
        let raw = concat!(
            "\u{feff}7\r\n00:00:02,000 --> 00:00:03,001\r\n <i>中文</i> <unfinished\r\n",
            " \t第二行\\N{\\i1} 🌙\r\n \t\r\n",
            "invalid header\r\n00:00:00,000 --> 00:00:00,999\r\nignored\r\n\r\n",
            "1\r\n\r\n",
            "00:00:01,2 --> 00:00:01,2345\r\n早\r\n\r\n",
            "00:00:02,000 --> 00:00:02,500\r\n重复起点\r\n\r\n",
            "00:00:04,000 --> 00:00:05,000\r\n{\\i1}"
        );
        let cues = parse_subtitle_text(raw).unwrap();
        let rows: Vec<_> = cues
            .iter()
            .map(|c| (c.index, c.start_ms, c.end_ms, c.text.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                (0, 1200, 1234, "早"),
                (1, 2000, 3001, "中文\n第二行\n🌙"),
                (2, 2000, 2500, "重复起点"),
            ]
        );
        let native = clean_srt_text(" <i>中文</i> <unfinished\r\n \t第二行\\N{\\i1} 🌙");
        assert_eq!(native, cues[1].text);
    }

    #[test]
    fn vtt_accepts_identifiers_settings_short_times_and_adjacent_timings() {
        let cues = parse_subtitle_text(concat!(
            "WEBVTT\n\nNOTE label\n\ncue-a\n00:01.25 --> 00:02.000 align:start\n",
            "<v Speaker>Été</v>\n<i>Đà Nẵng</i>\n00:00:02.001 --> 00:00:03.4\n再见"
        ))
        .unwrap();
        assert_eq!(cues.len(), 2);
        assert_eq!((cues[0].start_ms, cues[0].end_ms), (1250, 2000));
        assert_eq!(cues[0].text, "Été\nĐà Nẵng");
        assert_eq!((cues[1].start_ms, cues[1].end_ms), (2001, 3400));
        assert_eq!(cues[1].text, "再见");
    }

    #[test]
    fn ass_preserves_commas_and_cleans_escapes_after_overrides() {
        let cues = parse_subtitle_text(concat!(
            "[Script Info]\nDialogue: 0,invalid,skipped\n",
            "Dialogue: 0,0:00:02.456,00:00:03.8,Default,,0,0,0,,",
            "{\\i1}One, two\\N <i>三</i>\\h四 \\{x}N 五"
        ))
        .unwrap();
        assert_eq!(cues.len(), 1);
        assert_eq!((cues[0].start_ms, cues[0].end_ms), (2450, 3800));
        assert_eq!(cues[0].text, "One, two\n三\n四\n五");
    }

    #[test]
    fn fixed_width_matches_flexible_times_and_rejects_malformed_digits() {
        for (clock, stamp, expected) in [
            (Clock::Srt, "01:02:03,045", 3_723_045),
            (Clock::Srt, "99:59:59.999", 359_999_999),
            (Clock::Vtt, "00:59:59.009", 3_599_009),
        ] {
            assert_eq!(clock.fixed_milliseconds(stamp), Some(expected));
            assert_eq!(clock.milliseconds(stamp), Some(expected));
        }
        assert_eq!(Clock::Srt.parse("100:00:00,7").unwrap(), 360_000_700);
        assert_eq!(Clock::Ass.parse("00:00:00.567").unwrap(), 560);
        assert!(Clock::Vtt.parse("01:02:03,004").is_err());
        for invalid in [
            "00:0x:10,200",
            "00:04:10,🍎",
            "18446744073709551615:00:00,000",
        ] {
            let raw = format!("00:00:00,000 --> {invalid}\nline");
            let error = parse_srt(&raw).unwrap_err();
            assert_eq!(error.message, "无法解析字幕");
            assert_eq!(error.details.as_deref(), Some(invalid));
        }
    }

    #[test]
    fn empty_markup_keeps_format_specific_diagnostics() {
        for (body, detail) in [
            ("<b></b>", "no valid SRT cues found"),
            ("{\\i1}", "no cues left after cleanup"),
        ] {
            let raw = format!("00:00:00,000 --> 00:00:01,000\n{body}");
            assert_eq!(
                parse_srt(&raw).unwrap_err().details.as_deref(),
                Some(detail)
            );
        }
    }
}
