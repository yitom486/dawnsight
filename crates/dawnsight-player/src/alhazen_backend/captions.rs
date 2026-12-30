//! Project the same immutable timeline into the old plain lines and optional
//! display data. No file path, font file, raw override or markup crosses IPC.
use crate::model::{AssFrame, AssLine, AssPoint, AssRun, SubtitleFrame};
use alhazen_core::subtitle::ass;
use dawnsight_media::alhazen_probe::DisplaySubtitle;
use std::time::Duration;

pub(super) fn frame(
    track: &DisplaySubtitle,
    at: Duration,
    video: Option<(u32, u32)>,
) -> SubtitleFrame {
    let lines = lines(track, at);
    let ass = if lines.is_empty() || lines.len() > 64 {
        None
    } else {
        styled(track, at, video, lines.len())
    };
    SubtitleFrame {
        lines,
        ass,
        native: false,
    }
}

fn styled(
    track: &DisplaySubtitle,
    at: Duration,
    video: Option<(u32, u32)>,
    count: usize,
) -> Option<AssFrame> {
    let DisplaySubtitle::Styled { layout, .. } = track else {
        return None;
    };
    let (width, height) = layout.resolution().unwrap_or((384, 288));
    if !(16..=32768).contains(&width) || !(16..=32768).contains(&height) {
        return None;
    }
    let (w, h) = video
        .filter(|(w, h)| *w > 0 && *h > 0)
        .unwrap_or((width, height));
    let mut lines = Vec::with_capacity(count);
    let mut remaining = 512usize;
    for line in layout.active_at(at) {
        let plain = line.cue.plain_text();
        if plain.trim().is_empty() {
            continue;
        }
        remaining = remaining.checked_sub(line.runs.len())?;
        // If markup cleanup crosses run boundaries, retain the canonical text.
        if !line
            .runs
            .iter()
            .flat_map(|r| r.text.chars())
            .eq(plain.chars())
        {
            return None;
        }
        let m = line.margins;
        if line.position.is_none()
            && (m.left.saturating_add(m.right) >= width || m.vertical >= height)
        {
            return None;
        }
        lines.push(AssLine {
            runs: line.runs.iter().map(run).collect(),
            alignment: line.alignment,
            layer: line.layer,
            left: m.left,
            right: m.right,
            vertical: m.vertical,
            position: line.position.map(|(x, y)| AssPoint { x, y }),
            opacity: line.opacity.clamp(0., 1.),
        });
    }
    (lines.len() == count).then_some(AssFrame {
        width,
        height,
        video_aspect: f64::from(w) / f64::from(h),
        lines,
    })
}

fn run(run: &ass::Run) -> AssRun {
    let s = &run.style;
    AssRun {
        text: run.text.clone(),
        font: s
            .font
            .as_deref()
            .filter(|f| {
                f.len() <= 128
                    && !f.is_empty()
                    && f.chars()
                        .all(|c| c.is_alphanumeric() || " ._+-".contains(c))
            })
            .map(str::to_owned),
        size: s.size.filter(|n| n.is_finite() && *n > 0.),
        color: u32::from_be_bytes(s.color),
        outline_color: u32::from_be_bytes(s.outline_color),
        shadow_color: u32::from_be_bytes(s.shadow_color),
        outline: s.outline,
        shadow: s.shadow,
        bold: s.bold,
        italic: s.italic,
        underline: s.underline,
        strikeout: s.strikeout,
    }
}

pub(super) fn lines(track: &DisplaySubtitle, at: Duration) -> Vec<String> {
    track
        .text()
        .active_at(at)
        .map(|cue| cue.plain_text().into_owned())
        .filter(|s| !s.trim().is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn script(body: &str) -> DisplaySubtitle {
        DisplaySubtitle::sidecar(format!("[Script Info]\nPlayResX: 640\nPlayResY: 360\n[Events]\nFormat: Start,End,Text\nDialogue: 0:00:00.00,0:00:02.00,{body}").into_bytes())
    }
    #[test]
    fn style_only_delta_and_backwards_seek_share_one_clock() {
        let track = script(r"{\an7\move(0,12,400,12)\fad(1000,0)\c&H0000FF&\i1}駅\N车站");
        let sample = |ms| frame(&track, Duration::from_millis(ms), Some((1920, 1080)));
        let early = sample(500);
        assert_eq!(early.lines, ["駅\n车站"]);
        let ass = early.ass.as_ref().unwrap();
        assert_eq!(ass.video_aspect, 16. / 9.);
        let line = &ass.lines[0];
        assert_eq!(line.position.as_ref().unwrap().x, 100.);
        assert_eq!(line.opacity, 0.5);
        assert_eq!(line.alignment, 7);
        assert!(line.runs[0].italic);
        assert_eq!(line.runs[0].color, 0xff0000ff);
        assert_ne!(sample(1000), early);
        assert_eq!(sample(500), early);
        assert_eq!(sample(2000), SubtitleFrame::default());
    }

    #[test]
    fn unsafe_fonts_and_over_budget_styles_do_not_lose_dialogue() {
        let f = frame(&script(r"{\fnBad;url(x)}ok"), Duration::ZERO, None);
        assert!(f.ass.unwrap().lines[0].runs[0].font.is_none());
        for body in ["<i>ok</i>".to_string(), r"{\b1}a".repeat(513)] {
            let f = frame(&script(&body), Duration::ZERO, None);
            assert!(f.ass.is_none());
            assert!(!f.lines.is_empty());
        }
    }
}
