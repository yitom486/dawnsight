//! Run the window's upload and draw paths without a window. The noop backend
//! validates commands only. Pixel assertions require the explicit Vulkan test.
use super::*;
use alhazen_core::audio::AudioOutputConfig;
use alhazen_core::backend::Registry;
use alhazen_core::{FrameFormat, Player, PlayerConfig, Source};
use std::path::{Path, PathBuf};
use std::time::Instant;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
const TIMEOUT: Duration = Duration::from_secs(10);

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .map(|dir| dir.join("crates/dawnsight-player/tests/fixtures/seek.webm"))
        .find(|path| path.is_file())
        .expect("missing VP9 fixture")
}

fn first_frame(path: PathBuf, registry: Registry, backend: &'static str) -> VideoFrame {
    let config = PlayerConfig {
        registry: Some(Arc::new(registry)),
        backend_order: Some(vec![backend]),
        autoplay: false,
        auto_fallback: false,
        audio_output: AudioOutputConfig::Disabled,
        frame_formats: vec![
            if backend == "nvdec" {
                FrameFormat::Native
            } else {
                FrameFormat::DmaBuf
            },
            FrameFormat::Yuv10,
            FrameFormat::Yuv,
            FrameFormat::Bgra,
        ],
        ..PlayerConfig::default()
    };
    let player = Player::open(Source::File(path), config).unwrap();
    let start = Instant::now();
    loop {
        if let Some(frame) = player.current_frame() {
            assert_eq!(player.stats().video_backend, Some(backend));
            return frame;
        }
        let state = player.state();
        assert!(
            !state.is_error() && start.elapsed() < TIMEOUT,
            "waiting for {backend}: {state:?}"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

fn target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("video-readback"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

// Copy rows independently of the texture pitch, including targets whose
// visible width does not align to wgpu's 256-byte copy requirement.
fn readback(video: &VideoRenderer, width: u32, height: u32) -> Vec<u8> {
    readback_ass(video, width, height, None)
}

fn readback_ass(
    video: &VideoRenderer,
    width: u32,
    height: u32,
    overlay: Option<&ass::Overlay>,
) -> Vec<u8> {
    let device = &video.device;
    let target = target(device, width, height, FORMAT);
    let view = target.create_view(&Default::default());
    assert!(video.draw_to(&view));
    if let Some(overlay) = overlay {
        assert!(overlay.draw(video, &view));
    }
    let stride = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("video-staging"),
        size: u64::from(stride) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: None,
            },
        },
        target.size(),
    );
    let submission = video
        .queue
        .submit([encoder.finish()])
        .expect("readback submission failed");
    let (tx, rx) = mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(TIMEOUT),
        })
        .unwrap();
    rx.recv_timeout(TIMEOUT).unwrap().unwrap();
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    {
        let bytes = buffer.slice(..).get_mapped_range().unwrap();
        for row in bytes.chunks_exact(stride as usize) {
            pixels.extend_from_slice(&row[..width as usize * 4]);
        }
    }
    buffer.unmap();
    assert_eq!(pixels.len(), width as usize * height as usize * 4);
    pixels
}

fn noop_renderer() -> VideoRenderer {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor {
        required_limits: wgpu::Limits::downlevel_webgl2_defaults(),
        ..Default::default()
    });
    VideoRenderer::new(device, queue, FORMAT, dmabuf::Capabilities::default())
}

#[test]
fn native_decode_upload_resize_and_clear_without_a_driver() {
    let frame = first_frame(fixture(), Registry::empty_with_native(), "native");
    assert_eq!((frame.size(), frame.pts()), ((64, 48), Duration::ZERO));
    let VideoFrame::Yuv(source) = &frame else {
        panic!("expected planar YUV");
    };
    let lease = Arc::downgrade(source);
    let mut video = noop_renderer();
    assert!(video.update(Some(frame.clone())));
    assert_eq!(readback(&video, 64, 48).len(), 64 * 48 * 4);
    assert!(!video.update(Some(frame)));
    assert_eq!(readback(&video, 85, 51).len(), 85 * 51 * 4);
    let replacement = first_frame(fixture(), Registry::empty_with_native(), "native");
    let VideoFrame::Yuv(next) = &replacement else {
        panic!("expected planar YUV");
    };
    let next_lease = Arc::downgrade(next);
    assert!(video.update(Some(replacement)));
    assert!(lease.upgrade().is_none());
    assert!(video.update(None));
    assert!(next_lease.upgrade().is_none());
    assert!(!video.update(None));
    assert_eq!(readback(&video, 17, 15).len(), 17 * 15 * 4);
}

