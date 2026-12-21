//! Exercise the Darwin import contract without creating an NSApplication or NSWindow.
use std::{error::Error, ffi::CStr, ptr};

#[path = "../../../../crates/ferrex-player-app/src/app/moltenvk.rs"]
mod moltenvk;

use ash::{ext, khr, vk};
use ferrex_player_mpv::{
    MpvFunctionTable, MpvSessionConfig, MpvVulkanRenderStartup, MpvWorker,
    render::{
        MpvRenderApi, MpvVulkanInitParams, MpvVulkanOutputMode, MpvVulkanQueue,
    },
};
use foreign_types::ForeignType;
use wgpu::hal::api::Vulkan;

fn version(value: u32) -> String {
    format!(
        "{}.{}.{}",
        vk::api_version_major(value),
        vk::api_version_minor(value),
        vk::api_version_patch(value)
    )
}

fn main() -> Result<(), Box<dyn Error>> {
    let instance = moltenvk::instance()?;
    let adapter =
        pollster::block_on(instance.request_adapter(&Default::default()))?;
    println!("adapter={:?}", adapter.get_info());
    // SAFETY: the adapter guard stays alive for all uses of the borrowed handles.
    let hal = unsafe { adapter.as_hal::<Vulkan>() }
        .ok_or("missing Vulkan adapter")?;
    let shared = hal.shared_instance();
    let raw = shared.raw_instance();
    let physical = hal.raw_physical_device();
    let extensions =
        unsafe { raw.enumerate_device_extension_properties(physical)? };
    let has = |name: &CStr| {
        extensions.iter().any(|ext| {
            ext.extension_name_as_c_str()
                .is_ok_and(|candidate| candidate == name)
        })
    };
    let mut driver = vk::PhysicalDeviceDriverProperties::default();
    let mut subset =
        vk::PhysicalDevicePortabilitySubsetPropertiesKHR::default();
    let mut properties = vk::PhysicalDeviceProperties2::default()
        .push_next(&mut subset)
        .push_next(&mut driver);
    unsafe { raw.get_physical_device_properties2(physical, &mut properties) };
    let api = properties.properties.api_version;
    let loader = shared.instance_api_version();
    // wgpu-hal 27 requests Vulkan 1.3 when the loader supports Vulkan 1.1+.
    let instance_api = moltenvk::INSTANCE_API;
    let mut vk12 = vk::PhysicalDeviceVulkan12Features::default();
    let mut sync = vk::PhysicalDeviceSynchronization2Features::default();
    let mut portability =
        vk::PhysicalDevicePortabilitySubsetFeaturesKHR::default();
    let mut features = vk::PhysicalDeviceFeatures2::default()
        .push_next(&mut vk12)
        .push_next(&mut sync)
        .push_next(&mut portability);
    unsafe { raw.get_physical_device_features2(physical, &mut features) };
    let view_formats = adapter
        .get_downlevel_capabilities()
        .flags
        .contains(wgpu::DownlevelFlags::SURFACE_VIEW_FORMATS);
    println!(
        "loader={} instance={} physical_device={}",
        version(loader),
        version(instance_api),
        version(api)
    );
    println!(
        "timelineSemaphore={} hostQueryReset={} synchronization2={} KHR_synchronization2={} KHR_swapchain_mutable_format={} SURFACE_VIEW_FORMATS={} EXT_metal_objects={}",
        vk12.timeline_semaphore,
        vk12.host_query_reset,
        sync.synchronization2,
        has(khr::synchronization2::NAME),
        has(khr::swapchain_mutable_format::NAME),
        view_formats,
        has(ext::metal_objects::NAME),
    );
    println!(
        "portability_subset={} properties={subset:#?} features={portability:#?}",
        has(khr::portability_subset::NAME)
    );

    let surface_api = khr::surface::Instance::new(shared.entry(), raw);
    let metal_api = ext::metal_surface::Instance::new(shared.entry(), raw);
    let layer = metal::MetalLayer::new();
    let mut size = layer.drawable_size();
    size.width = 64.0;
    size.height = 64.0;
    layer.set_drawable_size(size);
    let info =
        vk::MetalSurfaceCreateInfoEXT::default().layer(layer.as_ptr().cast());
    // SAFETY: the layer is retained through the surface queries and destruction.
    let (formats, caps) = unsafe {
        let surface = metal_api.create_metal_surface(&info, None)?;
        let formats =
            surface_api.get_physical_device_surface_formats(physical, surface);
        let caps = surface_api
            .get_physical_device_surface_capabilities(physical, surface);
        surface_api.destroy_surface(surface, None);
        (formats?, caps?)
    };
    println!("surface_usages={:?}", caps.supported_usage_flags);
    for f in &formats {
        println!("surface_format={:?} {:?}", f.format, f.color_space);
    }
    let sdr = formats.iter().any(|f| {
        f.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR
            && if view_formats {
                matches!(
                    f.format,
                    vk::Format::B8G8R8A8_UNORM | vk::Format::R8G8B8A8_UNORM
                )
            } else {
                matches!(
                    f.format,
                    vk::Format::B8G8R8A8_SRGB | vk::Format::R8G8B8A8_SRGB
                )
            }
    });
    println!("driver_id={:?} usable_srgb={sdr}", driver.driver_id);
    if !(driver.driver_id == vk::DriverId::MOLTENVK
        && loader >= vk::API_VERSION_1_2
        && api >= vk::API_VERSION_1_2
        && (api >= vk::API_VERSION_1_3 || has(khr::synchronization2::NAME))
        && sync.synchronization2 == vk::TRUE
        && vk12.timeline_semaphore == vk::TRUE
        && vk12.host_query_reset == vk::TRUE
        && sdr
        && caps.supported_usage_flags.contains(
            vk::ImageUsageFlags::COLOR_ATTACHMENT
                | vk::ImageUsageFlags::TRANSFER_DST,
        ))
    {
        return Err(
            "missing required Vulkan device or SDR surface capabilities".into(),
        );
    }

    let descriptor = wgpu::DeviceDescriptor::default();
    let mut reset = vk::PhysicalDeviceHostQueryResetFeatures::default()
        .host_query_reset(true);
    let mut sync2 = vk::PhysicalDeviceSynchronization2Features::default()
        .synchronization2(true);
    let mut queues = Vec::new();
    let callback: Box<wgpu::hal::vulkan::CreateDeviceCallback<'_>> =
        Box::new(|args| {
            for required in moltenvk::device_imports(api, &extensions) {
                if !args.extensions.contains(&required) {
                    args.extensions.push(required);
                }
            }
            queues.extend(
                args.queue_create_infos
                    .iter()
                    .map(|q| (q.queue_family_index, q.queue_count)),
            );
            *args.create_info = std::mem::take(args.create_info)
                .push_next(&mut reset)
                .push_next(&mut sync2);
        });
    // SAFETY: wgpu enables timeline semaphores. Add only supported feature nodes,
    // preserving the queue selection and the descriptor used for adoption.
    let open = unsafe {
        hal.open_with_callback(
            descriptor.required_features,
            &descriptor.memory_hints,
            Some(callback),
        )?
    };
    let (device, _queue) =
        unsafe { adapter.create_device_from_hal::<Vulkan>(open, &descriptor)? };
    let native =
        unsafe { device.as_hal::<Vulkan>() }.ok_or("missing Vulkan device")?;
    println!(
        "enabled_extensions={:#?}",
        native.enabled_device_extensions()
    );
    let family = native.queue_family_index();
    let count = queues
        .iter()
        .find(|&&(i, _)| i == family)
        .ok_or("missing queue")?
        .1;
    let enabled: Vec<_> = native
        .enabled_device_extensions()
        .iter()
        .map(|e| e.as_ptr())
        .collect();
    let mut features12 = vk::PhysicalDeviceVulkan12Features::default()
        .host_query_reset(true)
        .timeline_semaphore(true);
    let mut features_sync2 =
        vk::PhysicalDeviceSynchronization2Features::default()
            .synchronization2(true);
    let delegated = vk::PhysicalDeviceFeatures2::default()
        .push_next(&mut features_sync2)
        .push_next(&mut features12);
    let init = MpvVulkanInitParams {
        instance: raw.handle(),
        api_version: instance_api,
        physical_device: physical,
        device: native.raw_device().handle(),
        get_instance_proc_addr: Some(
            shared.entry().static_fn().get_instance_proc_addr,
        ),
        graphics_queue: MpvVulkanQueue {
            family_index: family,
            queue_count: count,
        },
        compute_queue: Default::default(),
        transfer_queue: Default::default(),
        enabled_extensions: enabled.as_ptr(),
        num_enabled_extensions: enabled.len().try_into()?,
        enabled_features: ptr::from_ref(&delegated).cast(),
        lock_queue: None,
        unlock_queue: None,
        queue_ctx: ptr::null_mut(),
    };
    // SAFETY: no other queue access occurs before the worker joins. All backing
    // storage and native owners above outlive context creation and shutdown.
    let startup = unsafe {
        MpvVulkanRenderStartup::new(MpvRenderApi::linked(), init, None)
    };
    let (mut worker, _client) = MpvWorker::spawn_with_vulkan_renderer(
        MpvFunctionTable::linked(),
        MpvSessionConfig::vulkan_composited(MpvVulkanOutputMode::SdrSrgb)
            .with_option("terminal", "yes"),
        Default::default(),
        startup,
    )?;
    worker.shutdown()?;
    println!("libmpv_vulkan_import=ok");

    // Check the actual WSI transition even on builders without an HDR monitor.
    // This layer is detached. No NSApplication or window session is needed.
    let supports = |format, space| {
        formats
            .iter()
            .any(|f| f.format == format && f.color_space == space)
    };
    if supports(
        vk::Format::R16G16B16A16_SFLOAT,
        vk::ColorSpaceKHR::EXTENDED_SRGB_LINEAR_EXT,
    ) && supports(
        vk::Format::B8G8R8A8_UNORM,
        vk::ColorSpaceKHR::SRGB_NONLINEAR,
    ) {
        let swapchain = khr::swapchain::Device::new(raw, native.raw_device());
        // SAFETY: the same instance, device and layer stay live until the last
        // swapchain is destroyed. No images are acquired or submitted here.
        let surface = unsafe { metal_api.create_metal_surface(&info, None)? };
        let result = check_layer(&swapchain, &layer, surface, caps);
        unsafe { surface_api.destroy_surface(surface, None) };
        result?;
    } else {
        println!("edr_layer=unsupported");
    }
    Ok(())
}

