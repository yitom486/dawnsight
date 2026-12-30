//! Cross-platform `wgpu` GPU video presenter thread for `AlhazenFrameSource`.
//!
//! Renders `VideoFrame::Yuv` (GPU planar YUV->RGB conversion) and
//! `VideoFrame::Bgra` with exact aspect-ratio letterboxing into the native
//! underlay surface without blocking the Tauri UI thread or `PlayerService`.

#[path = "ass.rs"]
mod ass;
#[cfg(target_os = "linux")]
#[path = "dmabuf.rs"]
mod dmabuf;
#[path = "history/mod.rs"]
pub(crate) mod history;
#[cfg(all(test, target_os = "linux"))]
#[path = "readback.rs"]
mod readback;
#[cfg(target_os = "linux")]
#[path = "upload.rs"]
mod upload;

use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use alhazen_core::color::ColorMatrix;
use alhazen_core::decode::{PixelLayout, YuvFrame};
use alhazen_core::VideoFrame;
use bytemuck::{Pod, Zeroable};
use dawnsight_player::AlhazenFrameSource;
use raw_window_handle::{RawDisplayHandle, RawWindowHandle};

use super::viewport::Viewport;
use crate::player::error::{PlayerError, PlayerErrorCode};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct VideoUniforms {
    scale: [f32; 2],
    mode: u32,
    matrix: u32,
    full_range: u32,
    srgb_output: u32,
    _pad: [u32; 2],
    size: [u32; 2],
    offsets: [u32; 2],
    pitches: [u32; 2],
    _reserved: [u32; 2],
}

#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct SurfaceBounds {
    pub client: (u32, u32),
    pub viewport: Option<Viewport>,
}

#[cfg(not(windows))]
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct SurfaceBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
}

enum PresenterCmd {
    SetBounds(SurfaceBounds),
    PollHistory,
    Shutdown,
}

/// Platform hook invoked on the presenter thread right before configuring /
/// presenting or hiding the surface (e.g. Wayland subsurface position + detach).
pub(super) trait SurfaceHook: Send + 'static {
    fn on_bounds(&mut self, bounds: SurfaceBounds);
    fn on_hide(&mut self);
}

pub(super) struct NoopHook;
impl SurfaceHook for NoopHook {
    fn on_bounds(&mut self, _bounds: SurfaceBounds) {}
    fn on_hide(&mut self) {}
}

pub(super) struct GpuPresenter {
    pub(super) history: Option<history::Reader>,
    tx: mpsc::Sender<PresenterCmd>,
    thread: Option<JoinHandle<()>>,
    // Drop runs after shutdown has joined the renderer and released its Metal surface.
    #[cfg(target_os = "macos")]
    view: super::macos::VideoView,
}

struct RawSurfaceHandles {
    display: RawDisplayHandle,
    window: RawWindowHandle,
}

// SAFETY: Raw handles are created on the UI thread, transferred once to the
// dedicated GPU presenter thread, and destroyed before the parent window closes.
#[cfg(not(target_os = "macos"))]
unsafe impl Send for RawSurfaceHandles {}