#[test]
fn replacing_a_paused_frame_at_the_same_timestamp_requires_an_upload() {
    let frame = |value| VideoFrame::Bgra {
        width: 2,
        height: 2,
        bgra: vec![value; 16].into(),
        pts: Duration::ZERO,
    };
    let first = frame(20);
    let mut video = noop_renderer();
    assert!(video.update(Some(first.clone())));
    assert!(!video.update(Some(first)));
    assert!(video.update(Some(frame(30))));
    assert_eq!(readback(&video, 2, 2).len(), 16);
}

#[test]
fn rejected_draw_can_retry_the_same_paused_frame() {
    let mut video = noop_renderer();
    let frame = VideoFrame::Bgra {
        width: 2,
        height: 2,
        bgra: vec![255; 16].into(),
        pts: Duration::ZERO,
    };
    assert!(video.update(Some(frame.clone())));
    // A pipeline for BGRA cannot draw to an RGBA target.
    let incompatible = target(&video.device, 2, 2, wgpu::TextureFormat::Rgba8Unorm);
    let errors = video.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let drawn = video.draw_to(&incompatible.create_view(&Default::default()));
    assert!(pollster::block_on(errors.pop()).is_some());
    assert!(!drawn);
    assert!(!video.update(Some(frame)));
    assert_eq!(readback(&video, 2, 2).len(), 16);
}

// An empty, flat or monochrome image cannot catch broken chroma addressing.
// Reject it even when *both* paths produced exactly the same bytes.
fn max_color_error(reference: &[u8], actual: &[u8]) -> Option<u8> {
    if reference.len() != actual.len() || !reference.len().is_multiple_of(4) {
        return None;
    }
    let first = reference.get(..4)?;
    let (mut varied, mut colored, mut error) = (false, false, 0);
    for (a, b) in reference
        .as_chunks::<4>()
        .0
        .iter()
        .zip(actual.as_chunks::<4>().0)
    {
        if a[3] != 255 || b[3] != 255 {
            return None;
        }
        varied |= a[..3] != first[..3];
        colored |= a[0].abs_diff(a[1]).max(a[1].abs_diff(a[2])) > 16;
        for channel in 0..3 {
            error = error.max(a[channel].abs_diff(b[channel]));
        }
    }
    (varied && colored).then_some(error)
}

#[test]
fn pixel_comparison_rejects_empty_output_and_catches_channel_errors() {
    let VideoFrame::Yuv(frame) = first_frame(fixture(), Registry::empty_with_native(), "native")
    else {
        panic!("expected planar YUV");
    };
    let mut reference = Vec::new();
    alhazen_core::convert::frame_to_bgra(&frame, &mut reference).unwrap();
    assert_eq!(max_color_error(&reference, &reference), Some(0));
    let black = [0, 0, 0, 255].repeat(reference.len() / 4);
    assert_eq!(max_color_error(&black, &black), None);
    assert_eq!(max_color_error(&reference, &reference[4..]), None);
    let mut changed = reference.clone();
    changed[0] ^= 128;
    assert_eq!(max_color_error(&reference, &changed), Some(128));
}

