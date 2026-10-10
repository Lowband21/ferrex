use super::AtmosphereMaterial;
use iced::{
    Rectangle,
    advanced::graphics::Viewport,
    wgpu,
    widget::shader::{Pipeline, Primitive},
};
use std::collections::HashMap;
use wgpu::util::DeviceExt;

#[derive(Debug, Clone)]
pub struct MaterialPrimitive {
    material: AtmosphereMaterial,
    key: u64,
}
impl MaterialPrimitive {
    pub(super) fn new(material: AtmosphereMaterial, key: u64) -> Self {
        Self { material, key }
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    bounds: [f32; 4],
    viewport_scene: [f32; 4],
    scene_source: [f32; 4],
    tint: [f32; 4],
    base: [f32; 4],
    options: [f32; 4],
}
#[derive(Debug)]
struct Texture {
    view: wgpu::TextureView,
    used: bool,
}
#[derive(Debug)]
struct Instance {
    texture_key: (u64, u32),
    buffer: wgpu::Buffer,
    group: wgpu::BindGroup,
    used: bool,
}
/// GPU resources belong to Iced's engine. Each widget/window has an independent
/// instance identity; immutable source textures can safely be shared.
/// A source/radius texture is shared across all cards and retired when unused.
#[derive(Debug)]
pub struct MaterialPipeline {
    draw: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    blur_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    textures: HashMap<(u64, u32), Texture>,
    instances: HashMap<u64, Instance>,
}
fn uniform(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}
fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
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
fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}
fn pipeline(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    source: &str,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Atmosphere material"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let layout =
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[layout],
            push_constant_ranges: &[],
        });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Atmosphere material"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview: None,
        cache: None,
    })
}
fn texture(device: &wgpu::Device, w: u32, h: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Shared atmosphere"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    })
}
impl Pipeline for MaterialPipeline {
    fn new(
        device: &wgpu::Device,
        _: &wgpu::Queue,
        format: wgpu::TextureFormat,
    ) -> Self {
        let layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: None,
                entries: &[uniform(0), texture_entry(1), sampler_entry(2)],
            });
        let blur_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: None,
                entries: &[texture_entry(0), sampler_entry(1), uniform(2)],
            });
        let draw = pipeline(
            device,
            &layout,
            include_str!("../../shaders/material.wgsl"),
            format,
        );
        let blur = pipeline(
            device,
            &blur_layout,
            include_str!("../../shaders/material_blur.wgsl"),
            wgpu::TextureFormat::Rgba8UnormSrgb,
        );
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: None,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            draw,
            blur,
            layout,
            blur_layout,
            sampler,
            textures: HashMap::new(),
            instances: HashMap::new(),
        }
    }
    fn trim(&mut self) {
        self.instances
            .retain(|_, v| std::mem::replace(&mut v.used, false));
        self.textures
            .retain(|_, v| std::mem::replace(&mut v.used, false));
    }
}
impl Primitive for MaterialPrimitive {
    type Pipeline = MaterialPipeline;
    fn prepare(
        &self,
        p: &mut MaterialPipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &Viewport,
    ) {
        let source = self.material.source.as_ref().map(|s| &*s.0);
        let (id, w, h, pixels) = source
            .map(|s| (s.id, s.width, s.height, s.pixels.as_slice()))
            .unwrap_or((0, 1, 1, &[0, 0, 0, 0]));
        let scene = self.material.scene;
        let cover = (scene.width / w as f32)
            .max(scene.height / h as f32)
            .max(0.001);
        let radius =
            (self.material.style.blur_radius.max(0.0) / cover).min(128.0);
        // Quantization prevents a texture allocation for every subpixel resize.
        let radius_key = (radius * 4.0).round() as u32;
        let key = (id, radius_key);
        if !p.textures.contains_key(&key) {
            let original = texture(device, w, h);
            queue.write_texture(
                original.as_image_copy(),
                pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4 * w),
                    rows_per_image: Some(h),
                },
                original.size(),
            );
            let mut view = original.create_view(&Default::default());
            if radius_key > 0 && source.is_some() {
                let intermediate = texture(device, w, h);
                let final_texture = texture(device, w, h);
                let mut encoder = device.create_command_encoder(
                    &wgpu::CommandEncoderDescriptor {
                        label: Some("Shared atmosphere blur"),
                    },
                );
                for (target, delta) in [
                    (
                        &intermediate,
                        [radius_key as f32 / 4.0 / w as f32, 0.0, 0.0, 0.0],
                    ),
                    (
                        &final_texture,
                        [0.0, radius_key as f32 / 4.0 / h as f32, 0.0, 0.0],
                    ),
                ] {
                    let buffer = device.create_buffer_init(
                        &wgpu::util::BufferInitDescriptor {
                            label: None,
                            contents: bytemuck::cast_slice(&delta),
                            usage: wgpu::BufferUsages::UNIFORM,
                        },
                    );
                    let group =
                        device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: None,
                            layout: &p.blur_layout,
                            entries: &[
                                wgpu::BindGroupEntry {
                                    binding: 0,
                                    resource:
                                        wgpu::BindingResource::TextureView(
                                            &view,
                                        ),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 1,
                                    resource: wgpu::BindingResource::Sampler(
                                        &p.sampler,
                                    ),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 2,
                                    resource: buffer.as_entire_binding(),
                                },
                            ],
                        });
                    let target_view = target.create_view(&Default::default());
                    {
                        let mut pass = encoder.begin_render_pass(
                            &wgpu::RenderPassDescriptor {
                                label: Some("Atmosphere blur axis"),
                                color_attachments: &[Some(
                                    wgpu::RenderPassColorAttachment {
                                        view: &target_view,
                                        depth_slice: None,
                                        resolve_target: None,
                                        ops: wgpu::Operations {
                                            load: wgpu::LoadOp::Clear(
                                                wgpu::Color::TRANSPARENT,
                                            ),
                                            store: wgpu::StoreOp::Store,
                                        },
                                    },
                                )],
                                depth_stencil_attachment: None,
                                timestamp_writes: None,
                                occlusion_query_set: None,
                            },
                        );
                        pass.set_pipeline(&p.blur);
                        pass.set_bind_group(0, &group, &[]);
                        pass.draw(0..6, 0..1);
                    }
                    view = target_view;
                }
                queue.submit([encoder.finish()]);
            }
            p.textures.insert(key, Texture { view, used: true });
        }
        let tex = p.textures.get_mut(&key).unwrap();
        tex.used = true;
        // Iced applies scroll/window transforms before prepare. Sampling the
        // original layout bounds would make the backdrop stick to a moving row.
        let b = *bounds;
        let size = viewport.logical_size();
        let globals = Globals {
            bounds: [b.x, b.y, b.width, b.height],
            viewport_scene: [size.width, size.height, scene.x, scene.y],
            scene_source: [
                scene.width.max(1.0),
                scene.height.max(1.0),
                w as f32,
                h as f32,
            ],
            tint: self.material.style.tint.into_linear(),
            base: self.material.style.base.into_linear(),
            options: [self.material.style.artwork_opacity, 0.0, 0.0, 0.0],
        };
        // Source/crop/blur changes replace only this instance's binding. Geometry
        // and scroll changes update its retained uniform buffer.
        if p.instances
            .get(&self.key)
            .is_some_and(|i| i.texture_key != key)
        {
            p.instances.remove(&self.key);
        }
        if let Some(instance) = p.instances.get_mut(&self.key) {
            queue.write_buffer(
                &instance.buffer,
                0,
                bytemuck::bytes_of(&globals),
            );
            instance.used = true;
        } else {
            let buffer =
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: None,
                    contents: bytemuck::bytes_of(&globals),
                    usage: wgpu::BufferUsages::UNIFORM
                        | wgpu::BufferUsages::COPY_DST,
                });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &p.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&tex.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&p.sampler),
                    },
                ],
            });
            p.instances.insert(
                self.key,
                Instance {
                    texture_key: key,
                    buffer,
                    group,
                    used: true,
                },
            );
        }
    }
    fn draw(
        &self,
        p: &MaterialPipeline,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> bool {
        if let Some(instance) = p.instances.get(&self.key) {
            pass.set_pipeline(&p.draw);
            pass.set_bind_group(0, &instance.group, &[]);
            pass.draw(0..6, 0..1);
        }
        true
    }
}
