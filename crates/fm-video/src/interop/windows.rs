#![allow(unsafe_code)]

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use fm_core::TextureAlpha;
use fm_gpu::wgpu::hal::api::Dx12;
use fm_gpu::wgpu::hal::dx12;
use fm_gpu::{GpuContext, SRGB_TO_REC2020, wgpu};
use fm_mpv_sys::RenderContext;
use fm_scene::{EyeLayout, SourceEncoding, SurfaceFrame};
use windows::Win32::Foundation::{CloseHandle, GENERIC_ALL, HANDLE, HMODULE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
    D3D_FEATURE_LEVEL_12_0, D3D_FEATURE_LEVEL_12_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_FENCE_FLAG_NONE, D3D11_RESOURCE_MISC_SHARED,
    D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device, ID3D11Device5, ID3D11DeviceContext,
    ID3D11DeviceContext4, ID3D11Fence, ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_SHARED, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS, D3D12_RESOURCE_STATE_COMMON, ID3D12Device,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE, IDXGIAdapter1,
    IDXGIFactory4, IDXGIResource1,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

use crate::port::{Drawn, FramePort, PortError};

/// Ten bits, so that the shades of an HDR film show no steps. mpv dithers to them.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgb10a2Unorm;
/// One is on screen, one is the newest, one is drawn, and a flight or a slow GPU can keep others.
const MOST_SLOTS: usize = 6;
/// A GPU that needs longer for one frame does not answer any more.
const PATIENCE: Duration = Duration::from_secs(1);
/// How long a frame waits for a free texture.
const FREE_WITHIN: Duration = Duration::from_millis(50);
/// Of the picture that is sent across first. One row has the 256 bytes that a copy needs.
const PROBE: [u32; 2] = [64, 16];
const PROBE_COLOR: [f32; 4] = [0.25, 0.5, 0.75, 1.0];

/// mpv draws into textures that the device of the window reads.
pub(crate) struct SharedPort {
    /// The generation of the device of the window.
    generation: u64,
    device: ID3D11Device5,
    context: ID3D11DeviceContext4,
    device12: ID3D12Device,
    fence: ID3D11Fence,
    /// The last value that the fence was told to reach.
    reached: u64,
    event: Event,
    maker: Maker,
    slots: Vec<Slot>,
    size: [u32; 2],
}

/// Which side makes the textures. Drivers differ in what they take.
#[derive(Clone, Copy, Debug)]
enum Maker {
    Direct3d12,
    Direct3d11,
}

struct Slot {
    texture: ID3D11Texture2D,
    view: wgpu::TextureView,
    /// Shared with every frame that shows the texture.
    lease: Arc<()>,
    /// Set once the GPU has read the texture for the last time. `None` before anybody asked.
    read: Option<Arc<AtomicBool>>,
    is_new: bool,
}

/// An event of the system, for the end of the work of the GPU.
struct Event(HANDLE);

// SAFETY: the handle belongs to the process and not to a thread.
unsafe impl Send for Event {}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and not used again.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn failed(what: &'static str) -> impl FnOnce(windows::core::Error) -> PortError {
    move |error| PortError::Gpu(format!("{what}: {error}"))
}

fn missing(what: &'static str) -> PortError {
    PortError::Gpu(format!("{what} gives nothing"))
}

impl SharedPort {
    pub fn open(gpu: &GpuContext) -> Result<Self, PortError> {
        // SAFETY: the device is only used through the reference that is taken here.
        let device12 = unsafe { gpu.device.as_hal::<Dx12>() }
            .map(|hal| hal.raw_device().clone())
            .ok_or_else(|| PortError::Gpu("the window is not drawn with Direct3D 12".into()))?;
        let (device, context) = second_device(&device12)?;
        // SAFETY: plain calls on live objects.
        let (fence, event) = unsafe {
            let mut fence: Option<ID3D11Fence> = None;
            device
                .CreateFence(0, D3D11_FENCE_FLAG_NONE, &mut fence)
                .map_err(failed("a fence"))?;
            let event = CreateEventW(None, false, false, None).map_err(failed("an event"))?;
            (fence.ok_or_else(|| missing("a fence"))?, Event(event))
        };
        let mut port = Self {
            generation: gpu.generation,
            device,
            context,
            device12,
            fence,
            reached: 0,
            event,
            maker: Maker::Direct3d12,
            slots: Vec::new(),
            size: [0; 2],
        };
        if let Err(error) = port.probe(gpu) {
            tracing::info!(%error, "shared textures of Direct3D 12 do not work, trying those of 11");
            port.maker = Maker::Direct3d11;
            port.probe(gpu)?;
        }
        tracing::info!(textures_of = ?port.maker, "films can stay on the GPU");
        Ok(port)
    }

    /// `ID3D11Device`
    pub fn device(&self) -> *mut c_void {
        self.device.as_raw()
    }

    /// Fills a small texture on one side and reads it on the other.
    fn probe(&mut self, gpu: &GpuContext) -> Result<(), PortError> {
        let (texture, seen) = self.texture(
            gpu,
            PROBE,
            wgpu::TextureUsages::COPY_SRC,
            wgpu::TextureUses::COPY_SRC,
        )?;
        // SAFETY: the texture can be drawn into and lives longer than the view.
        unsafe {
            let mut view = None;
            self.device
                .CreateRenderTargetView(&texture, None, Some(&mut view))
                .map_err(failed("a view of a shared texture"))?;
            let view = view.ok_or_else(|| missing("a view of a shared texture"))?;
            self.context.ClearRenderTargetView(&view, &PROBE_COLOR);
        }
        self.finish()?;

        let [width, height] = PROBE;
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("probe"),
            size: u64::from(width * height * 4),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            seen.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: None,
                },
            },
            seen.size(),
        );
        let submitted = gpu.queue.submit([encoder.finish()]);
        buffer.map_async(wgpu::MapMode::Read, .., |_| {});
        let waited = gpu.device.poll(wgpu::PollType::Wait {
            submission_index: Some(submitted),
            timeout: Some(PATIENCE),
        });
        waited.map_err(|error| PortError::Gpu(error.to_string()))?;
        let bytes = buffer
            .get_mapped_range(..)
            .map_err(|error| PortError::Gpu(error.to_string()))?;
        let (texels, _) = bytes.as_chunks::<4>();
        let is_right = |texel: &[u8; 4]| {
            let bits = u32::from_le_bytes(*texel);
            (0..3).all(|at| {
                let value = (bits >> (10 * at) & 0x3FF) as f32 / 1023.0;
                (value - PROBE_COLOR[at]).abs() < 0.004
            })
        };
        if texels.iter().all(is_right) {
            Ok(())
        } else {
            let first = texels.first().copied().unwrap_or_default();
            Err(PortError::Gpu(format!(
                "a shared texture arrives as {first:02x?}"
            )))
        }
    }

    /// Waits until the GPU has drawn all that the context was given.
    fn finish(&mut self) -> Result<(), PortError> {
        self.reached += 1;
        // SAFETY: plain calls on live objects.
        let waited = unsafe {
            self.context
                .Signal(&self.fence, self.reached)
                .map_err(failed("a signal"))?;
            self.context.Flush();
            self.fence
                .SetEventOnCompletion(self.reached, self.event.0)
                .map_err(failed("the end of a frame"))?;
            WaitForSingleObject(self.event.0, PATIENCE.as_millis() as u32)
        };
        // SAFETY: as above.
        unsafe { self.device.GetDeviceRemovedReason() }.map_err(failed("the device is gone"))?;
        if waited == WAIT_OBJECT_0 {
            Ok(())
        } else {
            Err(PortError::Gpu("a frame is not finished in time".into()))
        }
    }

    /// The same texture for both sides.
    fn texture(
        &self,
        gpu: &GpuContext,
        size: [u32; 2],
        usage: wgpu::TextureUsages,
        state: wgpu::TextureUses,
    ) -> Result<(ID3D11Texture2D, wgpu::Texture), PortError> {
        let (texture, resource) = match self.maker {
            Maker::Direct3d12 => self.made_by_12(size)?,
            Maker::Direct3d11 => self.made_by_11(size)?,
        };
        let extent = wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        };
        let dimension = wgpu::TextureDimension::D2;
        let seen = gpu.checked(|| {
            // SAFETY: the resource belongs to this device and has these properties. Such a texture
            // falls back to the common state after each submit and gets from there into `state` by
            // itself, so a texture with one use needs no barrier.
            unsafe {
                let raw = dx12::Device::texture_from_raw(resource, FORMAT, dimension, extent, 1, 1);
                gpu.device.create_texture_from_hal::<Dx12>(
                    raw,
                    &wgpu::TextureDescriptor {
                        label: Some("shared video frame"),
                        size: extent,
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension,
                        format: FORMAT,
                        usage,
                        view_formats: &[],
                    },
                    state,
                )
            }
        });
        let seen = seen.map_err(|error| PortError::Gpu(error.to_string()))?;
        Ok((texture, seen))
    }

    fn made_by_12(
        &self,
        [width, height]: [u32; 2],
    ) -> Result<(ID3D11Texture2D, ID3D12Resource), PortError> {
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: width.into(),
            Height: height,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R10G10B10A2_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET
                | D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS,
            ..Default::default()
        };
        // SAFETY: the descriptions live as long as the calls, and the handle is closed once.
        unsafe {
            let mut resource: Option<ID3D12Resource> = None;
            self.device12
                .CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_SHARED,
                    &desc,
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut resource,
                )
                .map_err(failed("a shared texture"))?;
            let resource = resource.ok_or_else(|| missing("a shared texture"))?;
            let handle = self
                .device12
                .CreateSharedHandle(&resource, None, GENERIC_ALL.0, None)
                .map_err(failed("a shared handle"))?;
            let opened = self.device.OpenSharedResource1::<ID3D11Texture2D>(handle);
            let _ = CloseHandle(handle);
            Ok((
                opened.map_err(failed("a texture in Direct3D 11"))?,
                resource,
            ))
        }
    }

    fn made_by_11(
        &self,
        [width, height]: [u32; 2],
    ) -> Result<(ID3D11Texture2D, ID3D12Resource), PortError> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R10G10B10A2_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: (D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0)
                as u32,
        };
        // SAFETY: the description lives as long as the call, and the handle is closed once.
        unsafe {
            let mut texture: Option<ID3D11Texture2D> = None;
            self.device
                .CreateTexture2D(&desc, None, Some(&mut texture))
                .map_err(failed("a shared texture"))?;
            let texture = texture.ok_or_else(|| missing("a shared texture"))?;
            let access = DXGI_SHARED_RESOURCE_READ.0 | DXGI_SHARED_RESOURCE_WRITE.0;
            let handle = texture
                .cast::<IDXGIResource1>()
                .and_then(|resource| resource.CreateSharedHandle(None, access, None))
                .map_err(failed("a shared handle"))?;
            let mut resource: Option<ID3D12Resource> = None;
            let opened = self.device12.OpenSharedHandle(handle, &mut resource);
            let _ = CloseHandle(handle);
            opened.map_err(failed("a texture in Direct3D 12"))?;
            let resource = resource.ok_or_else(|| missing("a texture in Direct3D 12"))?;
            Ok((texture, resource))
        }
    }

    /// A texture that nobody shows and the GPU no longer reads.
    fn free_slot(&mut self, gpu: &GpuContext, size: [u32; 2]) -> Result<usize, PortError> {
        let start = Instant::now();
        loop {
            for slot in &mut self.slots {
                if slot.is_new || slot.read.is_some() || Arc::strong_count(&slot.lease) > 1 {
                    continue;
                }
                // The last frame with it was submitted before its lease ended.
                let read = Arc::new(AtomicBool::new(false));
                let flag = Arc::clone(&read);
                gpu.queue
                    .on_submitted_work_done(move || flag.store(true, Ordering::Release));
                slot.read = Some(read);
            }
            // An error means that the device is lost, which the next frame finds out.
            let _ = gpu.device.poll(wgpu::PollType::Poll);
            let is_free = |slot: &Slot| {
                let is_read = |read: &Arc<AtomicBool>| read.load(Ordering::Acquire);
                slot.is_new || slot.read.as_ref().is_some_and(is_read)
            };
            if let Some(index) = self.slots.iter().position(is_free) {
                return Ok(index);
            }
            if self.slots.len() < MOST_SLOTS {
                let (texture, seen) = self.texture(
                    gpu,
                    size,
                    wgpu::TextureUsages::TEXTURE_BINDING,
                    wgpu::TextureUses::RESOURCE,
                )?;
                self.slots.push(Slot {
                    texture,
                    view: seen.create_view(&wgpu::TextureViewDescriptor::default()),
                    lease: Arc::new(()),
                    read: None,
                    is_new: true,
                });
                return Ok(self.slots.len() - 1);
            }
            if start.elapsed() > FREE_WITHIN {
                return Err(PortError::Busy);
            }
            thread::sleep(Duration::from_millis(1));
        }
    }
}

