//! Renderer-owned linear NV12/P010 storage. Vulkan exports OPAQUE_FD (never
//! DMA_BUF_EXT); NVDEC copies the mapped picture into this same device memory.
#[path = "cuda.rs"]
mod cuda;

use super::{khr, vk, Layout, Picture, Vulkan};
use alhazen_core::color::Transfer;
use alhazen_core::nvdec::{MappedPicture, NvdecOutput};
use std::os::fd::{FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

const MEMORY: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::OPAQUE_FD;
const SEMAPHORE: vk::ExternalSemaphoreHandleTypeFlags =
    vk::ExternalSemaphoreHandleTypeFlags::OPAQUE_FD;
const MAX_SLOTS: usize = 10;
const MAX_BYTES: u64 = 256 * 1024 * 1024;

pub(super) fn supported(adapter: &wgpu::Adapter) -> bool {
    if !cfg!(all(target_pointer_width = "64", target_endian = "little"))
        || std::env::var_os("DAWNSIGHT_DISABLE_NVDEC_INTEROP").is_some()
    {
        return false;
    }
    // SAFETY: only query extensions and properties on the borrowed adapter.
    unsafe {
        let Some(hal) = adapter.as_hal::<Vulkan>() else {
            return false;
        };
        let instance = hal.shared_instance().raw_instance();
        let physical = hal.raw_physical_device();
        let props = instance.get_physical_device_properties(physical);
        if props.vendor_id != 0x10de
            || props.api_version < vk::API_VERSION_1_2
            || hal.shared_instance().instance_api_version() < vk::API_VERSION_1_2
        {
            return false;
        }
        let mut timeline = vk::PhysicalDeviceTimelineSemaphoreFeatures::default();
        instance.get_physical_device_features2(
            physical,
            &mut vk::PhysicalDeviceFeatures2::default().push_next(&mut timeline),
        );
        if timeline.timeline_semaphore != vk::TRUE {
            return false;
        }
        let mut mem = vk::ExternalBufferProperties::default();
        instance.get_physical_device_external_buffer_properties(
            physical,
            &vk::PhysicalDeviceExternalBufferInfo::default()
                .handle_type(MEMORY)
                .usage(vk::BufferUsageFlags::STORAGE_BUFFER),
            &mut mem,
        );
        let mut ty =
            vk::SemaphoreTypeCreateInfo::default().semaphore_type(vk::SemaphoreType::TIMELINE);
        let mut sem = vk::ExternalSemaphoreProperties::default();
        instance.get_physical_device_external_semaphore_properties(
            physical,
            &vk::PhysicalDeviceExternalSemaphoreInfo::default()
                .handle_type(SEMAPHORE)
                .push_next(&mut ty),
            &mut sem,
        );
        mem.external_memory_properties
            .external_memory_features
            .contains(vk::ExternalMemoryFeatureFlags::EXPORTABLE)
            && sem
                .external_semaphore_features
                .contains(vk::ExternalSemaphoreFeatureFlags::EXPORTABLE)
    }
}

// Arc is retained by the externally owned wgpu buffer until its final GPU use,
// even if a seek drops the entire decoder and its pool during a draw.
pub(super) struct Allocation {
    device: ash::Device,
    raw: vk::Buffer,
    memory: vk::DeviceMemory,
    timeline: vk::Semaphore,
    bytes: u64,
    value: AtomicU64,
    mapping: Option<cuda::Mapping>,
}

impl Drop for Allocation {
    fn drop(&mut self) {
        drop(self.mapping.take());
        // SAFETY: unique final owner after wgpu retired the buffer, or rollback
        // before publication. Release imported CUDA handles before Vulkan.
        unsafe {
            if self.timeline != vk::Semaphore::null() {
                self.device.destroy_semaphore(self.timeline, None);
            }
            self.device.destroy_buffer(self.raw, None);
            if self.memory != vk::DeviceMemory::null() {
                self.device.free_memory(self.memory, None);
            }
        }
    }
}

impl Allocation {
    fn picture(
        device: &wgpu::Device,
        layout: Layout,
        remaining: u64,
    ) -> Result<Option<Arc<Picture>>, ()> {
        // SAFETY: create a dedicated allocation on the presenter's own adapter.
        // Every handle is owned immediately, including partially initialized paths.
        let (owner, family) = unsafe {
            let hal = device.as_hal::<Vulkan>().ok_or(())?;
            let d = hal.raw_device();
            let instance = hal.shared_instance().raw_instance();
            let physical = hal.raw_physical_device();
            let mut id = vk::PhysicalDeviceIDProperties::default();
            instance.get_physical_device_properties2(
                physical,
                &mut vk::PhysicalDeviceProperties2::default().push_next(&mut id),
            );
            let mut external = vk::ExternalMemoryBufferCreateInfo::default().handle_types(MEMORY);
            let info = vk::BufferCreateInfo::default()
                .size(layout.bytes)
                .usage(vk::BufferUsageFlags::STORAGE_BUFFER)
                .sharing_mode(vk::SharingMode::EXCLUSIVE)
                .push_next(&mut external);
            let raw = d.create_buffer(&info, None).map_err(|_| ())?;
            let req = d.get_buffer_memory_requirements(raw);
            let mut owner = Self {
                bytes: req.size,
                device: d.clone(),
                raw,
                memory: vk::DeviceMemory::null(),
                timeline: vk::Semaphore::null(),
                value: AtomicU64::new(0),
                mapping: None,
            };
            // The driver may round up beyond the usable buffer length.
            if req.size > remaining {
                return Ok(None);
            }
            let props = instance.get_physical_device_memory_properties(physical);
            let index = (0..props.memory_type_count)
                .find(|i| {
                    let flags = props.memory_types[*i as usize].property_flags;
                    req.memory_type_bits & (1 << i) != 0
                        && flags.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
                        && !flags.contains(vk::MemoryPropertyFlags::HOST_VISIBLE)
                })
                .ok_or(())?;
            let mut export = vk::ExportMemoryAllocateInfo::default().handle_types(MEMORY);
            let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().buffer(raw);
            let alloc = vk::MemoryAllocateInfo::default()
                .allocation_size(req.size)
                .memory_type_index(index)
                .push_next(&mut export)
                .push_next(&mut dedicated);
            owner.memory = d.allocate_memory(&alloc, None).map_err(|_| ())?;
            d.bind_buffer_memory(raw, owner.memory, 0).map_err(|_| ())?;
            let mut sem_export = vk::ExportSemaphoreCreateInfo::default().handle_types(SEMAPHORE);
            let mut ty =
                vk::SemaphoreTypeCreateInfo::default().semaphore_type(vk::SemaphoreType::TIMELINE);
            owner.timeline = d
                .create_semaphore(
                    &vk::SemaphoreCreateInfo::default()
                        .push_next(&mut sem_export)
                        .push_next(&mut ty),
                    None,
                )
                .map_err(|_| ())?;
            let mem_fd = OwnedFd::from_raw_fd(
                khr::external_memory_fd::Device::new(instance, d)
                    .get_memory_fd(
                        &vk::MemoryGetFdInfoKHR::default()
                            .memory(owner.memory)
                            .handle_type(MEMORY),
                    )
                    .map_err(|_| ())?,
            );
            let sem_fd = OwnedFd::from_raw_fd(
                khr::external_semaphore_fd::Device::new(instance, d)
                    .get_semaphore_fd(
                        &vk::SemaphoreGetFdInfoKHR::default()
                            .semaphore(owner.timeline)
                            .handle_type(SEMAPHORE),
                    )
                    .map_err(|_| ())?,
            );
            owner.mapping = Some(
                cuda::Mapping::import(id.device_uuid, mem_fd, sem_fd, req.size, layout.bytes)
                    .ok_or(())?,
            );
            (Arc::new(owner), hal.queue_family_index())
        };
        let lease = owner.clone();
        // SAFETY: same device, length and usage. CUDA cleared all bytes before wrapping.
        let buffer = unsafe {
            let hal = wgpu::hal::vulkan::Buffer::from_raw_externally_owned(
                owner.raw,
                Box::new(move || drop(lease)),
            );
            device.create_buffer_from_hal::<Vulkan>(
                hal,
                &wgpu::BufferDescriptor {
                    label: Some("dawnsight-nvdec"),
                    size: layout.bytes,
                    usage: wgpu::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                },
            )
        };
        Ok(Some(Arc::new(Picture {
            layout,
            buffer,
            device: owner.device.clone(),
            raw: owner.raw,
            family,
            shared: Some(owner),
        })))
    }

    fn idle(&self) -> Option<bool> {
        // SAFETY: allocation retains the live device semaphore. A busy GPU must
        // not block the decoder, even if the frame has been dropped by the UI.
        let done = unsafe { self.device.get_semaphore_counter_value(self.timeline) }.ok()?;
        Some(done >= self.value.load(Ordering::Acquire))
    }

    fn write(&self, p: &MappedPicture, pitch: u32) -> Option<()> {
        let previous = self.value.load(Ordering::Acquire);
        let next = previous.checked_add(1)?;
        // SAFETY: called synchronously while the surface is mapped. Pool owns the
        // sole picture reference and the last Vulkan submission is complete.
        unsafe {
            self.mapping
                .as_ref()?
                .write(p, pitch as usize, previous, next)?;
        }
        self.value.store(next, Ordering::Release);
        Some(())
    }

    // One timeline per slot. A discarded frame needs no consumer handshake,
    // and a paused frame can be submitted repeatedly, each with a new value.
    pub(super) fn submit(&self, queue: &wgpu::Queue, commands: [wgpu::CommandBuffer; 3]) -> bool {
        let current = self.value.load(Ordering::Acquire);
        let Some(next) = current.checked_add(1) else {
            return false;
        };
        // SAFETY: the sole submitting thread for this queue is the presenter.
        // Both semaphore operations belong to the acquire/draw/release batch.
        unsafe {
            let Some(hal) = queue.as_hal::<Vulkan>() else {
                return false;
            };
            hal.add_wait_semaphore(
                self.timeline,
                Some(current),
                vk::PipelineStageFlags::ALL_COMMANDS,
            );
            hal.add_signal_semaphore(self.timeline, Some(next));
        }
        if queue.submit(commands).is_none() {
            // Validation may reject the submission before the HAL consumed them.
            // SAFETY: no other submitter can stage work here.
            if let Some(hal) = unsafe { queue.as_hal::<Vulkan>() } {
                hal.remove_wait_semaphore(self.timeline);
                hal.remove_signal_semaphore(self.timeline);
            }
            return false;
        }
        self.value.store(next, Ordering::Release);
        true
    }
}

fn layout(size: [u32; 2], depth: u32, limit: u64) -> Option<Layout> {
    let [width, height] = size;
    if width == 0 || height == 0 {
        return None;
    }
    let (mode, bytes_per_sample) = match depth {
        8 => (3, 1),
        10 => (4, 2),
        _ => return None,
    };
    let pitch = width
        .checked_next_multiple_of(2)?
        .checked_mul(bytes_per_sample)?
        .checked_next_multiple_of(256)?;
    let uv = height.checked_next_multiple_of(2)?.checked_mul(pitch)?;
    let bytes = u64::from(uv.checked_add(height.div_ceil(2).checked_mul(pitch)?)?);
    (bytes <= limit.min(MAX_BYTES)).then_some(Layout {
        mode,
        size,
        pitches: [pitch; 2],
        offsets: [0, uv],
        bytes,
        has_padding: true,
    })
}

fn remaining(sizes: impl Iterator<Item = u64>) -> u64 {
    let (count, bytes) = sizes.fold((0, MAX_BYTES), |(n, left), b| {
        (n + 1, left.saturating_sub(b))
    });
    if count < MAX_SLOTS {
        bytes
    } else {
        0
    }
}

#[derive(Default)]
struct Pool {
    slots: Vec<Arc<Picture>>,
    disabled: bool,
    busy: bool,
}

impl Pool {
    fn transfer(&mut self, device: &wgpu::Device, p: &MappedPicture) -> Option<Arc<Picture>> {
        if self.disabled || p.color.transfer != Transfer::Sdr {
            return None;
        }
        let limit = device.limits().max_storage_buffer_binding_size;
        let layout = layout([p.size.0, p.size.1], p.bit_depth, limit)?;
        let result = self.acquire(device, layout, p);
        match result {
            Ok(picture) => {
                if picture.is_none() && !self.busy {
                    tracing::debug!("NVDEC shared pool busy, using texture upload");
                }
                self.busy = picture.is_none();
                picture
            }
            Err(()) => {
                tracing::warn!(
                    "NVDEC shared buffer unavailable, using texture uploads for this decoder"
                );
                self.disabled = true;
                self.slots.clear();
                None
            }
        }
    }

    fn acquire(
        &mut self,
        device: &wgpu::Device,
        layout: Layout,
        p: &MappedPicture,
    ) -> Result<Option<Arc<Picture>>, ()> {
        self.slots.retain(|slot| {
            Arc::strong_count(slot) > 1
                || (slot.layout.size == layout.size && slot.layout.mode == layout.mode)
        });
        for slot in &mut self.slots {
            // A previous-size frame can be released after retain() above.
            if slot.layout.size != layout.size || slot.layout.mode != layout.mode {
                continue;
            }
            if let Some(picture) = Arc::get_mut(slot) {
                let owner = picture.shared.as_ref().ok_or(())?;
                if owner.idle().ok_or(())? {
                    owner.write(p, layout.pitches[0]).ok_or(())?;
                    return Ok(Some(slot.clone()));
                }
            }
        }
        let budget = remaining(
            self.slots
                .iter()
                .map(|slot| slot.shared.as_ref().map_or(MAX_BYTES, |owner| owner.bytes)),
        );
        if budget < layout.bytes {
            return Ok(None);
        }
        let Some(picture) = Allocation::picture(device, layout, budget)? else {
            return Ok(None);
        };
        picture
            .shared
            .as_ref()
            .ok_or(())?
            .write(p, layout.pitches[0])
            .ok_or(())?;
        self.slots.push(picture.clone());
        Ok(Some(picture))
    }
}

pub(super) fn output(device: Weak<wgpu::Device>) -> NvdecOutput {
    NvdecOutput::new(move || {
        let device = device.clone();
        let mut pool = Pool::default();
        move |p| {
            let device = device.upgrade()?;
            pool.transfer(&device, p)
        }
    })
}

#[test]
fn checked_layout_and_pool_limits() {
    let odd = layout([49, 33], 10, u64::MAX).unwrap();
    assert_eq!(
        (odd.pitches, odd.offsets, odd.bytes),
        ([256; 2], [0, 34 * 256], 51 * 256)
    );
    assert_eq!(layout([3840, 2160], 10, u64::MAX).unwrap().bytes, 24883200);
    assert!(layout([320, 240], 8, 1024).is_none());
    assert!(layout([u32::MAX, 2], 10, u64::MAX).is_none());
    assert!(layout([1, 0], 8, u64::MAX).is_none());
    assert!(layout([640, 480], 12, u64::MAX).is_none());
    assert_eq!(remaining([1; MAX_SLOTS].into_iter()), 0);
    assert_eq!(remaining([MAX_BYTES].into_iter()), 0);
    assert_eq!(remaining([u64::MAX].into_iter()), 0);
    assert_eq!(remaining([1; MAX_SLOTS - 1].into_iter()), MAX_BYTES - 9);
}
