//! Pure-Rust offline video frame decoding, cropping, scaling, PNG/JPEG encoding,
//! scene-cut detection, whole-file timeline scanning, visual retrieval sampling,
//! and Y-plane subtitle ROI luma extraction powered by `alhazen-core`.
//!
//! Uses only permissively licensed pure-Rust / OS decoders (`ffmpeg-cli` is disabled),
//! eliminating external `ffmpeg` subprocesses across visual pipelines.

pub(crate) mod clip;
mod fallback;
pub mod jpeg;
#[cfg(target_os = "linux")]
mod nvdec;
mod pipeline;
mod preview;
pub(crate) mod sequence;
use sequence::{Cursor, Retention, NEARBY_MS};

pub use preview::{seek_preview_jpeg, SeekPreview};

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use alhazen_core::backend::Registry;
use alhazen_core::convert;
use alhazen_core::decode::{DecodedFrame, VideoDecoder, YuvFrame, YuvPlanes};
use alhazen_core::demux::{self, Demuxer, Packet, StreamInfo, StreamKind};
use alhazen_core::output::OutputPrefs;
use alhazen_core::source::{FileSource, MediaSource, MemorySource};
use alhazen_core::{FfmpegConfig, Source};
use fast_image_resize::images::{Image, TypedCroppedImage, TypedImageRef};
use fast_image_resize::pixels::{U8x3, U8x4};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};

use crate::error::MediaError;

/// Default bottom subtitle region: `[y_start, y_end)` = 78%..98% of frame height.
pub const DEFAULT_SUBTITLE_BAND: (f64, f64) = (0.78, 0.98);

/// Tightly packed RGB24 decoded video frame with presentation timestamp in ms.
#[derive(Clone, Debug)]
pub struct RgbFrame {
    pub pts_ms: u64,
    pub width: u32,
    pub height: u32,
    /// Tightly packed RGB24 (`width * height * 3`).
    pub data: Vec<u8>,
}

/// Cropped 8-bit grayscale luma strip (typically bottom subtitle band),
/// extracted directly from a decoded YUV Y-plane when available.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LumaRoi {
    pub pts_ms: u64,
    pub width: u32,
    pub height: u32,
    /// Tightly packed 8-bit luma (`width * height`).
    pub luma: Vec<u8>,
}

/// Resize filter selection matching Dawnsight's quality vs preview needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeMode {
    /// High-quality Lanczos3 resampling (stills, review crops, chapter frames).
    Lanczos,
    /// Fast box/area averaging (32x18 timeline, 64x36 visual search, 768px watched frames).
    Area,
}

impl ResizeMode {
    fn algorithm(self) -> ResizeAlg {
        match self {
            Self::Lanczos => ResizeAlg::Convolution(FilterType::Lanczos3),
            Self::Area => ResizeAlg::Convolution(FilterType::Box),
        }
    }
}

/// Rounded millisecond PTS matching FFmpeg `settb=1/1000`.
#[inline]
pub fn duration_to_ms_rounded(d: Duration) -> u64 {
    ((d.as_nanos() + 500_000) / 1_000_000) as u64
}

/// Some VP9 drivers require both dimensions to be at least 128 pixels.
/// A hardware session may open successfully and only fail at the first
/// keyframe. Both offline extraction and macOS playback use this rule.
pub fn prefer_native_vp9(stream: &StreamInfo) -> bool {
    stream.kind == StreamKind::Video
        && stream.codec == demux::Codec::Vp9
        && (1..128).contains(&stream.width.min(stream.height))
}

fn decoder_order(stream: &StreamInfo) -> Option<&'static [&'static str]> {
    if prefer_native_vp9(stream) {
        Some(&["native"])
    } else {
        None
    }
}

struct VideoSession {
    demuxer: Box<dyn Demuxer>,
    decoder: Box<dyn VideoDecoder>,
    stream: StreamInfo,
    hardware: bool,
    bgra_scratch: Vec<u8>,
}

impl VideoSession {
    fn open_file(media_path: &Path) -> Result<Self, MediaError> {
        Self::open_with_output(media_path, None::<fn(Duration) -> bool>)
    }

    fn open_with_output(
        media_path: &Path,
        skip: Option<impl Fn(Duration) -> bool + Send + Sync + 'static>,
    ) -> Result<Self, MediaError> {
        let registry = Registry::with_options(
            &FfmpegConfig {
                enabled: false,
                ..Default::default()
            },
            true,
        );
        let prefs = OutputPrefs {
            native: cfg!(target_os = "linux") && skip.is_some(),
            ..OutputPrefs::default()
        };
        #[cfg(target_os = "linux")]
        let registry = nvdec::with_readback_filter(registry, skip);
        Self::open_using(media_path, registry, prefs)
    }

    fn open_using(
        media_path: &Path,
        registry: Registry,
        prefs: OutputPrefs,
    ) -> Result<Self, MediaError> {
        if !media_path.is_file() {
            return Err(MediaError::file_not_found(&media_path.to_string_lossy()));
        }
        let mut source = FileSource::open(media_path).map_err(|error| {
            MediaError::internal(Some(&format!("alhazen open video file: {error}")))
        })?;
        let format = demux::probe(&mut source)
            .map_err(|error| MediaError::internal(Some(&format!("alhazen probe video: {error}"))))?
            .ok_or_else(|| MediaError::invalid_media(Some("unsupported video container")))?;

        let demuxer = registry
            .open_demuxer(
                &Source::File(media_path.to_path_buf()),
                format,
                Box::new(source),
                None,
            )
            .map_err(|error| {
                MediaError::internal(Some(&format!("alhazen demux video: {error}")))
            })?;
        Self::from_demuxer(&registry, demuxer, prefs)
    }

    fn open_memory(bytes: Vec<u8>) -> Result<Self, MediaError> {
        let mut source = MemorySource::new(bytes, "memory-clip");
        let format = demux::probe(&mut source)
            .map_err(|error| {
                MediaError::internal(Some(&format!("alhazen probe memory video: {error}")))
            })?
            .ok_or_else(|| MediaError::invalid_media(Some("unsupported memory video container")))?;

        let registry = Registry::with_options(
            &FfmpegConfig {
                enabled: false,
                ..Default::default()
            },
            true,
        );
        let demuxer = registry
            .open_demuxer(
                &Source::File(PathBuf::from("memory-clip")),
                format,
                Box::new(source) as Box<dyn MediaSource>,
                Some(&["native"]),
            )
            .map_err(|error| {
                MediaError::internal(Some(&format!("alhazen demux memory video: {error}")))
            })?;
        Self::from_demuxer(&registry, demuxer, OutputPrefs::default())
    }

    fn from_demuxer(
        registry: &Registry,
        demuxer: Box<dyn Demuxer>,
        prefs: OutputPrefs,
    ) -> Result<Self, MediaError> {
        let stream = demuxer
            .streams()
            .iter()
            .find(|s| s.kind == StreamKind::Video)
            .cloned()
            .ok_or_else(|| MediaError::internal(Some("no video stream found")))?;

        let (backend, decoder) = registry
            .open_video_decoder_except(&stream, 2, prefs, decoder_order(&stream), None)
            .map_err(|error| {
                MediaError::internal(Some(&format!("alhazen video decoder: {error}")))
            })?;
        let decoder = fallback::for_startup(backend, decoder, &stream, prefs);

        Ok(Self {
            demuxer,
            decoder,
            stream,
            hardware: backend != "native",
            bgra_scratch: Vec::new(),
        })
    }

    fn seek_at_or_before(&mut self, target: Duration) -> bool {
        let landed = self.demuxer.seek(target).is_ok_and(|pts| pts <= target);
        if !landed && !target.is_zero() {
            let _ = self.demuxer.seek(Duration::ZERO);
        }
        self.decoder.flush();
        landed
    }

    fn seek_for_capture(&mut self, target: Duration) {
        if self.seek_at_or_before(target) {
            self.skip_before_capture(target);
        }
    }

    fn skip_before_capture(&mut self, target: Duration) {
        // Stills match rounded milliseconds. Keep the first eligible picture
        // and an indexed predecessor for EOF, even between adjacent requests.
        let earliest = target.saturating_sub(Duration::from_micros(500));
        if let Some(floor) = self.demuxer.video_seek_floor(self.stream.id, earliest) {
            self.decoder.discard_output_before(floor);
        }
    }

