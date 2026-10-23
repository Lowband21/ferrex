//! Bounded final-surface readback for explicitly opted-in HDR smoke runs.
//!
//! The caller owns the control-directory opt-in and once-per-color-generation
//! scheduling. Call only after the final UI submission and before presenting
//! the acquired image. This module never calls libmpv or acquires a host lock.

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};

use iced_wgpu::wgpu;
use serde_json::{Value, json};

const MAX_WIDTH: u32 = 16_384;
const READBACK_TIMEOUT: Duration = Duration::from_secs(2);
static NEXT_WRITE: AtomicU64 = AtomicU64::new(0);

/// Capture the horizontal center row of the final presentation image.
///
/// SDR channels are reported as stored sRGB-encoded values normalized to
/// `[0, 1]`; float channels are the stored linear scRGB values, including
/// negatives and values above one. Neither is a measurement of panel output.
/// The readback allocation is at most 128 KiB. Results atomically replace
/// `pixel-state.json` in the caller's opted-in smoke control directory.
/// Returns false for a startup placeholder so the synthetic fixture runner can
/// capture again once decoded video arrives. Both QA fixtures have contrasting
/// left/right edge pixels on this row; a flat loading background or a central
/// spinner cannot establish video acceptance.
pub(crate) fn capture_row(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    color_generation: u64,
    control_dir: &Path,
) -> Result<bool, String> {
    if !texture.usage().contains(wgpu::TextureUsages::COPY_SRC) {
        return Err(
            "HDR smoke readback requires COPY_SRC on the presentation texture"
                .into(),
        );
    }
    let format = texture.format();
    let bytes_per_pixel = bytes_per_pixel(format)?;
    let size = texture.size();
    if size.width == 0 || size.width > MAX_WIDTH || size.height == 0 {
        return Err(format!(
            "HDR smoke readback requires width 1..={MAX_WIDTH} and nonzero height, got {}x{}",
            size.width, size.height
        ));
    }
    if texture.dimension() != wgpu::TextureDimension::D2
        || size.depth_or_array_layers != 1
        || texture.sample_count() != 1
    {
        return Err("HDR smoke readback requires a single-layer, single-sample 2D image".into());
    }
    if !control_dir.is_dir() {
        return Err("HDR smoke control directory does not exist".into());
    }

    let row_bytes = size.width * bytes_per_pixel;
    let row_pitch = row_bytes.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
        * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ferrex.hdr_smoke.center_row"),
        size: u64::from(row_pitch),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let y = size.height / 2;
    let mut encoder =
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ferrex.hdr_smoke.readback"),
        });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d { x: 0, y, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row_pitch),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d {
            width: size.width,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    let submission = queue.submit([encoder.finish()]);
    let (sender, receiver) = mpsc::sync_channel(1);
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            // A timed-out or cancelled capture may already have dropped its receiver.
            let _ = sender.send(result);
        });
    let mapped = (|| {
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(READBACK_TIMEOUT),
            })
            .map_err(|error| {
                format!("HDR smoke GPU readback did not complete: {error}")
            })?;
        receiver
            .recv_timeout(READBACK_TIMEOUT)
            .map_err(|error| {
                format!("HDR smoke map acknowledgment unavailable: {error}")
            })?
            .map_err(|error| {
                format!("HDR smoke buffer mapping failed: {error}")
            })?;
        let bytes = readback.slice(..).get_mapped_range();
        summarize_row(
            &bytes[..row_bytes as usize],
            format,
            size.width,
            size.height,
            y,
            color_generation,
        )
    })();
    // Also cancels a pending map after a timeout. wgpu retains any in-flight
    // resource ownership; an unsuccessful capture never publishes stale data.
    readback.unmap();
    let pixels = mapped?;
    let captured = pixels["non_finite_channels"].as_u64().unwrap_or(0) > 0
        || pixels["samples"].as_array().is_some_and(|samples| {
            let (Some(first), Some(last)) = (samples.first(), samples.last())
            else {
                return false;
            };
            (0..3).any(|channel| {
                first["rgb"][channel]
                    .as_f64()
                    .zip(last["rgb"][channel].as_f64())
                    .is_some_and(|(first, last)| (first - last).abs() > 0.25)
            })
        });
    if captured {
        atomic_write(control_dir, color_generation, &pixels)?;
    }
    Ok(captured)
}

fn bytes_per_pixel(format: wgpu::TextureFormat) -> Result<u32, String> {
    match format {
        wgpu::TextureFormat::Rgba16Float => Ok(8),
        wgpu::TextureFormat::Bgra8Unorm
        | wgpu::TextureFormat::Bgra8UnormSrgb
        | wgpu::TextureFormat::Rgba8Unorm
        | wgpu::TextureFormat::Rgba8UnormSrgb => Ok(4),
        _ => Err(format!("unsupported HDR smoke readback format: {format:?}")),
    }
}

