use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use wgpu::{Adapter, AdapterInfo, Backend, DeviceType, Features, Instance};

use crate::native;

/// Direct3D 12 reserves 32 bytes for each of these when the device is created. The adapter
/// offers a million, far more than the app keeps alive.
const MAX_BINDINGS: u32 = 100_000;

const OPTIONAL_FEATURES: Features = Features::TEXTURE_COMPRESSION_BC
    .union(Features::POLYGON_MODE_LINE)
    .union(Features::TIMESTAMP_QUERY)
    .union(Features::VULKAN_EXTERNAL_MEMORY_FD)
    .union(Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF);

/// In the order they are tried. Software adapters come after the hardware of every backend.
const BACKENDS: &[Backend] = if cfg!(windows) {
    &[Backend::Dx12, Backend::Vulkan]
} else if cfg!(target_os = "macos") {
    &[Backend::Metal]
} else {
    &[Backend::Vulkan, Backend::Gl]
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GpuPreference {
    /// The adapter that drives the monitor on Windows, the integrated one elsewhere.
    #[default]
    Automatic,
    PowerSaving,
    HighPerformance,
}

/// When WARP, lavapipe and llvmpipe are used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Software {
    #[default]
    LastResort,
    /// For tests, and after repeated device losses.
    Only,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceLost {
    /// Generation of the lost device.
    pub generation: u64,
    pub message: String,
}

#[derive(Clone, Default)]
pub struct GpuOptions {
    pub preference: GpuPreference,
    pub software: Software,
    /// Part of an adapter name, from `--gpu`. Without a match the choice is automatic.
    pub adapter_name: Option<String>,
    /// `HMONITOR` of the window. Without it the primary monitor counts.
    pub monitor: Option<isize>,
    /// Display connection of the event loop. OpenGL on Wayland cannot make a surface without it.
    pub display: Option<Arc<dyn wgpu::wgt::WgpuHasDisplayHandle>>,
    /// Called on any thread when the driver resets or the adapter goes away.
    pub on_lost: Option<Arc<dyn Fn(DeviceLost) + Send + Sync>>,
}

impl fmt::Debug for GpuOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GpuOptions")
            .field("preference", &self.preference)
            .field("software", &self.software)
            .field("adapter_name", &self.adapter_name)
            .field("monitor", &self.monitor)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, thiserror::Error)]
#[error("no usable GPU: {}", .tried.join("; "))]
pub struct GpuError {
    /// One line for each backend or adapter that failed.
    pub tried: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct GpuCaps {
    pub backend: Backend,
    pub name: String,
    pub driver: String,
    /// WARP, lavapipe or llvmpipe.
    pub software: bool,
    pub max_texture_2d: u32,
    pub max_buffer: u64,
    pub max_binding: u64,
    pub compute: bool,
    /// Block compressed textures.
    pub bc: bool,
    pub wire_lines: bool,
    pub timestamps: bool,
    pub dmabuf_import: bool,
    /// Windows with Direct3D 12 only.
    pub adapter_luid: Option<[u8; 8]>,
    /// Linux with Vulkan only.
    pub drm_render_node: Option<PathBuf>,
}

impl GpuCaps {
    fn new(adapter: &Adapter, device: &wgpu::Device) -> Self {
        let info = adapter.get_info();
        let limits = device.limits();
        let features = device.features();
        Self {
            backend: info.backend,
            name: info.name,
            driver: format!("{} {}", info.driver, info.driver_info)
                .trim()
                .to_owned(),
            software: info.device_type == DeviceType::Cpu,
            max_texture_2d: limits.max_texture_dimension_2d,
            max_buffer: limits.max_buffer_size,
            max_binding: limits.max_storage_buffer_binding_size,
            compute: adapter
                .get_downlevel_capabilities()
                .flags
                .contains(wgpu::DownlevelFlags::COMPUTE_SHADERS),
            bc: features.contains(Features::TEXTURE_COMPRESSION_BC),
            wire_lines: features.contains(Features::POLYGON_MODE_LINE),
            timestamps: features.contains(Features::TIMESTAMP_QUERY),
            dmabuf_import: features.contains(Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF),
            adapter_luid: native::luid(adapter),
            drm_render_node: native::drm_render_node(adapter),
        }
    }
}

impl fmt::Display for GpuCaps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = if self.software {
            "software"
        } else {
            "hardware"
        };
        write!(
            f,
            "{} on {:?}, {kind}, driver {}",
            self.name, self.backend, self.driver
        )
    }
}