    // A sample at t - 0.5 ms rounds to t. Backends may ignore the hint,
    // so callers still check every decoded PTS before converting pixels.
    fn skip_until_sample(&mut self, ms: u64) {
        let earliest = Duration::from_millis(ms).saturating_sub(Duration::from_micros(500));
        self.decoder.discard_output_before(earliest);
    }

    fn next_video_packet(&mut self) -> Result<Option<Packet>, MediaError> {
        let stream_id = self.stream.id;
        self.demuxer
            .next_packet_for(stream_id)
            .map(|sample| sample.map(|timed| timed.packet))
            .map_err(|error| MediaError::internal(Some(&format!("alhazen video pkt: {error}"))))
    }

    fn area_preview(
        &mut self,
        frame: &DecodedFrame,
        resizer: &mut Resizer,
        width: u32,
        height: u32,
    ) -> Option<RgbFrame> {
        let view = self.frame_bgra(frame)?;
        let bounds = [0, 0, view.width, view.height];
        view.resize(resizer, bounds, (width, height), ResizeMode::Area)
    }

    fn frame_to_rgb(&mut self, frame: &DecodedFrame) -> Option<RgbFrame> {
        self.frame_bgra(frame).map(BgraFrame::into_rgb)
    }

    fn frame_bgra<'a>(&'a mut self, frame: &'a DecodedFrame) -> Option<BgraFrame<'a>> {
        BgraFrame::from_decoded(frame, &mut self.bgra_scratch)
    }
}

/// Borrow the decoder output or the session's colour-conversion buffer. No
/// source pixels are retained by a still after the render callback returns.
struct BgraFrame<'a> {
    pts_ms: u64,
    width: u32,
    height: u32,
    data: &'a [u8],
}

impl<'a> BgraFrame<'a> {
    fn from_decoded(frame: &'a DecodedFrame, scratch: &'a mut Vec<u8>) -> Option<Self> {
        let (width, height, data) = match frame {
            DecodedFrame::Yuv(yuv) => {
                convert::frame_to_bgra(yuv, scratch).ok()?;
                (yuv.width, yuv.height, scratch.as_slice())
            }
            DecodedFrame::Bgra {
                width,
                height,
                bgra,
                ..
            } => (*width, *height, bgra.as_ref()),
            _ => return None,
        };
        Some(BgraFrame {
            pts_ms: duration_to_ms_rounded(frame.pts()),
            width,
            height,
            data,
        })
    }

    fn into_rgb(self) -> RgbFrame {
        RgbFrame {
            pts_ms: self.pts_ms,
            width: self.width,
            height: self.height,
            data: bgra_to_rgb24(self.data),
        }
    }

    fn still(
        self,
        resizer: &mut Resizer,
        max_width: Option<u32>,
        crop: Option<[f64; 4]>,
    ) -> Option<RgbFrame> {
        let [x, y, w, h] = match crop {
            Some(rect) => normalized_bounds(self.width, self.height, rect)?,
            None => [0, 0, self.width, self.height],
        };
        let (width, height) = fit_dimensions(w, h, max_width.unwrap_or(w), None, false)?;
        if (width, height) == (self.width, self.height) {
            return Some(self.into_rgb());
        }
        self.resize(resizer, [x, y, w, h], (width, height), ResizeMode::Lanczos)
    }

    fn resize(
        &self,
        resizer: &mut Resizer,
        [x, y, w, h]: [u32; 4],
        (width, height): (u32, u32),
        mode: ResizeMode,
    ) -> Option<RgbFrame> {
        // A bounded view clamps the Lanczos kernel to the same edges as an
        // independent crop. The fourth channel is padding, never opacity.
        let src = TypedImageRef::<U8x4>::from_buffer(self.width, self.height, self.data).ok()?;
        let view = TypedCroppedImage::new(src, x, y, w, h).ok()?;
        let mut dst = Image::new(width, height, PixelType::U8x4);
        let options = ResizeOptions::new()
            .resize_alg(mode.algorithm())
            .use_alpha(false);
        resizer
            .resize_typed(&view, &mut dst.typed_image_mut::<U8x4>()?, &options)
            .ok()?;
        Some(RgbFrame {
            pts_ms: self.pts_ms,
            width,
            height,
            data: bgra_to_rgb24(dst.buffer()),
        })
    }
}

fn bgra_to_rgb24(bgra: &[u8]) -> Vec<u8> {
    let src = bgra.as_chunks::<4>().0;
    let mut rgb = vec![0; src.len() * 3];
    for (p, out) in src.iter().zip(rgb.as_chunks_mut::<3>().0) {
        *out = [p[2], p[1], p[0]];
    }
    rgb
}

/// Encode tightly packed RGB24 (`width * height * 3`) to a standard PNG.
pub fn encode_png_rgb(rgb: &[u8], width: u32, height: u32) -> Result<Vec<u8>, MediaError> {
    if width == 0 || height == 0 {
        return Err(MediaError::internal(Some("invalid png dimensions")));
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(3))
        .ok_or_else(|| MediaError::internal(Some("png size overflow")))?;
    if rgb.len() < expected {
        return Err(MediaError::internal(Some(
            "rgb buffer shorter than png dims",
        )));
    }
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|error| MediaError::internal(Some(&format!("png header: {error}"))))?;
        writer
            .write_image_data(&rgb[..expected])
            .map_err(|error| MediaError::internal(Some(&format!("png write: {error}"))))?;
    }
    Ok(out)
}

/// Crop an RGB24 frame using normalized `[x, y, w, h]` coordinates in `[0.0, 1.0]`.
pub fn crop_rgb_normalized(frame: &RgbFrame, rect: [f64; 4]) -> Option<RgbFrame> {
    let [x, y, w, h] = normalized_bounds(frame.width, frame.height, rect)?;
    crop_rgb_pixels(frame, x, y, w, h)
}

fn normalized_bounds(width: u32, height: u32, [x, y, w, h]: [f64; 4]) -> Option<[u32; 4]> {
    if width == 0 || height == 0 {
        return None;
    }
    let cx = (f64::from(width) * x).floor().max(0.0) as u32;
    let cy = (f64::from(height) * y).floor().max(0.0) as u32;
    if cx >= width || cy >= height {
        return None;
    }
    let cw = ((f64::from(width) * w).floor() as u32)
        .max(1)
        .min(width - cx);
    let ch = ((f64::from(height) * h).floor() as u32)
        .max(1)
        .min(height - cy);
    Some([cx, cy, cw, ch])
}

/// Crop an RGB24 frame using per-mille `[x, y, w, h]` coordinates in `0..=1000`.
pub fn crop_rgb_permille(frame: &RgbFrame, [x, y, w, h]: [u16; 4]) -> Option<RgbFrame> {
    if frame.width == 0 || frame.height == 0 {
        return None;
    }
    let cx = (frame.width * u32::from(x)) / 1000;
    let cy = (frame.height * u32::from(y)) / 1000;
    if cx >= frame.width || cy >= frame.height {
        return None;
    }
    let cw = ((frame.width * u32::from(w)) / 1000)
        .max(1)
        .min(frame.width - cx);
    let ch = ((frame.height * u32::from(h)) / 1000)
        .max(1)
        .min(frame.height - cy);
    crop_rgb_pixels(frame, cx, cy, cw, ch)
}

fn crop_rgb_pixels(frame: &RgbFrame, cx: u32, cy: u32, cw: u32, ch: u32) -> Option<RgbFrame> {
    let src_stride = (frame.width as usize).checked_mul(3)?;
    let row_bytes = (cw as usize).checked_mul(3)?;
    let mut data = Vec::with_capacity(row_bytes.checked_mul(ch as usize)?);
    for row in cy..(cy + ch) {
        let start = (row as usize) * src_stride + (cx as usize) * 3;
        let end = start + row_bytes;
        data.extend_from_slice(frame.data.get(start..end)?);
    }
    Some(RgbFrame {
        pts_ms: frame.pts_ms,
        width: cw,
        height: ch,
        data,
    })
}

/// Resize an RGB24 frame to exact `(dst_w, dst_h)` dimensions.
pub fn resize_rgb_exact(
    resizer: &mut Resizer,
    frame: &RgbFrame,
    dst_w: u32,
    dst_h: u32,
    mode: ResizeMode,
) -> Option<RgbFrame> {
    if frame.width == 0 || frame.height == 0 || dst_w == 0 || dst_h == 0 {
        return None;
    }
    if frame.width == dst_w && frame.height == dst_h {
        return Some(frame.clone());
    }
    let src = TypedImageRef::<U8x3>::from_buffer(frame.width, frame.height, &frame.data).ok()?;
    let mut dst = Image::new(dst_w, dst_h, PixelType::U8x3);
    let opts = ResizeOptions::new().resize_alg(mode.algorithm());
    resizer
        .resize_typed(&src, &mut dst.typed_image_mut::<U8x3>()?, &opts)
        .ok()?;
    Some(RgbFrame {
        pts_ms: frame.pts_ms,
        width: dst_w,
        height: dst_h,
        data: dst.into_vec(),
    })
}