// Explicit hardware gate. Use an SDR clip with a colorful first picture on a
// VA-API device that can export a single linear NV12 or P010 object. Any
// missing capability or silent software fallback must fail this test.
#[test]
#[ignore = "requires VA-API export and a compatible Vulkan DMA-BUF importer"]
fn vulkan_dmabuf_matches_same_frame_texture_upload() {
    use alhazen_core::dmabuf::{fourcc, DmaBufImporter};
    use alhazen_core::vaapi::VaapiBackend;

    let mut video = hardware_renderer();
    assert!(
        video.direct.as_ref().unwrap().caps.dma,
        "Vulkan DMA-BUF import unavailable"
    );
    let import = video.direct.as_ref().expect("DMA-BUF pipeline").importer();
    let mut registry = Registry::empty_with_native();
    registry.register(Arc::new(VaapiBackend::new(true)));
    let (tx, rx) = mpsc::sync_channel(1);
    // Keep the real import alive and tell the decoder to copy this very
    // surface as well. Neither a second decode nor a seek is involved.
    registry.set_dmabuf_importer(DmaBufImporter::new(move |candidate| {
        let prepared = import.prepare(candidate.clone());
        if prepared.is_none() {
            eprintln!("Vulkan rejected {candidate:?}");
        }
        let _ = tx.try_send(prepared);
        None::<()>
    }));
    let path = std::env::var_os("DAWNSIGHT_DMABUF_FIXTURE")
        .map(PathBuf::from)
        .unwrap_or_else(fixture);
    let fallback = first_frame(path, registry, "vaapi");
    let shared = rx
        .try_recv()
        .expect("decoder did not export a DMA-BUF")
        .expect("DMA-BUF import failed");
    let VideoFrame::Yuv(planes) = &fallback else {
        panic!("expected same-frame YUV fallback");
    };
    assert_eq!(shared.pts(), planes.pts);
    assert_eq!((shared.width(), shared.height()), fallback.size());
    assert_eq!(*shared.color(), planes.color);
    // Linear filtering rounds on the texture path. P010 also loses two
    // low bits per sample when converted to 8-bit textures.
    let tolerance = match (shared.drm_format(), planes.bit_depth) {
        (fourcc::NV12, 8) => 3,
        (fourcc::P010, 10) => 6,
        _ => panic!("unexpected plane depth or format: {shared:?}"),
    };
    compare_pixels(&mut video, VideoFrame::DmaBuf(shared), fallback, tolerance);
}

fn hardware_renderer() -> VideoRenderer {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))
    .expect("Vulkan adapter");
    let info = adapter.get_info();
    assert_ne!(
        info.device_type,
        wgpu::DeviceType::Cpu,
        "software adapter: {}",
        info.name
    );
    eprintln!("Vulkan adapter: {}", info.name);
    let (device, queue, caps) = dmabuf::open(&adapter, &video_device_descriptor(&adapter))
        .expect("Vulkan sharing unavailable or disabled");
    VideoRenderer::new(device, queue, FORMAT, caps)
}

fn compare_pixels(
    video: &mut VideoRenderer,
    direct: VideoFrame,
    fallback: VideoFrame,
    tolerance: u8,
) -> u8 {
    let (width, height) = fallback.size();
    assert!(video.update(Some(direct.clone())));
    let pixels = readback(video, width, height);
    assert!(!video.update(Some(direct.clone())));
    assert!(
        pixels == readback(video, width, height),
        "paused redraw changed pixels"
    );
    assert!(video.update(Some(fallback)));
    assert!(matches!(
        video.current.as_ref().map(|active| &active.frame),
        Some(VideoFrame::Yuv(_))
    ));
    let reference = readback(video, width, height);
    let error =
        max_color_error(&reference, &pixels).expect("expected nonempty, opaque color pattern");
    assert!(
        error <= tolerance,
        "worst channel error {error} exceeds {tolerance}"
    );
    assert!(video.update(Some(direct)));
    assert!(
        pixels == readback(video, width, height),
        "switching back changed pixels"
    );
    assert!(video.update(None));
    assert!(readback(video, width, height)
        .as_chunks::<4>()
        .0
        .iter()
        .all(|p| *p == [0, 0, 0, 255]));
    error
}

fn nvdec_fixture() -> PathBuf {
    // The small 64 x 48 software fixture cannot create a decoder on some GPUs.
    std::env::var_os("DAWNSIGHT_DMABUF_FIXTURE")
        .map(PathBuf::from)
        .expect("set DAWNSIGHT_DMABUF_FIXTURE to a supported sample for this test")
}

