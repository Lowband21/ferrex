//! Copy the Iced overlay into SDL's window without changing its encoding.
//! A GLES blit decodes an sRGB source. A linear window then gets linear
//! bytes, which the compositor displays as sRGB. For example 128 becomes
//! 55. Keep normal sRGB rendering and blending inside Iced.
use anyhow::{Result, ensure};
use glow::HasContext;

use super::RESOLUTION;

pub(super) enum Transfer {
    // EXT_sRGB_write_control applies to both halves of a framebuffer blit.
    Raw,
    // When the window is itself sRGB, GLES encodes the values again.
    Srgb,
    // ES 3.2 can copy bytes between compatible RGBA8 and sRGB8_A8 images
    // even on drivers that lack write control. Only this path needs a copy.
    Linear(glow::NativeTexture),
}

impl Transfer {
    pub(super) fn open(gl: &glow::Context) -> Result<Self> {
        if gl
            .supported_extensions()
            .contains("GL_EXT_sRGB_write_control")
        {
            return Ok(Self::Raw);
        }
        // SAFETY: SDL keeps this context current on the UI thread. Restore
        // wgpu's bindings, including when the window is already sRGB.
        unsafe {
            let draw =
                gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
            let encoding = gl.get_framebuffer_attachment_parameter_i32(
                glow::DRAW_FRAMEBUFFER,
                glow::BACK,
                glow::FRAMEBUFFER_ATTACHMENT_COLOR_ENCODING,
            );
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, draw);
            if encoding == glow::SRGB as i32 {
                return Ok(Self::Srgb);
            }
            let version = gl.version();
            ensure!(
                (version.major, version.minor) >= (3, 2),
                "A linear window needs OpenGL ES 3.2 or sRGB write control"
            );
            let binding = gl.get_parameter_texture(glow::TEXTURE_BINDING_2D);
            let copy = gl.create_texture().map_err(anyhow::Error::msg)?;
            gl.bind_texture(glow::TEXTURE_2D, Some(copy));
            gl.tex_storage_2d(
                glow::TEXTURE_2D,
                1,
                glow::RGBA8,
                RESOLUTION.width as i32,
                RESOLUTION.height as i32,
            );
            gl.bind_texture(glow::TEXTURE_2D, binding);
            let error = gl.get_error();
            if error != glow::NO_ERROR {
                gl.delete_texture(copy);
                anyhow::bail!(
                    "Creating the TV color buffer failed: {error:#x}"
                );
            }
            Ok(Self::Linear(copy))
        }
    }

    pub(super) fn source(
        &self,
        gl: &glow::Context,
        texture: glow::NativeTexture,
    ) -> glow::NativeTexture {
        let Self::Linear(copy) = self else {
            return texture;
        };
        // SAFETY: both textures belong to this context, have compatible
        // storage and the same size, and the HAL guard holds the source.
        unsafe {
            gl.copy_image_sub_data(
                texture,
                glow::TEXTURE_2D,
                0,
                0,
                0,
                0,
                *copy,
                glow::TEXTURE_2D,
                0,
                0,
                0,
                0,
                RESOLUTION.width as i32,
                RESOLUTION.height as i32,
                1,
            );
        }
        *copy
    }

    pub(super) fn blit(&self, gl: &glow::Context, dw: i32, dh: i32) {
        // SAFETY: the source framebuffer is complete and the window is bound
        // for drawing. Change sRGB state only for this copy and only with EXT.
        unsafe {
            let restore = matches!(self, Self::Raw)
                && gl.is_enabled(glow::FRAMEBUFFER_SRGB);
            if restore {
                gl.disable(glow::FRAMEBUFFER_SRGB);
            }
            gl.blit_framebuffer(
                0,
                0,
                RESOLUTION.width as i32,
                RESOLUTION.height as i32,
                0,
                dh,
                dw,
                0,
                glow::COLOR_BUFFER_BIT,
                glow::NEAREST,
            );
            if restore {
                gl.enable(glow::FRAMEBUFFER_SRGB);
            }
        }
    }

    pub(super) fn close(&self, gl: &glow::Context) {
        if let Self::Linear(copy) = self {
            // SAFETY: Graphics owns this image and closes it once on the UI thread.
            unsafe { gl.delete_texture(*copy) }
        }
    }
}

// A capture of only the Iced target misses presentation errors. Check the
// actual window before swapping, including the alpha over the video plane.
#[cfg(feature = "verify-window")]
pub(super) fn verify(gl: &glow::Context, original: &[u8]) -> bool {
    let (w, h) = (RESOLUTION.width as i32, RESOLUTION.height as i32);
    let mut shown = vec![0; original.len()];
    // SAFETY: the drawable is the same size as the tightly packed source.
    // The caller restores both framebuffer bindings.
    unsafe {
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
        gl.read_pixels(
            0,
            0,
            w,
            h,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelPackData::Slice(Some(&mut shown)),
        );
    }
    let row = w as usize * 4;
    original
        .chunks_exact(row)
        .zip(shown.rchunks_exact(row))
        .all(|(a, b)| {
            a == b || a.iter().zip(b).all(|(x, y)| x.abs_diff(*y) <= 1)
        })
}