/// The one device of the process. Clones share it.
#[derive(Debug, Clone)]
pub struct GpuContext {
    pub instance: Instance,
    pub adapter: Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub caps: GpuCaps,
    /// Increases after each device loss.
    pub generation: u64,
}

impl GpuContext {
    /// Loads one driver after the other until a device opens. Blocks, so call it on a thread
    /// that runs beside the decoder.
    pub fn open(options: &GpuOptions) -> Result<Self, GpuError> {
        Self::open_generation(options, 0)
    }

    /// Opens a new device after this one was lost.
    pub fn reopen(&self, options: &GpuOptions) -> Result<Self, GpuError> {
        Self::open_generation(options, self.generation + 1)
    }

    /// Runs `create` and returns the first error the device reports for it. Without this, errors
    /// go to the log and the created objects are unusable.
    pub(crate) fn checked<T>(&self, create: impl FnOnce() -> T) -> Result<T, wgpu::Error> {
        let memory = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = self.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let created = create();
        let validation = pollster::block_on(validation.pop());
        let internal = pollster::block_on(internal.pop());
        let memory = pollster::block_on(memory.pop());
        // A failed allocation makes everything that uses it invalid, so it comes first.
        match memory.or(internal).or(validation) {
            Some(error) => Err(error),
            None => Ok(created),
        }
    }

    fn open_generation(options: &GpuOptions, generation: u64) -> Result<Self, GpuError> {
        let mut tried = Vec::new();
        if options.adapter_name.is_some() {
            if let Some(gpu) = Self::open_named(options, generation, &mut tried) {
                return Ok(gpu);
            }
            tracing::warn!(name = ?options.adapter_name, "no usable adapter has this name");
        }
        let mut software = Vec::new();
        for &backend in BACKENDS {
            let (instance, found) = adapters(backend, options, &mut tried);
            let (cpu, mut hardware): (Vec<_>, Vec<_>) = found
                .into_iter()
                .partition(|c| c.info.device_type == DeviceType::Cpu);
            software.extend(cpu.into_iter().map(|c| (instance.clone(), c)));
            if options.software == Software::Only {
                continue;
            }
            hardware
                .sort_by_key(|c| rank(c.info.device_type, c.drives_monitor, options.preference));
            for candidate in hardware {
                if let Some(gpu) =
                    Self::connect(&instance, candidate, options, generation, &mut tried)
                {
                    return Ok(gpu);
                }
            }
        }
        for (instance, candidate) in software {
            if let Some(gpu) = Self::connect(&instance, candidate, options, generation, &mut tried)
            {
                return Ok(gpu);
            }
        }
        Err(GpuError { tried })
    }

    fn open_named(options: &GpuOptions, generation: u64, tried: &mut Vec<String>) -> Option<Self> {
        let wanted = options.adapter_name.as_ref()?.to_lowercase();
        for &backend in BACKENDS {
            let (instance, found) = adapters(backend, options, tried);
            for candidate in found {
                if !candidate.info.name.to_lowercase().contains(&wanted) {
                    continue;
                }
                let gpu = Self::connect(&instance, candidate, options, generation, tried);
                if gpu.is_some() {
                    return gpu;
                }
            }
        }
        None
    }