fn nvdec_input() -> (
    Box<dyn alhazen_core::demux::Demuxer>,
    alhazen_core::demux::StreamInfo,
) {
    use alhazen_core::demux::{probe, StreamKind};
    let source = Source::File(nvdec_fixture());
    let mut input = source.open().unwrap();
    let format = probe(input.as_mut()).unwrap().unwrap();
    let demux = Registry::empty_with_native()
        .open_demuxer(&source, format, input, None)
        .unwrap();
    let stream = demux
        .streams()
        .iter()
        .find(|s| s.kind == StreamKind::Video)
        .unwrap()
        .clone();
    (demux, stream)
}

#[test]
#[ignore = "requires NVDEC and Vulkan on one GPU, plus DAWNSIGHT_DMABUF_FIXTURE"]
fn nvdec_registry_keeps_frames_alive_and_falls_back_after_renderer_drop() {
    let mut video = hardware_renderer();
    let mut registry = Registry::empty_with_native();
    registry.register(Arc::new(alhazen_core::nvdec::NvdecBackend::new(true)));
    registry.set_nvdec_output(
        video
            .direct
            .as_ref()
            .and_then(dmabuf::Direct::nvdec_output)
            .unwrap(),
    );
    let direct = first_frame(nvdec_fixture(), registry.clone(), "nvdec");
    assert!(matches!(direct, VideoFrame::Native(_)));
    let (w, h) = direct.size();
    assert!(video.update(Some(direct)));
    let pixels = readback(&video, w, h);
    assert_eq!(max_color_error(&pixels, &pixels), Some(0));
    drop(video);
    let fallback = first_frame(nvdec_fixture(), registry, "nvdec");
    assert!(matches!(fallback, VideoFrame::Yuv(_)));
}

// Compare two independent NVDEC sessions fed the same packets. No CPU decoding or
// silent fallback may satisfy the shared-video assertions.
#[test]
#[ignore = "requires NVIDIA NVDEC and Vulkan on the same GPU, colorful SDR fixture"]
fn nvdec_vulkan_matches_texture_upload() {
    use alhazen_core::decode::{DecodedFrame, VideoDecoder};
    use alhazen_core::nvdec::NvdecVideoDecoder;
    use alhazen_core::OutputPrefs;
    let mut video = hardware_renderer();
    let output = video
        .direct
        .as_ref()
        .and_then(dmabuf::Direct::nvdec_output)
        .expect("NVDEC interop disabled or unavailable");
    let (mut demux, stream) = nvdec_input();
    let prefs = OutputPrefs {
        ten_bit: true,
        ..Default::default()
    };
    let mut fallback = NvdecVideoDecoder::new(&stream, prefs).unwrap();
    let mut shared = NvdecVideoDecoder::new(
        &stream,
        OutputPrefs {
            native: true,
            ..prefs
        },
    )
    .unwrap();
    shared.set_nvdec_output(output);
    let mut count = 0;
    let mut worst = 0;
    loop {
        let packet = demux.next_packet().unwrap();
        if let Some(p) = &packet {
            if p.stream != stream.id {
                continue;
            }
            shared.send_packet(p).unwrap();
            fallback.send_packet(p).unwrap();
        } else {
            shared.send_eof();
            fallback.send_eof();
        }
        while let Some(frame) = shared.receive_frame().unwrap() {
            let DecodedFrame::Native(native) = frame else {
                panic!("NVDEC interop fallback at picture {count}");
            };
            let Some(DecodedFrame::Yuv(planes)) = fallback.receive_frame().unwrap() else {
                panic!("missing reference frame");
            };
            let direct = VideoFrame::Native(native);
            let (picture, color) = dmabuf::Picture::from_frame(&direct).unwrap();
            assert_eq!(direct.pts(), planes.pts);
            assert_eq!(direct.size(), (planes.width, planes.height));
            assert_eq!(color, planes.color);
            let tolerance = match (picture.layout.mode, planes.bit_depth) {
                (3, 8) => 3,
                (4, 10) => 6,
                _ => panic!("unexpected plane format"),
            };
            worst = worst.max(compare_pixels(
                &mut video,
                direct,
                VideoFrame::Yuv(Arc::new(planes)),
                tolerance,
            ));
            count += 1;
        }
        assert!(fallback.receive_frame().unwrap().is_none());
        if packet.is_none() {
            break;
        }
    }
    assert!(count > 0);
    eprintln!("NVDEC shared pictures {count}, worst channel error {worst}");
}

