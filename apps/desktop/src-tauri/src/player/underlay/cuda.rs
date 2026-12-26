//! CUDA driver ABI used only inside NVDEC's mapped-surface callback on 64-bit Linux.
//! The decoder already loaded the driver. No SDK, link dependency or extra context.
//! https://docs.nvidia.com/cuda/cuda-driver-api/group__CUDA__EXTRES__INTEROP.html
use alhazen_core::nvdec::MappedPicture;
use libloading::Library;
use std::os::fd::{AsRawFd, IntoRawFd, OwnedFd};
use std::sync::OnceLock;

const OPAQUE_FD: u32 = 1;
const DEDICATED: u32 = 1;
const TIMELINE_FD: u32 = 9;
const DEVICE: u32 = 2;

// Handle unions in cuda.h have size 16 and pointer alignment on LP64. Only
// the low int is used for an FD on the supported little-endian targets.
#[repr(C)]
#[derive(Default)]
struct MemoryDesc {
    kind: u32,
    handle: [u64; 2],
    size: u64,
    flags: u32,
    reserved: [u32; 16],
}

#[repr(C)]
#[derive(Default)]
struct BufferDesc {
    offset: u64,
    size: u64,
    flags: u32,
    reserved: [u32; 16],
}

#[repr(C)]
#[derive(Default)]
struct SemaphoreDesc {
    kind: u32,
    handle: [u64; 2],
    flags: u32,
    reserved: [u32; 16],
}

#[repr(C)]
#[derive(Default)]
struct Plane {
    offset: [usize; 2],
    kind: u32,
    host: usize,
    device: u64,
    array: usize,
    pitch: usize,
}

#[repr(C)]
struct Copy2D {
    src: Plane,
    dst: Plane,
    width: usize,
    rows: usize,
}

// Both signal and wait take a fence value first, then zeroed unused fields.
// One element only (no array stride), with space for both reserved tails.
#[repr(C)]
struct FenceParams {
    value: u64,
    unused: [u64; 31],
}
type FenceOp = unsafe extern "C" fn(*const usize, *const FenceParams, u32, usize) -> i32;

struct Driver {
    context: unsafe extern "C" fn(*mut usize) -> i32,
    device: unsafe extern "C" fn(*mut i32) -> i32,
    uuid: unsafe extern "C" fn(*mut u8, i32) -> i32,
    push: unsafe extern "C" fn(usize) -> i32,
    pop: unsafe extern "C" fn(*mut usize) -> i32,
    import: unsafe extern "C" fn(*mut usize, *const MemoryDesc) -> i32,
    map: unsafe extern "C" fn(*mut u64, usize, *const BufferDesc) -> i32,
    free: unsafe extern "C" fn(u64) -> i32,
    destroy: unsafe extern "C" fn(usize) -> i32,
    import_sem: unsafe extern "C" fn(*mut usize, *const SemaphoreDesc) -> i32,
    destroy_sem: unsafe extern "C" fn(usize) -> i32,
    wait: FenceOp,
    signal: FenceOp,
    clear: unsafe extern "C" fn(u64, u8, usize) -> i32,
    copy: unsafe extern "C" fn(*const Copy2D) -> i32,
    sync: unsafe extern "C" fn(usize) -> i32,
    _library: Library,
}

impl Driver {
    fn get() -> Option<&'static Self> {
        static DRIVER: OnceLock<Option<Driver>> = OnceLock::new();
        // SAFETY: CUDA driver API signatures above. The process-lifetime library
        // keeps the symbols valid. Missing entry points disable this path.
        DRIVER
            .get_or_init(|| unsafe {
                let lib = Library::new("libcuda.so.1").ok()?;
                Some(Self {
                    context: *lib.get(c"cuCtxGetCurrent").ok()?,
                    device: *lib.get(c"cuCtxGetDevice").ok()?,
                    uuid: *lib.get(c"cuDeviceGetUuid_v2").ok()?,
                    push: *lib.get(c"cuCtxPushCurrent_v2").ok()?,
                    pop: *lib.get(c"cuCtxPopCurrent_v2").ok()?,
                    import: *lib.get(c"cuImportExternalMemory").ok()?,
                    map: *lib.get(c"cuExternalMemoryGetMappedBuffer").ok()?,
                    free: *lib.get(c"cuMemFree_v2").ok()?,
                    destroy: *lib.get(c"cuDestroyExternalMemory").ok()?,
                    import_sem: *lib.get(c"cuImportExternalSemaphore").ok()?,
                    destroy_sem: *lib.get(c"cuDestroyExternalSemaphore").ok()?,
                    wait: *lib.get(c"cuWaitExternalSemaphoresAsync").ok()?,
                    signal: *lib.get(c"cuSignalExternalSemaphoresAsync").ok()?,
                    clear: *lib.get(c"cuMemsetD8_v2").ok()?,
                    copy: *lib.get(c"cuMemcpy2D_v2").ok()?,
                    sync: *lib.get(c"cuStreamSynchronize").ok()?,
                    _library: lib,
                })
            })
            .as_ref()
    }
}

fn check(code: i32, operation: &'static str) -> Option<()> {
    if code == 0 {
        Some(())
    } else {
        tracing::debug!(code, operation, "CUDA interop unavailable");
        None
    }
}

pub(super) struct Mapping {
    api: &'static Driver,
    context: usize,
    memory: usize,
    ptr: u64,
    semaphore: usize,
    length: usize,
}