impl FramePort for SharedPort {
    fn draw(
        &mut self,
        mpv: &mut RenderContext,
        gpu: &GpuContext,
        size: [u32; 2],
    ) -> Result<Drawn, PortError> {
        if gpu.generation != self.generation {
            return Err(PortError::OtherDevice);
        }
        let size = within(size, gpu.caps.max_texture_2d);
        if self.size != size {
            self.size = size;
            // Frames that are still shown keep their textures.
            self.slots.clear();
        }
        let index = self.free_slot(gpu, size)?;
        let start = Instant::now();
        // SAFETY: the texture belongs to the device that mpv was given, and can be drawn into.
        unsafe { mpv.draw_into(self.slots[index].texture.as_raw()) }?;
        let picture = start.elapsed();
        self.finish()?;
        let slot = &mut self.slots[index];
        (slot.is_new, slot.read) = (false, None);
        Ok(Drawn {
            frame: SurfaceFrame {
                view: slot.view.clone(),
                size,
                encoding: SourceEncoding::SrgbInShader,
                to_working: SRGB_TO_REC2020,
                alpha: TextureAlpha::Opaque,
                gain_map: None,
                eyes: EyeLayout::Mono,
                revision: 0,
                generation: gpu.generation,
                lease: Some(slot.lease.clone()),
            },
            picture,
            hand_over: start.elapsed() - picture,
        })
    }
}

