//! Small, infrequent pictures of the composited video. Never read the full
//! framebuffer back, wait on a fence, or include Ferrex's overlay.

use ferrex_player_playback::vulkan_compositor::MpvVulkanStill;
use iced_wgpu::wgpu::{self, util::DeviceExt};

pub(super) struct Pipeline {
    pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
}

pub(super) struct Pending {
    request: MpvVulkanStill,
    buffer: wgpu::Buffer,
    width: u32,
    height: u32,
    pitch: u32,
}

// Only remove bars added by the presenter itself, never scan or cut into
// the film. For zoom, fill and unknown display shapes keep the entire view.
fn region(
    width: u32,
    height: u32,
    aspect: Option<f32>,
) -> Option<([f32; 2], u32, u32)> {
    let (w, h) = (width as f32, height as f32);
    let ratio = aspect.filter(|a| a.is_finite() && *a > 0.).unwrap_or(w / h);
    let x = w.min(h * ratio);
    let y = h.min(w / ratio);
    let scale = (960. / x).min(540. / y).min(1.);
    let (out_w, out_h) =
        ((x * scale).round() as u32, (y * scale).round() as u32);
    (out_w >= 96 && out_h >= 72).then_some(([x / w, y / h], out_w, out_h))
}

impl Pipeline {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let shader =
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Ferrex video still"),
                source: wgpu::ShaderSource::Wgsl(
                    include_str!("shader/cut.wgsl").into(),
                ),
            });
        let pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Ferrex video still"),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vertex"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("sample_picture"),
                    targets: &[Some(wgpu::TextureFormat::Rgba8Unorm.into())],
                    compilation_options: Default::default(),
                }),
                primitive: Default::default(),
                multisample: Default::default(),
                depth_stencil: None,
                multiview: None,
                cache: None,
            });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self { pipeline, sampler }
    }

    /// The caller holds the queue gate after the mpv timeline handoff.
    pub(super) fn capture(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        video: &wgpu::Texture,
        request: MpvVulkanStill,
    ) -> Option<Pending> {
        if request.reply.is_closed()
            || !video.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING)
        {
            return None;
        }
        let gain = match video.format() {
            wgpu::TextureFormat::Bgra8Unorm
            | wgpu::TextureFormat::Rgba8Unorm => 0.,
            wgpu::TextureFormat::Rgba16Float => {
                80. / request.reference_white.max(1.)
            }
            _ => return None,
        };
        let ([x, y], width, height) =
            region(video.width(), video.height(), request.aspect)?;
        let params =
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Still geometry and luminance"),
                contents: &[x, y, gain, 0.].map(f32::to_ne_bytes).concat(),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let picture = video.create_view(&Default::default());
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Video before overlays"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&picture),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params.as_entire_binding(),
                },
            ],
        });
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Small video still"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let pitch =
            (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Small still readback"),
            size: u64::from(pitch * height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass =
                encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Scale video before controls"),
                    color_attachments: &[Some(
                        wgpu::RenderPassColorAttachment {
                            view: &target.create_view(&Default::default()),
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                store: wgpu::StoreOp::Store,
                            },
                        },
                    )],
                    ..Default::default()
                });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bindings, &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(pitch),
                    rows_per_image: Some(height),
                },
            },
            size,
        );
        queue.submit([encoder.finish()]);
        Some(Pending {
            request,
            buffer,
            width,
            height,
            pitch,
        })
    }
}

