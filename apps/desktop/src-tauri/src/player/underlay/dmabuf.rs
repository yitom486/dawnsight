//! Linux-only video import. One linear object holds both planes. A storage
//! binding allows the shader to address their independent offsets and pitches.
#[path = "nvdec.rs"]
mod nvdec;
use alhazen_core::color::Transfer;
use alhazen_core::dmabuf::{fourcc, DmaBufFrame, DmaBufImporter, DmaBufPlane};
use ash::{ext, khr, vk};
use std::os::fd::{AsRawFd, IntoRawFd};
use std::sync::Arc;
use wgpu::hal::api::Vulkan;

const DMA_BUF: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT;

#[derive(Debug, Clone, Copy)]
pub(super) struct Layout {
    pub mode: u32,
    pub offsets: [u32; 2],
    pub pitches: [u32; 2],
    pub size: [u32; 2],
    bytes: u64,
    has_padding: bool,
}

impl Layout {
    fn can_sample(
        &self,
        transfer: Transfer,
        padding_initialized: bool,
        binding_limit: u64,
    ) -> bool {
        // The shader reads whole u32 words, including gaps and trailing bytes.
        transfer == Transfer::Sdr
            && (!self.has_padding || padding_initialized)
            && self.bytes <= binding_limit
    }

    fn checked(
        format: u32,
        size: [u32; 2],
        planes: &[DmaBufPlane],
        length: u32,
        modifier: u64,
    ) -> Option<Self> {
        let (mode, stride) = match format {
            fourcc::NV12 => (3, 1u64),
            fourcc::P010 => (4, 2),
            _ => return None,
        };
        let [y, uv] = planes else { return None };
        let [w, h] = size.map(u64::from);
        if w == 0 || h == 0 || modifier != 0 || y.object != 0 || uv.object != 0 {
            return None;
        }
        let end = |p: &DmaBufPlane, width: u64, rows: u64| {
            let pitch = u64::from(p.pitch);
            if pitch < width || pitch % stride != 0 || u64::from(p.offset) % stride != 0 {
                return None;
            }
            u64::from(p.offset)
                .checked_add(pitch.checked_mul(rows - 1)?)?
                .checked_add(width)
        };
        let luma_end = end(y, w * stride, h)?;
        let chroma_end = end(uv, w.div_ceil(2) * 2 * stride, h.div_ceil(2))?;
        let bytes = chroma_end.checked_add(3)? & !3;
        if luma_end > u64::from(uv.offset) || bytes > u64::from(length) {
            return None;
        }
        Some(Self {
            mode,
            offsets: [y.offset, uv.offset],
            pitches: [y.pitch, uv.pitch],
            size,
            bytes,
            has_padding: y.offset != 0
                || u64::from(y.pitch) != w * stride
                || u64::from(uv.pitch) != w.div_ceil(2) * 2 * stride
                || u64::from(uv.offset) != luma_end
                || bytes != chroma_end,
        })
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Capabilities {
    pub dma: bool,
    pub native: bool,
}

/// Open the adapter only if at least one sharing direction is usable. The
/// ordinary wgpu device request remains available when any check fails.
pub(super) fn open(
    adapter: &wgpu::Adapter,
    desc: &wgpu::DeviceDescriptor<'_>,
) -> Option<(wgpu::Device, wgpu::Queue, Capabilities)> {
    if std::env::var_os("DAWNSIGHT_DISABLE_DMABUF").is_some() {
        return None;
    }
    let available = adapter.limits();
    if available.max_storage_buffers_per_shader_stage == 0
        || available.max_storage_buffers_in_fragment_stage == 0
        || !adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::FRAGMENT_STORAGE)
    {
        return None;
    }
    let mut desc = desc.clone();
    let limits = &mut desc.required_limits;
    limits.max_storage_buffers_per_shader_stage = 1;
    limits.max_storage_buffers_in_fragment_stage = 1;
    limits.max_storage_buffer_binding_size = available
        .max_storage_buffer_binding_size
        .min(limits.max_buffer_size);
    if limits.max_storage_buffer_binding_size == 0 || !limits.check_limits(&available) {
        return None;
    }
    let native = nvdec::supported(adapter);
    // SAFETY: inspect the borrowed adapter only, and enable advertised extensions.
    // All other features, queues and limits are the same as wgpu's device request.
    let (opened, caps) = unsafe {
        let hal = adapter.as_hal::<Vulkan>()?;
        let shared = hal.shared_instance();
        let instance = shared.raw_instance();
        let physical = hal.raw_physical_device();
        if shared.instance_api_version() < vk::API_VERSION_1_1
            || instance
                .get_physical_device_properties(physical)
                .api_version
                < vk::API_VERSION_1_1
        {
            return None;
        }
        let extensions = instance
            .enumerate_device_extension_properties(physical)
            .ok()?;
        let supports = |name: &std::ffi::CStr| {
            extensions
                .iter()
                .any(|e| e.extension_name_as_c_str().ok() == Some(name))
        };
        if !supports(khr::external_memory_fd::NAME) {
            return None;
        }
        let native = native && supports(khr::external_semaphore_fd::NAME);
        let dma = supports(ext::external_memory_dma_buf::NAME)
            && supports(ext::queue_family_foreign::NAME)
            && {
                let info = vk::PhysicalDeviceExternalBufferInfo::default()
                    .usage(vk::BufferUsageFlags::STORAGE_BUFFER)
                    .handle_type(DMA_BUF);
                let mut properties = vk::ExternalBufferProperties::default();
                instance.get_physical_device_external_buffer_properties(
                    physical,
                    &info,
                    &mut properties,
                );
                properties
                    .external_memory_properties
                    .external_memory_features
                    .contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE)
            };
        if !native && !dma {
            return None;
        }
        let opened = hal
            .open_with_callback(
                desc.required_features,
                limits,
                &desc.memory_hints,
                Some(Box::new(move |args| {
                    for (enable, name) in [
                        (true, khr::external_memory_fd::NAME),
                        (dma, ext::external_memory_dma_buf::NAME),
                        (dma, ext::queue_family_foreign::NAME),
                        (native, khr::external_semaphore_fd::NAME),
                    ] {
                        if enable && !args.extensions.contains(&name) {
                            args.extensions.push(name);
                        }
                    }
                })),
            )
            .ok()?;
        (opened, Capabilities { native, dma })
    };
    // SAFETY: opened on this very adapter with the same descriptor above.
    unsafe {
        adapter
            .create_device_from_hal::<Vulkan>(opened, &desc)
            .ok()
            .map(|(d, q)| (d, q, caps))
    }
}

