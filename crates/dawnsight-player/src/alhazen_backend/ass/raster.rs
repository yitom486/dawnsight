use super::{AssBitmap, AssInput, DisplaySubtitle, FileRevision, Request, Span};
use dawnsight_media::alhazen_probe::AttachmentFonts;
use std::{collections::BTreeMap, sync::Arc};
use subrs_core::{
    cache::event_has_time_tags,
    parser::{parse_chunk, parse_script},
    Library, LibraryConfig, ParsedTrack, RenderConfig, RenderedImage, Renderer, TrackPriv,
};

pub(super) struct Engine {
    source: Arc<DisplaySubtitle>,
    size: (u32, u32),
    track: ParsedTrack,
    intervals: BTreeMap<u64, (i32, i32)>,
    fonts: Library,
    renderer: Renderer,
}

fn parse(raw: &AssInput) -> Option<ParsedTrack> {
    let mut track = match raw {
        AssInput::Script(data) => parse_script(data),
        AssInput::Matroska(raw) => {
            let packets = &raw.packets;
            let mut track = parse_script(raw.codec_private.as_deref().unwrap_or_default());
            // CodecPrivate supplies styles only. The container owns event times.
            track.events.clear();
            let mut state = TrackPriv::new();
            let mut starts: Vec<_> = packets.iter().map(|p| p.packet.pts).collect();
            starts.sort_unstable();
            for p in packets {
                let start = p.packet.pts;
                let end = match p.duration {
                    Some(d) => start.checked_add(d)?,
                    None => match starts.get(starts.partition_point(|t| *t <= start)) {
                        Some(&next) => next,
                        None => continue,
                    },
                };
                let ms = i64::try_from(start.as_millis()).ok()?;
                let duration = i64::try_from(end.as_millis()).ok()?.checked_sub(ms)?;
                if duration == 0 {
                    continue;
                }
                let event = parse_chunk(
                    &mut state,
                    &p.packet.data,
                    ms,
                    duration,
                    &track.styles,
                    track.events.len(),
                )?;
                track.events.push(event);
            }
            track
        }
    };
    if track.events.is_empty()
        || track.events.len() > 50_000
        || track.styles.len() > 1024
        || track.fonts.len() > 16
        || track.fonts.iter().map(|f| f.data.len()).sum::<usize>() > 8 << 20
    {
        return None;
    }
    let info = &track.info;
    if [
        info.play_res_x,
        info.play_res_y,
        info.layout_res_x,
        info.layout_res_y,
    ]
    .iter()
    .any(|&n| n != 0 && !(16..=32768).contains(&n))
    {
        return None;
    }
    for s in &track.styles {
        if !(0.0..=1024.).contains(&s.font_size)
            || ![s.scale_x, s.scale_y, s.outline, s.shadow, s.spacing, s.blur]
                .iter()
                .all(|v| v.is_finite() && v.abs() <= 1000.)
        {
            return None;
        }
    }
    track.events.sort_by_key(|e| (e.layer, e.read_order));
    Some(track)
}

fn intervals(track: &ParsedTrack) -> Option<BTreeMap<u64, (i32, i32)>> {
    let mut changes = BTreeMap::<u64, (i32, i32)>::new();
    for event in &track.events {
        let start = u64::try_from(event.start_ms).ok()?;
        let end = u64::try_from(event.start_ms.checked_add(event.duration_ms)?).ok()?;
        if end <= start || event.text.len() > 16384 || event.text.matches('\\').count() > 1024 {
            return None;
        }
        let moving = i32::from(event_has_time_tags(&event.text) || !event.effect.trim().is_empty());
        for (t, n) in [(start, 1), (end, -1)] {
            let item = changes.entry(t).or_default();
            item.0 += n;
            item.1 += n * moving;
        }
    }
    let mut counts = (0, 0);
    for delta in changes.values_mut() {
        counts.0 += delta.0;
        counts.1 += delta.1;
        if counts.0 > 64 {
            return None;
        }
        *delta = counts;
    }
    Some(changes)
}

fn canvas((w, h): (u32, u32)) -> Option<(u32, u32)> {
    if w == 0 || h == 0 {
        return None;
    }
    let scale = (1920.0 / w as f64).min(1080.0 / h as f64);
    Some((
        ((w as f64 * scale).round() as u32).max(1),
        ((h as f64 * scale).round() as u32).max(1),
    ))
}

fn register_fonts(
    lib: &mut Library,
    media: &FileRevision,
    raw: &AssInput,
    embedded: Option<&AttachmentFonts>,
    cancelled: &dyn Fn() -> bool,
) -> Option<()> {
    let valid =
        || !cancelled() && FileRevision::read(&media.canonical).ok().as_ref() == Some(media);
    if !valid() {
        return None;
    }
    let sidecar = match raw {
        AssInput::Script(_) => AttachmentFonts::for_sidecar(&media.canonical),
        AssInput::Matroska(_) => None,
    };
    if let Some(fonts) = embedded.or(sidecar.as_ref()) {
        fonts.visit(cancelled, |bytes| {
            lib.add_memory_font("", bytes);
        });
    }
    valid().then_some(())
}