/// Downscale an RGB24 frame to fit within `(max_w, max_h)` while keeping aspect ratio.
/// Never upscales. When `even_dims` is true, dimensions are rounded to even `>= 2`.
pub fn downscale_rgb_fit(
    resizer: &mut Resizer,
    frame: &RgbFrame,
    max_w: u32,
    max_h: Option<u32>,
    even_dims: bool,
    mode: ResizeMode,
) -> Option<RgbFrame> {
    let (width, height) = fit_dimensions(frame.width, frame.height, max_w, max_h, even_dims)?;
    resize_rgb_exact(resizer, frame, width, height, mode)
}

fn fit_dimensions(
    width: u32,
    height: u32,
    max_w: u32,
    max_h: Option<u32>,
    even_dims: bool,
) -> Option<(u32, u32)> {
    if width == 0 || height == 0 || max_w == 0 {
        return None;
    }
    let scale_w = f64::from(max_w) / f64::from(width);
    let scale_h = max_h
        .filter(|&h| h > 0)
        .map(|h| f64::from(h) / f64::from(height))
        .unwrap_or(f64::INFINITY);
    let scale = scale_w.min(scale_h);

    let (mut tw, mut th) = if scale < 1.0 {
        (
            (f64::from(width) * scale).round().max(1.0) as u32,
            (f64::from(height) * scale).round().max(1.0) as u32,
        )
    } else {
        (width, height)
    };
    if even_dims {
        if tw > 1 {
            tw &= !1;
        }
        if th > 1 {
            th &= !1;
        }
        tw = tw.max(2).min(width.max(2));
        th = th.max(2).min(height.max(2));
    }
    Some((tw, th))
}

/// Extract an 8-bit grayscale luma ROI directly from a decoded YUV frame's Y plane
/// (zero RGB conversion — Hardsub Scheme 3 foundation).
pub fn extract_luma_roi_from_yuv(frame: &YuvFrame, y_band: (f64, f64)) -> Option<LumaRoi> {
    let (y0, y1) = band_rows(frame.height, y_band)?;
    let roi_h = y1 - y0;
    let w = frame.width as usize;
    let stride = frame.strides[0];
    let mut luma = Vec::with_capacity(w * roi_h as usize);
    match &frame.planes {
        YuvPlanes::U8(planes) => {
            let y_plane = &planes[0];
            for row in y0..y1 {
                let start = (row as usize).checked_mul(stride)?;
                let end = start.checked_add(w)?;
                luma.extend_from_slice(y_plane.get(start..end)?);
            }
        }
        YuvPlanes::U16(planes) => {
            let y_plane = &planes[0];
            let shift = frame.bit_depth.saturating_sub(8);
            for row in y0..y1 {
                let start = (row as usize).checked_mul(stride)?;
                let end = start.checked_add(w)?;
                let slice = y_plane.get(start..end)?;
                luma.extend(slice.iter().map(|&v| (v >> shift).min(255) as u8));
            }
        }
    }
    Some(LumaRoi {
        pts_ms: duration_to_ms_rounded(frame.pts),
        width: frame.width,
        height: roi_h,
        luma,
    })
}

/// Fallback grayscale luma ROI extractor for RGB24 frames (e.g. GPU BGRA decoders).
pub fn extract_luma_roi_from_rgb(frame: &RgbFrame, y_band: (f64, f64)) -> Option<LumaRoi> {
    let (y0, y1) = band_rows(frame.height, y_band)?;
    let roi_h = y1 - y0;
    let w = frame.width as usize;
    let mut luma = Vec::with_capacity(w * roi_h as usize);
    for row in y0..y1 {
        let start = (row as usize) * w * 3;
        let end = start + w * 3;
        let slice = frame.data.get(start..end)?;
        for px in slice.as_chunks::<3>().0 {
            let y =
                ((77u32 * u32::from(px[0]) + 150u32 * u32::from(px[1]) + 29u32 * u32::from(px[2]))
                    >> 8) as u8;
            luma.push(y);
        }
    }
    Some(LumaRoi {
        pts_ms: frame.pts_ms,
        width: frame.width,
        height: roi_h,
        luma,
    })
}

fn band_rows(height: u32, (start, end): (f64, f64)) -> Option<(u32, u32)> {
    if height == 0
        || !start.is_finite()
        || !end.is_finite()
        || start < 0.0
        || end <= start
        || end > 1.0
    {
        return None;
    }
    let y0 = (f64::from(height) * start).floor() as u32;
    let y1 = ((f64::from(height) * end).ceil() as u32)
        .min(height)
        .max((y0 + 1).min(height));
    (y1 > y0).then_some((y0, y1))
}

/// Fraction of ROI pixels whose absolute luma delta is `>= 24` (`[0.0, 1.0]`).
/// Used by Hardsub Scheme 3 to spot burned-in subtitle line transitions.
pub fn luma_roi_change_score(a: &LumaRoi, b: &LumaRoi) -> f32 {
    if a.width != b.width
        || a.height != b.height
        || a.luma.len() != b.luma.len()
        || a.luma.is_empty()
    {
        return 0.0;
    }
    let changed = a
        .luma
        .iter()
        .zip(&b.luma)
        .filter(|(&x, &y)| x.abs_diff(y) >= 24)
        .count();
    changed as f32 / a.luma.len() as f32
}

/// Packet PTS can jump ahead of a B picture that still belongs to the
/// window. Allow a bounded number of extra reference packets even at low
/// frame rates. Only decoded picture timestamps determine eligibility.
fn packet_window(end: Duration) -> impl FnMut(Duration) -> bool {
    let cutoff = end.saturating_add(Duration::from_millis(500));
    let mut extra = 16;
    move |pts| {
        if pts <= cutoff {
            return true;
        }
        if extra == 0 {
            return false;
        }
        extra -= 1;
        true
    }
}

/// Scan the subtitle luma ROI over `[start_ms, end_ms)` at `step_ms` cadence
/// directly from decoded Y-planes (zero full-frame RGB conversion).
pub fn scan_subtitle_roi(
    media_path: &Path,
    start_ms: u64,
    end_ms: u64,
    step_ms: u64,
    y_band: (f64, f64),
    cancelled: impl Fn() -> bool,
) -> Result<Vec<LumaRoi>, MediaError> {
    if end_ms <= start_ms || step_ms == 0 || cancelled() {
        return Err(MediaError::internal(Some(
            "invalid subtitle roi scan range",
        )));
    }
    let mut session = VideoSession::open_file(media_path)?;
    let start = Duration::from_millis(start_ms);
    let end = Duration::from_millis(end_ms);
    let mut accept_packet = packet_window(end);
    if start_ms > 0 {
        session.seek_at_or_before(start);
    }

    let mut rois = Vec::new();
    let mut last_kept: Option<u64> = None;
    let mut handle = |frame: DecodedFrame, session_bgra: &mut Vec<u8>| -> bool {
        let pts = frame.pts();
        if pts < start {
            return false;
        }
        if pts >= end {
            return true;
        }
        let pts_ms = duration_to_ms_rounded(pts);
        if pts_ms >= end_ms {
            return true;
        }
        if last_kept.is_some_and(|prev| pts_ms < prev.saturating_add(step_ms)) {
            return false;
        }
        let roi = match &frame {
            DecodedFrame::Yuv(yuv) => extract_luma_roi_from_yuv(yuv, y_band),
            DecodedFrame::Bgra {
                width,
                height,
                bgra,
                ..
            } => {
                let rgb = RgbFrame {
                    pts_ms,
                    width: *width,
                    height: *height,
                    data: bgra_to_rgb24(bgra),
                };
                let _ = session_bgra;
                extract_luma_roi_from_rgb(&rgb, y_band)
            }
            _ => None,
        };
        if let Some(roi) = roi {
            last_kept = Some(pts_ms);
            rois.push(roi);
        }
        false
    };

    let mut reached_end = false;
    while !reached_end {
        if cancelled() {
            return Err(MediaError::internal(Some("subtitle roi scan cancelled")));
        }
        let Some(packet) = session.next_video_packet()? else {
            break;
        };
        if !accept_packet(packet.pts) {
            break;
        }
        session
            .decoder
            .send_packet(&packet)
            .map_err(|error| MediaError::internal(Some(&format!("alhazen roi decode: {error}"))))?;
        while let Some(frame) = session
            .decoder
            .receive_frame()
            .map_err(|error| MediaError::internal(Some(&format!("alhazen roi receive: {error}"))))?
        {
            if handle(frame, &mut session.bgra_scratch) {
                reached_end = true;
                break;
            }
        }
    }
    if !reached_end {
        session.decoder.send_eof();
        while let Some(frame) = session
            .decoder
            .receive_frame()
            .map_err(|error| MediaError::internal(Some(&format!("alhazen roi flush: {error}"))))?
        {
            if handle(frame, &mut session.bgra_scratch) {
                break;
            }
        }
    }
    Ok(rois)
}

