//! Stable sRGB Iced UI composition into SDR or HDR presentation surfaces.

use std::borrow::Cow;

use iced_wgpu::wgpu;

use super::gpu_host::LoadOp;

// Keep one set of Iced pipelines across SDR and EDR. Use the BGRA sRGB view
// MoltenVK and Windows drivers present natively (DWM's own format) so
// ordinary frames need no UI intermediate.
pub(crate) const SDR_UI_FORMAT: wgpu::TextureFormat =
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        wgpu::TextureFormat::Bgra8UnormSrgb
    } else {
        wgpu::TextureFormat::Rgba8UnormSrgb
    };
pub(crate) const HDR_TARGET_FORMAT: wgpu::TextureFormat =
    wgpu::TextureFormat::Rgba16Float;

const HDR_OVERLAY_SHADER: &str = include_str!("shader/hdr_overlay.wgsl");

/// Lazily-created composition state owned by one hosted surface.
#[derive(Default)]
pub(crate) struct HdrOverlaySurface {
    pipeline: Option<Pipeline>,
    target: Option<Target>,
}

impl HdrOverlaySurface {
    pub(crate) fn ensure(
        &mut self,
        device: &wgpu::Device,
        size: wgpu::Extent3d,
        output_format: wgpu::TextureFormat,
        white_scale: f32,
    ) {
        if self.pipeline.as_ref().is_none_or(|pipeline| {
            pipeline.output_format != output_format
                || pipeline.white_scale != white_scale
        }) {
            self.pipeline =
                Some(Pipeline::new(device, output_format, white_scale));
            // Bind groups belong to the pipeline's exact layout generation.
            self.target = None;
        }

        if same_size(self.target.as_ref().map(|target| target.size), size) {
            return;
        }

        let pipeline = self
            .pipeline
            .as_ref()
            .expect("HDR overlay pipeline must exist");
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ferrex.hdr_overlay.sdr_texture"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SDR_UI_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ferrex.hdr_overlay.sdr_bind_group"),
            layout: &pipeline.texture_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        });

        self.target = Some(Target {
            size,
            _texture: texture,
            view,
            bind_group,
        });
    }

    /// Drops the size-dependent texture generation during surface reconfigure.
    pub(crate) fn reset_target(&mut self) {
        self.target = None;
    }

    pub(crate) fn view(&self) -> &wgpu::TextureView {
        &self
            .target
            .as_ref()
            .expect("HDR overlay target must be ensured before rendering")
            .view
    }

    pub(crate) fn encode_composite(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        destination: &wgpu::TextureView,
        load_op: LoadOp,
    ) {
        let pipeline = self
            .pipeline
            .as_ref()
            .expect("HDR overlay pipeline must be ensured before composition");
        let target = self
            .target
            .as_ref()
            .expect("HDR overlay target must be ensured before composition");

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ferrex.hdr_overlay.composite_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: destination,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    // Preserve host-rendered video only when the host asked us
                    // to load it. A clear plan must initialize the acquired
                    // R16F image before premultiplied overlay blending; the SDR
                    // intermediate already carries the converted background.
                    load: composite_load_op(load_op),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        pass.set_pipeline(&pipeline.render_pipeline);
        pass.set_bind_group(0, &target.bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn composite_load_op(load_op: LoadOp) -> wgpu::LoadOp<wgpu::Color> {
    match load_op {
        LoadOp::Clear => wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        LoadOp::Load => wgpu::LoadOp::Load,
    }
}

struct Pipeline {
    output_format: wgpu::TextureFormat,
    white_scale: f32,
    texture_layout: wgpu::BindGroupLayout,
    render_pipeline: wgpu::RenderPipeline,
}

impl Pipeline {
    fn new(
        device: &wgpu::Device,
        output_format: wgpu::TextureFormat,
        white_scale: f32,
    ) -> Self {
        let texture_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("ferrex.hdr_overlay.texture_layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float {
                            filterable: false,
                        },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                }],
            });
        let layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ferrex.hdr_overlay.pipeline_layout"),
                bind_group_layouts: &[&texture_layout],
                push_constant_ranges: &[],
            });
        let shader =
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("ferrex.hdr_overlay.shader"),
                source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(
                    HDR_OVERLAY_SHADER,
                )),
            });
        let render_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("ferrex.hdr_overlay.pipeline"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options:
                        wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: output_format,
                        blend: Some(
                            wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
                        ),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions {
                        constants: &[("ui_scale", f64::from(white_scale))],
                        ..Default::default()
                    },
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            });

        Self {
            output_format,
            white_scale,
            texture_layout,
            render_pipeline,
        }
    }
}

struct Target {
    size: wgpu::Extent3d,
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

fn same_size(
    current: Option<wgpu::Extent3d>,
    requested: wgpu::Extent3d,
) -> bool {
    current == Some(requested)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_cache_is_reused_only_for_the_same_extent() {
        let full_hd = wgpu::Extent3d {
            width: 1920,
            height: 1080,
            depth_or_array_layers: 1,
        };
        let ultra_hd = wgpu::Extent3d {
            width: 3840,
            height: 2160,
            depth_or_array_layers: 1,
        };

        assert!(same_size(Some(full_hd), full_hd));
        assert!(!same_size(None, full_hd));
        assert!(!same_size(Some(full_hd), ultra_hd));
    }

    #[test]
    fn clear_plan_initializes_hdr_destination_before_overlay_blending() {
        assert!(matches!(
            composite_load_op(LoadOp::Clear),
            wgpu::LoadOp::Clear(color) if color == wgpu::Color::TRANSPARENT
        ));
        assert!(matches!(
            composite_load_op(LoadOp::Load),
            wgpu::LoadOp::Load
        ));
    }
}
