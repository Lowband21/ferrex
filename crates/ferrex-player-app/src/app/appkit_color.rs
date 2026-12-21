//! Display feedback for Ferrex's NSView. Window ownership stays with winit,
//! and MoltenVK sets the CAMetalLayer color space through the swapchain.
use objc2::rc::Retained;
use objc2_app_kit::{NSScreen, NSView};
use std::time::{Duration, Instant};

use super::output_color::OutputColorTarget;

// scRGB defines 1.0 as 80 nits. AppKit reports gain relative to SDR white,
// not absolute panel luminance. Keep UI and diffuse white at 1.0 and tone
// map highlights to the *current* gain, never to the potential maximum.
const WHITE: f64 = 80.0;
const SAMPLE_INTERVAL: Duration = Duration::from_millis(250);
const ACTIVATION: Duration = Duration::from_secs(3);

pub(super) struct AppKitFeedback {
    view: Retained<NSView>,
    last: OutputColorTarget,
    last_sample: Option<Instant>,
    screen: Option<Retained<NSScreen>>,
    active_since: Option<Instant>,
}

impl AppKitFeedback {
    pub(super) fn new(view: Retained<NSView>) -> Self {
        Self {
            view,
            last: OutputColorTarget::unknown(),
            last_sample: None,
            screen: None,
            active_since: None,
        }
    }

    pub(super) fn poll(
        &mut self,
        hdr_video: bool,
    ) -> Option<OutputColorTarget> {
        let now = Instant::now();
        // Never throttle a switch to another screen. A move can be the last
        // event before a paused window goes idle.
        let screen = self.view.window().and_then(|window| window.screen());
        let changed = self.screen.as_ref().map(Retained::as_ptr)
            != screen.as_ref().map(Retained::as_ptr);
        if !changed
            && self.active_since.is_some() == hdr_video
            && self
                .last_sample
                .is_some_and(|last| now.duration_since(last) < SAMPLE_INTERVAL)
        {
            return None;
        }
        self.last_sample = Some(now);
        let started = hdr_video && self.active_since.is_none();
        if changed || !hdr_video {
            self.active_since = None;
        }
        self.screen = screen;
        let activating = hdr_video
            && now.duration_since(*self.active_since.get_or_insert(now))
                < ACTIVATION;
        let mut target = if let Some(screen) = &self.screen {
            let current =
                screen.maximumExtendedDynamicRangeColorComponentValue();
            let potential = screen
                .maximumPotentialExtendedDynamicRangeColorComponentValue();
            let target =
                output_for_headroom(current, potential, hdr_video, activating);
            if changed
                || started
                || self.last.peak_nits != target.peak_nits
                || self.last.hdr != target.hdr
            {
                log::info!(
                    "FERREX_EDR event=screen hdr_video={hdr_video} current={current:.3} potential={potential:.3} extended={} peak_nits={}",
                    target.hdr,
                    target.peak_nits
                );
            }
            target
        } else {
            OutputColorTarget::unknown()
        };
        target.generation = self.last.generation;
        if !changed && self.last == target {
            return None;
        }
        target.generation = target.generation.wrapping_add(1);
        self.last = target;
        Some(target)
    }
}

fn output_for_headroom(
    current: f64,
    potential: f64,
    hdr_video: bool,
    activating: bool,
) -> OutputColorTarget {
    let mut target = OutputColorTarget::unknown();
    if !current.is_finite()
        || !potential.is_finite()
        || current < 1.0
        || potential < 1.0
    {
        return target;
    }
    target.known = true;
    if !hdr_video || potential <= 1.0 {
        return target;
    }
    let peak = (WHITE * current.min(potential)).floor().min(10_000.0);
    // The first EDR layer can briefly see unity gain before WindowServer
    // raises display headroom. Prime it with an 80-nit cap, then return to
    // ordinary SDR if the display still has no usable highlight range.
    if peak > WHITE || activating {
        target.hdr = true;
        target.peak_nits = peak as f32;
        target.headroom = (peak / WHITE) as f32;
    }
    target
}

#[cfg(test)]
mod tests {
    use super::*;

