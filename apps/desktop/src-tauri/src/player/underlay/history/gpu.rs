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

// The fourth channel is unused for video. Keeping RGB24 also lets the
// worker copy whole rows, independent of the window's BGRA/RGBA order.
fn packed_width(width: u32) -> u32 {
    (3 * width).div_ceil(4)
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
    // Width is even, so at most two bytes per row are padding.
    let (width, height) = (tex.width() * 4 / 3, tex.height());
    let pitch = stride(tex.width()) as usize;
    let pixels = buf.slice(..).get_mapped_range().ok()?;
    let mut frames = Vec::with_capacity(4);
    for (picture, image) in pictures
        .into_iter()
        .zip(pixels.chunks_exact(pitch * height as usize))
    {
        let row_bytes = width as usize * 3;
        let mut data = Vec::with_capacity(row_bytes * height as usize);
        for row in image.chunks_exact(pitch) {
            data.extend_from_slice(&row[..row_bytes]);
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
    input: wgpu::TextureView,
    resident: Vec<Arc<wgpu::Texture>>,
    preview: wgpu::TextureView,
    reduce: wgpu::RenderPipeline,
    pack: wgpu::RenderPipeline,
    group: wgpu::BindGroup,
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
            let input = target(&v.device, size, format).create_view(&Default::default());
            let preview = target(&v.device, (64, 36), output).create_view(&Default::default());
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
            let pack = video_pipeline(&v.device, output, &layout, &shader, "pack_rgb");
            let group = v.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&input),
                }],
            });
            Self {
                size,
                input,
                resident: vec![],
                preview,
                reduce,
                pack,
                group,
                slots,
                spare,
            }
        })
    }

    fn render(&self, v: &VideoRenderer, texture: &wgpu::Texture, buf: &wgpu::Buffer) -> bool {
        if !v.draw_region(&self.input, None) {
            return false;
        }
        let mut enc = v.device.create_command_encoder(&Default::default());
        draw_video(&mut enc, &self.preview, Some((&self.reduce, &self.group)));
        draw_video(
            &mut enc,
            &texture.create_view(&Default::default()),
            Some((&self.pack, &self.group)),
        );
        copy(&mut enc, self.preview.texture(), buf, 0);
        v.queue.submit([enc.finish()]).is_some()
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
            let size = (packed_width(self.size.0), self.size.1);
            let Some(t) = checked(&v.device, || {
                target(&v.device, size, wgpu::TextureFormat::Rgba8Unorm)
            }) else {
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
        if !self.render(v, &texture, &buf) {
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

#[test]
fn rgb_rows_keep_their_width_and_bound_the_resident_pixel_bytes() {
    for width in (64..=854).step_by(2) {
        let packed = packed_width(width);
        assert_eq!(packed * 4 / 3, width);
        assert!(stride(packed) >= 3 * width);
    }
    let resident = (SLOTS + 2) * packed_width(854) as usize * 480 * 4;
    let scratch = 854 * 480 * 4 + 64 * 36 * 4;
    assert!(resident + scratch < 76 * 1024 * 1024);
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires a Vulkan software implementation such as lavapipe"]
fn software_adapter_checks_rgb_packing_for_both_channel_orders() {
    use super::super::PresentationDevice;
    use wgpu::TextureFormat::{Bgra8Unorm, Rgba8Unorm};
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    for format in [Bgra8Unorm, Rgba8Unorm] {
        // Exercise the shader directly. Desktop software adapters skip history.
        let opened = PresentationDevice::open(&instance, None, true).unwrap();
        let mut video = VideoRenderer::new(opened.device, opened.queue, format, opened.sharing);
        for width in [64, 66, 852, 854] {
            let height = 36;
            let pixels = (0..width * height)
                .map(|i| [i as u8, (i / 5) as u8, (i / 13) as u8, 255])
                .collect::<Vec<_>>();
            let expected = pixels
                .iter()
                .flat_map(|p| [p[2], p[1], p[0]])
                .collect::<Vec<_>>();
            let frame = alhazen_core::VideoFrame::Bgra {
                width,
                height,
                bgra: pixels.into_flattened().into(),
                pts: Duration::ZERO,
            };
            assert!(video.update(Some(frame)));
            let pool = Pool::create(&video, (width, height), format).unwrap();
            let tex = target(&video.device, (packed_width(width), height), Rgba8Unorm);
            let preview = staging(&video.device, 64 * 36 * 4);
            assert!(pool.render(&video, &tex, &preview));
            let size = stride(tex.width()) * height;
            let buf = staging(&video.device, size * 4);
            let mut enc = video.device.create_command_encoder(&Default::default());
            for i in 0..4 {
                copy(&mut enc, &tex, &buf, i * size);
            }
            let submission = video.queue.submit([enc.finish()]).unwrap();
            buf.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
            video
                .device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: Some(Duration::from_secs(5)),
                })
                .unwrap();
            let picture = Picture {
                pts: Duration::ZERO,
                preview: [0; PREVIEW_BYTES],
                texture: Arc::new(tex),
            };
            let frames = unpack(buf, [&picture; 4], 0).unwrap();
            for f in frames {
                assert_eq!((f.width, f.height), (width, height));
                assert!(f.data == expected, "{format:?}, {width} pixels");
            }
        }
    }
}