struct Allocation {
    device: ash::Device,
    raw: vk::Buffer,
    memory: vk::DeviceMemory,
    // The source clone predates attachment of the wgpu buffer. No reference cycle.
    _source: DmaBufFrame,
}

impl Drop for Allocation {
    fn drop(&mut self) {
        // SAFETY: owned handles, destroyed once on import rollback or by wgpu-hal
        // after the final submission referencing this buffer has completed.
        unsafe {
            self.device.destroy_buffer(self.raw, None);
            if self.memory != vk::DeviceMemory::null() {
                self.device.free_memory(self.memory, None);
            }
        }
    }
}

pub(super) struct Picture {
    pub layout: Layout,
    shared: Option<Arc<nvdec::Allocation>>,
    pub buffer: wgpu::Buffer,
    device: ash::Device,
    raw: vk::Buffer,
    family: u32,
}

impl Picture {
    pub fn from_frame(
        frame: &alhazen_core::VideoFrame,
    ) -> Option<(&Self, alhazen_core::ColorInfo)> {
        use alhazen_core::VideoFrame;
        match frame {
            VideoFrame::Native(n) => Some((n.resource::<Arc<Self>>()?.as_ref(), n.color)),
            VideoFrame::DmaBuf(d) => Some((d.imported::<Self>()?, *d.color())),
            _ => None,
        }
    }

