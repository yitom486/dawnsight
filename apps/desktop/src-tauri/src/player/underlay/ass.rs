//! Final surface only. History and snapshots continue to draw the clean video.
use super::{create_plane_tex, fit_aspect_scale, VideoRenderer, Viewport};
use dawnsight_player::alhazen_backend::{AssBitmap, AssRenderer};
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Overlay {
    pub renderer: AssRenderer,
    current: Option<Arc<AssBitmap>>,
    pipeline: Option<wgpu::RenderPipeline>,
    texture: Option<(wgpu::Texture, wgpu::BindGroup)>,
}

impl Overlay {
    pub fn update(
        &mut self,
        video: &VideoRenderer,
        next: Option<Arc<AssBitmap>>,
        format: wgpu::TextureFormat,
    ) -> bool {
        if self
            .current
            .as_ref()
            .zip(next.as_ref())
            .is_some_and(|(a, b)| Arc::ptr_eq(a, b))
        {
            return false;
        }
        let Some(bitmap) = next else {
            self.texture = None;
            return self.current.take().is_some();
        };
        let device = &video.device;
        let pipeline = self
            .pipeline
            .get_or_insert_with(|| pipeline(device, format));
        let (w, h) = bitmap.size;
        if self
            .texture
            .as_ref()
            .is_none_or(|(tex, _)| (tex.width(), tex.height()) != bitmap.size)
        {
            let texture =
                create_plane_tex(device, "ass-crop", w, h, wgpu::TextureFormat::Rgba8Unorm);
            let view = texture.create_view(&Default::default());
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ass-group"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&video.sampler),
                    },
                ],
            });
            self.texture = Some((texture, group));
        }
        if let Some((tex, _)) = &self.texture {
            video.queue.write_texture(
                tex.as_image_copy(),
                &bitmap.rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(w * 4),
                    rows_per_image: Some(h),
                },
                tex.size(),
            );
        }
        self.current = Some(bitmap);
        true
    }

    pub fn draw(&self, video: &VideoRenderer, view: &wgpu::TextureView) -> bool {
        let (Some(image), Some(pipeline), Some((_, group)), Some(active)) =
            (&self.current, &self.pipeline, &self.texture, &video.current)
        else {
            return true;
        };
        let target = view.texture();
        let bounds = video.viewport.unwrap_or(Viewport {
            x: 0,
            y: 0,
            width: target.width(),
            height: target.height(),
        });
        if !bounds.fits((target.width(), target.height())) {
            return false;
        }
        let (vw, vh) = active.frame.size();
        let [sx, sy] = fit_aspect_scale(vw, vh, bounds.width, bounds.height);
        let mut encoder = video.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ass-present"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let axis = |base: u32, span: u32, scale: f32, start: u32, size: u32, canvas: u32| {
                let width = span as f32 * scale;
                let offset = base as f32
                    + (span as f32 - width) * 0.5
                    + width * start as f32 / canvas as f32;
                let extent =
                    (width * size as f32 / canvas as f32).min((base + span) as f32 - offset);
                (offset, extent)
            };
            let (x, w) = axis(
                bounds.x,
                bounds.width,
                sx,
                image.origin.0,
                image.size.0,
                image.canvas.0,
            );
            let (y, h) = axis(
                bounds.y,
                bounds.height,
                sy,
                image.origin.1,
                image.size.1,
                image.canvas.1,
            );
            if w <= 0.0 || h <= 0.0 {
                return false;
            }
            pass.set_viewport(x, y, w, h, 0., 1.);
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..3, 0..1);
        }
        video.queue.submit([encoder.finish()]).is_some()
    }
}

fn pipeline(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ass-overlay"),
        source: wgpu::ShaderSource::Wgsl(include_str!("ass.wgsl").into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("ass-overlay"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vertex"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some(if super::format_is_srgb(format) {
                "linear_rgb"
            } else {
                "display_rgb"
            }),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}