impl GpuPresenter {
    pub(super) fn spawn(
        display: RawDisplayHandle,
        window: RawWindowHandle,
        frame_source: AlhazenFrameSource,
        hook: Box<dyn SurfaceHook>,
        #[cfg(target_os = "macos")] view: super::macos::VideoView,
    ) -> Result<Self, PlayerError> {
        let (tx, rx) = mpsc::channel();
        let wake = tx.clone();
        let (init_tx, init_rx) = mpsc::channel::<Result<Option<history::Reader>, String>>();
        let handles = RawSurfaceHandles { display, window };
        // Metal resolves NSView to a CAMetalLayer in create_surface_unsafe.
        // AppKit requires the setup thread for that access. Only the resulting
        // GPU state crosses threads, never the AppKit handles.
        #[cfg(target_os = "macos")]
        let initialized = GpuState::init(handles, hook);

        let thread = thread::Builder::new()
            .name("dawnsight-gpu-presenter".into())
            .spawn(move || {
                #[cfg(not(target_os = "macos"))]
                let initialized = GpuState::init(handles, hook);
                let mut state = match initialized {
                    Ok(state) => {
                        #[cfg(target_os = "linux")]
                        {
                            let direct = state.video.direct.as_ref();
                            frame_source.set_gpu_outputs(
                                direct.filter(|d| d.caps.dma).map(dmabuf::Direct::importer),
                                direct.and_then(dmabuf::Direct::nvdec_output),
                            );
                        }
                        state
                    }
                    Err(err) => {
                        let _ = init_tx.send(Err(err));
                        return;
                    }
                };
                let (reader, recorder) = history::connect(
                    wake,
                    state.config.format,
                    state.device_type,
                    std::env::var("DAWNSIGHT_VISUAL_CACHE").as_deref() == Ok("1"),
                )
                .unzip();
                let _ = init_tx.send(Ok(reader));
                state.run_loop(rx, frame_source, recorder);
            })
            .map_err(|err| {
                PlayerError::new(
                    PlayerErrorCode::NativeWindowError,
                    "无法启动视频渲染线程",
                    Some(err.to_string()),
                )
            })?;

        match init_rx.recv() {
            Ok(Ok(history)) => Ok(Self {
                history,
                tx,
                thread: Some(thread),
                #[cfg(target_os = "macos")]
                view,
            }),
            Ok(Err(details)) => {
                let _ = thread.join();
                Err(PlayerError::new(
                    PlayerErrorCode::NativeWindowError,
                    "无法初始化原生 GPU 视频渲染器",
                    Some(details),
                ))
            }
            Err(err) => {
                let _ = thread.join();
                Err(PlayerError::new(
                    PlayerErrorCode::NativeWindowError,
                    "视频渲染线程异常退出",
                    Some(err.to_string()),
                ))
            }
        }
    }

    pub(super) fn set_bounds(&self, bounds: SurfaceBounds) -> Result<(), PlayerError> {
        #[cfg(target_os = "macos")]
        self.view.set_bounds(bounds)?;
        self.tx
            .send(PresenterCmd::SetBounds(bounds))
            .map_err(|err| super::native_err("无法调整视频画面", err.to_string()))
    }

    pub(super) fn shutdown(&mut self) {
        let _ = self.tx.send(PresenterCmd::Shutdown);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for GpuPresenter {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct TextureSpec {
    mode: u32,
    w: u32,
    h: u32,
    cw: u32,
    ch: u32,
}

struct VideoTextures {
    spec: TextureSpec,
    tex_y: wgpu::Texture,
    tex_u: wgpu::Texture,
    tex_v: wgpu::Texture,
    bind_group: wgpu::BindGroup,
}

#[cfg(target_os = "linux")]
#[derive(Default)]
struct PresentationTotals {
    shared: u64,
    dma: u64,
    texture: u64,
}

#[cfg(target_os = "linux")]
impl PresentationTotals {
    fn record(&mut self, frame: &VideoFrame) {
        let (width, height) = frame.size();
        match frame {
            VideoFrame::Native(_) => {
                if self.shared == 0 {
                    tracing::info!(width, height, "NVDEC Vulkan shared picture presented");
                }
                self.shared += 1;
            }
            VideoFrame::DmaBuf(picture) => {
                if self.dma == 0 {
                    tracing::info!(
                        width,
                        height,
                        format = picture.drm_format(),
                        "DMA-BUF picture presented"
                    );
                }
                self.dma += 1;
            }
            _ => {
                if self.texture == 0 {
                    tracing::info!(width, height, "Video texture upload presented");
                }
                self.texture += 1;
            }
        }
    }
}

struct PresentationDevice {
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    #[cfg(target_os = "linux")]
    sharing: dmabuf::Capabilities,
}

impl PresentationDevice {
    fn open(
        instance: &wgpu::Instance,
        surface: Option<&wgpu::Surface<'_>>,
        software: bool,
    ) -> Result<Self, String> {
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: if software {
                wgpu::PowerPreference::None
            } else {
                wgpu::PowerPreference::HighPerformance
            },
            compatible_surface: surface,
            force_fallback_adapter: software,
            apply_limit_buckets: false,
        }))
        .map_err(|err| format!("request_adapter: {err}"))?;
        let desc = video_device_descriptor(&adapter);
        #[cfg(target_os = "linux")]
        if !software && adapter.get_info().device_type != wgpu::DeviceType::Cpu {
            if let Some((device, queue, sharing)) = dmabuf::open(&adapter, &desc) {
                return Ok(Self {
                    adapter,
                    device,
                    queue,
                    sharing,
                });
            }
        }
        let (device, queue) = pollster::block_on(adapter.request_device(&desc))
            .map_err(|err| format!("request_device: {err}"))?;
        Ok(Self {
            adapter,
            device,
            queue,
            #[cfg(target_os = "linux")]
            sharing: dmabuf::Capabilities::default(),
        })
    }
}