    fn import(device: &wgpu::Device, frame: &DmaBufFrame) -> Option<Self> {
        let [object] = frame.objects() else {
            return None;
        };
        let layout = Layout::checked(
            frame.drm_format(),
            [frame.width(), frame.height()],
            frame.planes(),
            object.size,
            object.modifier,
        )?;
        if !layout.can_sample(
            frame.color().transfer,
            object.padding_initialized,
            device.limits().max_storage_buffer_binding_size,
        ) {
            return None;
        }
        let fd = object.fd().try_clone_to_owned().ok()?;
        // SAFETY: borrow the Vulkan handles from this wgpu device. The sole fd
        // comes from the decoder and the plane bounds were checked above.
        let (allocation, family) = unsafe {
            let hal = device.as_hal::<Vulkan>()?;
            let raw_device = hal.raw_device();
            let instance = hal.shared_instance().raw_instance();
            let external = khr::external_memory_fd::Device::new(instance, raw_device);
            let mut properties = vk::MemoryFdPropertiesKHR::default();
            external
                .get_memory_fd_properties(DMA_BUF, fd.as_raw_fd(), &mut properties)
                .ok()?;
            let mut external_buffer =
                vk::ExternalMemoryBufferCreateInfo::default().handle_types(DMA_BUF);
            let info = vk::BufferCreateInfo::default()
                .size(layout.bytes)
                .usage(vk::BufferUsageFlags::STORAGE_BUFFER)
                .sharing_mode(vk::SharingMode::EXCLUSIVE)
                .push_next(&mut external_buffer);
            let raw = raw_device.create_buffer(&info, None).ok()?;
            let mut owner = Allocation {
                device: raw_device.clone(),
                raw,
                memory: vk::DeviceMemory::null(),
                _source: frame.clone(),
            };
            let req = raw_device.get_buffer_memory_requirements(raw);
            let types = req.memory_type_bits & properties.memory_type_bits;
            if types == 0 || req.size > u64::from(object.size) {
                return None;
            }
            let mut import = vk::ImportMemoryFdInfoKHR::default()
                .handle_type(DMA_BUF)
                .fd(fd.as_raw_fd());
            let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().buffer(raw);
            let alloc = vk::MemoryAllocateInfo::default()
                .allocation_size(req.size)
                .memory_type_index(types.trailing_zeros())
                .push_next(&mut import)
                .push_next(&mut dedicated);
            owner.memory = raw_device.allocate_memory(&alloc, None).ok()?;
            // Only successful vkAllocateMemory consumes the duplicated descriptor.
            let _ = fd.into_raw_fd();
            raw_device.bind_buffer_memory(raw, owner.memory, 0).ok()?;
            (owner, hal.queue_family_index())
        };
        let raw = allocation.raw;
        let vk_device = allocation.device.clone();
        // SAFETY: same device, size and storage usage. The producer has finished
        // writing both planes. Only the read-only video shader accesses the pixels.
        // The external drop callback owns the binding and the decoder lease.
        let buffer = unsafe {
            let hal = wgpu::hal::vulkan::Buffer::from_raw_externally_owned(
                raw,
                Box::new(move || drop(allocation)),
            );
            device.create_buffer_from_hal::<Vulkan>(
                hal,
                &wgpu::BufferDescriptor {
                    label: Some("dawnsight-dmabuf"),
                    size: layout.bytes,
                    usage: wgpu::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                },
            )
        };
        Some(Self {
            shared: None,
            layout,
            buffer,
            device: vk_device,
            raw,
            family,
        })
    }