/// Keeps the shape of a size that is too large for a texture.
fn within([width, height]: [u32; 2], most: u32) -> [u32; 2] {
    let scale = (f64::from(most) / f64::from(width.max(height).max(1))).min(1.0);
    [width, height].map(|side| ((f64::from(side) * scale).round() as u32).clamp(1, most))
}

/// A device of Direct3D 11 on the adapter of the window. It can decode where the driver allows it.
fn second_device(
    device12: &ID3D12Device,
) -> Result<(ID3D11Device5, ID3D11DeviceContext4), PortError> {
    // SAFETY: plain calls on live objects, and the places for the results outlive the calls.
    unsafe {
        let factory: IDXGIFactory4 =
            CreateDXGIFactory1().map_err(failed("the list of adapters"))?;
        let adapter: IDXGIAdapter1 = factory
            .EnumAdapterByLuid(device12.GetAdapterLuid())
            .map_err(failed("the adapter of the window"))?;
        let levels = [
            D3D_FEATURE_LEVEL_12_1,
            D3D_FEATURE_LEVEL_12_0,
            D3D_FEATURE_LEVEL_11_1,
            D3D_FEATURE_LEVEL_11_0,
        ];
        let mut opened = Err(missing("Direct3D 11"));
        // An adapter that cannot decode refuses the second flag.
        for flags in [
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        ] {
            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;
            let result = D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                flags,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            );
            opened = result
                .map_err(failed("Direct3D 11"))
                .and_then(|()| device.zip(context).ok_or_else(|| missing("Direct3D 11")));
            if opened.is_ok() {
                break;
            }
        }
        let (device, context) = opened?;
        // mpv decodes on a thread of its own.
        let guard = context
            .cast::<ID3D11Multithread>()
            .map_err(failed("a lock for the device"))?;
        let _ = guard.SetMultithreadProtected(true);
        Ok((
            device.cast().map_err(failed("Direct3D 11.4"))?,
            context.cast().map_err(failed("Direct3D 11.4"))?,
        ))
    }
}