struct GpuState {
    subtitles: ass::Overlay,
    device_type: wgpu::DeviceType,
    #[cfg(target_os = "linux")]
    totals: PresentationTotals,
    // Keep platform hook alive as long as the `wgpu::Surface` lives.
    surface: wgpu::Surface<'static>,
    video: VideoRenderer,
    config: wgpu::SurfaceConfiguration,
    hook: Box<dyn SurfaceHook>,
    visible: bool,
    configured: bool,
    dirty: bool,
    // Keep instance last so surface drops before instance.
    _instance: wgpu::Instance,
}

impl GpuState {
    fn init(handles: RawSurfaceHandles, hook: Box<dyn SurfaceHook>) -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        // SAFETY: Handles come from the live Tauri window/subsurface and are
        // dropped before parent destruction via `GpuPresenter::shutdown`.
        let surface = unsafe {
            instance
                .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                    raw_display_handle: Some(handles.display),
                    raw_window_handle: handles.window,
                })
                .map_err(|err| format!("create_surface_unsafe: {err}"))?
        };

        let PresentationDevice {
            adapter,
            device,
            queue,
            #[cfg(target_os = "linux")]
            sharing,
        } = PresentationDevice::open(&instance, Some(&surface), false).or_else(|err| {
            tracing::debug!(%err, "retrying presenter setup with a software adapter");
            PresentationDevice::open(&instance, Some(&surface), true)
        })?;
        let info = adapter.get_info();
        tracing::info!(
            adapter = %info.name,
            backend = ?info.backend,
            "wgpu underlay presenter adapter ready"
        );

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !format_is_srgb(*f))
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| "surface reported no texture formats".to_string())?;

        let alpha_mode = if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque) {
            wgpu::CompositeAlphaMode::Opaque
        } else {
            caps.alpha_modes
                .first()
                .copied()
                .unwrap_or(wgpu::CompositeAlphaMode::Auto)
        };

        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::Fifo
        };

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: 1,
            height: 1,
            present_mode,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
            color_space: wgpu::SurfaceColorSpace::Auto,
        };

        Ok(Self {
            subtitles: Default::default(),
            device_type: info.device_type,
            surface,
            #[cfg(target_os = "linux")]
            totals: PresentationTotals::default(),
            video: VideoRenderer::new(
                device,
                queue,
                format,
                #[cfg(target_os = "linux")]
                sharing,
            ),
            config,
            hook,
            visible: false,
            configured: false,
            dirty: false,
            _instance: instance,
        })
    }

    fn run_loop(
        &mut self,
        rx: mpsc::Receiver<PresenterCmd>,
        frame_source: AlhazenFrameSource,
        mut recorder: Option<history::Recorder>,
    ) {
        loop {
            let timeout = if self.visible && frame_source.is_playing() {
                Duration::from_millis(4)
            } else if self.visible && frame_source.has_media() {
                Duration::from_millis(20)
            } else {
                Duration::from_millis(50)
            };

            let timeout = recorder
                .as_ref()
                .map_or(timeout, |history| history.poll_interval(timeout));
            let mut latest_bounds = None;
            let mut shutdown = false;

            match rx.recv_timeout(timeout) {
                Ok(PresenterCmd::SetBounds(b)) => latest_bounds = Some(b),
                Ok(PresenterCmd::PollHistory) => {}
                Ok(PresenterCmd::Shutdown) => shutdown = true,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => shutdown = true,
            }

            // Coalesce burst resize events so we only reconfigure once.
            while let Ok(cmd) = rx.try_recv() {
                match cmd {
                    PresenterCmd::SetBounds(b) => latest_bounds = Some(b),
                    PresenterCmd::PollHistory => {}
                    PresenterCmd::Shutdown => shutdown = true,
                }
            }

            if shutdown {
                #[cfg(target_os = "linux")]
                {
                    frame_source.set_gpu_outputs(None, None);
                    tracing::info!(
                        shared_frames = self.totals.shared,
                        dma_frames = self.totals.dma,
                        texture_frames = self.totals.texture,
                        "GPU presentation totals"
                    );
                }
                if self.visible {
                    self.hook.on_hide();
                }
                break;
            }

            if let Some(bounds) = latest_bounds {
                self.apply_bounds(bounds, &frame_source);
            }

            let epoch = recorder.as_ref().and_then(|_| frame_source.visual_epoch());
            if let Some(history) = recorder.as_mut() {
                history.tick(&self.video, epoch.as_ref());
            }
            if self.visible && self.configured && self.tick_frame(&frame_source) {
                if let (Some(history), Some(epoch)) = (recorder.as_mut(), epoch.as_ref()) {
                    if frame_source
                        .visual_epoch()
                        .is_some_and(|now| now.matches(epoch))
                    {
                        history.presented(&self.video, epoch);
                    }
                }
            }
        }
    }

    fn apply_bounds(&mut self, bounds: SurfaceBounds, frame_source: &AlhazenFrameSource) {
        // Subsurfaces are already positioned by their host. On Windows the
        // swapchain covers the entire client area, including the UI around the video.
        #[cfg(windows)]
        let layout = bounds
            .viewport
            .map(|viewport| (bounds.client, Some(viewport)));
        #[cfg(not(windows))]
        let layout = (bounds.width >= 2 && bounds.height >= 2).then(|| {
            let physical = |v: u32| (f64::from(v) * bounds.scale).round().max(1.0) as u32;
            (
                (physical(bounds.width), physical(bounds.height)),
                None::<Viewport>,
            )
        });
        let Some(((px_w, px_h), viewport)) = layout else {
            if self.visible {
                self.visible = false;
                self.video.update(None);
                self.subtitles = Default::default();
                // A main HWND cannot be hidden like a child surface. Clear it
                // once before stopping playback polls, unless it is minimized.
                #[cfg(windows)]
                if self.configured && bounds.client.0 > 0 && bounds.client.1 > 0 {
                    let _ = self.render();
                }
                self.configured = false;
                self.hook.on_hide();
            }
            return;
        };

        self.hook.on_bounds(bounds);
        let resized = !self.configured || self.config.width != px_w || self.config.height != px_h;
        if resized {
            self.config.width = px_w;
            self.config.height = px_h;
            self.surface.configure(&self.video.device, &self.config);
            self.configured = true;
        }
        if resized || self.video.viewport != viewport {
            self.video.viewport = viewport;
            frame_source.set_max_output_size(Some(viewport.map_or((px_w, px_h), Viewport::size)));
        }
        self.visible = true;
        self.dirty = true;
    }

    fn tick_frame(&mut self, frame_source: &AlhazenFrameSource) -> bool {
        let changed = self.video.update(frame_source.current_frame());
        let video_size = self.video.current.as_ref().map(|v| v.frame.size());
        let bitmap = self.subtitles.renderer.sample(frame_source, video_size);
        self.dirty |= changed
            | self
                .subtitles
                .update(&self.video, bitmap, self.config.format);
        if self.dirty {
            // A paused frame has no new timestamp to trigger another redraw.
            self.dirty = !self.render();
            if self.dirty {
                self.subtitles.renderer.presented(false);
            }
        }
        changed && !self.dirty
    }

    fn render(&mut self) -> bool {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(tex)
            | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.video.device, &self.config);
                return false;
            }
            wgpu::CurrentSurfaceTexture::Timeout
            | wgpu::CurrentSurfaceTexture::Occluded
            | wgpu::CurrentSurfaceTexture::Validation => return false,
        };

        let view = frame.texture.create_view(&Default::default());
        if !self.video.draw_to(&view) {
            return false;
        }
        // A failed optional pass must never prevent a clean video frame
        // from reaching the surface. Keep the text fallback enabled.
        let painted = self.subtitles.draw(&self.video, &view);
        self.video.queue.present(frame);
        self.subtitles.renderer.presented(painted);
        #[cfg(target_os = "linux")]
        if let Some(active) = &self.video.current {
            self.totals.record(&active.frame);
        }
        true
    }
}

