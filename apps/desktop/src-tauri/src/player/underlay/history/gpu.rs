//! The staging buffers contain downsized video only. Never keep a decoder
//! surface, swapchain view, window chrome or a WebView texture in history.
use super::super::{draw_video, tex_entry, video_pipeline};
use super::*;

pub(super) fn dimensions((w, h): (u32, u32)) -> Option<(u32, u32)> {
    if w < 64 || h < 36 {
        return None;
    }
    let factor = (854. / f64::from(w)).min(480. / f64::from(h)).min(1.);
    let size = (
        (f64::from(w) * factor).round() as u32 & !1,
        (f64::from(h) * factor).round() as u32 & !1,
    );
    (size.0 >= 64 && size.1 >= 36).then_some(size)
}

fn stride(width: u32) -> u32 {
    (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
}

pub(super) fn unpack(
    buf: wgpu::Buffer,
    pictures: [&Picture; 4],
    start: u64,
) -> Option<[RgbFrame; 4]> {
    let tex = &pictures[0].texture;
    let (width, height) = (tex.width(), tex.height());
    let pitch = stride(width) as usize;
    let bgra = tex.format() == wgpu::TextureFormat::Bgra8Unorm;
    let pixels = buf.slice(..).get_mapped_range().ok()?;
    let mut frames = Vec::with_capacity(4);
    for (picture, image) in pictures
        .into_iter()
        .zip(pixels.chunks_exact(pitch * height as usize))
    {
        let mut data = vec![0u8; (width * height * 3) as usize];
        for (row, dst) in image
            .chunks_exact(pitch)
            .zip(data.chunks_exact_mut(width as usize * 3))
        {
            for (src, pixel) in row
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst.as_chunks_mut::<3>().0)
            {
                *pixel = if bgra {
                    [src[2], src[1], src[0]]
                } else {
                    [src[0], src[1], src[2]]
                };
            }
        }
        frames.push(RgbFrame {
            pts_ms: ms(picture.pts).checked_sub(start)?,
            width,
            height,
            data,
        });
    }
    drop(pixels);
    buf.unmap();
    frames.try_into().ok()
}

// On native wgpu these scopes are resolved when popped. Never wait for
// GPU completion on the presenter thread. A rejected allocation disables
// only this optional path for the life of the surface.
fn checked<T>(device: &wgpu::Device, make: impl FnOnce() -> T) -> Option<T> {
    let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let invalid = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let result = make();
    let validation = pollster::block_on(invalid.pop());
    let memory = pollster::block_on(oom.pop());
    (validation.is_none() && memory.is_none()).then_some(result)
}

fn target(
    device: &wgpu::Device,
    (width, height): (u32, u32),
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("visual-history"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

fn staging(device: &wgpu::Device, size: u32) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("visual-staging"),
        size: u64::from(size),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn copy(enc: &mut wgpu::CommandEncoder, tex: &wgpu::Texture, buf: &wgpu::Buffer, offset: u32) {
    enc.copy_texture_to_buffer(
        tex.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: offset.into(),
                bytes_per_row: Some(stride(tex.width())),
                rows_per_image: None,
            },
        },
        tex.size(),
    );
}

pub(super) fn read(v: &VideoRenderer, job: Read) -> bool {
    let tex = &job.pictures[0];
    let size = stride(tex.width()) * tex.height();
    let Some(out) = checked(&v.device, || staging(&v.device, 4 * size)) else {
        return false;
    };
    let mut enc = v.device.create_command_encoder(&Default::default());
    for (i, tex) in job.pictures.iter().enumerate() {
        copy(&mut enc, tex, &out, i as u32 * size);
    }
    if v.queue.submit([enc.finish()]).is_none() {
        return false;
    }
    out.clone()
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |r| {
            if r.is_ok() {
                let _ = job.reply.send(out);
            }
        });
    true
}

pub(super) struct Pool {
    pub(super) size: (u32, u32),
    format: wgpu::TextureFormat,
    resident: Vec<Arc<wgpu::Texture>>,
    preview: wgpu::Texture,
    reduce: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    slots: mpsc::Receiver<wgpu::Buffer>,
    spare: mpsc::Sender<wgpu::Buffer>,
}

impl Pool {
    pub(super) fn create(
        v: &VideoRenderer,
        size: (u32, u32),
        format: wgpu::TextureFormat,
    ) -> Option<Self> {
        checked(&v.device, || {
            let (spare, slots) = mpsc::channel();
            for _ in 0..2 {
                let _ = spare.send(staging(&v.device, 64 * 36 * 4));
            }
            let output = wgpu::TextureFormat::Rgba8Unorm;
            let preview = target(&v.device, (64, 36), output);
            let layout = v
                .device
                .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: None,
                    entries: &[tex_entry(0)],
                });
            let shader = v.device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: None,
                source: wgpu::ShaderSource::Wgsl(include_str!("preview.wgsl").into()),
            });
            let reduce = video_pipeline(&v.device, output, &layout, &shader, "reduce");
            Self {
                size,
                format,
                resident: vec![],
                preview,
                reduce,
                layout,
                slots,
                spare,
            }
        })
    }

    pub(super) fn record(
        &mut self,
        v: &VideoRenderer,
        epoch: &VisualEpoch,
        pts: Duration,
        shared: &Arc<Shared>,
    ) -> bool {
        // Two staging slots bound work in flight. If a reader still owns
        // an old texture we skip sampling rather than stall presentation.
        let texture = if let Some(t) = self.resident.iter().find(|t| Arc::strong_count(t) == 1) {
            t.clone()
        } else if self.resident.len() < SLOTS + 2 {
            let Some(t) = checked(&v.device, || target(&v.device, self.size, self.format)) else {
                return false;
            };
            let t = Arc::new(t);
            self.resident.push(t.clone());
            t
        } else {
            return true;
        };
        let Ok(buf) = self.slots.try_recv() else {
            return true;
        };
        let view = texture.create_view(&Default::default());
        if !v.draw_region(&view, None) {
            return false;
        }
        let group = v.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        });
        let mut enc = v.device.create_command_encoder(&Default::default());
        draw_video(
            &mut enc,
            &self.preview.create_view(&Default::default()),
            Some((&self.reduce, &group)),
        );
        copy(&mut enc, &self.preview, &buf, 0);
        if v.queue.submit([enc.finish()]).is_none() {
            return false;
        }
        if let Ok(mut w) = shared.window.lock() {
            w.last = Some(pts);
        }
        let weak = Arc::downgrade(shared);
        let epoch = epoch.clone();
        let spare = self.spare.clone();
        buf.clone()
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |r| {
                if r.is_err() {
                    return;
                }
                let mut preview = [0; PREVIEW_BYTES];
                {
                    let Ok(pixels) = buf.slice(..).get_mapped_range() else {
                        return;
                    };
                    for (src, pixel) in pixels
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .zip(preview.as_chunks_mut::<3>().0)
                    {
                        pixel.copy_from_slice(&src[..3]);
                    }
                }
                buf.unmap();
                if let Some(shared) = weak.upgrade() {
                    if let Ok(mut w) = shared.window.try_lock() {
                        w.push(
                            &epoch,
                            Picture {
                                pts,
                                preview,
                                texture,
                            },
                        );
                    }
                    shared.ready.notify_all();
                }
                let _ = spare.send(buf);
            });
        true
    }
}