#[test]
#[ignore = "requires NVIDIA NVDEC and Vulkan on the same GPU, 12+ SDR pictures"]
fn nvdec_pool_exhaustion_recovers_after_skipped_picture() {
    use alhazen_core::decode::{DecodedFrame, VideoDecoder};
    use alhazen_core::nvdec::NvdecVideoDecoder;
    use alhazen_core::OutputPrefs;
    let video = hardware_renderer();
    let output = video
        .direct
        .as_ref()
        .and_then(dmabuf::Direct::nvdec_output)
        .unwrap();
    let (mut demux, stream) = nvdec_input();
    let mut decoder = NvdecVideoDecoder::new(
        &stream,
        OutputPrefs {
            native: true,
            ..Default::default()
        },
    )
    .unwrap();
    decoder.set_nvdec_output(output);
    let mut held = Vec::new();
    let mut exhausted = false;
    while let Some(packet) = demux.next_packet().unwrap() {
        if packet.stream != stream.id {
            continue;
        }
        decoder.send_packet(&packet).unwrap();
        while let Some(frame) = decoder.receive_frame().unwrap() {
            match frame {
                DecodedFrame::Native(_) if exhausted => return,
                DecodedFrame::Native(frame) => held.push(frame),
                DecodedFrame::Yuv(_) if !exhausted => {
                    assert_eq!(held.len(), 10);
                    held.pop();
                    exhausted = true;
                }
                _ => panic!("unexpected fallback or stalled pool"),
            }
        }
    }
    panic!("did not see pool exhaustion and recovery");
}

#[test]
#[ignore = "requires NVDEC and Vulkan on one GPU, plus DAWNSIGHT_DMABUF_FIXTURE with PQ or HLG"]
fn nvdec_hdr_keeps_ten_bit_texture_fallback() {
    let mut video = hardware_renderer();
    let mut registry = Registry::empty_with_native();
    registry.register(Arc::new(alhazen_core::nvdec::NvdecBackend::new(true)));
    registry.set_nvdec_output(
        video
            .direct
            .as_ref()
            .and_then(dmabuf::Direct::nvdec_output)
            .unwrap(),
    );
    let frame = first_frame(nvdec_fixture(), registry, "nvdec");
    let VideoFrame::Yuv(planes) = &frame else {
        panic!("expected HDR texture upload");
    };
    assert!(planes.color.transfer.is_hdr());
    assert_eq!(planes.bit_depth, 10);
    let (w, h) = frame.size();
    assert!(video.update(Some(frame)));
    let pixels = readback(&video, w, h);
    assert_eq!(max_color_error(&pixels, &pixels), Some(0));
}