impl Pending {
    /// Only arm readback after the broker confirms that exact presentation.
    /// Normal queue submissions advance the map. No device poll or wait.
    pub(super) fn presented(self) {
        let Self {
            request,
            buffer,
            width,
            height,
            pitch,
        } = self;
        if request.reply.is_closed() {
            return;
        }
        buffer.clone().slice(..).map_async(
            wgpu::MapMode::Read,
            move |result| {
                if result.is_err() {
                    return;
                }
                if !request.reply.is_closed() {
                    let mut rgba =
                        Vec::with_capacity((width * height * 4) as usize);
                    for row in buffer
                        .slice(..)
                        .get_mapped_range()
                        .chunks_exact(pitch as usize)
                    {
                        rgba.extend_from_slice(&row[..(width * 4) as usize]);
                    }
                    let _ = request.reply.send((width, height, rgba));
                }
                buffer.unmap();
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn preserve_the_picture_and_remove_only_presentation_bars() {
        assert_eq!(region(3840, 2160, None), Some(([1., 1.], 960, 540)));
        assert_eq!(
            region(3840, 2160, Some(4. / 3.)),
            Some(([0.75, 1.], 720, 540))
        );
        assert_eq!(
            region(1536, 1152, Some(16. / 9.)),
            Some(([1., 0.75], 960, 540))
        );
        assert_eq!(
            region(1440, 2560, Some(9. / 16.)),
            Some(([1., 1.], 304, 540))
        );
        assert_eq!(region(333, 172, None), Some(([1., 1.], 333, 172)));
        assert_eq!(region(96, 21, None), None);
    }

    #[tokio::test]
    #[ignore = "requires a Vulkan adapter (lavapipe is sufficient)"]
    async fn capture_before_overlay_at_uhd_and_odd_sizes() {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..Default::default()
        });
        let adapter =
            instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) =
            adapter.request_device(&Default::default()).await.unwrap();
        let pipeline = Pipeline::new(&device);
        for format in [
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::TextureFormat::Rgba16Float,
        ] {
            let hdr = format == wgpu::TextureFormat::Rgba16Float;
            let (width, height) = if hdr { (3840, 2160) } else { (337, 201) };
            let size = wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            };
            let video = device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size,
                dimension: wgpu::TextureDimension::D2,
                mip_level_count: 1,
                sample_count: 1,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let clear = |color| {
                let mut encoder =
                    device.create_command_encoder(&Default::default());
                let _ =
                    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        color_attachments: &[Some(
                            wgpu::RenderPassColorAttachment {
                                view: &video.create_view(&Default::default()),
                                resolve_target: None,
                                depth_slice: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Clear(color),
                                    store: wgpu::StoreOp::Store,
                                },
                            },
                        )],
                        ..Default::default()
                    });
                queue.submit([encoder.finish()]);
            };
            let aspect = if hdr {
                clear(wgpu::Color {
                    r: 110. / 80.,
                    g: 170. / 80.,
                    b: 280. / 80.,
                    a: 1.,
                });
                None
            } else {
                let mut bgra = vec![0u8; (width * height * 4) as usize];
                for y in 0..height {
                    for x in 68..269 {
                        let i = ((y * width + x) * 4) as usize;
                        bgra[i..i + 4]
                            .copy_from_slice(&[29, y as u8, 152, 255]);
                    }
                }
                queue.write_texture(
                    video.as_image_copy(),
                    &bgra,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(width * 4),
                        rows_per_image: Some(height),
                    },
                    size,
                );
                Some(1.)
            };
            let (reply, mut receive) = tokio::sync::oneshot::channel();
            let request = MpvVulkanStill {
                aspect,
                reference_white: 203.,
                reply,
            };
            let pending =
                pipeline.capture(&device, &queue, &video, request).unwrap();
            // Simulate a completely opaque overlay after the video.
            clear(wgpu::Color::WHITE);
            assert!(matches!(
                receive.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty)
            ));
            pending.presented();
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: Some(Duration::from_secs(10)),
                })
                .unwrap();
            let (w, h, rgba) = receive.try_recv().unwrap();
            assert_eq!((w, h), if hdr { (960, 540) } else { (201, 201) });
            assert_eq!(rgba.len(), (w * h * 4) as usize);
            for (i, pixel) in rgba.chunks_exact(4).enumerate() {
                let expected = if hdr {
                    [160, 193, 239, 255]
                } else {
                    [152, (i / 201) as u8, 29, 255]
                };
                assert!(
                    pixel.iter().zip(expected).all(|(p, e)| p.abs_diff(e) <= 2),
                    "{format:?} at pixel {i}: {pixel:?}"
                );
            }
        }
    }
}
