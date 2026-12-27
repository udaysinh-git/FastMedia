//! Facts about an adapter that wgpu does not report, read from the driver API below it.

use std::path::PathBuf;

use wgpu::Adapter;

pub use system::{drives_monitor, drm_render_node, free_memory, hardware_exists, luid};

#[cfg(windows)]
#[allow(unsafe_code)]
mod system {
    use wgpu::hal::api::Dx12;
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG, DXGI_ADAPTER_FLAG_SOFTWARE,
        DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3,
        IDXGIFactory1,
    };

    use super::*;

    /// WARP. A machine without a GPU also lists it a second time without the software flag.
    const MICROSOFT: u32 = 0x1414;

    /// False when no backend can find a real GPU. DXGI lists them without loading a driver.
    pub fn hardware_exists() -> bool {
        // SAFETY: takes no input and returns an owned COM object.
        let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
            return true;
        };
        // SAFETY: plain queries on live COM objects. An index past the end returns an error.
        let mut adapters = (0..).map_while(|index| unsafe { factory.EnumAdapters1(index) }.ok());
        adapters.any(|adapter| {
            // SAFETY: as above.
            unsafe { adapter.GetDesc1() }.is_ok_and(|about| {
                about.VendorId != MICROSOFT
                    && !DXGI_ADAPTER_FLAG(about.Flags as i32).contains(DXGI_ADAPTER_FLAG_SOFTWARE)
            })
        })
    }

    /// Bytes that this process may still use on the adapter.
    pub fn free_memory(adapter: &Adapter) -> Option<u64> {
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        let dxgi = dxgi(adapter)?;
        // SAFETY: the pointer is valid for the call.
        unsafe { dxgi.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) }.ok()?;
        (info.Budget > 0).then(|| info.Budget.saturating_sub(info.CurrentUsage))
    }

    fn dxgi(adapter: &Adapter) -> Option<IDXGIAdapter3> {
        // SAFETY: the clone holds its own reference, and nothing destroys the adapter.
        let hal = unsafe { adapter.as_hal::<Dx12>() }?;
        Some(hal.as_raw().clone())
    }

    pub fn luid(adapter: &Adapter) -> Option<[u8; 8]> {
        // SAFETY: a plain query on a live COM object.
        let luid = unsafe { dxgi(adapter)?.GetDesc() }.ok()?.AdapterLuid;
        let mut bytes = [0; 8];
        bytes[..4].copy_from_slice(&luid.LowPart.to_le_bytes());
        bytes[4..].copy_from_slice(&luid.HighPart.to_le_bytes());
        Some(bytes)
    }

    pub fn drives_monitor(adapter: &Adapter, monitor: Option<isize>) -> bool {
        let Some(dxgi) = dxgi(adapter) else {
            return false;
        };
        // SAFETY: plain queries on live COM objects. An index past the end returns an error.
        let outputs = (0..).map_while(|index| unsafe { dxgi.EnumOutputs(index) }.ok());
        outputs
            // SAFETY: as above.
            .filter_map(|output| unsafe { output.GetDesc() }.ok())
            .any(|output| match monitor {
                Some(monitor) => output.Monitor.0 as isize == monitor,
                // The primary monitor holds the origin of the desktop.
                None => {
                    let area = output.DesktopCoordinates;
                    output.AttachedToDesktop.as_bool() && area.left == 0 && area.top == 0
                }
            })
    }

    pub fn drm_render_node(_: &Adapter) -> Option<PathBuf> {
        None
    }
}

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
mod system {
    use ash::vk;
    use wgpu::hal::api::Vulkan;

    use super::*;

    pub fn luid(_: &Adapter) -> Option<[u8; 8]> {
        None
    }

    pub fn drives_monitor(_: &Adapter, _: Option<isize>) -> bool {
        false
    }

    /// False when no backend can find a real GPU: every driver needs one of these devices.
    pub fn hardware_exists() -> bool {
        let render_node = std::fs::read_dir("/dev/dri").is_ok_and(|mut entries| {
            entries.any(|entry| {
                entry.is_ok_and(|e| e.file_name().to_string_lossy().starts_with("renderD"))
            })
        });
        render_node
            || ["/dev/nvidiactl", "/dev/dxg", "/dev/mali0"]
                .iter()
                .any(|device| std::path::Path::new(device).exists())
    }

    /// Bytes that this process may still use in the largest heap of the adapter.
    pub fn free_memory(adapter: &Adapter) -> Option<u64> {
        // SAFETY: the guard outlives the handles read from it, and nothing is destroyed.
        let hal = unsafe { adapter.as_hal::<Vulkan>() }?;
        let instance = hal.shared_instance();
        let known = hal
            .physical_device_capabilities()
            .supports_extension(ash::ext::memory_budget::NAME);
        if !known || instance.instance_api_version() < vk::API_VERSION_1_1 {
            return None;
        }
        let mut budget = vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
        let mut properties = vk::PhysicalDeviceMemoryProperties2::default().push_next(&mut budget);
        // SAFETY: the instance has Vulkan 1.1 and the device the extension, both checked above.
        unsafe {
            instance
                .raw_instance()
                .get_physical_device_memory_properties2(hal.raw_physical_device(), &mut properties);
        }
        let memory = properties.memory_properties;
        (0..memory.memory_heap_count as usize)
            .filter(|&heap| {
                let flags = memory.memory_heaps[heap].flags;
                flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL)
            })
            .map(|heap| budget.heap_budget[heap].saturating_sub(budget.heap_usage[heap]))
            .max()
            .filter(|&free| free > 0)
    }

    pub fn drm_render_node(adapter: &Adapter) -> Option<PathBuf> {
        // SAFETY: the guard outlives the handles read from it, and nothing is destroyed.
        let hal = unsafe { adapter.as_hal::<Vulkan>() }?;
        let instance = hal.shared_instance();
        let known = hal
            .physical_device_capabilities()
            .supports_extension(ash::ext::physical_device_drm::NAME);
        if !known || instance.instance_api_version() < vk::API_VERSION_1_1 {
            return None;
        }
        let mut drm = vk::PhysicalDeviceDrmPropertiesEXT::default();
        let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut drm);
        // SAFETY: the instance has Vulkan 1.1 and the device the extension, both checked above.
        unsafe {
            instance
                .raw_instance()
                .get_physical_device_properties2(hal.raw_physical_device(), &mut properties);
        }
        (drm.has_render == vk::TRUE)
            .then(|| PathBuf::from(format!("/dev/dri/renderD{}", drm.render_minor)))
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod system {
    use super::*;

    pub fn luid(_: &Adapter) -> Option<[u8; 8]> {
        None
    }

    pub fn drives_monitor(_: &Adapter, _: Option<isize>) -> bool {
        false
    }

    pub fn drm_render_node(_: &Adapter) -> Option<PathBuf> {
        None
    }

    pub fn hardware_exists() -> bool {
        true
    }

    pub fn free_memory(_: &Adapter) -> Option<u64> {
        None
    }
}