fn video_device_descriptor(adapter: &wgpu::Adapter) -> wgpu::DeviceDescriptor<'static> {
    wgpu::DeviceDescriptor {
        label: Some("dawnsight-video-device"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::downlevel_webgl2_defaults()
            .using_resolution(adapter.limits()),
        ..Default::default()
    }
}

// The window owns presentation and retries. The renderer only needs a target view.
struct VideoRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniform_buf: wgpu::Buffer,
    textures: Option<VideoTextures>,
    #[cfg(target_os = "linux")]
    direct: Option<dmabuf::Direct>,
    current: Option<UploadedFrame>,
    viewport: Option<Viewport>,
}

struct UploadedFrame {
    frame: VideoFrame,
    group: wgpu::BindGroup,
    uniforms: VideoUniforms,
}

impl VideoRenderer {
    fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        format: wgpu::TextureFormat,
        #[cfg(target_os = "linux")] sharing: dmabuf::Capabilities,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("dawnsight-video-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("video.wgsl").into()),
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("dawnsight-video-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("dawnsight-video-uniforms"),
            size: std::mem::size_of::<VideoUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("dawnsight-video-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                tex_entry(2),
                tex_entry(3),
                tex_entry(4),
            ],
        });

        let pipeline = video_pipeline(&device, format, &bind_group_layout, &shader, "fs_main");
        #[cfg(target_os = "linux")]
        let direct = if sharing.dma || sharing.native {
            let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let pipeline = dmabuf::Direct::new(&device, format, sharing);
            if let Some(err) = pollster::block_on(scope.pop()) {
                tracing::warn!(error=%err, "Shared video pipeline rejected, using texture uploads");
                None
            } else {
                Some(pipeline)
            }
        } else {
            None
        };
        #[cfg(target_os = "linux")]
        tracing::info!(
            available = direct.as_ref().is_some_and(|d| d.caps.dma),
            nvdec = direct.as_ref().is_some_and(|d| d.caps.native),
            "Vulkan DMA-BUF capability check"
        );

        Self {
            device,
            queue,
            pipeline,
            bind_group_layout,
            sampler,
            uniform_buf,
            textures: None,
            #[cfg(target_os = "linux")]
            direct,
            current: None,
            viewport: None,
        }
    }

    fn update(&mut self, frame: Option<VideoFrame>) -> bool {
        let Some(frame) = frame else {
            return self.current.take().is_some();
        };
        if self
            .current
            .as_ref()
            .is_some_and(|active| same_picture(&active.frame, &frame))
        {
            return false;
        }
        let Some((group, uniforms)) = self.upload_frame(&frame) else {
            return false;
        };
        self.current = Some(UploadedFrame {
            frame,
            group,
            uniforms,
        });
        true
    }

    fn ensure_textures(&mut self, spec: TextureSpec) {
        if self.textures.as_ref().is_some_and(|t| t.spec == spec) {
            return;
        }
        let y_format = if spec.mode == 0 {
            wgpu::TextureFormat::Bgra8Unorm
        } else {
            wgpu::TextureFormat::R8Unorm
        };
        let tex_y = create_plane_tex(&self.device, "video-y", spec.w, spec.h, y_format);
        let tex_u = create_plane_tex(
            &self.device,
            "video-u",
            spec.cw.max(1),
            spec.ch.max(1),
            wgpu::TextureFormat::R8Unorm,
        );
        let tex_v = create_plane_tex(
            &self.device,
            "video-v",
            spec.cw.max(1),
            spec.ch.max(1),
            wgpu::TextureFormat::R8Unorm,
        );

        let view_y = tex_y.create_view(&Default::default());
        let view_u = tex_u.create_view(&Default::default());
        let view_v = tex_v.create_view(&Default::default());

        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("dawnsight-video-bg"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&view_y),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&view_u),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&view_v),
                },
            ],
        });

        self.textures = Some(VideoTextures {
            spec,
            tex_y,
            tex_u,
            tex_v,
            bind_group,
        });
    }

    fn upload_frame(&mut self, frame: &VideoFrame) -> Option<(wgpu::BindGroup, VideoUniforms)> {
        #[cfg(target_os = "linux")]
        if let Some((picture, color)) = dmabuf::Picture::from_frame(frame) {
            let (layout, group) =
                self.direct
                    .as_ref()?
                    .bind(&self.device, &self.uniform_buf, picture)?;
            let uniforms = VideoUniforms {
                mode: layout.mode,
                matrix: matrix_id(color.matrix),
                full_range: u32::from(color.full_range),
                size: layout.size,
                offsets: layout.offsets,
                pitches: layout.pitches,
                ..VideoUniforms::zeroed()
            };
            return Some((group, uniforms));
        }
        let uniforms = match frame {
            VideoFrame::Bgra {
                width,
                height,
                bgra,
                ..
            } => self.upload_bgra(*width, *height, bgra),
            #[cfg(target_os = "linux")]
            VideoFrame::Yuv(yuv) => match upload::prepare(yuv) {
                Ok(upload::Image::Planar(planes)) => self.upload_yuv(&planes),
                Ok(upload::Image::Bgra(bytes)) => self.upload_bgra(yuv.width, yuv.height, &bytes),
                Err(err) => {
                    tracing::warn!(error = %err, "Could not tone map video frame");
                    None
                }
            },
            #[cfg(not(target_os = "linux"))]
            VideoFrame::Yuv(yuv) => self.upload_yuv(yuv),
            _ => None,
        }?;
        Some((self.textures.as_ref()?.bind_group.clone(), uniforms))
    }

    fn upload_bgra(&mut self, width: u32, height: u32, bgra: &[u8]) -> Option<VideoUniforms> {
        if width == 0 || height == 0 {
            return None;
        }
        self.ensure_textures(TextureSpec {
            mode: 0,
            w: width,
            h: height,
            cw: 1,
            ch: 1,
        });
        let tex = self.textures.as_ref()?;
        self.queue.write_texture(
            tex.tex_y.as_image_copy(),
            bgra,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        Some(VideoUniforms {
            full_range: 1,
            ..VideoUniforms::zeroed()
        })
    }

    fn upload_yuv(&mut self, yuv: &YuvFrame) -> Option<VideoUniforms> {
        let planes = yuv.u8_planes()?;
        if yuv.width == 0 || yuv.height == 0 {
            return None;
        }
        let (cw, ch, mode) = match yuv.layout {
            PixelLayout::I420 => (yuv.width.div_ceil(2), yuv.height.div_ceil(2), 1),
            PixelLayout::I422 => (yuv.width.div_ceil(2), yuv.height, 1),
            PixelLayout::I444 => (yuv.width, yuv.height, 1),
            PixelLayout::I400 => (1, 1, 2),
        };
        self.ensure_textures(TextureSpec {
            mode,
            w: yuv.width,
            h: yuv.height,
            cw,
            ch,
        });
        let tex = self.textures.as_ref()?;

        upload_r8_plane(
            &self.queue,
            &tex.tex_y,
            &planes[0],
            yuv.strides[0],
            yuv.width,
            yuv.height,
        );
        if mode == 1 {
            upload_r8_plane(&self.queue, &tex.tex_u, &planes[1], yuv.strides[1], cw, ch);
            upload_r8_plane(&self.queue, &tex.tex_v, &planes[2], yuv.strides[2], cw, ch);
        }

        Some(VideoUniforms {
            mode,
            matrix: matrix_id(yuv.color.matrix),
            full_range: u32::from(yuv.color.full_range),
            ..VideoUniforms::zeroed()
        })
    }

    fn draw_to(&self, view: &wgpu::TextureView) -> bool {
        self.draw_region(view, self.viewport)
    }

    fn draw_region(&self, view: &wgpu::TextureView, viewport: Option<Viewport>) -> bool {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("dawnsight-video-encoder"),
            });
        if let Some(active) = &self.current {
            let (width, height) = active.frame.size();
            let target = view.texture();
            // A suboptimal swapchain image may still have the previous size.
            let size = (target.width(), target.height());
            if viewport.is_some_and(|area| !area.fits(size)) {
                return false;
            }
            let (surface_w, surface_h) = viewport.map_or(size, Viewport::size);
            let uniforms = VideoUniforms {
                scale: fit_aspect_scale(width, height, surface_w, surface_h),
                srgb_output: u32::from(format_is_srgb(target.format())),
                ..active.uniforms
            };
            self.queue
                .write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniforms));
            #[cfg(target_os = "linux")]
            if let Some((picture, _)) = dmabuf::Picture::from_frame(&active.frame) {
                let Some(direct) = &self.direct else {
                    return false;
                };
                draw_video(&mut encoder, view, Some((&direct.pipeline, &active.group)));
                return picture.submit(&self.device, &self.queue, encoder.finish());
            }
            draw_in_viewport(
                &mut encoder,
                view,
                Some((&self.pipeline, &active.group)),
                viewport,
            );
        } else {
            draw_video(&mut encoder, view, None);
        }
        self.queue.submit([encoder.finish()]).is_some()
    }
}