#[test]
#[ignore = "requires NVDEC, Vulkan and a >= 6s 24fps DAWNSIGHT_DMABUF_FIXTURE"]
fn presented_history_uses_actual_player_frames_and_invalidates_on_seek() {
    use dawnsight_player::PlayerService;
    use std::sync::atomic::AtomicBool;
    let mut video = hardware_renderer();
    let (wake, requests) = mpsc::channel();
    let (reader, mut recorder) =
        history::connect(wake, FORMAT, wgpu::DeviceType::DiscreteGpu, true).unwrap();
    let mut player = PlayerService::new();
    let source = player.attach_headless_alhazen_backend().unwrap();
    player.track_presented_frames(Some(source.clone()));
    source.set_gpu_outputs(
        None,
        Some(
            video
                .direct
                .as_ref()
                .and_then(dmabuf::Direct::nvdec_output)
                .unwrap(),
        ),
    );
    player
        .open(nvdec_fixture().to_string_lossy().into_owned())
        .unwrap();
    let output = target(&video.device, 1280, 720, FORMAT).create_view(&Default::default());
    let started = Instant::now();
    let mut count = 0;
    loop {
        assert!(started.elapsed() < TIMEOUT);
        player.poll_tick();
        let epoch = source.visual_epoch();
        recorder.tick(&video, epoch.as_ref());
        if video.update(source.current_frame()) {
            let frame = &video.current.as_ref().unwrap().frame;
            assert!(matches!(frame, VideoFrame::Native(_)));
            assert!(video.draw_to(&output));
            if let Some(epoch) = epoch {
                recorder.presented(&video, &epoch);
            }
            count += 1;
            if frame.pts() >= Duration::from_millis(5200) {
                break;
            }
        }
        thread::sleep(Duration::from_millis(4));
    }
    player.pause().unwrap();
    let epoch = player.visual_epoch().unwrap();
    let cancel = AtomicBool::new(false);
    let read = |recorder: &mut history::Recorder, video: &VideoRenderer, from: u64, len: u64| {
        thread::scope(|scope| {
            let work = scope.spawn(|| {
                let start = Instant::now();
                let sample = reader.sample(&epoch, from, from + len, &cancel);
                (sample, start.elapsed())
            });
            while !work.is_finished() {
                // Same wake-up and idle cadence as a visible, paused window.
                let timeout = recorder.poll_interval(Duration::from_millis(20));
                let _ = requests.recv_timeout(timeout);
                recorder.tick(video, Some(&epoch));
            }
            work.join().unwrap()
        })
    };
    let (sample, elapsed) = read(&mut recorder, &video, 1000, 4000);
    let sample = sample.unwrap_or_else(|| panic!("history miss after {count} frames, {elapsed:?}"));
    let offsets = sample.frames.each_ref().map(|f| f.offset_ms);
    eprintln!("rendered {count} frames; offsets {offsets:?}, read and JPEG {elapsed:?}");
    assert!(offsets[0] <= 100 && offsets[3] >= 3900 && offsets[3] < 4000);
    assert!(offsets.windows(2).all(|t| t[0] < t[1]));
    assert!(sample
        .frames
        .iter()
        .all(|f| f.jpeg.starts_with(&[255, 216])));
    // A watch record almost 750 ms behind the last presented frame still fits.
    assert!(read(&mut recorder, &video, 460, 4000).0.is_some());
    let normal = Duration::from_millis(20);
    assert_eq!(recorder.poll_interval(normal), normal);

    // Cancel while the request is queued. A late wake must not initiate a read.
    thread::scope(|scope| {
        let work = scope.spawn(|| reader.sample(&epoch, 1000, 5000, &cancel));
        assert!(matches!(
            requests.recv_timeout(TIMEOUT),
            Ok(PresenterCmd::PollHistory)
        ));
        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(work.join().unwrap().is_none());
    });
    recorder.tick(&video, Some(&epoch));
    assert_eq!(recorder.poll_interval(normal), normal);
    cancel.store(false, std::sync::atomic::Ordering::Relaxed);

    // Simulate a decoder resizing its output in the same media generation.
    // A cross-size interval must miss and a fresh one must recover.
    for i in 0..12 {
        let pts = Duration::from_millis(5300 + i * 100);
        assert!(video.update(Some(VideoFrame::Bgra {
            width: 66,
            height: 36,
            bgra: vec![i as u8; 66 * 36 * 4].into(),
            pts,
        })));
        recorder.presented(&video, &epoch);
        video
            .device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(TIMEOUT),
            })
            .unwrap();
        recorder.tick(&video, Some(&epoch));
    }
    assert!(read(&mut recorder, &video, 4800, 1400).0.is_none());
    assert!(read(&mut recorder, &video, 5300, 1100).0.is_some());
    player.seek(500).unwrap();
    assert!(player.visual_epoch().is_none());
    recorder.tick(&video, source.visual_epoch().as_ref());
    assert!(reader.sample(&epoch, 1000, 5000, &cancel).is_none());
    assert!(reader.sample(&epoch, 5300, 6400, &cancel).is_none());
}