fn summarize_row(
    bytes: &[u8],
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
    y: u32,
    color_generation: u64,
) -> Result<Value, String> {
    let stride = bytes_per_pixel(format)? as usize;
    if width == 0 || bytes.len() != width as usize * stride {
        return Err("HDR smoke row size does not match its pixel format".into());
    }
    let sample_positions = [
        0,
        (width - 1) / 4,
        (width - 1) / 2,
        (width - 1) * 3 / 4,
        width - 1,
    ];
    let mut min_rgb = [f32::INFINITY; 3];
    let mut max_rgb = [f32::NEG_INFINITY; 3];
    let mut negative_channels = 0_u64;
    let mut above_one_channels = 0_u64;
    let mut non_finite_channels = 0_u64;
    let mut samples = Vec::with_capacity(5);
    for (x, bytes) in bytes.chunks_exact(stride).enumerate() {
        let rgba = match format {
            wgpu::TextureFormat::Rgba16Float => {
                std::array::from_fn(|channel| {
                    decode_f16(u16::from_le_bytes([
                        bytes[channel * 2],
                        bytes[channel * 2 + 1],
                    ]))
                })
            }
            wgpu::TextureFormat::Bgra8Unorm
            | wgpu::TextureFormat::Bgra8UnormSrgb => {
                [bytes[2], bytes[1], bytes[0], bytes[3]]
                    .map(|value| f32::from(value) / 255.0)
            }
            _ => [bytes[0], bytes[1], bytes[2], bytes[3]]
                .map(|value| f32::from(value) / 255.0),
        };
        for channel in 0..3 {
            let value = rgba[channel];
            if !value.is_finite() {
                non_finite_channels += 1;
                continue;
            }
            min_rgb[channel] = min_rgb[channel].min(value);
            max_rgb[channel] = max_rgb[channel].max(value);
            negative_channels += u64::from(value < 0.0);
            above_one_channels += u64::from(value > 1.0);
        }
        if sample_positions.contains(&(x as u32)) {
            samples.push(json!({
                "x": x, "y": y,
                "rgb": [finite(rgba[0]), finite(rgba[1]), finite(rgba[2])],
                "alpha": finite(rgba[3]),
            }));
        }
    }
    Ok(json!({
        "version": 1,
        "pid": std::process::id(),
        "color_generation": color_generation,
        "format": format!("{format:?}"),
        "width": width,
        "height": height,
        "row_y": y,
        "encoding": if format == wgpu::TextureFormat::Rgba16Float { "linear-scrgb" } else { "stored-srgb-normalized" },
        "min_rgb": min_rgb.map(finite),
        "max_rgb": max_rgb.map(finite),
        "negative_channels": negative_channels,
        "above_one_channels": above_one_channels,
        "non_finite_channels": non_finite_channels,
        "samples": samples,
    }))
}

fn finite(value: f32) -> Option<f32> {
    value.is_finite().then_some(value)
}

fn decode_f16(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exponent = u32::from((bits >> 10) & 0x1f);
    let fraction = u32::from(bits & 0x03ff);
    match exponent {
        0 => {
            let magnitude = fraction as f32 * (1.0 / 16_777_216.0);
            if sign != 0 { -magnitude } else { magnitude }
        }
        31 => f32::from_bits(sign | 0x7f80_0000 | (fraction << 13)),
        _ => f32::from_bits(sign | ((exponent + 112) << 23) | (fraction << 13)),
    }
}

fn atomic_write(
    control_dir: &Path,
    color_generation: u64,
    value: &Value,
) -> Result<(), String> {
    let temporary = control_dir.join(format!(
        ".pixel-state-{}-{color_generation}-{}.tmp",
        std::process::id(),
        NEXT_WRITE.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temporary)
        .map_err(|error| {
            format!("could not create HDR smoke pixel-state file: {error}")
        })?;
    let result = (|| {
        let bytes = serde_json::to_vec_pretty(value)
            .map_err(|error| error.to_string())?;
        file.write_all(&bytes).map_err(|error| error.to_string())?;
        file.write_all(b"\n").map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        fs::rename(&temporary, control_dir.join("pixel-state.json"))
            .map_err(|error| error.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_float_readback_preserves_hdr_range_and_special_values() {
        assert_eq!(decode_f16(0x0001), 2.0_f32.powi(-24));
        assert_eq!(decode_f16(0x3c00), 1.0);
        assert_eq!(decode_f16(0xc000), -2.0);
        assert_eq!(decode_f16(0x4a40), 12.5);
        assert_eq!(decode_f16(0x7bff), 65_504.0);
        assert_eq!(decode_f16(0x8000).to_bits(), (-0.0_f32).to_bits());
        assert!(decode_f16(0x7c00).is_infinite());
        assert!(decode_f16(0x7e00).is_nan());
    }

    #[test]
    fn float_summary_retains_negative_and_over_white_channels_without_serializing_nan()
     {
        let bytes = [
            0xbc00_u16, 0x4000, 0x7e00, 0x3c00, 0x0000, 0x4a40, 0x3c00, 0x3c00,
        ]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
        let report =
            summarize_row(&bytes, wgpu::TextureFormat::Rgba16Float, 2, 3, 1, 4)
                .unwrap();
        assert_eq!(report["negative_channels"], 1);
        assert_eq!(report["above_one_channels"], 2);
        assert_eq!(report["non_finite_channels"], 1);
        assert_eq!(report["min_rgb"], json!([-1.0, 2.0, 1.0]));
        assert_eq!(report["max_rgb"], json!([0.0, 12.5, 1.0]));
        assert_eq!(report["samples"][0]["rgb"][2], Value::Null);
    }

    #[test]
    fn bgra_readback_reports_rgb_order_and_ignores_alpha_for_headroom() {
        let report = summarize_row(
            &[0, 127, 255, 0],
            wgpu::TextureFormat::Bgra8Unorm,
            1,
            1,
            0,
            8,
        )
        .unwrap();
        assert_eq!(report["samples"][0]["rgb"][0], 1.0);
        assert_eq!(report["samples"][0]["rgb"][2], 0.0);
        assert_eq!(report["above_one_channels"], 0);
        assert_eq!(report["negative_channels"], 0);
    }
}