// A seek or a new source can reuse the timestamp and dimensions. Alhazen
// returns cheap clones of the same allocation until a new picture is due.
fn same_picture(previous: &VideoFrame, next: &VideoFrame) -> bool {
    if previous.pts() != next.pts() || previous.size() != next.size() {
        return false;
    }
    match (previous, next) {
        (VideoFrame::Bgra { bgra: a, .. }, VideoFrame::Bgra { bgra: b, .. }) => Arc::ptr_eq(a, b),
        (VideoFrame::Yuv(a), VideoFrame::Yuv(b)) => Arc::ptr_eq(a, b),
        #[cfg(target_os = "linux")]
        (VideoFrame::Native(a), VideoFrame::Native(b)) => a.same_picture(b),
        #[cfg(target_os = "linux")]
        (VideoFrame::DmaBuf(a), VideoFrame::DmaBuf(b)) => a
            .imported::<dmabuf::Picture>()
            .zip(b.imported::<dmabuf::Picture>())
            .is_some_and(|(a, b)| std::ptr::eq(a, b)),
        _ => false,
    }
}

fn draw_video(
    encoder: &mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    draw: Option<(&wgpu::RenderPipeline, &wgpu::BindGroup)>,
) {
    draw_in_viewport(encoder, view, draw, None);
}