/// Strictly decode the FIRST presented frame in half-open `[start_ms, end_ms)`.
/// Never returns a frame before `start_ms` or at/after `end_ms` (V5/R5 spoiler guard).
pub fn decode_first_frame_in_range(
    media_path: &Path,
    start_ms: u64,
    end_ms: u64,
    timeout: Duration,
    cancelled: impl Fn() -> bool,
) -> Result<Option<RgbFrame>, MediaError> {
    if end_ms <= start_ms || cancelled() {
        return Ok(None);
    }
    let started = Instant::now();
    let start = Duration::from_millis(start_ms);
    let end = Duration::from_millis(end_ms);
    let mut session =
        VideoSession::open_with_output(media_path, Some(move |pts| pts < start || pts >= end))?;
    if start_ms > 0 {
        session.seek_at_or_before(start);
    }
    first_frame(&mut session, start, end, usize::MAX, || {
        cancelled() || started.elapsed() >= timeout
    })
}

/// Feed enough packets to drain reordered pictures. Only a decoded presentation
/// timestamp, never the packet or seek position, can authorize a picture.
fn first_frame(
    session: &mut VideoSession,
    start: Duration,
    end: Duration,
    packet_limit: usize,
    stopped: impl Fn() -> bool,
) -> Result<Option<RgbFrame>, MediaError> {
    // Previews and watched ranges never fall back to an earlier picture.
    // This hint only saves conversion work. Keep both PTS checks below for
    // decoders that ignore the hint or restart on another backend.
    if !start.is_zero() {
        session.decoder.discard_output_before(start);
    }
    let mut accept_packet = packet_window(end);
    let stream = session.stream.id;
    for _ in 0..packet_limit {
        // A long run of audio after the last video packet must also yield to
        // cancellation. next_packet_for would skip that entire run in one call.
        let packet = loop {
            if stopped() {
                return Ok(None);
            }
            let step = session
                .demuxer
                .scan_packet(&|id| id == stream)
                .map_err(|error| {
                    MediaError::internal(Some(&format!("alhazen bounded packet: {error}")))
                })?;
            match step {
                demux::PacketStep::Skipped => continue,
                demux::PacketStep::Packet(p) if accept_packet(p.packet.pts) => {
                    break Some(p.packet)
                }
                _ => break None,
            }
        };
        if let Some(packet) = &packet {
            session.decoder.send_packet(packet).map_err(|error| {
                MediaError::internal(Some(&format!("alhazen bounded decode: {error}")))
            })?;
        } else {
            session.decoder.send_eof();
        }
        while let Some(frame) = session.decoder.receive_frame().map_err(|error| {
            MediaError::internal(Some(&format!("alhazen bounded receive: {error}")))
        })? {
            if stopped() {
                return Ok(None);
            }
            let pts = frame.pts();
            if pts < start {
                continue;
            }
            if pts >= end || Duration::from_millis(duration_to_ms_rounded(pts)) >= end {
                return Ok(None);
            }
            return Ok(session.frame_to_rgb(&frame));
        }
        if packet.is_none() {
            break;
        }
    }

    Ok(None)
}