fn check_layer(
    api: &khr::swapchain::Device,
    layer: &metal::MetalLayerRef,
    surface: vk::SurfaceKHR,
    caps: vk::SurfaceCapabilitiesKHR,
) -> Result<(), Box<dyn Error>> {
    let alpha = [
        vk::CompositeAlphaFlagsKHR::OPAQUE,
        vk::CompositeAlphaFlagsKHR::INHERIT,
        vk::CompositeAlphaFlagsKHR::PRE_MULTIPLIED,
        vk::CompositeAlphaFlagsKHR::POST_MULTIPLIED,
    ]
    .into_iter()
    .find(|alpha| caps.supported_composite_alpha.contains(*alpha))
    .ok_or("no supported alpha mode")?;
    for (format, space, pixel, extended) in [
        (
            vk::Format::R16G16B16A16_SFLOAT,
            vk::ColorSpaceKHR::EXTENDED_SRGB_LINEAR_EXT,
            metal::MTLPixelFormat::RGBA16Float,
            true,
        ),
        (
            vk::Format::B8G8R8A8_UNORM,
            vk::ColorSpaceKHR::SRGB_NONLINEAR,
            metal::MTLPixelFormat::BGRA8Unorm,
            false,
        ),
    ] {
        let info = vk::SwapchainCreateInfoKHR::default()
            .surface(surface)
            .min_image_count(caps.min_image_count)
            .image_format(format)
            .image_color_space(space)
            .image_extent(vk::Extent2D {
                width: 64,
                height: 64,
            })
            .image_array_layers(1)
            .image_usage(vk::ImageUsageFlags::COLOR_ATTACHMENT)
            .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
            .pre_transform(caps.current_transform)
            .composite_alpha(alpha)
            .present_mode(vk::PresentModeKHR::FIFO)
            .clipped(true);
        // SAFETY: only advertised pairs are tested, on an idle device.
        let chain = unsafe { api.create_swapchain(&info, None)? };
        let wants_edr = layer.wants_extended_dynamic_range_content();
        let actual = layer.pixel_format();
        unsafe { api.destroy_swapchain(chain, None) };
        println!("layer={actual:?} space={space:?} wants_edr={wants_edr}");
        if wants_edr != extended || actual != pixel {
            return Err(
                "MoltenVK did not apply the requested layer format".into()
            );
        }
    }
    Ok(())
}