impl Engine {
    fn open(req: &Request, cancelled: &dyn Fn() -> bool) -> Option<Self> {
        if cancelled() {
            return None;
        }
        let DisplaySubtitle::Styled {
            raw: Some(raw),
            layout,
            fonts: embedded,
        } = req.session.track.as_ref()
        else {
            return None;
        };
        let track = parse(raw)?;
        let intervals = intervals(&track)?;
        // Malformed/legacy scripts may have different parsers. Never suppress a
        // line on the canonical timeline if its interval disappeared.
        let mut times = BTreeMap::new();
        for e in &track.events {
            *times
                .entry((e.start_ms, e.start_ms + e.duration_ms))
                .or_insert(0usize) += 1;
        }
        for cue in layout.text().cues() {
            let n = times.get_mut(&(cue.start.as_millis() as i64, cue.end.as_millis() as i64))?;
            *n = n.checked_sub(1)?;
        }
        let (w, h) = canvas(req.size)?;
        let renderer = Renderer::new(RenderConfig {
            frame_w: w,
            frame_h: h,
            storage_w: req.size.0,
            storage_h: req.size.1,
            glyph_cache_bytes: 16 << 20,
            outline_cache_bytes: 8 << 20,
            default_family: Some("Arial".into()),
            ..Default::default()
        });
        let mut fonts = Library::new(LibraryConfig {
            max_mem_font_bytes: 48 << 20,
            ..Default::default()
        });
        if let Some(media) = &req.session.media {
            register_fonts(&mut fonts, media, raw, embedded.as_ref(), cancelled)?;
        }
        Some(Self {
            source: req.session.track.clone(),
            size: req.size,
            track,
            intervals,
            fonts,
            renderer,
        })
    }

    fn frame(&mut self, now: u64) -> Option<(Span, Option<Arc<AssBitmap>>)> {
        let (&start, &(active, moving)) = self
            .intervals
            .range(..=now)
            .next_back()
            .unwrap_or((&0, &(0, 0)));
        let end = self
            .intervals
            .range(now.saturating_add(1)..)
            .next()
            .map_or(u64::MAX, |(&t, _)| t);
        let span = Span {
            start,
            end,
            animation: (moving > 0).then_some(now),
        };
        if active == 0 {
            return Some((span, None));
        }
        let (layers, _) = self
            .renderer
            .render_frame(&self.fonts, &self.track, now as i64);
        let bitmap = compose(layers, canvas(self.size)?).map(Arc::new);
        Some((span, bitmap))
    }
}

pub(super) fn render(
    engine: &mut Option<Engine>,
    req: &Request,
    cancelled: &dyn Fn() -> bool,
) -> Option<(Span, Option<Arc<AssBitmap>>)> {
    if engine
        .as_ref()
        .is_none_or(|e| !Arc::ptr_eq(&e.source, &req.session.track) || e.size != req.size)
    {
        *engine = None;
        *engine = Some(Engine::open(req, cancelled)?);
    }
    engine.as_mut()?.frame(req.now)
}