    // Raw commands get their own encoders. Submit both barriers and the draw
    // together on wgpu's queue, in that order, including on paused redraws.
    fn barrier(&self, device: &wgpu::Device, acquire: bool) -> Option<wgpu::CommandBuffer> {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let foreign = if self.shared.is_some() {
            vk::QUEUE_FAMILY_EXTERNAL
        } else {
            vk::QUEUE_FAMILY_FOREIGN_EXT
        };
        let (src, dst, before, after, read, write) = if acquire {
            (
                foreign,
                self.family,
                vk::PipelineStageFlags::TOP_OF_PIPE,
                vk::PipelineStageFlags::FRAGMENT_SHADER,
                vk::AccessFlags::empty(),
                vk::AccessFlags::SHADER_READ,
            )
        } else {
            (
                self.family,
                foreign,
                vk::PipelineStageFlags::FRAGMENT_SHADER,
                vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                vk::AccessFlags::SHADER_READ,
                vk::AccessFlags::empty(),
            )
        };
        let barrier = vk::BufferMemoryBarrier::default()
            .src_queue_family_index(src)
            .dst_queue_family_index(dst)
            .src_access_mask(read)
            .dst_access_mask(write)
            .buffer(self.raw)
            .offset(0)
            .size(vk::WHOLE_SIZE);
        // SAFETY: this dedicated command encoder is on the importing device, the
        // buffer remains live through submission and no wgpu calls overlap recording.
        unsafe {
            encoder.as_hal_mut::<Vulkan, _, _>(|hal| {
                self.device.cmd_pipeline_barrier(
                    hal?.raw_handle(),
                    before,
                    after,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[barrier],
                    &[],
                );
                Some(())
            })?;
        }
        Some(encoder.finish())
    }

    pub fn submit(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        draw: wgpu::CommandBuffer,
    ) -> bool {
        let (Some(before), Some(after)) = (self.barrier(device, true), self.barrier(device, false))
        else {
            return false;
        };
        let commands = [before, draw, after];
        match &self.shared {
            Some(allocation) => allocation.submit(queue, commands),
            None => queue.submit(commands).is_some(),
        }
    }
}

pub(super) struct Direct {
    device: Arc<wgpu::Device>,
    pub pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    pub caps: Capabilities,
}

impl Direct {
    pub fn nvdec_output(&self) -> Option<alhazen_core::nvdec::NvdecOutput> {
        self.caps
            .native
            .then(|| nvdec::output(Arc::downgrade(&self.device)))
    }