impl Mapping {
    pub(super) fn import(
        uuid: [u8; 16],
        memory: OwnedFd,
        semaphore: OwnedFd,
        allocation: u64,
        bytes: u64,
    ) -> Option<Self> {
        let api = Driver::get()?;
        let (mut dev, mut context, mut actual) = (0, 0, [0u8; 16]);
        // SAFETY: writable outputs. The calling decoder owns the current primary
        // context and retains it for the process lifetime. Never select device 0
        // on behalf of a renderer on another adapter.
        unsafe {
            check((api.context)(&mut context), "context")?;
            check((api.device)(&mut dev), "device")?;
            check((api.uuid)(actual.as_mut_ptr(), dev), "uuid")?;
        }
        if context == 0 || uuid == [0; 16] || actual != uuid || bytes > allocation {
            return None;
        }
        let mut m = Self {
            api,
            context,
            memory: 0,
            ptr: 0,
            semaphore: 0,
            length: usize::try_from(bytes).ok()?,
        };
        let desc = MemoryDesc {
            kind: OPAQUE_FD,
            handle: [memory.as_raw_fd() as u64, 0],
            size: allocation,
            flags: DEDICATED,
            ..Default::default()
        };
        let map = BufferDesc {
            size: bytes,
            ..Default::default()
        };
        let sem = SemaphoreDesc {
            kind: TIMELINE_FD,
            handle: [semaphore.as_raw_fd() as u64, 0],
            ..Default::default()
        };
        // SAFETY: dedicated Vulkan allocation and timeline on this UUID. Each
        // successful import consumes exactly its FD. Drop unwinds partial imports.
        unsafe {
            check((api.import)(&mut m.memory, &desc), "import memory")?;
            let _ = memory.into_raw_fd();
            check((api.map)(&mut m.ptr, m.memory, &map), "map memory")?;
            check((api.import_sem)(&mut m.semaphore, &sem), "import timeline")?;
            let _ = semaphore.into_raw_fd();
            let cleared = (api.clear)(m.ptr, 0, m.length);
            let synced = (api.sync)(0);
            check(cleared, "initialize padding")?;
            check(synced, "initialize buffer")?;
        }
        Some(m)
    }

    // Safety: picture must still be mapped by NVDEC, and the caller must have
    // exclusive access to this allocation after the previous Vulkan signal.
    pub(super) unsafe fn write(
        &self,
        p: &MappedPicture,
        pitch: usize,
        previous: u64,
        next: u64,
    ) -> Option<()> {
        let api = self.api;
        let mut ctx = 0;
        // SAFETY: writable output and an active NVDEC callback.
        check(unsafe { (api.context)(&mut ctx) }, "current context")?;
        if ctx != self.context {
            return None;
        }
        let (w, h) = (p.size.0 as usize, p.size.1 as usize);
        let bps = match p.bit_depth {
            8 => 1,
            10 => 2,
            _ => return None,
        };
        let rows = h.next_multiple_of(2);
        let uv = w.div_ceil(2) * 2 * bps;
        if p.pitch < uv || pitch < uv || pitch.checked_mul(rows + h.div_ceil(2))? > self.length {
            return None;
        }
        let src = p.device_address();
        let chroma = src.checked_add(p.pitch.checked_mul(rows)? as u64)?;
        let copy = |from, to, width, rows| {
            let rect = Copy2D {
                src: Plane {
                    kind: DEVICE,
                    device: from,
                    pitch: p.pitch,
                    ..Default::default()
                },
                dst: Plane {
                    kind: DEVICE,
                    device: to,
                    pitch,
                    ..Default::default()
                },
                width,
                rows,
            };
            // SAFETY: both planes bounded above, same active device and context.
            check(unsafe { (api.copy)(&rect) }, "copy plane")
        };
        let fence = |op: FenceOp, value| {
            let params = FenceParams {
                value,
                unused: [0; 31],
            };
            // SAFETY: one live imported timeline semaphore, default CUDA stream.
            check(unsafe { op(&self.semaphore, &params, 1, 0) }, "timeline")
        };
        let queued = (|| {
            if previous != 0 {
                fence(api.wait, previous)?;
            }
            copy(src, self.ptr, w * bps, h)?;
            copy(chroma, self.ptr + (pitch * rows) as u64, uv, h.div_ceil(2))?;
            fence(api.signal, next)
        })();
        // SAFETY: even a partial write must finish before NVDEC unmaps the picture.
        check(unsafe { (api.sync)(0) }, "finish frame")?;
        queued
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        let d = self.api;
        // SAFETY: last owner after GPU completion, possibly on the render thread.
        // Balance push/pop without changing the caller's CUDA context.
        unsafe {
            if check((d.push)(self.context), "push context").is_none() {
                return;
            }
            if self.semaphore != 0 {
                let _ = check((d.destroy_sem)(self.semaphore), "destroy timeline");
            }
            if self.ptr != 0 {
                let _ = check((d.free)(self.ptr), "unmap");
            }
            if self.memory != 0 {
                let _ = check((d.destroy)(self.memory), "destroy memory");
            }
            let mut popped = 0;
            let _ = check((d.pop)(&mut popped), "pop context");
        }
    }
}

#[cfg(target_pointer_width = "64")]
#[test]
fn lp64_driver_layouts() {
    use std::mem::{offset_of, size_of};
    assert_eq!(offset_of!(MemoryDesc, size), 24);
    assert_eq!(size_of::<MemoryDesc>(), 104);
    assert_eq!(size_of::<SemaphoreDesc>(), 96);
    assert_eq!(size_of::<BufferDesc>(), 88);
    assert_eq!(size_of::<Copy2D>(), 128);
    assert_eq!(offset_of!(Copy2D, width), 112);
}