    // No NSWindow or monitor is needed. Render actual Iced primitives over
    // known SDR and FP16 frames so the edge and middle pixels distinguish keeping
    // video, blending controls, and drawing an opaque UI at SDR white.
    #[tokio::test]
    async fn moltenvk_preserves_highlights_and_blends_iced_in_linear_light() {
        use crate::app::{
            gpu_host::LoadOp,
            hdr_overlay::{
                HDR_TARGET_FORMAT, HdrOverlaySurface, SDR_UI_FORMAT,
            },
            hdr_smoke_readback, moltenvk,
        };
        use iced::advanced::{Renderer as _, renderer::Quad};
        use iced::{Color, Font, Pixels, Rectangle, Size};
        use iced_wgpu::{
            Engine, Renderer,
            graphics::{Shell, Viewport},
            wgpu,
        };

        let instance = moltenvk::instance().unwrap();
        let adapter =
            instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) =
            adapter.request_device(&Default::default()).await.unwrap();
        let size = wgpu::Extent3d {
            width: 96,
            height: 8,
            depth_or_array_layers: 1,
        };
        let engine = Engine::new(
            &adapter,
            device.clone(),
            queue.clone(),
            SDR_UI_FORMAT,
            None,
            Shell::headless(),
        );
        let mut renderer = Renderer::new(engine, Font::DEFAULT, Pixels(16.0));
        let viewport = Viewport::with_physical_size(
            Size::new(size.width, size.height),
            1.0,
        );
        // Use the same Iced renderer as the surface alternates between an
        // FP16 target and the normal UNORM swapchain with its sRGB view.
        for extended in [true, false] {
            let format = if extended {
                HDR_TARGET_FORMAT
            } else {
                wgpu::TextureFormat::Bgra8Unorm
            };
            let views: &[wgpu::TextureFormat] =
                if extended { &[] } else { &[SDR_UI_FORMAT] };
            let video = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Ferrex overlay test frame"),
                size,
                format,
                dimension: wgpu::TextureDimension::D2,
                mip_level_count: 1,
                sample_count: 1,
                view_formats: views,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_SRC,
            });
            let view = video.create_view(&wgpu::TextureViewDescriptor {
                format: views.first().copied(),
                ..Default::default()
            });
            let underlay = if extended { 2.0 } else { 1.0 };
            let mut encoder =
                device.create_command_encoder(&Default::default());
            {
                let _pass =
                    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        color_attachments: &[Some(
                            wgpu::RenderPassColorAttachment {
                                view: &view,
                                depth_slice: None,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Clear(wgpu::Color {
                                        r: underlay,
                                        g: 0.0,
                                        b: 0.0,
                                        a: 1.0,
                                    }),
                                    store: wgpu::StoreOp::Store,
                                },
                            },
                        )],
                        ..Default::default()
                    });
            }
            renderer.reset(Rectangle::with_size(viewport.logical_size()));
            for (x, alpha) in [(32.0, 0.5), (64.0, 1.0)] {
                renderer.fill_quad(
                    Quad {
                        bounds: Rectangle {
                            x,
                            y: 0.0,
                            width: 32.0,
                            height: 8.0,
                        },
                        ..Default::default()
                    },
                    Color::from_rgba(0.0, 1.0, 0.0, alpha),
                );
            }

            if extended {
                let mut overlay = HdrOverlaySurface::default();
                let profile = output_for_headroom(2.5, 5.0, true, false);
                overlay.ensure(
                    &device,
                    size,
                    HDR_TARGET_FORMAT,
                    profile.reference_white_nits / 80.0,
                );
                renderer.present(
                    Some(Color::TRANSPARENT),
                    SDR_UI_FORMAT,
                    overlay.view(),
                    &viewport,
                );

                overlay.encode_composite(&mut encoder, &view, LoadOp::Load);
                queue.submit([encoder.finish()]);
            } else {
                queue.submit([encoder.finish()]);
                renderer.present(None, SDR_UI_FORMAT, &view, &viewport);
            }
            let temp = tempfile::tempdir().unwrap();
            assert!(
                hdr_smoke_readback::capture_row(
                    &device,
                    &queue,
                    &video,
                    1,
                    temp.path()
                )
                .unwrap()
            );
            let pixels: serde_json::Value = serde_json::from_slice(
                &std::fs::read(temp.path().join("pixel-state.json")).unwrap(),
            )
            .unwrap();
            // The readback returns stored channel values. Linear 0.5 encodes
            // to about 0.735 in sRGB. A blend in gamma space would return 0.5.
            let (red_mix, green_mix) =
                if extended { (1.0, 0.5) } else { (0.735, 0.735) };
            for (index, red, green) in [
                (1usize, underlay, 0.0),
                (2, red_mix, green_mix),
                (3, 0.0, 1.0),
            ] {
                let rgb = &pixels["samples"][index]["rgb"];
                assert!((rgb[0].as_f64().unwrap() - red).abs() < 0.03, "{rgb}");
                assert!(
                    (rgb[1].as_f64().unwrap() - green).abs() < 0.03,
                    "{rgb}"
                );
            }
        }
    }

    #[test]
    fn sdr_and_unknown_displays_never_claim_edr() {
        assert!(!output_for_headroom(1.0, 1.0, true, true).hdr);
        assert!(!output_for_headroom(3.0, 5.0, false, false).hdr);
        for invalid in [0.0, f64::NAN, f64::INFINITY] {
            assert_eq!(
                output_for_headroom(invalid, 5.0, true, true),
                OutputColorTarget::unknown()
            );
            assert_eq!(
                output_for_headroom(1.5, invalid, true, true),
                OutputColorTarget::unknown()
            );
        }
    }

    #[test]
    fn unity_gain_can_activate_but_cannot_keep_an_edr_surface() {
        let start = output_for_headroom(1.0, 5.0, true, true);
        assert!(start.hdr);
        assert_eq!(start.peak_nits, start.reference_white_nits);
        assert!(!output_for_headroom(1.0, 5.0, true, false).hdr);
    }

    #[test]
    fn output_peak_uses_measured_gain_relative_to_sdr_white() {
        let target = output_for_headroom(2.5, 8.0, true, false);
        assert!(target.hdr);
        assert_eq!(target.reference_white_nits, 80.0);
        assert_eq!(target.peak_nits, 200.0);
        assert_eq!(target.headroom, 2.5);
        assert_eq!(output_for_headroom(4.0, 3.0, true, false).peak_nits, 240.0);
    }
}