    pub fn importer(&self) -> DmaBufImporter {
        // A decoder can outlive the surface. Stop accepting pictures when the
        // presenter goes away, including in decoders already opened.
        let device = Arc::downgrade(&self.device);
        DmaBufImporter::new(move |frame| {
            let device = device.upgrade()?;
            let picture = Picture::import(&device, frame);
            if picture.is_none() {
                tracing::debug!(
                    format = frame.drm_format(),
                    "DMA-BUF import unavailable, using player fallback"
                );
            }
            picture
        })
    }

    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, caps: Capabilities) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("dawnsight-dmabuf"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("video.wgsl"),
                    "\n",
                    include_str!("dmabuf.wgsl")
                )
                .into(),
            ),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("dawnsight-dmabuf-layout"),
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
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline = super::video_pipeline(device, format, &layout, &module, "fs_dmabuf");
        Self {
            pipeline,
            layout,
            caps,
            device: Arc::new(device.clone()),
        }
    }

    fn group(
        &self,
        device: &wgpu::Device,
        uniforms: &wgpu::Buffer,
        pixels: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("dawnsight-dmabuf-bind"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: pixels.as_entire_binding(),
                },
            ],
        })
    }

    pub fn bind(
        &self,
        device: &wgpu::Device,
        uniforms: &wgpu::Buffer,
        picture: &Picture,
    ) -> Option<(Layout, wgpu::BindGroup)> {
        // SAFETY: only compare device handles; resources never cross devices.
        if unsafe { device.as_hal::<Vulkan>()? }.raw_device().handle() != picture.device.handle() {
            return None;
        }
        let group = self.group(device, uniforms, &picture.buffer);
        Some((picture.layout, group))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plane(offset: u32, pitch: u32) -> DmaBufPlane {
        DmaBufPlane {
            object: 0,
            offset,
            pitch,
        }
    }

    #[test]
    fn accepts_padded_odd_sizes_and_checks_last_chroma_sample() {
        let planes = [plane(4, 8), plane(28, 12)];
        let layout = Layout::checked(fourcc::NV12, [5, 3], &planes, 48, 0).unwrap();
        assert!(layout.has_padding);
        assert_eq!(layout.bytes, 48);
        let tight =
            Layout::checked(fourcc::NV12, [8, 4], &[plane(0, 8), plane(32, 8)], 48, 0).unwrap();
        assert!(!tight.has_padding);
        assert_eq!(layout.offsets, [4, 28]);
        assert_eq!(layout.pitches, [8, 12]);
        assert!(Layout::checked(fourcc::NV12, [5, 3], &planes, 44, 0).is_none());
        let deep = [plane(0, 16), plane(48, 16)];
        let layout = Layout::checked(fourcc::P010, [5, 3], &deep, 76, 0).unwrap();
        assert_eq!((layout.bytes, layout.mode), (76, 4));
        assert!(Layout::checked(fourcc::P010, [5, 3], &deep, 72, 0).is_none());
    }

    #[test]
    fn only_sample_sdr_pictures_with_initialized_bytes_within_device_limits() {
        let planes = [plane(0, 8), plane(32, 8)];
        for (format, width) in [(fourcc::NV12, 8), (fourcc::P010, 4)] {
            let tight = Layout::checked(format, [width, 4], &planes, 48, 0).unwrap();
            assert!(tight.can_sample(Transfer::Sdr, false, 48));
            assert!(!tight.can_sample(Transfer::Pq, true, 48));
            assert!(!tight.can_sample(Transfer::Hlg, true, 48));
            assert!(!tight.can_sample(Transfer::Sdr, true, 47));
            let padded = Layout::checked(format, [width - 1, 4], &planes, 48, 0).unwrap();
            assert!(!padded.can_sample(Transfer::Sdr, false, 48));
            assert!(padded.can_sample(Transfer::Sdr, true, 48));
        }
    }

    #[test]
    fn rejects_tiling_bad_plane_ranges_and_overflow_before_import() {
        let planes = [plane(0, 16), plane(64, 16)];
        for (format, size, modifier) in [
            (0, [4, 4], 0),
            (fourcc::NV12, [0, 1], 0),
            (fourcc::NV12, [4, 4], 1),
            (fourcc::P010, [u32::MAX, u32::MAX], 0),
        ] {
            assert!(Layout::checked(format, size, &planes, u32::MAX, modifier).is_none());
        }
        for uv in [
            plane(48, 16),
            plane(64, 6),
            plane(65, 16),
            plane(u32::MAX - 1, 16),
            DmaBufPlane {
                object: 1,
                ..planes[1]
            },
        ] {
            assert!(Layout::checked(fourcc::P010, [4, 4], &[planes[0], uv], 128, 0).is_none());
        }
        assert!(Layout::checked(fourcc::NV12, [4, 4], &planes[..1], 128, 0).is_none());
    }

    #[test]
    fn validate_direct_shader_and_render_pipeline_without_a_driver() {
        let mut limits = wgpu::Limits::downlevel_webgl2_defaults();
        limits.max_storage_buffers_per_shader_stage = 1;
        limits.max_storage_buffers_in_fragment_stage = 1;
        limits.max_storage_buffer_binding_size = 128 << 20;
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor {
            required_limits: limits,
            ..Default::default()
        });
        assert_eq!(std::mem::size_of::<super::super::VideoUniforms>(), 64);
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let format = wgpu::TextureFormat::Bgra8UnormSrgb;
        let direct = Direct::new(&device, format, Capabilities::default());
        let target = device
            .create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: 8,
                    height: 4,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&Default::default());
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let pixels = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 96,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let bind = direct.group(&device, &uniforms, &pixels);
        for mode in [3, 4] {
            let parameters = super::super::VideoUniforms {
                scale: [1.0, 1.0],
                mode,
                size: [8, 4],
                pitches: [8 * (mode - 2); 2],
                offsets: [0, 32 * (mode - 2)],
                ..bytemuck::Zeroable::zeroed()
            };
            queue.write_buffer(&uniforms, 0, bytemuck::bytes_of(&parameters));
            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            super::super::draw_video(&mut encoder, &target, Some((&direct.pipeline, &bind)));
            queue.submit([encoder.finish()]);
        }
        if let Some(err) = pollster::block_on(scope.pop()) {
            panic!("{err}");
        }
    }
}