/// Extract frames at arbitrary requested timestamps (ms) in caller order.
/// Uses smart sequential decoding for nearby timestamps and seeks across large gaps.
pub fn extract_frames_at_timestamps(
    media_path: &Path,
    times_ms: &[u64],
    timeout: Duration,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<RgbFrame>, MediaError> {
    map_frames_at_timestamps(
        media_path,
        times_ms,
        timeout,
        cancelled,
        |frame| Ok(frame.into_rgb()),
        |_| Ok(()),
        &mut None,
    )
}

// Consume selected frames as we go. Keep only one unconverted candidate for the
// ordinary stills EOF fallback. The strict watched/review path never uses it.
fn map_frames_at_timestamps<T: Clone + Send, E: From<MediaError> + Send>(
    media_path: &Path,
    times_ms: &[u64],
    timeout: Duration,
    cancelled: impl Fn() -> bool,
    mut render: impl FnMut(BgraFrame<'_>) -> Result<T, E> + Send,
    mut charge: impl FnMut(&T) -> Result<(), E> + Send,
    idle: &mut Option<Cursor>,
) -> Result<Vec<T>, E> {
    // Take ownership before the first check so errors and cancellation
    // cannot return a partially advanced decoder to the next caller.
    let prior = idle.take();
    let started = Instant::now();
    let check = || {
        if cancelled() || started.elapsed() >= timeout {
            Err(MediaError::internal(Some(
                "frame capture timed out or cancelled",
            )))
        } else {
            Ok(())
        }
    };
    check()?;
    if times_ms.is_empty() {
        return Ok(Vec::new());
    }
    let mut order: Vec<_> = times_ms.iter().copied().enumerate().collect();
    order.sort_by_key(|&(_, ms)| ms);
    let mut output: Vec<(usize, T)> = Vec::with_capacity(order.len());
    let mut cursor = match prior.filter(|cursor| cursor.can_advance(order[0].1)) {
        Some(cursor) => cursor,
        None => Cursor::open(media_path)?,
    };
    let mut scratch = std::mem::take(&mut cursor.session.bgra_scratch);
    // Avoid competing with a software decoder for CPU time. Only batches
    // with more than one requested time can overlap any work.
    let parallel = cursor.session.hardware
        && cursor.retention == Retention::Large
        && order[0].1 != order[order.len() - 1].1;
    let mut next = pipeline::run(
        parallel,
        check,
        |emit, check| select_frames(media_path, cursor, &order, check, emit),
        |selection| {
            // Multiple timestamps can share a picture, including the final
            // picture already consumed before EOF. Charge for every copy.
            let value = match selection.picture {
                Some(frame) => {
                    let view = BgraFrame::from_decoded(&frame, &mut scratch)
                        .ok_or_else(|| MediaError::internal(Some("invalid capture picture")))?;
                    render(view)?
                }
                None => output
                    .last()
                    .map(|(_, v)| v.clone())
                    .ok_or_else(|| MediaError::internal(Some("missing final picture")))?,
            };
            for _ in 1..selection.copies {
                charge(&value)?;
                output.push((order[output.len()].0, value.clone()));
            }
            charge(&value)?;
            output.push((order[output.len()].0, value));
            Ok::<_, E>(())
        },
    )?;
    check()?;
    if let Some(active) = &mut next {
        if active.retention == Retention::Large {
            active.session.bgra_scratch = scratch;
        }
    }
    *idle = next;
    output.sort_unstable_by_key(|&(index, _)| index);
    Ok(output.into_iter().map(|(_, v)| v).collect())
}

fn select_frames<E: From<MediaError>>(
    media_path: &Path,
    cursor: Cursor,
    order: &[(usize, u64)],
    check: impl Fn() -> Result<(), MediaError>,
    emit: &mut pipeline::Emit<'_, E>,
) -> Result<Option<Cursor>, E> {
    let Cursor {
        mut session,
        mut position,
        mut retention,
        #[cfg(target_os = "linux")]
        threshold,
        #[cfg(target_os = "linux")]
        mut last_seek,
    } = cursor;
    let mut eof = false;
    let mut index = 0;
    while index < order.len() {
        let target = order[index].1;
        #[cfg(target_os = "linux")]
        threshold.store(target, std::sync::atomic::Ordering::Relaxed);
        if position.map_or(target > 0, |pos| target.saturating_sub(pos) > NEARBY_MS) {
            session.seek_for_capture(Duration::from_millis(target));
            position = None;
            #[cfg(target_os = "linux")]
            {
                last_seek = Some(Duration::from_millis(target));
            }
            eof = false;
        } else if !eof && position.is_some() {
            session.skip_before_capture(Duration::from_millis(target));
        }

        let mut previous = None;
        let (picture, through) = loop {
            check()?;
            // Drain queued pictures before submitting another packet, including
            // the delayed pictures released by the one EOF signal.
            if let Some(frame) = session.decoder.receive_frame().map_err(|error| {
                MediaError::internal(Some(&format!("alhazen capture receive: {error}")))
            })? {
                let pts = duration_to_ms_rounded(frame.pts());
                if pts < target {
                    previous = Some(frame);
                    continue;
                }
                let size = match &frame {
                    DecodedFrame::Yuv(yuv) => (yuv.width, yuv.height),
                    DecodedFrame::Bgra { width, height, .. } => (*width, *height),
                    _ => continue,
                };
                position = Some(pts);
                retention = retention.max(Retention::for_size(size.0, size.1));
                break (Some(frame), pts);
            } else if eof {
                // A previous request may have consumed the final picture
                // before the decoder ever saw EOF. Replay from this target
                // once, without retaining or reusing the previous pixels.
                if index == 0 && position.is_some() && previous.is_none() {
                    drop(session);
                    session = VideoSession::open_file(media_path)?;
                    session.seek_for_capture(Duration::from_millis(target));
                    position = None;
                    eof = false;
                    retention = Retention::Disabled;
                    continue;
                }
                // A packet can contain the final picture even before flushing.
                // If its pixels were skipped, replay just this seek window once
                // with normal readback, under the original timeout.
                #[cfg(target_os = "linux")]
                if previous.as_ref().is_some_and(nvdec::skipped) {
                    drop(session);
                    session = VideoSession::open_file(media_path)?;
                    if let Some(from) = last_seek {
                        session.seek_at_or_before(from);
                    }
                    previous = None;
                    eof = false;
                    continue;
                }
                if previous.is_none() && (index == 0 || position.is_none()) {
                    return Err(MediaError::internal(Some(
                        "no video frame decoded at target timestamp",
                    ))
                    .into());
                }
                break (previous, u64::MAX);
            } else {
                let stream = session.stream.id;
                match session
                    .demuxer
                    .scan_packet(&|id| id == stream)
                    .map_err(|error| {
                        MediaError::internal(Some(&format!("alhazen capture packet: {error}")))
                    })? {
                    demux::PacketStep::Skipped => continue,
                    demux::PacketStep::Packet(sample) => {
                        session
                            .decoder
                            .send_packet(&sample.packet)
                            .map_err(|error| {
                                MediaError::internal(Some(&format!(
                                    "alhazen capture decode: {error}"
                                )))
                            })?;
                        continue;
                    }
                    demux::PacketStep::End => {}
                }
                // Keep delayed pictures available for the near-EOF fallback.
                #[cfg(target_os = "linux")]
                threshold.store(0, std::sync::atomic::Ordering::Relaxed);
                session.decoder.send_eof();
                eof = true;
            }
        };

        let first = index;
        index += 1;
        while order.get(index).is_some_and(|&(_, t)| t <= through) {
            index += 1;
        }
        check()?;
        emit(pipeline::Selection {
            picture,
            copies: index - first,
        })?;
    }
    Ok(
        (retention != Retention::Disabled && !eof).then_some(Cursor {
            session,
            position,
            retention,
            #[cfg(target_os = "linux")]
            threshold,
            #[cfg(target_os = "linux")]
            last_seek,
        }),
    )
}

/// Capture up to `sample_times_sec.len()` JPEG frames (`<= 640px` wide, q=5) to `output_dir`
/// natively via `alhazen-core`.
pub fn capture_frames_native(
    media_path: &Path,
    sample_times_sec: &[f64],
    output_dir: &Path,
    max_width: u32,
    timeout: Duration,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<PathBuf>, MediaError> {
    if sample_times_sec.is_empty() {
        return Ok(Vec::new());
    }
    let times_ms: Vec<u64> = sample_times_sec
        .iter()
        .map(|&s| (s.max(0.0) * 1000.0).round() as u64)
        .collect();
    let mut resizer = Resizer::new();
    let quality = jpeg::ffmpeg_q_to_jpeg_quality(5);
    let images = map_frames_at_timestamps(
        media_path,
        &times_ms,
        timeout,
        &cancelled,
        |frame| {
            let scaled = frame
                .still(&mut resizer, Some(max_width), None)
                .ok_or_else(|| MediaError::internal(Some("resize frame failed")))?;
            jpeg::encode_rgb24(&scaled.data, scaled.width, scaled.height, quality)
        },
        |_| Ok(()),
        &mut None,
    )?;

    std::fs::create_dir_all(output_dir)
        .map_err(|error| MediaError::internal(Some(&format!("create capture dir: {error}"))))?;
    let mut outputs = Vec::with_capacity(images.len());
    for (index, bytes) in images.into_iter().enumerate() {
        if cancelled() {
            return Err(MediaError::internal(Some("frame capture cancelled")));
        }
        let output = output_dir.join(format!("frame-{index:02}.jpg"));
        std::fs::write(&output, bytes)
            .map_err(|error| MediaError::internal(Some(&format!("write frame jpeg: {error}"))))?;
        outputs.push(output);
    }
    Ok(outputs)
}

/// Native JPEG and PNG capture. Unsupported encodings return None.
pub fn capture_stills_native(
    media: &Path,
    times: &[u64],
    options: &crate::frame_capture::stills::StillOptions,
    remaining: usize,
    timeout: Duration,
    cancelled: impl Fn() -> bool,
) -> Option<Result<Vec<Vec<u8>>, crate::frame_capture::stills::StillError>> {
    capture_stills_with_cursor(
        media, times, options, remaining, timeout, cancelled, &mut None,
    )
}

fn capture_stills_with_cursor(
    media: &Path,
    times: &[u64],
    options: &crate::frame_capture::stills::StillOptions,
    mut remaining: usize,
    timeout: Duration,
    cancelled: impl Fn() -> bool,
    idle: &mut Option<Cursor>,
) -> Option<Result<Vec<Vec<u8>>, crate::frame_capture::stills::StillError>> {
    use crate::frame_capture::stills::{Encoding, StillError};
    if options.encoding == Encoding::Webp {
        return None;
    }
    let mut resizer = Resizer::new();
    let jpeg_quality = jpeg::ffmpeg_q_to_jpeg_quality(options.jpeg_q);
    Some(map_frames_at_timestamps(
        media,
        times,
        timeout,
        cancelled,
        |frame| {
            let image = frame
                .still(&mut resizer, options.width, options.crop)
                .ok_or(StillError::Capture)?;
            let bytes = match options.encoding {
                Encoding::Jpeg => {
                    jpeg::encode_rgb24(&image.data, image.width, image.height, jpeg_quality)?
                }
                Encoding::Png => encode_png_rgb(&image.data, image.width, image.height)?,
                Encoding::Webp => return Err(StillError::Capture),
            };
            if bytes.is_empty() {
                return Err(StillError::Capture);
            }
            Ok(bytes)
        },
        |bytes| {
            remaining = remaining
                .checked_sub(bytes.len())
                .ok_or(StillError::Budget)?;
            Ok(())
        },
        idle,
    ))
}

/// Sizing and crop constraints for [`bounded_still_jpeg_native`].
#[derive(Clone, Copy, Debug)]
pub struct BoundedStillOptions {
    pub crop_permille: Option<[u16; 4]>,
    pub max_width: u32,
    pub max_height: Option<u32>,
    pub even_dims: bool,
    pub mode: ResizeMode,
    pub timeout: Duration,
}

/// Native replacement for `stills::watched_frame` and `stills::review_frame`.
/// Enforces strict half-open `[at, end)` bounds, optional per-mille crop, resize,
/// and `<= 1 MiB` JPEG cap.
pub fn bounded_still_jpeg_native(
    media: &Path,
    at: u64,
    end: u64,
    opts: BoundedStillOptions,
    cancelled: impl Fn() -> bool,
) -> Result<Option<Vec<u8>>, MediaError> {
    let remaining = match end.checked_sub(at) {
        Some(span) if span > 0 => span.min(2000),
        _ => return Ok(None),
    };
    if cancelled() {
        return Ok(None);
    }
    let clamped_end = at.saturating_add(remaining);
    let Some(frame) =
        decode_first_frame_in_range(media, at, clamped_end, opts.timeout, &cancelled)?
    else {
        return Ok(None);
    };
    if cancelled() {
        return Ok(None);
    }
    let cropped = match opts.crop_permille {
        Some(crop) => match crop_rgb_permille(&frame, crop) {
            Some(c) => c,
            None => return Ok(None),
        },
        None => frame,
    };
    let mut resizer = Resizer::new();
    let Some(scaled) = downscale_rgb_fit(
        &mut resizer,
        &cropped,
        opts.max_width,
        opts.max_height,
        opts.even_dims,
        opts.mode,
    ) else {
        return Ok(None);
    };
    let quality = jpeg::ffmpeg_q_to_jpeg_quality(3);
    let data = jpeg::encode_rgb24(&scaled.data, scaled.width, scaled.height, quality)?;
    if data.len() > 1024 * 1024
        || !data.starts_with(&[0xff, 0xd8])
        || !data.ends_with(&[0xff, 0xd9])
    {
        return Ok(None);
    }
    Ok(Some(data))
}

/// FFmpeg `vf_select.c` scene-change score (`0.0..=1.0`) between two identically sized RGB buffers.
fn scene_score(curr: &[u8], prev: &[u8], prev_mafd: &mut f64) -> f32 {
    if curr.len() != prev.len() || curr.is_empty() {
        return 0.0;
    }
    let sad: u64 = curr
        .iter()
        .zip(prev)
        .map(|(&a, &b)| u64::from(a.abs_diff(b)))
        .sum();
    let mafd = sad as f64 / curr.len() as f64;
    let diff = (mafd - *prev_mafd).abs();
    *prev_mafd = mafd;
    (mafd.min(diff) / 100.0).clamp(0.0, 1.0) as f32
}

/// Native scene-cut detection across the entire media file (`detect_scene_times`).
pub fn detect_scene_times_native(
    media_path: &Path,
    threshold: f32,
) -> Result<Vec<f64>, MediaError> {
    let threshold = threshold.clamp(0.1, 0.9);
    let mut session = VideoSession::open_file(media_path)?;
    let mut resizer = Resizer::new();
    let mut prev_rgb: Option<Vec<u8>> = None;
    let mut prev_mafd = 0.0f64;
    let mut times = Vec::new();

    let mut process = |rgb: RgbFrame| {
        let Some(small) = resize_rgb_exact(&mut resizer, &rgb, 160, 90, ResizeMode::Area) else {
            return;
        };
        if let Some(ref prev) = prev_rgb {
            if scene_score(&small.data, prev, &mut prev_mafd) > threshold {
                times.push(rgb.pts_ms as f64 / 1000.0);
            }
        }
        prev_rgb = Some(small.data);
    };

    while let Some(packet) = session.next_video_packet()? {
        session.decoder.send_packet(&packet).map_err(|error| {
            MediaError::internal(Some(&format!("alhazen scene decode: {error}")))
        })?;
        while let Some(frame) = session.decoder.receive_frame().map_err(|error| {
            MediaError::internal(Some(&format!("alhazen scene receive: {error}")))
        })? {
            if let Some(rgb) = session.frame_to_rgb(&frame) {
                process(rgb);
            }
        }
    }
    session.decoder.send_eof();
    while let Some(frame) = session
        .decoder
        .receive_frame()
        .map_err(|error| MediaError::internal(Some(&format!("alhazen scene flush: {error}"))))?
    {
        if let Some(rgb) = session.frame_to_rgb(&frame) {
            process(rgb);
        }
    }

    times.sort_by(|left, right| left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal));
    times.dedup_by(|left, right| (*left - *right).abs() < 0.05);
    Ok(times)
}

/// Native bounded-window scene-cut detection (`stills::window_cuts`).
pub fn window_cuts_native(
    media: &Path,
    start: u64,
    end: u64,
    threshold: f32,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<u64>, MediaError> {
    let check_cancelled = || {
        if cancelled() {
            Err(MediaError::internal(Some("scene detection cancelled")))
        } else {
            Ok(())
        }
    };
    check_cancelled()?;
    let span = end
        .checked_sub(start)
        .filter(|&s| s > 0 && s <= 14_000)
        .ok_or_else(|| MediaError::internal(Some("invalid scene window")))?;
    let _ = span;
    let started = Instant::now();
    let timeout = Duration::from_secs(5);
    let mut session = VideoSession::open_with_output(
        media,
        Some(move |pts| {
            let at = duration_to_ms_rounded(pts);
            at < start || at > end
        }),
    )?;
    let start_dur = Duration::from_millis(start);
    let end_dur = Duration::from_millis(end);
    let mut accept_packet = packet_window(end_dur);
    if start > 0 {
        session.seek_at_or_before(start_dur);
    }

    let mut resizer = Resizer::new();
    let mut prev_rgb: Option<Vec<u8>> = None;
    let mut prev_mafd = 0.0f64;
    let mut cuts = Vec::new();
    let mut reached_end = false;

    let mut process = |session: &mut VideoSession, frame: &DecodedFrame| -> bool {
        let at = duration_to_ms_rounded(frame.pts());
        if at < start {
            return false;
        }
        if at > end {
            return true;
        }
        let Some(rgb) = session.frame_to_rgb(frame) else {
            return false;
        };
        if let Some(small) = resize_rgb_exact(&mut resizer, &rgb, 160, 90, ResizeMode::Area) {
            if let Some(ref prev) = prev_rgb {
                if scene_score(&small.data, prev, &mut prev_mafd) > threshold {
                    cuts.push(rgb.pts_ms);
                }
            }
            prev_rgb = Some(small.data);
        }
        false
    };

    while !reached_end {
        check_cancelled()?;
        if started.elapsed() >= timeout {
            return Err(MediaError::internal(Some("window cuts timed out")));
        }
        let Some(packet) = session.next_video_packet()? else {
            break;
        };
        if !accept_packet(packet.pts) {
            break;
        }
        session.decoder.send_packet(&packet).map_err(|error| {
            MediaError::internal(Some(&format!("alhazen window scene decode: {error}")))
        })?;
        while let Some(frame) = session.decoder.receive_frame().map_err(|error| {
            MediaError::internal(Some(&format!("alhazen window scene receive: {error}")))
        })? {
            check_cancelled()?;
            if process(&mut session, &frame) {
                reached_end = true;
                break;
            }
        }
    }
    if !reached_end {
        session.decoder.send_eof();
        while let Some(frame) = session.decoder.receive_frame().map_err(|error| {
            MediaError::internal(Some(&format!("alhazen window scene flush: {error}")))
        })? {
            check_cancelled()?;
            if process(&mut session, &frame) {
                break;
            }
        }
    }

    Ok(cuts)
}

/// Timestamped `32×18` RGB24 preview returned by [`scan_timeline_native`].
pub type TimelinePreview = (u64, Vec<u8>);

/// Native whole-file `32×18` RGB24 timeline preview scan (`timeline::scan`).
/// For media longer than 10 minutes (`duration > 600_000`), decodes keyframes only.
pub fn scan_timeline_native(
    path: &Path,
    duration: u64,
    limit: usize,
    cancelled: impl Fn() -> bool,
) -> Result<Option<Vec<TimelinePreview>>, MediaError> {
    if duration == 0 || duration > i32::MAX as u64 || cancelled() {
        return Ok(None);
    }
    let started = Instant::now();
    let timeout = Duration::from_secs(180);
    let step = duration.div_ceil(limit as u64).max(500);
    let keyframe_only = duration > 600_000;
    let mut accept_packet = packet_window(Duration::from_millis(duration));

    let mut session = VideoSession::open_file(path)?;
    let mut resizer = Resizer::new();
    let mut previews: Vec<(u64, Vec<u8>)> = Vec::new();
    let mut reached_end = false;

    while !reached_end {
        if cancelled() || started.elapsed() >= timeout {
            return Ok(None);
        }
        let Some(packet) = session.next_video_packet()? else {
            break;
        };
        if keyframe_only {
            if !packet.keyframe {
                continue;
            }
            let pkt_ms = duration_to_ms_rounded(packet.pts);
            if pkt_ms >= duration {
                break;
            }
            if previews
                .last()
                .is_some_and(|(prev, _)| pkt_ms < prev.saturating_add(step))
            {
                continue;
            }
        } else if !accept_packet(packet.pts) {
            break;
        }

        if session.decoder.send_packet(&packet).is_err() {
            if keyframe_only {
                session.decoder.flush();
                if session.decoder.send_packet(&packet).is_err() {
                    continue;
                }
            } else {
                return Err(MediaError::internal(Some("alhazen timeline decode error")));
            }
        }
        while let Some(frame) = session.decoder.receive_frame().map_err(|error| {
            MediaError::internal(Some(&format!("alhazen timeline receive: {error}")))
        })? {
            if push_timeline_preview(
                &mut session,
                &frame,
                &mut resizer,
                duration,
                step,
                limit,
                &mut previews,
            ) {
                reached_end = true;
                break;
            }
        }
    }

    if !reached_end {
        session.decoder.send_eof();
        while let Some(frame) = session.decoder.receive_frame().map_err(|error| {
            MediaError::internal(Some(&format!("alhazen timeline flush: {error}")))
        })? {
            if cancelled() || started.elapsed() >= timeout {
                return Ok(None);
            }
            if push_timeline_preview(
                &mut session,
                &frame,
                &mut resizer,
                duration,
                step,
                limit,
                &mut previews,
            ) {
                break;
            }
        }
    }

    if cancelled() {
        return Ok(None);
    }
    Ok(Some(previews))
}

fn push_timeline_preview(
    session: &mut VideoSession,
    frame: &DecodedFrame,
    resizer: &mut Resizer,
    duration: u64,
    step: u64,
    limit: usize,
    previews: &mut Vec<TimelinePreview>,
) -> bool {
    let at = duration_to_ms_rounded(frame.pts());
    if at >= duration || previews.len() >= limit {
        return true;
    }
    if previews
        .last()
        .is_some_and(|(prev, _)| at < prev.saturating_add(step))
    {
        return false;
    }
    if let Some(small) = session.area_preview(frame, resizer, 32, 18) {
        previews.push((at, small.data));
        session.skip_until_sample(at.saturating_add(step).min(duration));
    }
    previews.len() >= limit
}

/// Decoded candidate frames + `64×36` RGB24 previews for visual 4-frame selection.
pub struct VisualCandidates {
    pub frames: Vec<RgbFrame>,
    pub previews_rgb: Vec<u8>,
}

/// Decode candidate frames from an in-memory clip strictly in `[0, length_ms)`.
pub fn decode_visual_candidates_from_bytes(
    clip: &[u8],
    length_ms: u64,
    max_frames: usize,
    timeout: Duration,
    cancelled: impl Fn() -> bool,
) -> Result<Option<VisualCandidates>, MediaError> {
    let started = Instant::now();
    if cancelled() {
        return Ok(None);
    }
    let session = VideoSession::open_memory(clip.to_vec())?;
    decode_visual_candidates_inner(
        session, 0, length_ms, max_frames, false, None, started, timeout, cancelled,
    )
}

/// Decode candidate frames directly from a source media file strictly in `[start_ms, end_ms)`
/// (zero MP4 transcoding, zero `ffmpeg`), capping cadence to `<= 12 fps` when dense and
/// downscaling kept frames to fit `854×480` (matching `VideoClipPreset::Standard`).
pub fn decode_visual_candidates_from_range(
    media: &Path,
    start_ms: u64,
    end_ms: u64,
    max_frames: usize,
    timeout: Duration,
    cancelled: impl Fn() -> bool,
) -> Result<Option<VisualCandidates>, MediaError> {
    let started = Instant::now();
    if end_ms <= start_ms || max_frames < 4 || timeout.is_zero() || cancelled() {
        return Ok(None);
    }
    let session = VideoSession::open_file(media)?;
    sample_with_fallback(
        session,
        || VideoSession::open_using(media, Registry::empty_with_native(), OutputPrefs::default()),
        || cancelled() || started.elapsed() >= timeout,
        |mut session| {
            if start_ms > 0 {
                session.seek_at_or_before(Duration::from_millis(start_ms));
            }
            decode_visual_candidates_inner(
                session,
                start_ms,
                end_ms,
                max_frames,
                true,
                Some((854, 480)),
                started,
                timeout,
                &cancelled,
            )
        },
    )
}

// A device can fail after returning valid frames, beyond the startup
// decoder's replay window. Release that session and all partial images
// before a single software retry. Both attempts share the original deadline.
fn sample_with_fallback(
    session: VideoSession,
    software: impl FnOnce() -> Result<VideoSession, MediaError>,
    stopped: impl Fn() -> bool,
    sample: impl Fn(VideoSession) -> Result<Option<VisualCandidates>, MediaError>,
) -> Result<Option<VisualCandidates>, MediaError> {
    if stopped() {
        return Ok(None);
    }
    let hardware = session.hardware;
    let result = sample(session);
    if stopped() {
        return Ok(None);
    }
    if !hardware || matches!(result, Ok(Some(_))) {
        return result;
    }
    tracing::debug!("retrying visual sample with software decoding");
    let native = software()?;
    if stopped() {
        return Ok(None);
    }
    sample(native)
}

#[allow(clippy::too_many_arguments)]
fn decode_visual_candidates_inner(
    mut session: VideoSession,
    start_ms: u64,
    end_ms: u64,
    max_frames: usize,
    pace_to_budget: bool,
    max_frame_dims: Option<(u32, u32)>,
    started: Instant,
    timeout: Duration,
    cancelled: impl Fn() -> bool,
) -> Result<Option<VisualCandidates>, MediaError> {
    if max_frames < 4 {
        return Ok(None);
    }
    let start = Duration::from_millis(start_ms);
    if pace_to_budget {
        session.decoder.discard_output_before(start);
    }
    let end = Duration::from_millis(end_ms);
    let length_ms = end_ms - start_ms;
    let mut accept_packet = packet_window(end);
    // When sampling directly from a high-fps source file (24/30/60fps), pace to <= ~12fps
    // so a 4s clip produces <= 48 frames (within MAX_FRAMES=60) while keeping 6/10/12fps intact.
    let min_gap_ms = if pace_to_budget {
        (length_ms / (max_frames.min(48) as u64)).max(75)
    } else {
        0
    };

    let mut resizer = Resizer::new();
    let mut frames: Vec<RgbFrame> = Vec::new();
    let mut previews_rgb: Vec<u8> = Vec::new();
    let mut last_offset: Option<u64> = None;
    let mut reached_end = false;
    let mut overflowed = false;

    let mut push = |session: &mut VideoSession, frame: &DecodedFrame| -> bool {
        let pts = frame.pts();
        if pts < start {
            return false;
        }
        if pts >= end {
            return true;
        }
        let abs_ms = duration_to_ms_rounded(pts);
        if abs_ms < start_ms {
            return false;
        }
        let offset_ms = abs_ms - start_ms;
        if offset_ms >= length_ms {
            return true;
        }
        if pace_to_budget {
            if last_offset.is_some_and(|prev| offset_ms < prev.saturating_add(min_gap_ms)) {
                return false;
            }
            if frames.len() >= max_frames {
                return true;
            }
        } else if frames.len() >= max_frames {
            overflowed = true;
            return true;
        }
        // Filter by PTS before touching pixels. Both resizes use the original
        // view so the selection previews do not depend on the JPEG dimensions.
        let Some(view) = session.frame_bgra(frame) else {
            return false;
        };
        let bounds = [0, 0, view.width, view.height];
        let Some(preview) = view.resize(&mut resizer, bounds, (64, 36), ResizeMode::Area) else {
            return false;
        };
        let mut rgb = if let Some((mw, mh)) = max_frame_dims {
            let Some(dims) = fit_dimensions(view.width, view.height, mw, Some(mh), true) else {
                return false;
            };
            if dims == (view.width, view.height) {
                view.into_rgb()
            } else if let Some(scaled) =
                view.resize(&mut resizer, bounds, dims, ResizeMode::Lanczos)
            {
                scaled
            } else {
                // Never retain dozens of full-resolution frames if scaling failed.
                return false;
            }
        } else {
            view.into_rgb()
        };
        rgb.pts_ms = offset_ms;
        last_offset = Some(offset_ms);
        previews_rgb.extend_from_slice(&preview.data);
        frames.push(rgb);
        if pace_to_budget {
            session.skip_until_sample(abs_ms.saturating_add(min_gap_ms).min(end_ms));
        }
        false
    };

    while !reached_end {
        if cancelled() || started.elapsed() >= timeout {
            return Ok(None);
        }
        let Some(packet) = session.next_video_packet()? else {
            break;
        };
        if !accept_packet(packet.pts) {
            break;
        }
        session.decoder.send_packet(&packet).map_err(|error| {
            MediaError::internal(Some(&format!("alhazen visual decode: {error}")))
        })?;
        while let Some(frame) = session.decoder.receive_frame().map_err(|error| {
            MediaError::internal(Some(&format!("alhazen visual receive: {error}")))
        })? {
            if cancelled() || started.elapsed() >= timeout {
                return Ok(None);
            }
            if push(&mut session, &frame) {
                reached_end = true;
                break;
            }
        }
    }

    if !reached_end {
        session.decoder.send_eof();
        while let Some(frame) = session.decoder.receive_frame().map_err(|error| {
            MediaError::internal(Some(&format!("alhazen visual flush: {error}")))
        })? {
            if cancelled() || started.elapsed() >= timeout {
                return Ok(None);
            }
            if push(&mut session, &frame) {
                break;
            }
        }
    }

    if cancelled() || started.elapsed() >= timeout || overflowed || frames.len() < 4 {
        return Ok(None);
    }

    Ok(Some(VisualCandidates {
        frames,
        previews_rgb,
    }))
}

/// Sample `64×36` RGB24 previews at 1 fps across a bounded watched span `[start, end)`
/// for `VisualSample::earlier_windows`.
pub fn sample_span_1fps_previews(
    media: &Path,
    start_ms: u64,
    end_ms: u64,
    deadline: Instant,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<(usize, [u8; 64 * 36 * 3])>, SpanSampleError> {
    if cancelled() {
        return Err(SpanSampleError::Cancelled);
    }
    if Instant::now() >= deadline {
        return Err(SpanSampleError::Timeout);
    }
    let length = end_ms
        .checked_sub(start_ms)
        .filter(|&l| l >= 1000)
        .ok_or(SpanSampleError::Decode)?;
    let count = length.div_ceil(1000) as usize;

    let mut session = VideoSession::open_file(media).map_err(|_| SpanSampleError::Decode)?;
    let start = Duration::from_millis(start_ms);
    let end = Duration::from_millis(end_ms);
    let mut accept_packet = packet_window(end);
    if start_ms > 0 {
        session.seek_at_or_before(start);
    }

    let mut resizer = Resizer::new();
    let mut out: Vec<(usize, [u8; 64 * 36 * 3])> = Vec::with_capacity(count);
    let mut next_bucket = 0usize;
    let mut reached_end = false;

    session.decoder.discard_output_before(start);
    let mut handle = |session: &mut VideoSession, frame: &DecodedFrame| -> bool {
        let pts = frame.pts();
        if pts < start {
            return false;
        }
        if pts >= end {
            return true;
        }
        let abs_ms = duration_to_ms_rounded(pts);
        if abs_ms < start_ms {
            return false;
        }
        if abs_ms >= end_ms {
            return true;
        }
        let bucket = ((abs_ms - start_ms) / 1000) as usize;
        if bucket < next_bucket {
            return false;
        }
        if bucket >= count {
            return true;
        }
        if let Some(small) = session.area_preview(frame, &mut resizer, 64, 36) {
            if let Ok(arr) = <[u8; 64 * 36 * 3]>::try_from(small.data.as_slice()) {
                out.push((bucket, arr));
                next_bucket = bucket + 1;
                if next_bucket < count {
                    session.skip_until_sample(start_ms + next_bucket as u64 * 1000);
                }
            }
        }
        next_bucket >= count
    };

    while !reached_end {
        if cancelled() {
            return Err(SpanSampleError::Cancelled);
        }
        if Instant::now() >= deadline {
            return Err(SpanSampleError::Timeout);
        }
        let Some(packet) = session
            .next_video_packet()
            .map_err(|_| SpanSampleError::Decode)?
        else {
            break;
        };
        if !accept_packet(packet.pts) {
            break;
        }
        session
            .decoder
            .send_packet(&packet)
            .map_err(|_| SpanSampleError::Decode)?;
        while let Some(frame) = session
            .decoder
            .receive_frame()
            .map_err(|_| SpanSampleError::Decode)?
        {
            if handle(&mut session, &frame) {
                reached_end = true;
                break;
            }
        }
    }

    if !reached_end {
        session.decoder.send_eof();
        while let Some(frame) = session
            .decoder
            .receive_frame()
            .map_err(|_| SpanSampleError::Decode)?
        {
            if cancelled() {
                return Err(SpanSampleError::Cancelled);
            }
            if Instant::now() >= deadline {
                return Err(SpanSampleError::Timeout);
            }
            if handle(&mut session, &frame) {
                break;
            }
        }
    }

    if cancelled() {
        return Err(SpanSampleError::Cancelled);
    }
    if out.is_empty() {
        return Err(SpanSampleError::Decode);
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpanSampleError {
    Cancelled,
    Timeout,
    Decode,
}

#[cfg(test)]
mod tests {
    use super::*;
    use demux::Codec;

    #[test]
    fn packet_window_allows_reordered_references_but_bounds_lookahead() {
        let mut accept = packet_window(Duration::from_millis(600));
        // 2 fps AVC, packet order differs from presentation order.
        for ms in [0, 1500, 500, 1000] {
            assert!(accept(Duration::from_millis(ms)));
        }
        for _ in 1..16 {
            assert!(accept(Duration::from_secs(2)));
        }
        assert!(!accept(Duration::from_secs(2)));
    }

    #[test]
    fn still_pixels_match_crop_then_lanczos_in_rgb() {
        let mut resizer = Resizer::new();
        for (width, height) in [(1, 1), (13, 7), (193, 119), (640, 360)] {
            // Include non-opaque padding, odd dimensions and high-contrast edges.
            let mut bgra = Vec::new();
            let mut rgb = Vec::new();
            for y in 0..height {
                for x in 0..width {
                    let r = (x * 97 + y * 13) as u8;
                    let g = (y * 53) as u8;
                    let b = if x % 2 == 0 { 255 } else { 0 };
                    bgra.extend([b, g, r, x as u8]);
                    rgb.extend([r, g, b]);
                }
            }
            let src = RgbFrame {
                pts_ms: 317,
                width,
                height,
                data: rgb,
            };
            for (dw, dh) in [(32, 18), (64, 36)] {
                let expected =
                    resize_rgb_exact(&mut resizer, &src, dw, dh, ResizeMode::Area).unwrap();
                let actual = BgraFrame {
                    pts_ms: 317,
                    width,
                    height,
                    data: &bgra,
                }
                .resize(
                    &mut resizer,
                    [0, 0, width, height],
                    (dw, dh),
                    ResizeMode::Area,
                )
                .unwrap();
                assert_eq!(actual.data, expected.data);
            }
            for crop in [
                None,
                Some([0.11, 0.33, 0.79, 0.45]),
                Some([0.95, 0.91, 0.05, 0.09]),
            ] {
                let reference = match crop {
                    None => src.clone(),
                    Some(rect) => crop_rgb_normalized(&src, rect).unwrap(),
                };
                for limit in [None, Some(1), Some(9), Some(77), Some(1280)] {
                    let expected = downscale_rgb_fit(
                        &mut resizer,
                        &reference,
                        limit.unwrap_or(width),
                        None,
                        false,
                        ResizeMode::Lanczos,
                    )
                    .unwrap();
                    let actual = BgraFrame {
                        pts_ms: 317,
                        width,
                        height,
                        data: &bgra,
                    }
                    .still(&mut resizer, limit, crop)
                    .unwrap();
                    assert_eq!(
                        (actual.width, actual.height, actual.pts_ms),
                        (expected.width, expected.height, expected.pts_ms)
                    );
                    assert!(
                        actual.data == expected.data,
                        "{width}x{height}, {crop:?}, {limit:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn prefer_native_only_for_known_small_vp9_dimensions() {
        let mut stream = StreamInfo::new(1, StreamKind::Video, Codec::Vp9);
        for (width, height) in [(64, 48), (127, 256), (256, 127)] {
            stream.width = width;
            stream.height = height;
            assert_eq!(decoder_order(&stream), Some(["native"].as_slice()));
        }
        for (width, height) in [(0, 0), (0, 96), (128, 128), (1920, 1080)] {
            stream.width = width;
            stream.height = height;
            assert_eq!(decoder_order(&stream), None);
        }
        stream.width = 64;
        stream.height = 48;
        for codec in [Codec::H264, Codec::Av1, Codec::Hevc] {
            stream.codec = codec;
            assert_eq!(decoder_order(&stream), None);
        }
    }
}