#[test]
#[ignore = "requires a Vulkan software implementation such as lavapipe"]
fn software_adapter_presents_native_yuv_without_enabling_history() {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let opened = PresentationDevice::open(&instance, None, true).unwrap();
    let info = opened.adapter.get_info();
    eprintln!("software renderer: {}", info.name);
    assert_eq!(info.device_type, wgpu::DeviceType::Cpu);
    assert!(!opened.sharing.dma && !opened.sharing.native);
    assert!(history::connect(mpsc::channel().0, FORMAT, info.device_type, true).is_none());
    let mut video = VideoRenderer::new(opened.device, opened.queue, FORMAT, opened.sharing);
    let frame = first_frame(fixture(), Registry::empty_with_native(), "native");
    assert!(video.update(Some(frame)));
    let image = readback(&video, 64, 48);
    assert_eq!(max_color_error(&image, &image), Some(0));
}

fn ass_crop() -> Arc<dawnsight_player::alhazen_backend::AssBitmap> {
    Arc::new(dawnsight_player::alhazen_backend::AssBitmap {
        canvas: (64, 48),
        origin: (8, 4),
        size: (4, 2),
        rgba: [128, 0, 0, 128].repeat(8),
    })
}

#[test]
fn ass_overlay_uploads_once_and_clears_without_a_new_video_frame() {
    let mut video = noop_renderer();
    let frame = first_frame(fixture(), Registry::empty_with_native(), "native");
    assert!(video.update(Some(frame)));
    let mut overlay = ass::Overlay::default();
    let image = ass_crop();
    assert!(overlay.update(&video, Some(image.clone()), FORMAT));
    assert!(!overlay.update(&video, Some(image), FORMAT));
    let out = target(&video.device, 128, 96, FORMAT);
    assert!(overlay.draw(&video, &out.create_view(&Default::default())));
    assert!(overlay.update(&video, None, FORMAT));
    assert!(!overlay.update(&video, None, FORMAT));
    let mut srgb = ass::Overlay::default();
    let f = wgpu::TextureFormat::Bgra8UnormSrgb;
    assert!(srgb.update(&video, Some(ass_crop()), f));
    let out = target(&video.device, 128, 96, f);
    assert!(srgb.draw(&video, &out.create_view(&Default::default())));
}

#[test]
#[ignore = "requires Vulkan software rendering (lavapipe)"]
fn software_ass_crop_respects_viewport_bars_alpha_and_clean_history() {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let opened = PresentationDevice::open(&instance, None, true).unwrap();
    let mut video = VideoRenderer::new(opened.device, opened.queue, FORMAT, opened.sharing);
    let frame = first_frame(fixture(), Registry::empty_with_native(), "native");
    assert!(video.update(Some(frame)));
    video.viewport = Some(Viewport {
        x: 4,
        y: 6,
        width: 80,
        height: 48,
    });
    let mut overlay = ass::Overlay::default();
    assert!(overlay.update(&video, Some(ass_crop()), FORMAT));
    let clean = readback(&video, 100, 64);
    let displayed = readback_ass(&video, 100, 64, Some(&overlay));
    for (i, (original, pixel)) in clean
        .as_chunks::<4>()
        .0
        .iter()
        .zip(displayed.as_chunks::<4>().0.iter())
        .enumerate()
    {
        let (x, y) = (i % 100, i / 100);
        if (20..24).contains(&x) && (10..12).contains(&y) {
            for c in 0..3 {
                let expected = if c == 2 { 128 } else { 0 } + original[c] as u32 * 127 / 255;
                assert!(
                    expected.abs_diff(pixel[c] as u32) <= 1,
                    "at {x},{y} {pixel:?}"
                );
            }
        } else {
            assert_eq!(original, pixel, "at {x},{y}")
        }
    }
    assert_eq!(clean, readback(&video, 100, 64));
    assert!(overlay.update(&video, None, FORMAT));
    assert_eq!(clean, readback_ass(&video, 100, 64, Some(&overlay)));
}