fn draw_in_viewport(
    encoder: &mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    draw: Option<(&wgpu::RenderPipeline, &wgpu::BindGroup)>,
    viewport: Option<Viewport>,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("dawnsight-video-pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });

    if let Some((pipeline, group)) = draw {
        if let Some(area) = viewport {
            pass.set_viewport(
                area.x as f32,
                area.y as f32,
                area.width as f32,
                area.height as f32,
                0.0,
                1.0,
            );
        }
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..6, 0..1);
    }
}

fn matrix_id(matrix: ColorMatrix) -> u32 {
    match matrix {
        ColorMatrix::Bt709 => 0,
        ColorMatrix::Bt601 => 1,
        ColorMatrix::Bt2020 => 2,
    }
}

fn video_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    bind_group_layout: &wgpu::BindGroupLayout,
    shader: &wgpu::ShaderModule,
    fragment: &str,
) -> wgpu::RenderPipeline {
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("dawnsight-video-pipeline-layout"),
        bind_group_layouts: &[Some(bind_group_layout)],
        immediate_size: 0,
    });

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("dawnsight-video-pipeline"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn tex_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn create_plane_tex(
    device: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

fn format_is_srgb(format: wgpu::TextureFormat) -> bool {
    matches!(
        format,
        wgpu::TextureFormat::Rgba8UnormSrgb | wgpu::TextureFormat::Bgra8UnormSrgb
    )
}

fn upload_r8_plane(
    queue: &wgpu::Queue,
    tex: &wgpu::Texture,
    data: &[u8],
    stride: usize,
    width: u32,
    height: u32,
) {
    let w = width as usize;
    let h = height as usize;
    let needed = stride.saturating_mul(h);
    if w == 0 || h == 0 || stride < w || data.len() < needed {
        return;
    }
    queue.write_texture(
        tex.as_image_copy(),
        &data[..needed],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(stride as u32),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}

fn fit_aspect_scale(vid_w: u32, vid_h: u32, surf_w: u32, surf_h: u32) -> [f32; 2] {
    if vid_w == 0 || vid_h == 0 || surf_w == 0 || surf_h == 0 {
        return [1.0, 1.0];
    }
    let vid_aspect = vid_w as f32 / vid_h as f32;
    let surf_aspect = surf_w as f32 / surf_h as f32;
    if vid_aspect > surf_aspect {
        [1.0, surf_aspect / vid_aspect]
    } else {
        [vid_aspect / surf_aspect, 1.0]
    }
}
