//! The Vulkan drivers the Windows player composites playback on.
//!
//! wgpu-hal 27 asks for Vulkan 1.3 in VkApplicationInfo whatever the loader
//! offers, so mpv is told that version, as on macOS. Copy-back decoding
//! (`d3d11va-copy`) imports nothing into Vulkan, and Vulkan 1.3 makes
//! synchronization2 core, so the Windows device enables no extra extensions.
use ash::vk;

#[cfg(target_os = "windows")]
pub(crate) const INSTANCE_API: u32 = vk::API_VERSION_1_3;

/// Accept the vendors' own Windows drivers and lavapipe; decline the rest.
///
/// lavapipe is Mesa's CPU driver. It is accepted so the GPU-less test VM runs
/// the real path; wgpu's high-performance request prefers any GPU over it.
/// Mesa's dozen (Vulkan on Direct3D 12) and anything unreviewed is declined,
/// and the player opens its UI on Direct3D 12 instead.
pub(crate) fn driver_gate(driver: vk::DriverId) -> Result<(), String> {
    match driver {
        vk::DriverId::NVIDIA_PROPRIETARY
        | vk::DriverId::AMD_PROPRIETARY
        | vk::DriverId::AMD_OPEN_SOURCE
        | vk::DriverId::INTEL_PROPRIETARY_WINDOWS
        | vk::DriverId::MESA_LLVMPIPE => Ok(()),
        other => Err(format!(
            "Vulkan driver {other:?} is not a reviewed Windows playback driver \
             (NVIDIA, AMD, Intel or lavapipe)"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendor_drivers_and_lavapipe_pass_the_gate() {
        for driver in [
            vk::DriverId::NVIDIA_PROPRIETARY,
            vk::DriverId::AMD_PROPRIETARY,
            vk::DriverId::AMD_OPEN_SOURCE,
            vk::DriverId::INTEL_PROPRIETARY_WINDOWS,
            vk::DriverId::MESA_LLVMPIPE,
        ] {
            assert_eq!(driver_gate(driver), Ok(()), "{driver:?}");
        }
    }

    #[test]
    fn dozen_and_other_drivers_are_declined_with_their_name() {
        for driver in [
            vk::DriverId::MESA_DOZEN,
            vk::DriverId::MOLTENVK,
            vk::DriverId::MESA_RADV,
            vk::DriverId::GOOGLE_SWIFTSHADER,
        ] {
            let reason = driver_gate(driver).unwrap_err();
            assert!(reason.contains(&format!("{driver:?}")), "{reason}");
        }
    }
}
