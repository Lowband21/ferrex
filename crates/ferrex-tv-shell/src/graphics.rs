//! An external GLES adapter, with a transparent Iced target. The target
//! always has a top-left origin. SDL presents the flipped, scaled result.
mod transfer;

use super::sdl::Window;
use anyhow::{Context, Result, bail, ensure};
use glow::HasContext;
use iced_program::core::{Color, Settings, Size, window::Screenshot};
use iced_wgpu::{
    Engine, Renderer,
    graphics::{Shell, Viewport, shell::Notifier},
};
use std::{
    num::NonZeroU32,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use transfer::Transfer;
use wgpu::hal::api::Gles;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const RESOLUTION: Size<u32> = Size::new(1920, 1080);

#[derive(Clone, Default)]
struct Wake(Arc<AtomicBool>);
impl Notifier for Wake {
    fn request_redraw(&self) {
        self.0.store(true, Ordering::Release)
    }
    fn invalidate_layout(&self) {
        self.request_redraw()
    }
}

// Keep the queue alive until all renderers, image workers and targets are
// dropped, even on errors. The external context is still current here.
struct Drain {
    device: wgpu::Device,
    _queue: wgpu::Queue,
}
impl Drop for Drain {
    fn drop(&mut self) {
        if let Err(e) = self.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_secs(3)),
        }) {
            log::warn!("Draining the TV graphics queue failed: {e}");
        }
    }
}

pub(crate) struct Graphics {
    pub renderer: Renderer,
    view: wgpu::TextureView,
    target: wgpu::Texture,
    viewport: Viewport,
    read: glow::NativeFramebuffer,
    transfer: Transfer,
    gl: glow::Context,
    wake: Wake,
    _last: Drain,
}