// Source-over in display RGB. Only upload the clipped union, never video pixels.
fn compose(layers: &[RenderedImage], canvas: (u32, u32)) -> Option<AssBitmap> {
    let (mut x0, mut y0) = canvas;
    let (mut x1, mut y1) = (0, 0);
    if layers.len() > 1024 {
        return None;
    }
    let mut budget = 16_777_216usize;
    for layer in layers {
        if layer.stride < layer.w as usize
            || layer.stride.checked_mul(layer.h as usize)? > layer.alpha.len()
        {
            return None;
        }
        budget = budget.checked_sub((layer.w as usize).checked_mul(layer.h as usize)?)?;
        x0 = x0.min(layer.x.max(0) as u32);
        y0 = y0.min(layer.y.max(0) as u32);
        x1 = x1.max((i64::from(layer.x) + i64::from(layer.w)).clamp(0, canvas.0.into()) as u32);
        y1 = y1.max((i64::from(layer.y) + i64::from(layer.h)).clamp(0, canvas.1.into()) as u32);
    }
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let (w, h) = (x1 - x0, y1 - y0);
    let mut rgba = vec![0u8; w as usize * h as usize * 4];
    let mut visible = false;
    for layer in layers {
        let [r, g, b, transparency] = layer.color.to_be_bytes();
        for row in 0..layer.h {
            let y = i64::from(layer.y) + i64::from(row);
            if y < i64::from(y0) || y >= i64::from(y1) {
                continue;
            }
            for col in 0..layer.w {
                let x = i64::from(layer.x) + i64::from(col);
                if x < i64::from(x0) || x >= i64::from(x1) {
                    continue;
                }
                let coverage = layer.alpha[row as usize * layer.stride + col as usize];
                let a = (u32::from(coverage) * (255 - u32::from(transparency)) + 127) / 255;
                if a == 0 {
                    continue;
                }
                visible = true;
                let dest = (((y as u32 - y0) * w + (x as u32 - x0)) * 4) as usize;
                for (dst, src) in rgba[dest..dest + 4].iter_mut().zip([r, g, b, 255]) {
                    *dst = ((u32::from(src) * a + u32::from(*dst) * (255 - a) + 127) / 255) as u8;
                }
            }
        }
    }
    visible.then_some(AssBitmap {
        canvas,
        origin: (x0, y0),
        size: (w, h),
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alhazen_core::demux::{Packet, TimedPacket};
    use std::{path::Path, time::Duration};

    #[test]
    fn negative_crop_stride_and_inverted_alpha_are_composed_in_order() {
        let mut layer = RenderedImage {
            x: -1,
            y: -1,
            w: 2,
            h: 2,
            stride: 3,
            alpha: Arc::new(vec![0, 0, 0, 0, 255, 0]),
            color: 0xff000000,
            kind: subrs_core::ImageKind::Character,
        };
        let mut blue = layer.clone();
        blue.color = 0x0000ff7f;
        let result = compose(&[layer.clone(), blue], (10, 10)).unwrap();
        assert_eq!(result.origin, (0, 0));
        assert_eq!(result.size, (1, 1));
        assert_eq!(result.rgba, [127, 0, 128, 255]);
        layer.stride = 1;
        assert!(compose(&[layer.clone()], (10, 10)).is_none());
        layer.stride = usize::MAX;
        assert!(compose(&[layer], (10, 10)).is_none());
        assert!(compose(&[], (10, 10)).is_none());
    }

    #[test]
    fn missing_duration_uses_next_strictly_later_pts_and_read_order_is_preserved() {
        let make = |id: u32, start: u64, duration: Option<u64>| TimedPacket {
            packet: Packet {
                stream: 2,
                pts: Duration::from_millis(start),
                keyframe: true,
                generation: 0,
                data: format!("{id},1,Default,,0,0,0,,cue,{id}").into_bytes(),
            },
            duration: duration.map(Duration::from_millis),
        };
        let raw = |packets| {
            AssInput::Matroska(alhazen_core::subtitle::ass::RawTrack {
                codec_private: Some(b"[Script Info]\nScriptType: v4.00+\n".to_vec()),
                packets,
            })
        };
        let track = parse(&raw(vec![
            make(2, 3000, None),
            make(1, 1000, None),
            make(0, 1000, Some(400)),
            make(3, 2100, Some(0)),
        ]))
        .unwrap();
        assert_eq!(track.events.len(), 2);
        assert_eq!(track.events[0].read_order, 0);
        assert_eq!(track.events[1].text, "cue,1");
        assert_eq!(track.events[1].duration_ms, 1100);
        assert!(parse(&raw(vec![make(0, 0, Some(50)), make(0, 100, Some(20))])).is_none());
    }

    #[test]
    fn invalid_size_and_excessive_overlap_fall_back() {
        assert_eq!(canvas((3840, 2160)), Some((1920, 1080)));
        assert_eq!(canvas((720, 1280)), Some((608, 1080)));
        assert_eq!(canvas((0, 480)), None);
        let mut track = parse_script(include_bytes!("../../../tests/fixtures/native.ass"));
        let e = track.events[0].clone();
        track.events = vec![e; 65];
        assert!(intervals(&track).is_none());
        let bad=AssInput::Script(b"[Script Info]\nPlayResX: 999999\n[Events]\nDialogue: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,test".to_vec());
        assert!(parse(&bad).is_none());
    }

    #[test]
    #[ignore = "set DAWNSIGHT_ASS_FIXTURE to an MKV with DejaVu Sans and a text attachment"]
    fn attached_font_is_selected_without_system_fonts_and_revisions_are_checked() {
        let path = std::env::var("DAWNSIGHT_ASS_FIXTURE").unwrap();
        let mut rev = FileRevision::read(Path::new(&path)).unwrap();
        let mut lib = Library::new(LibraryConfig {
            scan_system_fonts: false,
            ..Default::default()
        });
        register_fonts(&mut lib, &rev, &AssInput::Script(Vec::new()), None, &|| {
            false
        })
        .unwrap();
        assert_eq!(lib.memory_font_count(), 1);
        let face = lib.resolve("DejaVu Sans", 400, false).unwrap();
        assert!(face.path.is_none());
        assert!(face.names_lower.iter().any(|s| s == "dejavu sans"));
        assert!(lib.has_char(face.id, 'A', &[]));
        rev.canonical.set_extension("missing");
        assert!(
            register_fonts(&mut lib, &rev, &AssInput::Script(Vec::new()), None, &|| {
                false
            })
            .is_none()
        );
    }
}