    fn connect(
        instance: &Instance,
        candidate: Candidate,
        options: &GpuOptions,
        generation: u64,
        tried: &mut Vec<String>,
    ) -> Option<Self> {
        let Candidate { adapter, info, .. } = candidate;
        let mut limits = adapter.limits();
        limits.max_non_sampler_bindings = limits.max_non_sampler_bindings.min(MAX_BINDINGS);
        let request = adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("FastMedia"),
            required_features: adapter.features() & OPTIONAL_FEATURES,
            required_limits: limits,
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..Default::default()
        });
        let (device, queue) = match pollster::block_on(request) {
            Ok(opened) => opened,
            Err(error) => {
                tried.push(format!("{} on {:?}: {error}", info.name, info.backend));
                return None;
            }
        };
        // The default handler panics.
        device.on_uncaptured_error(Arc::new(|error: wgpu::Error| {
            tracing::error!(%error, "GPU error");
        }));
        let on_lost = options.on_lost.clone();
        device.set_device_lost_callback(move |reason, message| {
            if reason == wgpu::DeviceLostReason::Destroyed {
                return;
            }
            tracing::warn!(generation, message, "GPU device lost");
            if let Some(on_lost) = &on_lost {
                on_lost(DeviceLost {
                    generation,
                    message,
                });
            }
        });
        let caps = GpuCaps::new(&adapter, &device);
        tracing::info!(%caps, generation, "GPU device opened");
        Some(Self {
            instance: instance.clone(),
            adapter,
            device,
            queue,
            caps,
            generation,
        })
    }
}

struct Candidate {
    adapter: Adapter,
    info: AdapterInfo,
    drives_monitor: bool,
}

fn adapters(
    backend: Backend,
    options: &GpuOptions,
    tried: &mut Vec<String>,
) -> (Instance, Vec<Candidate>) {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = backend.into();
    // Part of Windows, so there is no compiler to ship.
    descriptor.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::Fxc;
    if let Some(display) = &options.display {
        descriptor = descriptor.with_display_handle(Box::new(display.clone()));
    }
    let instance = Instance::new(descriptor);
    let found: Vec<_> = pollster::block_on(instance.enumerate_adapters(backend.into()))
        .into_iter()
        .map(|adapter| Candidate {
            info: adapter.get_info(),
            drives_monitor: native::drives_monitor(&adapter, options.monitor),
            adapter,
        })
        .collect();
    if found.is_empty() {
        tried.push(format!("{backend:?}: no adapter"));
    }
    (instance, found)
}

/// The lowest rank is tried first.
fn rank(device: DeviceType, drives_monitor: bool, preference: GpuPreference) -> u8 {
    if preference == GpuPreference::Automatic && drives_monitor {
        return 0;
    }
    let (integrated, discrete) = if preference == GpuPreference::HighPerformance {
        (2, 1)
    } else {
        (1, 2)
    };
    match device {
        DeviceType::IntegratedGpu => integrated,
        DeviceType::DiscreteGpu => discrete,
        DeviceType::VirtualGpu => 3,
        DeviceType::Other => 4,
        DeviceType::Cpu => 5,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INTEGRATED: DeviceType = DeviceType::IntegratedGpu;
    const DISCRETE: DeviceType = DeviceType::DiscreteGpu;

    #[test]
    fn the_adapter_of_the_monitor_wins_unless_the_user_chose() {
        let first = |preference| {
            let mut found = [(INTEGRATED, false), (DISCRETE, true)];
            found.sort_by_key(|&(device, monitor)| rank(device, monitor, preference));
            found[0].0
        };
        assert_eq!(first(GpuPreference::Automatic), DISCRETE);
        assert_eq!(first(GpuPreference::PowerSaving), INTEGRATED);
        assert_eq!(first(GpuPreference::HighPerformance), DISCRETE);
    }

    #[test]
    fn without_a_known_monitor_the_integrated_adapter_wins() {
        let automatic = |device| rank(device, false, GpuPreference::Automatic);
        assert!(automatic(INTEGRATED) < automatic(DISCRETE));
        assert!(automatic(DISCRETE) < automatic(DeviceType::Other));
    }
}
