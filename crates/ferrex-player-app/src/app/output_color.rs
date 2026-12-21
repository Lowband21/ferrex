//! Color information from the native window system for a Vulkan surface.

use super::gpu_host::GpuHostWindowHandle;
use ferrex_player_playback::vulkan_compositor::{
    MpvVulkanSdrFallbackReason as Reason,
    MpvVulkanSurfaceColorProfile as Profile,
};

/// The current output preference for a surface. Unknown metadata selects SDR.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct OutputColorTarget {
    pub(super) hdr: bool,
    pub(super) known: bool,
    pub(super) reference_white_nits: f32,
    pub(super) peak_nits: f32,
    pub(super) headroom: f32,
    pub(super) generation: u64,
    pub(super) identity: Option<u64>,
    pub(super) transfer_function: Option<u32>,
}

impl OutputColorTarget {
    pub(super) const fn unknown() -> Self {
        Self {
            hdr: false,
            known: false,
            reference_white_nits: 80.0,
            peak_nits: 80.0,
            headroom: 1.0,
            generation: 0,
            identity: None,
            transfer_function: None,
        }
    }

    // Preserve the existing Gamescope WSI contract. This is capability-only
    // provenance, not a measured/preferred display peak; leave tone mapping to
    // Gamescope across the full scRGB signal range.
    #[cfg(target_os = "linux")]
    pub(super) const fn gamescope_capability() -> Self {
        Self {
            hdr: true,
            reference_white_nits: 203.0,
            peak_nits: 10000.0,
            headroom: 10000.0 / 203.0,
            ..Self::unknown()
        }
    }
}

impl Default for OutputColorTarget {
    fn default() -> Self {
        Self::unknown()
    }
}

pub(super) struct ColorSelection {
    pub(super) decision: Profile,
    pub(super) target: OutputColorTarget,
    pub(super) session: Option<ColorSession>,
}

impl ColorSelection {
    pub(super) fn discover(
        window: Option<GpuHostWindowHandle>,
        rgba16_float: bool,
    ) -> Self {
        let reason = match window {
            #[cfg(target_os = "linux")]
            Some(GpuHostWindowHandle::Wayland(window)) => {
                return Self::discover_wayland(window, rgba16_float);
            }
            #[cfg(target_os = "linux")]
            None => Reason::MissingWaylandHandle,
            #[cfg(target_os = "macos")]
            Some(GpuHostWindowHandle::AppKit(view)) => {
                // Create the initial UI in SDR. Display capability alone
                // does not warrant activating extended range while browsing.
                let mut feedback =
                    super::appkit_color::AppKitFeedback::new(view);
                let target = feedback.poll(false).unwrap_or_default();
                let reason = if !rgba16_float {
                    Reason::Rgba16FloatUnavailable
                } else if target.known {
                    Reason::OutputSdr
                } else {
                    Reason::OutputUnknown
                };
                return Self {
                    decision: Profile::SdrFallback(reason),
                    target,
                    session: Some(ColorSession::AppKit(feedback)),
                };
            }
            #[cfg(target_os = "macos")]
            None => Reason::UnsupportedWindowSystem,
            #[cfg(target_os = "windows")]
            Some(GpuHostWindowHandle::Win32(window)) => {
                // Start in SDR, as on macOS: an HDR display alone does not
                // warrant an fp16 swapchain while browsing.
                let mut feedback =
                    super::windows_color::WindowsColorSession::new(
                        window.hwnd(),
                    );
                let target = feedback.poll(false).unwrap_or_default();
                let reason = if !rgba16_float {
                    Reason::Rgba16FloatUnavailable
                } else if target.known {
                    Reason::OutputSdr
                } else {
                    Reason::OutputUnknown
                };
                return Self {
                    decision: Profile::SdrFallback(reason),
                    target,
                    session: Some(ColorSession::Windows(feedback)),
                };
            }
            #[cfg(target_os = "windows")]
            None => Reason::UnsupportedWindowSystem,
            Some(GpuHostWindowHandle::Unsupported) => {
                Reason::UnsupportedWindowSystem
            }
        };
        Self {
            decision: Profile::SdrFallback(reason),
            target: OutputColorTarget::unknown(),
            session: None,
        }
    }
}

/// Native feedback must be dropped before the borrowed window.
pub(super) enum ColorSession {
    #[cfg(target_os = "macos")]
    AppKit(super::appkit_color::AppKitFeedback),
    #[cfg(target_os = "linux")]
    Wayland(super::wayland_color::WaylandColorSession),
    #[cfg(target_os = "windows")]
    Windows(super::windows_color::WindowsColorSession),
}

impl ColorSession {
    pub(super) fn poll(
        &mut self,
        _hdr_video: bool,
    ) -> Result<Option<OutputColorTarget>, String> {
        match *self {
            #[cfg(target_os = "macos")]
            Self::AppKit(ref mut feedback) => Ok(feedback.poll(_hdr_video)),
            #[cfg(target_os = "linux")]
            Self::Wayland(ref mut feedback) => feedback.pump_guest_queue(),
            #[cfg(target_os = "windows")]
            Self::Windows(ref mut feedback) => Ok(feedback.poll(_hdr_video)),
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) const fn extended_profile() -> Profile {
    Profile::MacOsEdr
}

#[cfg(target_os = "linux")]
pub(super) const fn extended_profile() -> Profile {
    Profile::WaylandScRgb
}

#[cfg(target_os = "windows")]
pub(super) const fn extended_profile() -> Profile {
    Profile::WindowsScRgb
}
