//! A private Vulkan target follows the actual Iced widget. Video stays in
//! the destination color space, including HDR output. Iced's SDR layer
//! has a transparent window at the corresponding position.
use super::*;
use ash::vk::Handle as _;
use ferrex_player_ui::domains::ui::playback_ui::picture::{
    Picture, main_picture,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Placement {
    Full,
    Hidden,
    Inset(wgpu::Origin3d, wgpu::Extent3d),
}

impl Placement {
    pub(super) fn for_frame(frame: &GpuHostFrame<'_>) -> Self {
        Self::fit(
            main_picture(),
            frame.viewport.scale_factor(),
            frame.texture.size(),
        )
    }

    fn fit(picture: Picture, scale: f32, size: wgpu::Extent3d) -> Self {
        let rect = match picture {
            Picture::Full => return Self::Full,
            Picture::Hidden => return Self::Hidden,
            Picture::Inset(rect) => rect,
        };
        // No cropping on a stale layout. A fresh resize will supply the
        // updated widget and surface together. Snap common edges once.
        let edges = [rect.x, rect.y, rect.x + rect.width, rect.y + rect.height]
            .map(|edge| (edge * scale).round());
        if !scale.is_finite()
            || scale <= 0.0
            || edges.iter().any(|v| !v.is_finite() || *v < 0.0)
        {
            return Self::Hidden;
        }
        let [x, y, right, bottom] = edges.map(|v| v as u32);
        if right > size.width
            || bottom > size.height
            || right.saturating_sub(x) < 32
            || bottom.saturating_sub(y) < 18
        {
            return Self::Hidden;
        }
        Self::Inset(
            wgpu::Origin3d { x, y, z: 0 },
            wgpu::Extent3d {
                width: right - x,
                height: bottom - y,
                depth_or_array_layers: 1,
            },
        )
    }
}

impl VulkanCompositingHost {
    pub(super) fn picture_target(
        &mut self,
        surface_id: u64,
        size: wgpu::Extent3d,
        format: wgpu::TextureFormat,
        hidden: bool,
    ) -> Result<wgpu::Texture, MpvVulkanCompositorError> {
        let generation =
            self.surfaces.get_mut(&surface_id).ok_or_else(|| {
                MpvVulkanCompositorError::device(
                    "missing picture host generation",
                )
            })?;
        let slot = if hidden {
            &mut generation.hidden
        } else {
            &mut generation.picture
        };
        if let Some(texture) = slot.as_ref() {
            if texture.size() == size && texture.format() == format {
                return Ok(texture.clone());
            }
            // A scale change can resize the inset without reconfiguring the
            // swapchain. Retire the broker's wrappers before dropping a
            // texture, exactly as for a new swapchain generation.
            self.graph.wait_idle_impl()?;
            self.broker.unregister_surface(surface_id)?;
            let id = vulkan_image(texture)?.as_raw();
            if let Some(command) = generation.bridge_commands.remove(&id) {
                self.graph.free_bridge_commands(std::iter::once(command))?;
            }
        }
        let texture =
            self.graph._device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Ferrex background video"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
        *slot = Some(texture.clone());
        Ok(texture)
    }

    pub(super) fn copy_picture(
        &self,
        texture: &wgpu::Texture,
        destination: &wgpu::Texture,
        origin: wgpu::Origin3d,
    ) {
        let mut encoder = self.graph._device.create_command_encoder(
            &wgpu::CommandEncoderDescriptor {
                label: Some("Ferrex bounded video copy"),
            },
        );
        let view = destination.create_view(&Default::default());
        // The rest of the window may be translucent. It must never contain
        // old swapchain data or pixels from the full-screen presentation.
        {
            let _clear =
                encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Clear outside the mini player"),
                    color_attachments: &[Some(
                        wgpu::RenderPassColorAttachment {
                            view: &view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                store: wgpu::StoreOp::Store,
                            },
                        },
                    )],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
        }
        let mut dst = destination.as_image_copy();
        dst.origin = origin;
        encoder.copy_texture_to_texture(
            texture.as_image_copy(),
            dst,
            texture.size(),
        );
        self.graph._queue.submit([encoder.finish()]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::Rectangle;
    #[test]
    fn bounded_at_fractional_scale_and_hidden_on_stale_layout() {
        let size = wgpu::Extent3d {
            width: 1200,
            height: 900,
            depth_or_array_layers: 1,
        };
        let rect = Rectangle {
            x: 460.,
            y: 336.,
            width: 320.,
            height: 180.,
        };
        assert_eq!(
            Placement::fit(Picture::Inset(rect), 1.5, size),
            Placement::Inset(
                wgpu::Origin3d {
                    x: 690,
                    y: 504,
                    z: 0
                },
                wgpu::Extent3d {
                    width: 480,
                    height: 270,
                    depth_or_array_layers: 1
                }
            )
        );
        for scale in [0., f32::NAN, 2.] {
            assert_eq!(
                Placement::fit(Picture::Inset(rect), scale, size),
                Placement::Hidden
            );
        }
        assert_eq!(Placement::fit(Picture::Full, 1.5, size), Placement::Full);
        assert_eq!(
            Placement::fit(Picture::Hidden, 1.5, size),
            Placement::Hidden
        );
    }
}
