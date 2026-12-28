# Rendering architecture

Scope: how pixels reach the screen for images, video, audio visuals, 3D, splats and 360 media, and how all of them share one frame with the interface. The core engine study owns decoding, caches in main memory, the file layer and the catalogue. The toolkit study owns widgets, the app shell, animation values and the final workspace layout. Sections 16 and 17 list what this document needs from both.

Facts were checked on 27 December 2026 against crates.io, the wgpu source at v30.0.1 and v31.0.1, the mpv source at v0.42.0 and master, and Microsoft's documentation. Nothing was compiled or run. Statements marked "unverified" and every figure marked "estimate" need a measurement before code depends on them. Section 16 lists the experiments, X1 to X9.

## 1. Decisions

| Topic | Decision | Reason |
| --- | --- | --- |
| GPU layer | wgpu `=30.0.2` | egui, Slint, Vello, Masonry and `wgpu-3dgs-viewer` 0.8.0 all accept 30, and 31 rebuilds the swapchain on every resize |
| Windows backend | Direct3D 12, then Vulkan, then WARP | Best path to the D3D11 video frames, to HDR output and to frame latency control |
| macOS backend | Metal | The only native choice |
| Linux backend | Vulkan, then OpenGL | Vulkan can import DMA-BUF frames in wgpu 30, OpenGL keeps old machines working |
| Device | One device and one queue per process, created by `fm-gpu` | Media textures can then be drawn beside widgets without copies |
| Interface compositing | The toolkit draws into two textures we own: browser and chrome | A video frame can be shown without running the toolkit |
| Final image | One pass straight into the swapchain, no full screen FP16 intermediate | Saves 66 MB and one full screen pass at 4K |
| Colour maths | Linear light, Rec.2020 primaries, 1.0 is SDR white | One meaning for every medium |
| Embedded profiles | `moxcms` on the CPU at decode, 3x3 matrix in the shader | Textures then filter correctly in hardware |
| HDR output | FP16 with linear extended sRGB on Windows and macOS, SDR on Linux at first | wgpu 30 exposes that one combination on both systems |
| First video path | libmpv software render API on every OS | One implementation, no graphics interop, stays as the fallback |
| Windows video target | mpv D3D11 render API into D3D12 textures shared with D3D11 | Hardware decode with no copy to main memory |
| Linux video target | mpv OpenGL render API in our own EGL context, DMA-BUF to Vulkan | Works while the UI stays on Vulkan |
| macOS video target | mpv OpenGL render API in our own CGL context, IOSurface to Metal | Same shape as Linux |
| 3D | Own small PBR renderer | The maintained alternatives bring OpenGL, another GPU layer or an engine |
| Splats | Adopt `wgpu-3dgs-viewer` `=0.8.0` behind our trait | It has a GPU radix sort, runs on wgpu 30 and reads PLY and SPZ |
| Frame structure | A fixed list of passes, no render graph | There are fewer than ten passes and their order never changes |
| Drawing | On demand, zero frames while idle | Required by the UI spec |

## 2. wgpu setup

### Version

Pin `wgpu = "=30.0.2"` in the workspace manifest. `fm-gpu` re-exports it as `fm_gpu::wgpu`, and no other crate names wgpu in its own manifest. A version change is then one edit.

| Crate | wgpu requirement |
| --- | --- |
| egui-wgpu 0.38.1 | 30 |
| slint 1.19.1 | 30 or 29 (optional, marked unstable) |
| vello 0.12.1 | 30 |
| masonry_winit 0.5.0 | 30.0.1 |
| glyphon 0.12.0 | 30 |
| iced_wgpu 0.14.0 | 27 (its main branch is on 30) |
| wgpu-3dgs-viewer 0.8.0 | 30 |
| wgpu-3dgs-viewer 0.9.0 | 31 |

Reasons against the neighbours:

- 29 lacks the hal calls for foreign fences and the DMA-BUF import.
- 31.0.1 recreates the swapchain on every `Surface::configure`. [Issue 11502](https://github.com/gfx-rs/wgpu/issues/11502) measures 116 ms per resize step on D3D12, against 9 ms with 30.0.2. It is open.
- 30 has a known present cost over 29 of about 30 microseconds on one Linux test machine ([issue 9937](https://github.com/gfx-rs/wgpu/issues/9937)). That is acceptable.

Move to 31 or later when 11502 is fixed and the chosen toolkit has moved.

### Backend and adapter

Create the `Instance` with one backend only, and try the next one after a failure. Loading two drivers at start costs time that nobody sees a benefit from.

| OS | Order |
| --- | --- |
| Windows | DX12 hardware, Vulkan hardware, DX12 on WARP |
| macOS | Metal |
| Linux | Vulkan hardware, OpenGL hardware, lavapipe or llvmpipe when Mesa provides them |

D3D12 comes before Vulkan on Windows because the video textures are D3D resources, DXGI reports luminance and SDR white, and the D3D12 surface honours a frame latency of 1.

Adapter choice on machines with two GPUs:

- On Windows, enumerate DXGI adapters and take the one whose outputs include the monitor under the window. On a laptop this is usually the integrated GPU, which avoids waking the discrete one and copying each frame between them. On a desktop with an unused integrated GPU it picks the card that has the monitor.
- Elsewhere, ask for `PowerPreference::LowPower`. Wayland and macOS do not give an app a cheap way to learn which GPU scans out.
- A setting `GPU: automatic, power saving, high performance` applies at the next start. `--gpu <name>` overrides it for one run and for bug reports.
- The video decoder must use the same adapter. Pass the LUID on Windows and the DRM render node on Linux to `fm-video`.
- If a 3D model needs more than 50 ms per frame on an integrated GPU, show one notice that names the setting. Moving a live device between adapters is out of scope.

### Device

```rust
pub struct GpuContext {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub caps: GpuCaps,
    pub generation: u64,          // increases after each device loss
}

pub struct GpuCaps {
    pub backend: wgpu::Backend,
    pub software: bool,           // WARP, lavapipe, llvmpipe
    pub max_texture_2d: u32,
    pub max_buffer: u64,
    pub max_binding: u64,
    pub compute: bool,
    pub bc: bool,                 // block compressed textures
    pub wire_lines: bool,         // POLYGON_MODE_LINE
    pub timestamps: bool,
    pub dmabuf_import: bool,
    pub adapter_luid: Option<[u8; 8]>,
    pub drm_render_node: Option<PathBuf>,
}
```

Request the adapter's real limits. The wgpu defaults stop at 8192 px textures, 256 MiB buffers and 128 MiB storage bindings, and current desktop GPUs allow more. Request these features only when the adapter has them: `TEXTURE_COMPRESSION_BC`, `POLYGON_MODE_LINE`, `TIMESTAMP_QUERY`, `VULKAN_EXTERNAL_MEMORY_FD`, `VULKAN_EXTERNAL_MEMORY_DMA_BUF`. Every feature needs a working path without it.

### Surface

| Session | Format | Colour space | When |
| --- | --- | --- | --- |
| SDR | `Bgra8Unorm`, else `Rgba8Unorm` | sRGB, or Display P3 on macOS | Default |
| HDR | `Rgba16Float` | `ExtendedSrgbLinear` | The window's display is in an HDR mode at start, and the setting allows it |

- Use the formats without the `Srgb` suffix. Our shader does the encoding, and blending then happens on encoded values, which is what the toolkits assume for text.
- Present mode is `AutoVsync` with `desired_maximum_frame_latency: 1`. If the frame log shows missed frames over a two second window, use 2 for the rest of the session. Latency 1 gives the shortest delay from input to picture.
- The surface keeps its format for the whole session, because a format change flashes. Moving to an HDR monitor offers "Restart in HDR" in the info panel.
- Handle every variant of `CurrentSurfaceTexture`. Skip the frame on `Timeout` and `Occluded`, reconfigure on `Suboptimal`, `Outdated` and `Lost`, and log `Validation` as a bug.
- All windows of the process share the device. Each has its own surface, layer textures and frame log.

### Device loss

Drivers reset after updates, sleep and docking. `set_device_lost_callback` posts an event to the UI thread. The shell then:

1. Stops the video thread and drops every GPU object.
2. Creates a new device with `generation + 1` and reconfigures the surfaces.
3. Asks the core engine for the current picture, which is still in its main memory cache.
4. Refills thumbnails on demand and restarts video at its last position, paused if it was paused.

Every GPU cache entry stores its generation, so a handle from the old device cannot reach a draw call. Three losses in 60 seconds switch to the software adapter and show a notice. A flight in progress ends at its target.

### Machines with no usable GPU

WARP ships with Windows and Metal is present on every supported Mac, so the gap is Linux without Mesa's software drivers. In software mode:

- cap video output at 1280 x 720 and use the software video path
- turn off MSAA, shadows and splats
- draw at rest only, with animations set to reduced

If no adapter exists at all, show a native error dialog that names the missing package. A second renderer on the CPU for the interface would double the work for very few machines.

### Time to the first image

The budget is 150 ms warm and 400 ms cold. Device creation starts first and runs beside the decode:

```
main thread    parse arguments, create hidden window ............ configure, draw, show
gpu thread     instance, adapter, device, first pipeline ....|
decode pool    open file, header, decode at display size ....|
```

- The first frame uses one small pipeline, `first.wgsl`: a textured quad with nearest or linear sampling, the matrix and the display encoding. All other pipelines compile on a background thread after the first present.
- Show the window at the first frame or after 100 ms, filled with the canvas colour.
- On D3D12, wgpu compiles HLSL at run time and has no pipeline cache, since `PIPELINE_CACHE` is Vulkan only. A changed copy of wgpu-hal (`vendor/README.md`) keeps the output of FXC in `shaders-1.bin` in the cache folder, by the hash of the HLSL.
- It also creates a device for every adapter during the enumeration. The copy opens only the adapter that DXGI names first.
- On Windows the window is made visible behind a cloak (`DWMWA_CLOAK`) while the device opens, since the first `ShowWindow` takes 40 to 100 ms. The first frame lifts the cloak.
- Use the FXC compiler that is part of Windows for the 2D shaders. The 3D milestone repeats the measurement and adds `dxcompiler.dll` only if 3D pipelines take more than 500 ms to compile.
- Do not present the first frame through GDI or a CPU blit. It adds a second presentation path that has to hand over to DXGI without a flash. X1 can reopen this if a warm device takes more than 90 ms on the reference machine.
- Cache Vulkan pipelines on disk, keyed by adapter, driver version and app version.

## 3. The shared frame

### What a medium hands over

Every medium produces a `SurfaceFrame`. This is the contract that makes the morph work for all of them.

```rust
/// A drawable picture. Cheap to clone. Keeps its texture alive.
#[derive(Clone)]
pub struct SurfaceFrame {
    pub view: wgpu::TextureView,
    pub size: [u32; 2],
    pub encoding: SourceEncoding,
    pub to_working: [[f32; 3]; 3],     // source primaries to linear Rec.2020
    pub alpha: AlphaMode,              // Opaque, Premultiplied
    pub gain_map: Option<GainMapRef>,
    pub eyes: EyeLayout,               // Mono, SideBySide, TopBottom, TwoLayers
    pub revision: u64,                 // changes when the pixels change
    pub lease: Option<Arc<FrameLease>>,// returns a video slot when dropped
}

pub enum SourceEncoding {
    SrgbHardware,                      // *Srgb format, the sampler returns linear
    Linear,                            // Rgba16Float, 1.0 is SDR white
    SrgbInShader,
    Pq { reference_white_nits: f32, peak_nits: f32 },
}

/// One draw of a picture, for the canvas, a flight, a compare pane or an album cover.
pub struct MediaQuad {
    pub frame: SurfaceFrame,
    pub next: Option<(SurfaceFrame, f32)>, // cross fade target and amount
    pub dst: Rect,                         // physical px, may be fractional
    pub src: Rect,                         // 0..1 in the picture, for the crop
    pub orient: Orient,                    // eight flips and quarter turns
    pub clip: RoundedClip,                 // rect and radius in physical px
    pub opacity: f32,
    pub adjust: AdjustId,                  // exposure and similar, see section 5
    pub filter: Filter,                    // Exact, Smooth, Nearest, Rest
}

/// Implemented by the image canvas, video, 3D, splats, panorama and covers.
pub trait MediaSurface {
    /// Record offscreen work. Returns whether another frame is wanted.
    fn prepare(&mut self, cx: &mut FrameCx<'_>) -> Next;
    /// Picture for flights, thumbnails and copies. Always one plain quad.
    fn frame(&self) -> Option<SurfaceFrame>;
    /// Draw into the final pass while at rest in the viewer.
    fn draw(&self, pass: &mut wgpu::RenderPass<'_>, cx: &DrawCx<'_>);
}
```

During a flight only `frame()` is used. A tiled image returns its display size texture, a 3D view its offscreen result, and a video its newest published slot. The content keeps updating because `frame()` is read again on every frame while the animation supplies `dst`, `src`, `clip` and `opacity`.

### Layers and passes

```
offscreen, only when their content changed
  1 uploads        copies from staging into images, tiles, thumbnails, video
  2 mips           for the current image
  3 media          3D, splats, resampled image, panorama while flying
  4 browser layer  cell plates, thumbnails (ours), then the toolkit's browser draw list
  5 chrome layer   the toolkit's viewer controls, menus, dialogs

final pass, into the swapchain
  6 clear to the canvas colour
  7 browser layer quad, when the browser is visible
  8 scrim quad, during a flight
  9 media, or the flight, or two to four compare panes
 10 chrome layer quad
```

The browser and chrome layers are window sized `Rgba8Unorm` textures that hold sRGB encoded values. Chrome is premultiplied and cleared to transparent. We draw plates and thumbnails into the browser layer first, then the toolkit draws text, badges and focus rings over them with `LoadOp::Load`.

Consequences of this split:

- A new video frame needs passes 6 to 10 and an upload at most. The toolkit does not lay out or tessellate anything.
- A flight repaints the browser layer only if a thumbnail arrives.
- In full screen with nothing shown, pass 10 is skipped. The chrome texture is freed after 5 seconds.
- Each layer costs 8.3 MB at 1080p and 33 MB at 4K.

An FP16 scene target with a separate encode pass was considered, as research 02 proposes. It costs 66 MB at 4K and a full screen read and write per frame. The places that need linear light (filtering, cross fades, alpha over the checkerboard, gain maps) all happen inside one fragment shader, so the shader does that maths in linear light and writes the encoded result. What remains is fixed function blending of rounded edges, the scrim and the chrome, which looks right on encoded values.

In an HDR session the swapchain is linear. The layer shader then decodes the chrome and scales it to SDR white, and blending becomes linear. Thin text can look slightly lighter or heavier. Correct it with a coverage curve in that shader and compare by eye in task C5.

### Display encoding

Each pipeline that writes to the swapchain ends in the same function.

```wgsl
struct Display {
    to_display: mat3x3<f32>,   // linear Rec.2020 to display primaries
    mode: u32,                 // 0 sRGB curve, 1 scRGB linear, 2 PQ, 3 matrix + curve, 4 LUT
    sdr_scale: f32,            // Windows HDR: sdr_white_nits / 80, otherwise 1
    headroom: f32,             // display peak / SDR white, 1 on SDR
    dither: f32,               // one output step, 0 for FP16
}

fn encode_display(linear2020: vec3<f32>, px: vec2<u32>) -> vec3<f32> {
    let c = display.to_display * linear2020;
    if display.mode == 1u { return c * display.sdr_scale; }
    var e = display_curve(clamp(c, vec3(0.0), vec3(1.0)));   // curve or LUT by mode
    return e + (blue_noise(px) - 0.5) * display.dither;
}
```

### Redraw and pacing

```rust
bitflags! { pub struct Dirty: u32 {
    const BROWSER = 1; const CHROME = 2; const MEDIA = 4; const GEOMETRY = 8;
    const FLIGHT = 16; const DISPLAY = 32;
}}
```

- Sources of a frame: input that changes state, a finished upload, a published video frame, a running animation, a caret blink. If `Dirty` is empty, no frame is requested and the event loop sleeps.
- Read input as late as possible: wait for the swapchain image first, then drain events, step animations and record. This shortens drag latency by most of a refresh interval.
- During a flight, present on every refresh. On ProMotion displays keep presenting for 250 ms after it, as research 07 found.
- Video on a 144 Hz display presents only when a new frame is published or the interface changes. That is 24 to 60 presents per second.
- Submit once per frame. Thumbnail renders of models go in their own later submits, so they never delay the visible frame.
- The frame log stores CPU time, GPU time by timestamp query, present interval and upload bytes for the last 600 frames. A developer overlay draws it and the smoke test prints it.

### GPU memory

```rust
pub enum Class { Pinned, Neighbour, Tile, Thumb, Idle }

pub struct GpuBudget { limit: u64, used: [u64; 5], lru: SlotMap<Key, Entry> }
impl GpuBudget {
    /// Makes room, evicting lower classes first, oldest first. Err when only Pinned is left.
    pub fn reserve(&mut self, bytes: u64, class: Class) -> Result<Reservation, OverBudget>;
}
```

- The current picture, a flight's textures and the video ring are pinned. Everything else can go.
- The limit is the smaller of 512 MB and half of the free budget the OS reports. Read it with `IDXGIAdapter3::QueryVideoMemoryInfo`, `VK_EXT_memory_budget` or `recommendedMaxWorkingSetSize`. wgpu has no public call for this, so `fm-gpu` reads it through hal. Without a figure, use 256 MB.
- A 3D scene can take up to half of the free budget. Its textures are halved in size until it fits.
- On integrated GPUs these bytes are main memory, so report the total to the core engine, which keeps the process under one limit.

Working set in an SDR session with one picture fitted to the window:

| Item | 1920 x 1080 | 3840 x 2160 |
| --- | --- | --- |
| Swapchain, 3 images | 25 MB | 100 MB |
| Browser and chrome layers | 17 MB | 66 MB |
| Display size picture | 8 MB | 33 MB |
| Two neighbours | 17 MB | 66 MB |
| Total | 67 MB | 265 MB |

The 100 MB target holds at 1080p. At 4K it cannot include the GPU share. While the viewer is open and idle, free the browser layer after 5 seconds and rebuild it from cached thumbnails on return.

## 4. Image canvas

### Textures and upload

| Source | Texture | Bytes per pixel |
| --- | --- | --- |
| 8-bit, any matrix profile | `Rgba8UnormSrgb` | 4 |
| 8-bit greyscale | `Rgba8UnormSrgb` | 4 |
| 10-bit and more, float, HDR, LUT profiles | `Rgba16Float`, linear | 8 |
| Gain map | `R8Unorm` or `Rgba8Unorm` | 1 or 4 |

Pictures come in two sizes. The decoder first delivers one resampled to its exact size on screen with Lanczos3 in linear light. It is drawn one texel per pixel, so the fitted view is as sharp as the filter allows and costs almost nothing. The full resolution is requested when the user zooms past the display size texture, or after 300 ms at rest on the current picture.

Upload rules:

1. A pool of eight mapped staging buffers of 8 MB each. Decode threads write converted rows directly into them, with rows padded to the 256 byte alignment of `bytes_per_row`.
2. The render thread only records `copy_buffer_to_texture`. It never converts or copies pixels.
3. Limits per frame: no limit for the first picture after launch, 8 MB during a flight, 32 MB otherwise.
4. A partly filled texture is never drawn. The canvas swaps when the last band is in.
5. If all staging buffers are in use, the decoder waits. This bounds memory at 64 MB. Release buffers beyond two after 2 seconds without uploads.

wgpu 30 exposes mapped memory through a write only view. Confirm in task A3 that the view can be sent to another thread. If it cannot, decode threads produce bands in ordinary memory and the render thread copies at most 8 MB per frame.

### Mips

Generate the chain for full resolution textures on the GPU, one level per draw with a linear sampler on `Srgb` or float formats, so averaging happens in linear light. A 24 megapixel picture with mips takes 128 MB. Premultiply alpha before upload, or edges get dark fringes.

### Filters

| Zoom | Filter | Reason |
| --- | --- | --- |
| Exact display size texture | `textureLoad` | Already filtered by the CPU |
| Below 100%, moving | Trilinear from the mip chain | Cheap and stable during motion |
| Below 100%, at rest for 150 ms | Two pass Lanczos3 into a cached texture, blended in over 80 ms | Restores fine detail that trilinear blurs |
| 100% | `textureLoad` with the origin on a whole pixel | One texel is one physical pixel |
| 100% to 400% | Catmull-Rom with nine linear samples | Sharp, and cheap on integrated GPUs |
| 400% and up | Nearest with one physical pixel of edge blending | Even pixel sizes at fractional zoom |

```wgsl
fn sample_nearest_aa(uv_px: vec2<f32>, zoom: f32) -> vec4<f32> {
    let i = floor(uv_px - 0.5) + 0.5;
    let f = clamp((uv_px - i - 0.5) * zoom + 0.5, vec2(0.0), vec2(1.0));
    return textureSampleLevel(tex, linear_clamp, (i + f) / size, 0.0);
}

fn pixel_grid(uv_px: vec2<f32>, zoom: f32, c: vec3<f32>) -> vec3<f32> {
    let d = fract(uv_px) * zoom;                 // distance from the texel edge in screen px
    let dark = any(d < vec2(1.0));
    let light = any(d >= vec2(1.0) & d < vec2(2.0));
    return select(select(c, mix(c, vec3(1.0), 0.24), light), c * 0.76, dark);
}
```

The grid starts at 800%. From 4800% the toolkit draws hex values over the canvas, with colours read from the CPU copy through the core engine. The checkerboard comes from the fragment position in 8 px squares and is mixed under the picture in linear light before encoding. The checker colours are converted from their sRGB values.

### Transform

```rust
#[derive(Clone, Copy)]
pub struct ViewTransform {
    pub centre: DVec2,    // screen position of the picture centre, physical px
    pub zoom: f64,        // physical px per image px
    pub orient: Orient,   // file orientation combined with user turns and flips
    pub straighten: f64,  // radians, only while editing
}

impl ViewTransform {
    pub fn zoom_at(&mut self, cursor: DVec2, zoom: f64) {
        let k = zoom / self.zoom;
        self.centre = cursor + (self.centre - cursor) * k;
        self.zoom = zoom;
    }
    pub fn image_to_screen(&self, p: DVec2, size: DVec2) -> DVec2 {
        self.centre + self.matrix() * (p - size * 0.5) * self.zoom
    }
    pub fn screen_to_image(&self, s: DVec2, size: DVec2) -> DVec2 {
        self.matrix().inverse() * (s - self.centre) / self.zoom + size * 0.5
    }
}
```

- `f64` on the CPU keeps pan steps exact on gigapixel images. The shader gets the four corners and texture coordinates relative to the visible tile.
- A zoom step that crosses 100% or the fit size stops exactly on it.
- At rest, round the top left corner to a whole physical pixel. While panning, the position may be fractional except at 100%, where it always snaps.
- Clamp the centre so the picture edge stops at the window edge, and centre an axis that fits.
- Linked compare panes share `zoom` and the relative position. Each pane sets a scissor rectangle. Difference mode is one shader that samples both pictures and writes the absolute difference in linear light.

### Tiled images

Use tiles above 40 megapixels or when a side exceeds the adapter's limit (commonly 16384). Below that, one texture is simpler and pans without any streaming.

```rust
pub trait TileSource: Send + Sync {
    fn levels(&self) -> &[LevelInfo];                 // level 0 is full size, each next is half
    fn request(&self, id: TileId, prio: Priority) -> Ticket;
    fn cancel(&self, t: Ticket);
}
pub struct TileId { pub level: u8, pub x: u32, pub y: u32 }
```

- Tiles are 512 px with a 4 px border on each side, so filters never read across a seam.
- They live in array textures with 64 layers of 520 px. A page takes 69 MB in 8-bit. Draw visible tiles as one instanced call per page.
- Pick the level by rounding `log2(1 / zoom)`. The worst case then reads 1.41 texels per pixel, and a 4K window needs up to 84 tiles, or two pages.
- Request missing tiles by distance from the cursor or the window centre, plus one ring outside the view. While a tile is missing, draw its nearest loaded parent.
- Cancel requests that leave the view. Keep the coarsest level resident, so the screen never shows a hole.
- Panorama viewers use the same source with tiles from an equirectangular or cube layout.

### Animated images

- The decoder delivers frames with a start time. The canvas keeps a ring of four textures and swaps the visible one.
- Show the last frame whose start time is at or before the predicted display time. Late frames are dropped and the clock never drifts.
- A duration of 10 ms or less counts as 100 ms, which matches common browser behaviour.
- Keep every frame on the GPU when they total under 64 MB. Otherwise stream them.
- Schedule the wake-up for the next frame time, so a slow animation uses no GPU time between frames.

## 5. Colour

### Working space

All shader maths uses linear light with Rec.2020 primaries, where 1.0 is SDR white. Rec.2020 holds Display P3 and Adobe RGB except for a sliver at the P3 red corner, and FP16 keeps the small negative values there. PQ sources map 203 nits to 1.0.

### Profiles

`moxcms` 0.9.3 runs on the decode threads:

- Matrix profiles at 8 bits keep their own primaries. The CPU maps the file's curve to the sRGB curve with a 256 entry table when they differ, and the shader applies one 3x3 matrix. sRGB and Display P3 files need no CPU work.
- LUT profiles (CMYK, scanner and some printer profiles) and all sources above 8 bits convert on the CPU to linear FP16 in Rec.2020.
- A missing profile means sRGB. A broken one means sRGB with a note in the info panel.

A 3D LUT per file in the shader was the alternative from research 02. It leaves native values in the texture, and then the sampler and the mips average encoded values, which darkens fine detail. Converting first avoids that and leaves one sampling shader. The price is 8 bytes per pixel for the files that need it.

### Display profile

- Windows with an SDR display: read the monitor's ICC profile. For a matrix profile, upload its 3x3 matrix and a 1024 entry curve. For a LUT profile, bake a 33 point 3D LUT with `moxcms`, indexed by sRGB encoded values. Cache it by profile hash.
- Windows with HDR on: output linear extended sRGB and let the system convert to the panel.
- macOS: tag the surface and let the system convert.
- X11: read `_ICC_PROFILE` from the root window and use the Windows SDR path.
- Wayland: output sRGB. The compositor converts if it can.
- The interface layers pass through the same conversion, so canvas grey and picture grey match.

Windows 11 can also run an SDR display in automatic colour management. DXGI cannot tell this apart from ordinary SDR. Whether the profile lookup then returns a neutral profile is unverified. Test it on such a display, or colours are converted twice.

### HDR output

| System | Output | Values |
| --- | --- | --- |
| Windows, HDR on | FP16, `ExtendedSrgbLinear` | Multiply by `sdr_white_nits / 80` |
| macOS with headroom | FP16, `ExtendedSrgbLinear` | 1.0 is SDR white, values above it use headroom |
| Linux, Wayland | SDR at first. Later `Bt2100Pq` where the driver lists it | Mesa and compositor support varies |
| Linux, X11 | SDR | No standard path |

Microsoft documents 1.0 as 80 nits on an HDR display, and Windows users commonly set SDR white near 200 nits. The wgpu documentation describes 1.0 as SDR reference white. Our scale follows Microsoft. Experiment X7 checks it on a real display.

`Surface::display_hdr_info()` supplies the figures: absolute nits on Windows, multipliers on macOS. Re-read it on window moves between displays, on display change events, and every 500 ms on macOS while an HDR picture is visible, because headroom changes with brightness. `tone_map_headroom().unwrap_or(1.0)` gives the display boost.

Thumbnails and the interface are always SDR.

### Tone mapping

| Content | Operator | Where |
| --- | --- | --- |
| HDR photos and EXR | BT.2390 roll-off on the largest channel, from content peak to display peak | Canvas shader |
| Gain map photos | Gain map weight for the current headroom, no tone mapper | Canvas shader |
| Video | mpv's tone mapping to the peak we pass | mpv |
| 3D | Khronos PBR Neutral, SDR output | End of the 3D pass |

Applying the roll-off to the largest channel and scaling the other two by the same factor keeps hue. Content peak is the 99.99th percentile, measured by the decoder from the display size picture. We write the curve ourselves, since `zentone` is AGPL.

```wgsl
fn eetf(x: f32, src_peak: f32, dst_peak: f32) -> f32 {      // SDR white units in and out
    let s = pq_encode(src_peak * 203.0);
    let e1 = pq_encode(x * 203.0) / s;
    let max_l = pq_encode(dst_peak * 203.0) / s;
    let ks = 1.5 * max_l - 0.5;
    if max_l >= 1.0 || e1 < ks { return x; }
    let t = (e1 - ks) / (1.0 - ks);
    let t2 = t * t; let t3 = t2 * t;
    let p = (2.0*t3 - 3.0*t2 + 1.0)*ks + (t3 - 2.0*t2 + t)*(1.0 - ks) + (3.0*t2 - 2.0*t3)*max_l;
    return pq_decode(p * s) / 203.0;
}

fn apply_gain(base: vec3<f32>, g: vec3<f32>, m: GainMeta, headroom: f32) -> vec3<f32> {
    let w = clamp((log2(headroom) - m.cap_min) / (m.cap_max - m.cap_min), 0.0, 1.0);
    let lg = mix(m.gain_min, m.gain_max, pow(g, 1.0 / m.gamma));
    return (base + m.offset_sdr) * exp2(lg * w) - m.offset_hdr;
}
```

With headroom 1 the weight is 0 and the base picture passes through, apart from the two offsets. Return `base` directly in that case so an SDR display shows the exact file values.

### Adjustments and dithering

One uniform block serves every medium: exposure, contrast, saturation, temperature, channel view, clipping marks and false colour. It runs in linear light after the gain map and before tone mapping. The editing panel previews with it, and the core engine applies the same formulas when saving. A test compares both.

Dither with a 64 x 64 blue noise texture and one output step when writing 8 or 10 bits. Skip it when an sRGB picture is shown at 100% on an unconverted sRGB display, so a screenshot matches the file bytes.

## 6. Video

### Why libmpv

Direct FFmpeg would give decoded surfaces with less indirection. We would then own audio output on three systems, audio and video sync, pitch correction, ASS subtitles, seeking, stream buffering, tone mapping, deinterlacing and three hardware decode paths. mpv has all of these in daily use. Keep `VideoBackend` free of mpv types, so another backend stays possible.

Ship the LGPL build. mpv's own [0.42.0 release](https://github.com/mpv-player/mpv/releases/tag/v0.42.0) publishes LGPL libmpv archives for Windows x86_64 and arm64 (56 MB and 40 MB zipped). Research 02 names only a third party source. It has no libmpv archive for macOS, so that build is ours to make in CI. Linux uses the distribution's library or the one in the Flatpak.

`fm-mpv-sys` is a small hand written binding loaded with `libloading`. `libmpv2-sys` 4.0.1 predates the D3D11 render API and links at build time.

Two version facts matter:

- 0.42.0 (client API 2.6) added the D3D11 render API.
- The render API in 0.42.0 uses mpv's older `gpu` renderer. Master (API 2.7, not released) selects `gpu-next` by default for it. Dolby Vision profile 7 and the newer tone mapping need that version. Read the API version at run time and record it in the info panel.

### Paths that were evaluated

| Path | Result |
| --- | --- |
| Software render API | First implementation and permanent fallback |
| D3D11 render API with shared textures | Target on Windows |
| OpenGL render API in a separate context with shared memory | Target on Linux and macOS |
| OpenGL render API sharing wgpu's own GLES context | Rejected: the whole app would run on OpenGL, which loses HDR and D3D12, and wgpu does not expect foreign calls in its context |
| OpenGL through ANGLE on Windows | Rejected: the D3D11 API does the same work without ANGLE's libraries |
| Vulkan render API | Wait: [pull request 18952](https://github.com/mpv-player/mpv/pull/18952) is open. It would replace the Linux path |
| Child window with `--wid` | Rejected: no rounded clip, opacity or animated rectangle, overlays need a second transparent window, no 360, and native Wayland has no foreign child windows |

If a machine has broken interop, it falls back to the software path. Morphs and overlays then still work, at a lower resolution. This happens inside the film: the player sets `vo=null`, makes the other render context, sets `vo=libmpv` again, and mpv follows with an exact seek to the present position.

### Frame port

mpv renders on its own thread. The compositor never waits for it.

```rust
pub trait VideoBackend: Send {
    fn load(&mut self, src: MediaSource, opts: LoadOptions) -> Result<()>;
    fn command(&mut self, c: PlayerCommand);          // play, pause, seek, tracks, speed
    fn poll_events(&mut self, out: &mut Vec<PlayerEvent>);
    fn set_output(&mut self, spec: OutputSpec);       // size, encoding, peak
    fn latest(&mut self) -> Option<SurfaceFrame>;     // newest completed frame
    fn presented(&mut self, at: Instant);
}

pub struct OutputSpec {
    pub size: [u32; 2],          // final size on screen, from the viewer at rest
    pub encoding: VideoEncoding, // Sdr8, Sdr10, Pq10
    pub peak_nits: f32,
}

/// Three slots: one on screen, one ready, one being drawn.
enum Slot { Free, Rendering, Ready { seq: u64 }, Leased { seq: u64 } }
```

Synchronisation is the same on every OS:

1. The video thread takes a `Free` slot, calls `mpv_render_context_render`, inserts a fence in its own API and waits for it on the CPU.
2. It marks the slot `Ready` and wakes the UI thread.
3. The compositor takes the newest `Ready` slot. An older ready slot becomes `Free`.
4. When the compositor drops the lease, `Queue::on_submitted_work_done` returns the slot after the GPU has finished reading it. Each frame polls the device once, and the video thread polls it when it finds no free slot.

This gives a correct hand-over without foreign semaphores in the UI's queue, so a slow video frame can never stall the interface. It costs the video thread a few milliseconds of waiting (estimate). The hal calls `add_wait_fence`, `add_wait_event` and `add_wait_semaphore` exist in wgpu 30 if that wait proves expensive.

Rules from mpv's headers that the video thread must follow: call no other libmpv function for that handle from the render thread, one render context per player, no calls from inside callbacks, and free the render context before the player. Set `MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME` to 0.

### Output size and encoding

- mpv scales to the exact size on screen, since its scalers are better than our sampler. During a flight the size stays at the final size. After a window resize, recreate the ring once the size has been stable for 100 ms.
- SDR session: `target-trc=srgb`, `target-prim` set to sRGB or Display P3. `RGB10A2` on hardware paths and 8-bit on the software path.
- HDR session with an HDR file: `target-trc=pq`, `target-prim=bt.2020`, `target-peak` from the display, `RGB10A2`. The canvas shader decodes PQ. This uses half the memory of FP16 and works in the older `gpu` renderer, whose render API has no scRGB target.
- SDR file in an HDR session: keep sRGB output. Our shader places it at SDR white.
- Three 4K slots take 100 MB.
- Subtitles are drawn by mpv into the frame. For 360 video the toolkit draws the subtitle text instead, because baked text would bend with the sphere.

### Software path, first milestone

mpv writes `rgb0` pixels into a 64 byte aligned buffer. We copy that into staging and upload it as `Rgba8UnormSrgb`.

| Output size | Bytes per frame | Upload at 60 fps |
| --- | --- | --- |
| 1280 x 720 | 3.7 MB | 0.2 GB/s |
| 1920 x 1080 | 8.3 MB | 0.5 GB/s |
| 3840 x 2160 | 33.2 MB | 2 GB/s |

Cap the output at 1920 x 1080. The conversion runs on one CPU thread, and mpv's header calls this path very slow. Use `hwdec=auto-copy`, so decoding still runs on the GPU and frames are copied back. A 4K 60 fps file decodes, is scaled down on the CPU and will likely drop frames on older machines. HDR files may look wrong here. Show "Software video path" in the info panel.

### Windows target

mpv draws with D3D11 and we draw with D3D12, so frames cross between APIs on the same adapter.

Built in `fm-video/src/interop/windows.rs` and `fm-video/src/player/frames.rs`. Hardware with a GPU is still to be reported (X2). `fastmedia --bench-film <file>` measures both ways.

1. Create a D3D11 device on the adapter with our LUID, with video support and without the single threaded flag. Only the video thread uses its immediate context, apart from mpv's decoder, for which the device has its lock on.
2. Create the textures, up to six, in D3D12 on `raw_device()` with a shared heap, `ALLOW_RENDER_TARGET` and `ALLOW_SIMULTANEOUS_ACCESS`. The second flag lets the resource return to the common state after each submit, which wgpu's state tracking does not know about.
3. Open them in D3D11 with `OpenSharedResource1` and pass each as `MPV_RENDER_PARAM_D3D11_FBO`.
4. Wrap the D3D12 side with `Device::texture_from_raw` and `create_texture_from_hal`, with the initial state set to shader resource.
5. After each render, signal a D3D11 fence, flush, and wait for it on the video thread.
6. A texture is drawn again after the last frame with it was dropped and the queue has passed that point (`on_submitted_work_done`).

Before the first film a small picture with a known colour goes across and is read back. A machine where it does not arrive uses the software path. The same happens after an error of a call, a fence that takes over a second, a lost device, or an error that mpv logs for `libmpv_render`, since mpv draws a blue frame then and returns no error. `playback.films_on_gpu` turns the path off, WARP does not use it, and songs stay on the software path.

Hardware decode is `d3d11va` on the same D3D11 device, with no trip through main memory. mpv copies each decoded picture once inside the GPU, because `d3d11va-zero-copy` is off by default. Our own part adds no pixel copy: mpv draws into the texture we sample.

- `hwdec` is `d3d11va,auto-copy`. A film with a filter of FFmpeg (black bars, adjusted colours, turned subtitles) uses `auto-copy` until its end, since mpv does not download frames for those filters.
- The texture is `RGB10A2`, holds the values of mpv as they are, and our shader undoes the sRGB curve, as the software path does with its format. mpv leaves the curve of SDR films alone and maps HDR films to SDR, with the peak of each scene.
- HDR films (PQ and HLG) take this path too, and `playback.hdr_on_gpu` sends them to the software path when it is off. mpv maps their brightness on the GPU, with the curve of BT.2390. The software path has its own curve in `tone.rs`, so the two do not look the same. The curve of a film is known only after it opens, so the player chooses again before it lets the first frame through.
- There is no size cap on this path. `playback.largest_picture` counts for the software path.

If a driver refuses step 3, create the textures in D3D11 with `SHARED | SHARED_NTHANDLE` and open them in D3D12. If both fail, use the software path. mpv's header suggests a keyed mutex for sharing. D3D12 offers no keyed mutex call, so a fence is the way across.

### Linux target

1. The video thread owns an EGL display and context for the same DRM device as our Vulkan adapter.
2. Allocate three buffers with GBM, using format modifiers that both EGL and Vulkan list.
3. Import each into OpenGL as an `EGLImage` with a framebuffer, and into wgpu with `vulkan::Device::texture_from_dmabuf_fd`. That call takes single plane RGB, which is all we need.
4. Render, then wait on an EGL fence before publishing.

GBM allocation is preferred over exporting an existing GL texture, because the modifier is then chosen from the list both sides support.

Pass `MPV_RENDER_PARAM_WL_DISPLAY` or `X11_DISPLAY` so mpv can load VAAPI for Intel and AMD. NVIDIA decodes through NVDEC and CUDA interop with OpenGL. DMA-BUF import with NVIDIA's own driver is unverified and gets its own experiment run. When the app itself runs on the OpenGL backend, use the software path.

### macOS target

1. The video thread owns a CGL context.
2. Three IOSurfaces, `BGRA8` or a 10-bit format. Bind each to a rectangle texture with `CGLTexImageIOSurface2D` and a framebuffer.
3. Wrap the same IOSurface as an `MTLTexture`, then `metal::Device::texture_from_raw`.
4. Render, wait on a GL sync object, publish.

mpv's render header lists CGL as the requirement for hardware decode through this API, while its manual documents VideoToolbox with `vo=libmpv` for iOS only. So zero copy decode is unverified on macOS, and `videotoolbox-copy` is the fallback. Apple has deprecated OpenGL since macOS 10.14 but still ships it. The Vulkan render API over MoltenVK, or a Metal backend in mpv, would replace this path.

### Later: a separate process

Research 06 asks for libmpv to move into its own process before remote places ship. The frame port already allows it. D3D shared handles, DMA-BUF descriptors and IOSurface identifiers cross process borders, and slot states move to a small shared memory block. No type in `VideoBackend` may hold a raw pointer.

### Preview thumbnails

Use hidden libmpv players for both timeline previews and grid thumbnails, so no second FFmpeg is shipped.

- Settings: `vo=null`, audio off, `hwdec=no`, paused, keyframe seeks, two decode threads, and a scale filter to 320 px. Read the frame with `screenshot-raw`. In 0.42.0 that command falls back to the output's current frame when the output has no screenshot support. That this works with `vo=null` is unverified, see X6.
- mpv's header advises against the software render API for taking single frames, so this path avoids it.
- One player serves the timeline of the open video. It takes the request nearest to the pointer first and drops older ones. Results go into a strip of 160 px frames kept by the core engine.
- One more player serves the grid, two on machines with eight or more cores. It pauses while a video plays.
- Pick the grid frame at 10% of the duration. If more than 95% of it is black, try 25%.
- Remote files get neither by default, since each frame costs requests.

## 7. Audio visuals

The core engine decodes PCM for peaks and stores minimum, maximum and RMS in a pyramid of 256, 2048 and 16384 samples per entry.

- Waveform: upload the level closest to the drawn width as a storage buffer, or as a texture on OpenGL. Draw one instanced quad per 2 px bar with 1 px gaps, coloured by position against the playhead. Moving the playhead changes one uniform. Peaks that arrive during analysis append to the buffer.
- Spectrum: off by default and outside the MVP. `realfft` 3.5.1 with a 2048 sample Hann window, 64 logarithmic bands from 40 Hz to 16 kHz, fast rise and slow fall. mpv's API does not hand out PCM, so the core engine decodes the same file a second time around the playback position. Streams with no local copy show no spectrum.
- Album covers use the same `MediaQuad` as pictures, with a 2 px radius, so they take part in flights.

Both draw into the chrome layer at the rectangle the toolkit reserves. They live in `fm-scene`, since each is under 200 lines.

## 8. 3D renderer

### Own or adopted

Build time and binary size below are estimates from dependency lists, for a release build on a four core CI runner. Nothing was built.

| Option | State | Added build, size (estimate) | Verdict |
| --- | --- | --- | --- |
| Own renderer on wgpu | To write, 4,000 to 6,000 lines | under 1 min, 1 MB | Chosen |
| rend3 0.3.0 | Repository archived, last push July 2024, crate on wgpu 0.12 | 1 min, 2 MB | No maintainer |
| Bevy 0.20.1 | Active, wgpu 30, Rust 1.97.1 | 5 to 10 min, 20 to 40 MB | Brings an ECS, scheduler and asset system, and its major releases would set our wgpu version |
| three-d 0.19.0 | Active, uses OpenGL through `glow` | 1 min, 3 MB | Cannot share textures with our device |
| blade-graphics 0.9.0 | Active, its own GPU layer over Vulkan and Metal | 1 min, 2 MB | Would sit beside wgpu, with no D3D12 |
| renderling 0.4.9 | Last release 2024, wgpu 22 | 2 min, 5 MB | Too old |
| kiss3d 0.47.0 | Active, wgpu 30 | 1 to 2 min, 4 MB | Has its own window and scene loop, and lacks the material fidelity and views the spec needs |

A viewer needs one light rig, one camera, a fixed set of materials and a few debug views. That is a small part of what an engine does, and owning it keeps the output texture, memory limits and startup under our control. The Khronos sample viewer is the reference for shading.

### Scene

```rust
pub struct Scene {
    pub meshes: Vec<Mesh>, pub materials: Vec<Material>, pub textures: Vec<TextureSlot>,
    pub nodes: Vec<Node>, pub skins: Vec<Skin>, pub clips: Vec<Clip>, pub lights: Vec<Light>,
    pub bounds: Aabb, pub up: UpAxis, pub unit_metres: Option<f32>, pub warnings: Vec<Warning>,
}
pub struct Mesh {
    pub positions: Range<u64>,      // 12 bytes per vertex, own stream for shadow passes
    pub attributes: Range<u64>,     // 24 bytes: normal, tangent, uv0, uv1, colour
    pub indices: Range<u64>,        // u32
    pub chunks: Vec<Chunk>,         // up to 65,536 triangles, bounds, index range
    pub material: MaterialId, pub skin: Option<SkinId>, pub morphs: Option<MorphId>,
}
```

Import runs on worker threads in the core engine's pool and fills staging buffers directly. `gltf` 1.4.1 parses GLB and glTF, `mikktspace` 0.3.0 makes missing tangents. STL gets welded vertices and flat or 30 degree smoothed normals.

### Passes

```
1 deform        compute: morph targets, then skinning, into a vertex buffer (animated meshes only)
2 shadow        one directional map, 2048 px, depth only
3 opaque        FP16 colour, D32 reversed depth, 4x MSAA, front to back
4 ground        shadow receiver and optional grid
5 environment   only when "Show environment" is on
6 splats        into their own target, tested against mesh depth
7 transparent   back to front by chunk, two sided materials draw back faces first
8 resolve       MSAA resolve, exposure, PBR Neutral, sRGB encode into Rgba8UnormSrgb
```

- The result is an ordinary `SurfaceFrame` with alpha, so the canvas colour, morph and thumbnails need nothing special.
- Without compute shaders, deform on the CPU for meshes up to 200,000 vertices and show larger ones in their rest pose.
- The scene renders at the viewport size. During a flight it renders at the final size.
- On an integrated GPU, drop to half resolution while the camera moves if the last frame took over 25 ms. Redraw at full resolution after 100 ms at rest.

### Shading

- Metallic roughness with GGX distribution, Smith height correlated visibility, Schlick Fresnel and energy compensation for rough metals.
- Image based light from four cube maps at 256 px. CI prefilters them into GGX mips stored as BC6H, with nine spherical harmonic coefficients for diffuse light. That is about 0.5 MB each and no work at start. Ship `Rg11b10Ufloat` copies of the default one for GPUs without BC.
- A 128 px table supplies the split sum terms.
- First set of extensions: `KHR_texture_transform`, `KHR_mesh_quantization`, `KHR_materials_unlit`, `emissive_strength`, `ior`, `specular`, `clearcoat`, and `transmission` as plain alpha blending. Second set: `sheen`, `anisotropy`, `KHR_texture_basisu`, `EXT_meshopt_compression`, `KHR_draco_mesh_compression`. List unsupported required extensions in the notice.
- Lights inside a file are used when present, up to eight. Only the first directional light casts shadows. Without file lights, one soft key light matches the environment's brightest direction.
- One shader with a `view_mode` uniform covers Material, Clay, Normals and UV checker, so switching needs no compile. Alpha mask and double sided are pipeline variants, eight in total.
- Wireframe draws with line polygons when the feature exists, else from a line index buffer built on first use.

### Transparency and edges

Sorted blending per chunk is enough for product models and scans. Intersecting glass can sort wrong, and weighted blended transparency would make ordinary glass look worse. Alpha masked materials use alpha to coverage with MSAA. Raise roughness from the screen space change of the normal to stop sparkle on dense meshes.

### Camera

```rust
pub struct Orbit { pub pivot: Vec3, pub yaw: f32, pub pitch: f32, pub distance: f32, pub fov: f32 }

impl Orbit {
    pub fn frame(&mut self, bounds: Sphere, aspect: f32) {
        let half = (self.fov * 0.5).tan() * aspect.min(1.0);
        self.pivot = bounds.centre;
        self.distance = bounds.radius / (0.8 * half).atan().sin();
    }
    pub fn dolly(&mut self, notches: f32, toward: Vec3) {     // world point under the pointer
        let k = 0.9_f32.powf(notches);
        self.pivot = toward + (self.pivot - toward) * k;
        self.distance *= k;
    }
}
```

Drag, pitch limits and presets follow the UI spec. The near plane is `distance / 1000` with an infinite far plane and reversed depth. The point under the pointer comes from a one pixel depth copy, read back a frame later, so no CPU ray tree is needed.

### Large meshes

- Split buffers at the adapter's limit and draw by chunk, with frustum culling on the CPU.
- 20 million triangles need 240 MB of indices plus 360 MB for 10 million vertices. Check against the budget before upload.
- Above 5 million triangles, build a second index buffer at 10% with `meshopt` 0.7.0 on a worker. Use it while the camera moves if frames take over 33 ms.
- Above the budget, load only the simplified mesh and say so in the info panel.

### Thumbnails

The same renderer draws 512 px pictures with the default view, neutral light and transparent background, then reads them back for the core engine's cache. Run one at a time, only while no flight or playback is active. Skip files above 200 MB or 20 million triangles.

## 9. Gaussian splats

Adopt `wgpu-3dgs-viewer` `=0.8.0` in `fm-splat`, behind the `splat` feature. It uses wgpu 30, draws into a view we supply, culls and sorts on the GPU with a radix sort, and reads PLY and SPZ. Writing a radix sort that works on every vendor is the hardest part of a splat renderer, so that is what we take from it. The project is small (67 stars) and moves with wgpu. The pin and our trait limit the exposure. If it stalls, vendor it: the licence is MIT or Apache-2.0.

```rust
pub trait SplatRenderer {
    fn upload(&mut self, cx: &mut FrameCx, data: &SplatData) -> Result<()>;
    fn render(&mut self, cx: &mut FrameCx, cam: &Camera, target: &SplatTarget);
}
pub enum Sorter { GpuRadix, CpuBucket }
```

- Sort when the camera has turned more than 0.5 degrees or moved 0.1% of the scene size since the last sort, and always at rest.
- Without compute, or on software adapters, sort on a worker with a 16-bit bucket sort by depth and upload the order. It lags the camera by a frame or two.
- Blend in the colour space the file was trained in, usually sRGB encoded, in their own FP16 target. Convert to linear afterwards.
- Store harmonics at 8 bits. Use half resolution while moving when a frame takes over 25 ms.
- Files in SPLAT, KSPLAT, SOG or glTF splat form convert to `SplatData` in the core engine's importers.

## 10. 360, 180 and stereo

One pipeline covers photos and video. Packing (where an eye's picture sits in the texture) and projection (how a direction maps to that picture) are separate values.

```wgsl
fn direction(screen: vec2<f32>) -> vec3<f32> {            // -1..1, y up
    return normalize(view.rot * vec3(screen * view.tan_half_fov, -1.0));
}

fn project(d: vec3<f32>, kind: u32) -> vec3<f32> {        // uv, and 1 when covered
    switch kind {
        case EQUIRECT_360: { return vec3(atan2(d.x, -d.z) / TAU + 0.5, acos(d.y) / PI, 1.0); }
        case EQUIRECT_180: {
            let lon = atan2(d.x, -d.z);
            return vec3(lon / PI + 0.5, acos(d.y) / PI, f32(abs(lon) <= PI * 0.5));
        }
        case FISHEYE: {                                    // equidistant, field of view in view.fisheye
            let r = acos(-d.z) / view.fisheye;
            let a = atan2(d.y, d.x);
            return vec3(0.5 + r * cos(a), 0.5 - r * sin(a), f32(r <= 0.5));
        }
        case CUBE_3X2: { return cube_uv(d); }
        default: { return vec3(0.0); }
    }
}

fn pack(uv: vec2<f32>, eye: u32) -> vec2<f32> {
    return view.eye_offset[eye].xy + uv * view.eye_scale;
}
```

- Compute the mip level from the angle covered by one pixel. Automatic derivatives jump at the seam and draw a visible line.
- Wrap horizontally with a repeat sampler for 360 content without packing. With packed eyes or cube faces, clamp half a texel inside each region.
- A photo wider than the texture limit uses the tile source. The shader loops over visible tiles, and the coarse level fills gaps.
- For video, mpv must output the native picture up to 4096 px wide, since scaling to the window would blur a small part of the sphere. The ring size then follows the file.
- Anaglyph draws both eyes in one shader. The view takes an eye index and a matrix, so a headset output can be added later.
- At rest this draws in the final pass. During a flight it draws into a texture of the final size.

## 11. Grid thumbnails

Use array textures by size bucket. An atlas packs non-square pictures tighter, but it fragments under scrolling and needs padding for mips. Array layers all have the same size, so eviction is one index.

| Bucket | Layers per page | Page with one extra mip |
| --- | --- | --- |
| 128 px | 256 | 21 MB |
| 256 px | 64 | 21 MB |
| 512 px | 16 | 21 MB |
| 640 px | 10 | 20 MB |

```rust
pub struct ThumbInstance {            // 48 bytes
    dst: [f32; 4], uv_max: [f32; 2],
    layer: u32, flags: u32,           // selected, cut, missing, hidden by a flight
    placeholder: [u8; 4], opacity: f32, radius: f32, _pad: f32,
}
```

- One instanced draw per page. A 4K grid with 96 px cells at 200% scaling shows about 140 cells.
- Cap thumbnail textures at 64 MB at 1080p and 128 MB at 4K. Keep one screen above and below the view.
- Upload at most 4 MB per frame, 2 MB at 120 Hz and above. At 60 Hz that is about 750 thumbnails of 256 px per second.
- Before a picture arrives, draw its average colour from the catalogue. Pictures then appear without a fade, as the spec asks.
- While the list moves faster than two screens per second, request nothing for rows that will leave within 100 ms. When it slows, request from the centre outward.
- Only visible cells produce instances. Folder size affects the scroll range alone, so 100,000 items cost the same per frame as 100.
- When the user opens a cell, the flight holds a reference to its layer, which blocks eviction.

## 12. Shaders

- WGSL only, one folder `shaders/` per crate. Shared functions (`display`, `color`, `quad`, `noise`) live in `fm-gpu`.
- `ShaderLibrary` joins files on `//!include name` lines at run time. `naga_oil` and `wesl` do more than this needs, and each follows naga's release cycle.
- Pipeline constants use WGSL `override` values. Variants stay few enough to list in one table per crate.
- `cargo test` parses and validates every assembled shader with naga for all backends. No GPU is needed, so this runs on each push.
- The `shader-reload` feature watches the source folders with `notify`, rebuilds changed pipelines and keeps the old ones when validation fails. The error appears in the developer overlay. Release builds embed the files.
- After the first present, a worker thread compiles pipelines in this order: canvas, layers, flight, thumbnails, then video. 3D, splat and panorama pipelines compile when such a file is first opened. wgpu has no asynchronous pipeline creation in 30, so the thread is ours.

## 13. Tests in CI

| Job | Runner | Adapter | Runs |
| --- | --- | --- | --- |
| Shader validation, maths | ubuntu | none | Each push |
| GPU images | ubuntu | lavapipe | Each push that touches rendering crates |
| GPU images | windows | WARP | Each push that touches rendering crates |
| GPU images | macos | Metal, if the runner exposes it | Nightly, failures reported only |

- wgpu's own CI downloads a pinned Mesa build from `gfx-rs/ci-build`, sets `VK_DRIVER_FILES` to it, and installs a pinned WARP library. Do the same, since a changing driver changes pixels.
- `fm-gpu-test` gives a headless device, renders to a texture, reads it back and compares with a PNG. Use `nv-flip` 0.2.0 with a mean limit of 0.01, and exact comparison for the 100%, nearest and grid cases.
- Reference pictures are kept per adapter only where they differ. A failed test uploads the result, the reference and the difference.
- Shading tests compare spheres of varying roughness and four Khronos sample models with stored output from the Khronos viewer, with a wider limit.
- Video tests use the software path with a generated clip that carries the frame number as a block pattern.
- `fastmedia --exit-after-first-frame` prints the time of each start-up phase. CI records it and warns on a rise of 20%. Absolute limits are checked on the reference machine only.
- Hardware decode cannot run on free runners. WARP has supported shared resources since Windows 8, so try the D3D11 to D3D12 hand-over there with a generated pattern. For real hardware, the `interop-check` example of `fm-video` prints a report that people with real hardware attach to an issue.

## 14. Crates

| Crate | Holds | Depends on |
| --- | --- | --- |
| `fm-color` | Matrices, curves, PQ, tone curves, gain map maths, ICC conversion. No GPU | `moxcms`, `glam` |
| `fm-gpu` | wgpu re-export, device, surface, budget, staging, shader library, frame log, texture import | `wgpu`, `glam`, OS crates |
| `fm-scene` | `SurfaceFrame`, `MediaQuad`, layers, final pass, flight drawing, thumbnails, waveform | `fm-gpu`, `fm-color` |
| `fm-canvas` | Image canvas, tiles, filters, compare, panorama | `fm-scene` |
| `fm-mpv-sys` | Hand written libmpv types and `libloading` table | `libloading` |
| `fm-video` | `VideoBackend`, frame port, software path, one interop module per OS, frame extractor | `fm-scene`, `fm-mpv-sys`, OS crates |
| `fm-3d` | Scene, passes, camera, model thumbnails | `fm-scene` |
| `fm-splat` | Splat trait and adapter | `fm-3d`, `wgpu-3dgs-viewer` |
| `fm-gpu-test` | Headless device and image comparison, development only | `fm-gpu`, `nv-flip` |

The flight's geometry and springs belong to the toolkit study's motion module. `fm-scene` only draws the quads it receives. Decoders and importers belong to the core engine and hand over plain data types.

App features: `video`, `model3d`, `splat`, all on in release builds. Development features: `shader-reload`, `gpu-trace`. A build without the three media features is enough to work on the interface.

Compile time notes for `cargo check` on small machines:

- wgpu and naga are the largest dependency. Set `default-features = false` and enable `std`, `parking_lot` and `wgsl`, plus `dx12` and `vulkan` on Windows, `metal` on macOS, `vulkan` and `gles` on Linux.
- `fm-color` and the camera, transform and slot logic have no GPU dependency, so their tests are quick.
- Use the `windows` crate with only the D3D11, D3D12 and DXGI modules, at version 0.62, which wgpu-hal 30 uses. The interop calls take its types, so a newer version would not compile.
- `fm-splat` is the only crate that pulls in `wesl`. It is off in the default development features.

## 15. Build order

Each task fits one developer session. A task is done when its check passes in CI, unless it names hardware.

### Milestone A: one image with pan and zoom

| Task | Content | Check |
| --- | --- | --- |
| A1 | Workspace pin, `fm-gpu` device creation with backend order and capability report | Prints an adapter on WARP and lavapipe |
| A2 | Window surface, clear colour, resize, occlusion, frame log, `--exit-after-first-frame` | Smoke test on three systems |
| A3 | Staging pool with threads, banded texture upload | A 24 megapixel pattern arrives intact |
| A4 | `ShaderLibrary`, naga validation test, `first.wgsl` | Test fails on a broken shader |
| A5 | `fm-gpu-test` with image comparison | One reference on two adapters |
| A6 | `ViewTransform` with fit modes, clamping, zoom at a point | Property tests: the point under the cursor stays put |
| A7 | Canvas with `textureLoad`, trilinear and mips | References at 25%, 100%, 200% |
| A8 | Catmull-Rom, nearest, pixel grid, checkerboard | References at 300%, 800%, 4800% |
| A9 | Orientation, matrix profiles, display encoding, dithering | Known patches within 1 step |
| A10 | Viewer example: open a path, pan, zoom, previous and next | Runs on real machines, X1 recorded |

### Milestone B: frame sharing and grid

| Task | Content | Check |
| --- | --- | --- |
| B1 | Browser and chrome layers with the toolkit's renderer | Reference with text over a picture |
| B2 | `MediaQuad` with rounded clip, crop, opacity and cross fade | References at five flight positions |
| B3 | Thumbnail pages, instances, upload limit | 100,000 fake items scroll under 4 ms of CPU per frame |
| B4 | `GpuBudget` and eviction | Test never exceeds the limit |
| B5 | Device loss and rebuild | Destroying the device in a test recovers |
| B6 | Lanczos at rest, animated image ring | References and timing test with a fake clock |

### Milestone C: colour and large images

| Task | Content | Check |
| --- | --- | --- |
| C1 | LUT and high bit depth profiles to FP16 | Compare with `moxcms` on the CPU |
| C2 | Monitor profile on Windows and X11 | Matrix and LUT test profiles |
| C3 | BT.2390 curve and gain maps | CPU and shader agree within 0.5% |
| C4 | Tile source and tiled canvas | A generated 100,000 px image pans with no holes |
| C5 | HDR surface on Windows and macOS | X7 on hardware |

### Milestone D: video

| Task | Content | Check |
| --- | --- | --- |
| D1 | `fm-mpv-sys`, loading, version check, clear error when missing | Loads the LGPL library in CI |
| D2 | Player commands and events on their own thread | Plays, pauses and seeks a generated clip |
| D3 | Frame port with a fake producer | Slot tests, no frame shown twice out of order |
| D4 | Software path | Frame numbers match, 1080p on hardware |
| D5 | Video inside a flight, resize rule, chrome on top | References with the fake producer |
| D6 | Windows D3D11 path | X2 report from three GPU vendors |
| D7 | Linux DMA-BUF path | X3 report from Mesa and NVIDIA |
| D8 | macOS IOSurface path | X4 report from one Apple silicon and one Intel Mac |
| D9 | Frame extractor for timeline and grid | X6, 10 previews per second on a 1080p file |
| D10 | HDR video through PQ | By eye against mpv on an HDR display |

D1 to D5 make the first video release. D6 to D8 can run in parallel.

### Milestone E: 3D

| Task | Content | Check |
| --- | --- | --- |
| E1 | Scene buffers, orbit camera, depth, clay shading for STL, OBJ and PLY | References of three models |
| E2 | PBR with environment light and the prefilter tool | Sphere grid against the Khronos viewer |
| E3 | Textures, alpha modes, extensions of the first set | Khronos sample models |
| E4 | Shadow, ground, grid, MSAA, PBR Neutral | References |
| E5 | Skinning, morph targets, clips | Frame at a fixed time |
| E6 | Normals, UV checker, wireframe, inspector figures | References |
| E7 | Chunk culling, simplified mesh, budget halving | 20 million triangle generated mesh loads |
| E8 | Thumbnails | Same framing as the viewer |
| E9 | `fm-splat` | A small scene on lavapipe |

### Milestone F: panoramas and audio

F1 is the panorama pipeline for photos, F2 the same for video with native size output, F3 stereo packing and anaglyph, F4 the waveform, F5 the spectrum. The compass and controls come from the toolkit.

## 16. Experiments and risks

| Id | Question | Method | If it fails |
| --- | --- | --- | --- |
| X1 | How long do instance, device and first pipeline take, cold and warm, on D3D12, Vulkan and Metal? | A10 with phase timing on three machines | Precompiled DXIL, then a first frame by CPU |
| X2 | Does mpv's D3D11 API draw into D3D12 shared textures with d3d11va on Intel, AMD and NVIDIA? | Small program: 4K 60 fps for 10 minutes, block pattern check, dropped frame count | Textures created by D3D11, then software path |
| X3 | Do GBM buffers import into both EGL and wgpu's Vulkan on Mesa and NVIDIA, with correct layout and no corruption? | Same program on Wayland and X11 | Vulkan memory exported to OpenGL with `GL_EXT_memory_object_fd`, then software path |
| X4 | Does VideoToolbox work through the CGL render context, and is an IOSurface complete after a GL sync? | Same program on two Macs | `videotoolbox-copy` with the same surfaces |
| X5 | How many CPU milliseconds does the software path take at 720p, 1080p and 4K? | D4 with timing on an older laptop | Lower the cap |
| X6 | Does `screenshot-raw` return frames with `vo=null`, and how fast? | 200 seeks in a long file | A software render context for the extractor |
| X7 | Is SDR white in our FP16 surface equal to a normal window's white on Windows and macOS? | A white patch beside Notepad or TextEdit | Correct the scale factor |
| X8 | Is latency 1 stable at 60, 120 and 240 Hz in wgpu 30? | Flight test with the frame log and PresentMon | Latency 2 during flights |
| X9 | Does the splat crate sort correctly on Intel, AMD, NVIDIA and Apple GPUs at 3 million splats? | Its example with our pin | CPU sort, or our own |

Run X2 first, then X3 and X4, before the player interface is built on hardware frames. They are the largest risk in this document, and each needs only the frame port and a window.

Other risks:

- wgpu's hal functions are outside its stability promise. All uses sit in `fm-gpu::import` and the three interop modules of `fm-video`, so an upgrade touches four files.
- The wait on the video thread could exceed a frame at 4K 60 fps on weak integrated GPUs. The fence calls listed in section 6 are the alternative.
- Drivers can fail on interop without reporting an error. Before the first video on a given driver version, draw a known pattern through the hardware path into a small shared texture, read it back, and choose the software path when it differs. Store the result.
- mpv 0.43 changes the render API's default renderer. Pin the bundled version and rerun the video tests before changing it.

## 17. Needed from the toolkit and shell

1. Accept wgpu 30.0.2 and a device, queue and adapter created by us. It must not create its own.
2. Leave the window surface, `get_current_texture` and `present` to us.
3. Paint two separate draw lists, browser and chrome, into texture views and an encoder we supply, in sRGB encoded premultiplied alpha, with `LoadOp::Load` on the browser layer.
4. Report for each layer whether it needs painting, and schedule no frame of its own while idle.
5. Give physical pixel rectangles before painting: canvas, visible cells with item ids and content rectangles, album cover, waveform. During a flight, give the current target rectangle every frame.
6. Pass pointer, wheel, pinch and key release events in the canvas area without delay, in physical pixels.
7. Provide the raw window handle, and events for scale, monitor, display mode, occlusion and sleep.
8. Support several windows on one device.
9. Drive our `render(now)` from its loop, and wake it from another thread when a video frame or upload is ready.

With egui, items 1 to 4 mean using `egui-winit` and `egui_wgpu::Renderer` in our own loop, since eframe owns the surface. GPUI fails items 1 and 3.

## 18. Needed from the core engine

1. Pictures at an exact display size, Lanczos3 in linear light, premultiplied, written into a buffer we supply with a given row stride. Then the full picture in bands of up to 8 MB.
2. With each picture: matrix to Rec.2020, encoding, alpha, orientation, content peak for HDR, and the gain map with its metadata.
3. `TileSource` for large images, and single pixel reads for the hex view.
4. Cancellation that takes effect within one band or tile.
5. Thumbnails in the four bucket sizes in sRGB, and an average colour per item in the catalogue.
6. Animated image frames with start times, decoded ahead by four.
7. Audio peak pyramids, and PCM near a playback position.
8. Model importers that fill the `Scene` type, and splat importers that fill `SplatData`.
9. A custom stream callback for mpv, so remote files go through the same file layer and cache.
10. One memory limit for the process, with a way for us to report GPU use on shared memory systems.

## 19. Open questions

- Which reference machines are used for start time, frame pacing and interop? At least one Intel integrated GPU, one NVIDIA card under Linux and one Mac are needed.
- Does the 100 MB target count GPU memory on integrated GPUs at 4K? Section 3 shows it cannot.
- Is a 1080p cap acceptable for the first video release, before the hardware paths land?
- Should Linux builds bundle libmpv outside Flatpak? Old distribution versions vary in render API behaviour.
- The UI spec gives 0 ms for browser to viewer, and research 07 adds the morph. The toolkit study should record the final rule. Rendering supports both.
