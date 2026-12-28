//! Facts about an adapter that wgpu does not report, read from the driver API below it.

use std::path::PathBuf;

use wgpu::{Adapter, Backend, Instance};

pub use system::{
    drives_monitor, drm_render_node, enumerate, free_memory, hardware_exists, in_order, luid,
};

use crate::GpuPreference;

/// An adapter that no driver was loaded for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Listed {
    pub luid: [u8; 8],
    pub is_software: bool,
}

/// Every adapter of the instance.
fn all(instance: &Instance, backend: Backend) -> Vec<Adapter> {
    pollster::block_on(instance.enumerate_adapters(backend.into()))
}

/// Windows with Direct3D 12 only.
#[cfg(not(windows))]
mod unordered {
    use super::*;

    pub fn in_order(_: Backend, _: GpuPreference, _: Option<isize>) -> Vec<Listed> {
        Vec::new()
    }

    pub fn enumerate(instance: &Instance, backend: Backend, _: Option<[u8; 8]>) -> Vec<Adapter> {
        all(instance, backend)
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod system {
    use wgpu::hal::api::Dx12;
    use wgpu::hal::dx12::fastmedia::with_only_adapter;
    use windows::Win32::Foundation::LUID;
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG, DXGI_ADAPTER_FLAG_SOFTWARE,
        DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, DXGI_GPU_PREFERENCE_MINIMUM_POWER,
        DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter1,
        IDXGIAdapter3, IDXGIFactory1, IDXGIFactory6,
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
            unsafe { adapter.GetDesc1() }.is_ok_and(|about| !is_software(&about))
        })
    }

    fn is_software(about: &DXGI_ADAPTER_DESC1) -> bool {
        about.VendorId == MICROSOFT
            || DXGI_ADAPTER_FLAG(about.Flags as i32).contains(DXGI_ADAPTER_FLAG_SOFTWARE)
    }

    /// The adapters in the order in which they should be tried, the software ones last. DXGI knows
    /// all of this without loading a driver. Empty for Vulkan, and before Windows 10 1803.
    pub fn in_order(
        backend: Backend,
        preference: GpuPreference,
        monitor: Option<isize>,
    ) -> Vec<Listed> {
        if backend != Backend::Dx12 {
            return Vec::new();
        }
        // SAFETY: takes no input and returns an owned COM object.
        let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory6>() }) else {
            return Vec::new();
        };
        let order = match preference {
            GpuPreference::HighPerformance => DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
            GpuPreference::Automatic | GpuPreference::PowerSaving => {
                DXGI_GPU_PREFERENCE_MINIMUM_POWER
            }
        };
        let mut found: Vec<_> = (0..)
            .map_while(|index| {
                // SAFETY: a plain query on a live COM object. An index past the end is an error.
                unsafe { factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(index, order) }.ok()
            })
            .filter_map(|adapter| {
                // SAFETY: as above.
                let about = unsafe { adapter.GetDesc1() }.ok()?;
                let is_software = is_software(&about);
                let is_first = preference == GpuPreference::Automatic
                    && !is_software
                    && has_monitor(&adapter, monitor);
                let listed = Listed {
                    luid: bytes(about.AdapterLuid),
                    is_software,
                };
                Some((listed, (is_software, !is_first)))
            })
            .collect();
        found.sort_by_key(|(_, rank)| *rank);
        found.into_iter().map(|(listed, _)| listed).collect()
    }

    /// With `only` at most the adapter with this LUID. The drivers of the others are not loaded.
    pub fn enumerate(instance: &Instance, backend: Backend, only: Option<[u8; 8]>) -> Vec<Adapter> {
        with_only_adapter(only, || all(instance, backend))
    }

    fn bytes(luid: LUID) -> [u8; 8] {
        let mut bytes = [0; 8];
        bytes[..4].copy_from_slice(&luid.LowPart.to_le_bytes());
        bytes[4..].copy_from_slice(&luid.HighPart.to_le_bytes());
        bytes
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
        Some(bytes(unsafe { dxgi(adapter)?.GetDesc() }.ok()?.AdapterLuid))
    }

    pub fn drives_monitor(adapter: &Adapter, monitor: Option<isize>) -> bool {
        dxgi(adapter).is_some_and(|dxgi| has_monitor(&dxgi, monitor))
    }

    fn has_monitor(dxgi: &IDXGIAdapter1, monitor: Option<isize>) -> bool {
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
    pub use super::unordered::{enumerate, in_order};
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
    pub use super::unordered::{enumerate, in_order};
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
