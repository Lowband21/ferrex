//! Vulkan instance and device imports shared with the MoltenVK capability probe.
//!
//! wgpu-hal 27 advertises Vulkan 1.3 in VkApplicationInfo even when the
//! installed loader supports a newer version. Pass the requested version to mpv.
use ash::{ext, khr, vk};
use std::ffi::CStr;

pub(crate) const INSTANCE_API: u32 = vk::API_VERSION_1_3;

pub(crate) fn instance() -> Result<wgpu::Instance, wgpu::hal::InstanceError> {
    let desc = wgpu::hal::InstanceDescriptor {
        name: "Ferrex Player",
        flags: wgpu::InstanceFlags::empty(),
        memory_budget_thresholds: Default::default(),
        backend_options: Default::default(),
    };
    // VideoToolbox's libplacebo mapper exports the MTLDevice used to
    // create CVMetalTextureCache. VK_EXT_metal_objects requires opting
    // into that export at instance creation, before adapter selection.
    let mut export = vk::ExportMetalObjectCreateInfoEXT::default()
        .export_object_type(vk::ExportMetalObjectTypeFlagsEXT::METAL_DEVICE);
    let callback: Box<wgpu::hal::vulkan::CreateInstanceCallback<'_>> =
        Box::new(|args| {
            *args.create_info =
                std::mem::take(args.create_info).push_next(&mut export);
        });
    // SAFETY: the callback preserves the extensions, flags and pNext chain
    // requested by wgpu. The extra node lives until vkCreateInstance returns.
    let hal = unsafe {
        wgpu::hal::vulkan::Instance::init_with_callback(&desc, Some(callback))?
    };
    // SAFETY: transfer the newly created HAL instance to wgpu exactly once.
    Ok(unsafe { wgpu::Instance::from_hal::<wgpu::hal::api::Vulkan>(hal) })
}

pub(crate) fn device_imports(
    api: u32,
    extensions: &[vk::ExtensionProperties],
) -> Vec<&'static CStr> {
    let mut imports = Vec::new();
    if api < vk::API_VERSION_1_3 {
        imports.push(khr::synchronization2::NAME);
    }
    if extensions.iter().any(|item| {
        item.extension_name_as_c_str()
            .is_ok_and(|name| name == ext::metal_objects::NAME)
    }) {
        imports.push(ext::metal_objects::NAME);
    }
    imports
}