impl Graphics {
    pub fn open(
        instance: &wgpu::Instance,
        win: &Window,
        settings: Settings,
        #[cfg_attr(not(feature = "scroll-cache"), allow(unused_variables))]
        retained: bool,
    ) -> Result<Self> {
        // SAFETY: SDL owns this context and keeps it current for this
        // thread throughout Graphics and every wgpu resource created here.
        let exposed = unsafe {
            wgpu::hal::gles::Adapter::new_external(
                |name| win.address(name),
                Default::default(),
            )
        }
        .context("The display has no OpenGL ES adapter")?;
        let adapter =
            unsafe { instance.create_adapter_from_hal::<Gles>(exposed) };
        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("TV display"),
                required_limits: wgpu::Limits {
                    max_bind_groups: 2,
                    max_non_sampler_bindings: 2048,
                    ..wgpu::Limits::downlevel_defaults()
                },
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                ..Default::default()
            },
        ))
        .context("Creating the OpenGL ES device")?;
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("TV overlay"),
            size: wgpu::Extent3d {
                width: RESOLUTION.width,
                height: RESOLUTION.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let wake = Wake::default();
        let engine = Engine::new(
            &adapter,
            device.clone(),
            queue.clone(),
            FORMAT,
            None,
            Shell::new(wake.clone()),
        );
        let renderer = Renderer::new(
            engine,
            settings.default_font,
            settings.default_text_size,
        );
        let mut fonts =
            iced_wgpu::graphics::text::font_system().write().unwrap();
        for font in settings.fonts {
            fonts.load_font(font);
        }
        drop(fonts);
        let gl = unsafe {
            glow::Context::from_loader_function(|name| win.address(name))
        };
        let transfer = Transfer::open(&gl)?;
        let read =
            unsafe { gl.create_framebuffer() }.map_err(anyhow::Error::msg)?;
        log::info!(
            "Ferrex TV display: 1920x1080 on {} ({})",
            adapter.get_info().name,
            unsafe { gl.get_parameter_string(glow::VERSION) }
        );
        #[cfg(feature = "scroll-cache")]
        if retained {
            let engine = Engine::new(
                &adapter,
                device.clone(),
                queue.clone(),
                FORMAT,
                None,
                Shell::new(wake.clone()),
            );
            let renderer = Renderer::new(
                engine,
                settings.default_font,
                settings.default_text_size,
            );
            crate::scroll::install(renderer, &device, FORMAT);
        }
        Ok(Self {
            renderer,
            view,
            target,
            viewport: Viewport::with_physical_size(RESOLUTION, 1.0),
            read,
            transfer,
            gl,
            wake,
            _last: Drain {
                device,
                _queue: queue,
            },
        })
    }
    pub fn notified(&self) -> bool {
        self.wake.0.swap(false, Ordering::AcqRel)
    }
    pub fn present(
        &mut self,
        win: &Window,
        capture: bool,
    ) -> Result<Option<Screenshot>> {
        self.renderer.present(
            Some(Color::TRANSPARENT),
            FORMAT,
            &self.view,
            &self.viewport,
        );
        let (dw, dh) = win.drawable();
        let gl = &self.gl;
        let (w, h) = (RESOLUTION.width as i32, RESOLUTION.height as i32);
        let mut snapshot = None;
        #[cfg(feature = "verify-window")]
        let mut verified = true;
        // SAFETY: the target remains borrowed by the HAL guard during these
        // commands. No name escapes. Restore wgpu's read, draw and scissor
        // state before it can submit the next frame.
        unsafe {
            let backing = self
                .target
                .as_hal::<Gles>()
                .context("Expected a GLES texture")?;
            let wgpu::hal::gles::TextureInner::Texture { raw, .. } =
                &backing.inner
            else {
                bail!("Expected a sampled TV texture")
            };
            let framebuffer = |parameter| {
                NonZeroU32::new(gl.get_parameter_i32(parameter) as u32)
                    .map(glow::NativeFramebuffer)
            };
            let r = framebuffer(glow::READ_FRAMEBUFFER_BINDING);
            let d = framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
            let scissor = gl.is_enabled(glow::SCISSOR_TEST);
            gl.disable(glow::SCISSOR_TEST);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.read));
            gl.framebuffer_texture_2d(
                glow::READ_FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(self.transfer.source(gl, *raw)),
                0,
            );
            let status = gl.check_framebuffer_status(glow::READ_FRAMEBUFFER);
            if status == glow::FRAMEBUFFER_COMPLETE {
                if capture {
                    let mut bytes = vec![0; (w * h * 4) as usize];
                    gl.read_pixels(
                        0,
                        0,
                        w,
                        h,
                        glow::RGBA,
                        glow::UNSIGNED_BYTE,
                        glow::PixelPackData::Slice(Some(&mut bytes)),
                    );
                    snapshot = Some(bytes);
                }
                if dw > 0 && dh > 0 {
                    gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
                    self.transfer.blit(gl, dw, dh);
                    #[cfg(feature = "verify-window")]
                    if (w, h) == (dw, dh)
                        && let Some(bytes) = &snapshot
                    {
                        verified = transfer::verify(gl, bytes);
                    }
                }
            }
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, r);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, d);
            if scissor {
                gl.enable(glow::SCISSOR_TEST);
            }
            ensure!(
                status == glow::FRAMEBUFFER_COMPLETE,
                "Incomplete TV framebuffer {status:#x}"
            );
            let error = gl.get_error();
            ensure!(
                error == glow::NO_ERROR,
                "GLES presentation error {error:#x}"
            );
        }
        #[cfg(feature = "verify-window")]
        ensure!(
            verified,
            "The SDL window changed the TV overlay's RGBA values"
        );
        if dw > 0 && dh > 0 {
            win.swap();
        }
        Ok(snapshot.map(|bytes| Screenshot::new(bytes, RESOLUTION, 1.0)))
    }
}

impl Drop for Graphics {
    fn drop(&mut self) {
        #[cfg(feature = "scroll-cache")]
        crate::scroll::remove();
        self.transfer.close(&self.gl);
        // SAFETY: the framebuffer was created on this context in open().
        unsafe { self.gl.delete_framebuffer(self.read) }
    }
}
