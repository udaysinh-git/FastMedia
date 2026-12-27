# Core engine

Date: 2026-12-27. Status: design. Nothing here has been compiled or measured. Every millisecond figure is a budget or an estimate until the experiment named beside it has run.

Scope: everything below the user interface that opens, lists, decodes, caches and stores. GPU rendering, video frames, 3D and colour output belong to the rendering study. The toolkit, shell and final workspace layout belong to the app study. Section 16 lists what this engine needs from both.

Crate versions, dates and licences were read from the crates.io API today. Claims about crate behaviour come from docs.rs or the source and are linked. "Unverified" marks the rest.

## 1. Decisions

| Topic | Decision | Reason |
| --- | --- | --- |
| First image | Decode starts on its own thread before the window and GPU device exist | GPU setup and JPEG decode take similar time, so run them side by side |
| What the UI tells the engine | One `Demand` value describing what is on screen, replaced on every change | The scheduler can cancel and reorder by comparing two values, and no caller can forget to cancel |
| Scheduling | One priority queue, our own `std::thread` workers | rayon has no priorities or cancellation, and tokio's blocking pool has no priorities |
| rayon | Only inside a single decode or resize | Tile grids and EXR blocks split well there |
| tokio | Started on first use of a remote place, two worker threads | Local viewing should not pay for it |
| Decoder shape | Sync trait over a positioned reader | Every decoder crate chosen in 02 is sync |
| JPEG | `zune-jpeg` 0.5.19 with reduced-size decode | Has scaled output, EXIF, ICC, cancellation and row output in pure Rust |
| AVIF | `heifer` with only its `avif` feature | Pure Rust, no Meson or NASM, and it has previews, regions, limits and cancellation |
| HEIC | OS decoder in the worker, `heifer` HEVC behind a feature that official builds leave off | HEVC is not bundled in our binaries |
| C, C++ and OS decoders | Separate `fm-worker` program, started on first need | JPEG folders never pay for it |
| Thumbnail store | JPEG blobs in SQLite, one file `thumbs.db` | Blobs under 100 KB read faster from SQLite than from files, and one open file avoids a virus scan per thumbnail |
| Remote originals, tile pyramids | Plain files with an index in SQLite | Large blobs are faster as files |
| SQL crate | `rusqlite` 0.44.0, bundled SQLite | No async needed, small build, and the bundled version contains the WAL fix from March 2026 |
| Listing | Own streaming lister, 256 entries first, columnar store | The first rows appear early and 100,000 entries stay near 7 MB |
| Watching | `notify` 9.0.1 on open folders only, not recursive. Timed relisting on network volumes | One watch per folder stays far below every OS limit |
| Storage trait | Async, object safe, one trait for local, remote and archives | Same browser code everywhere |
| Local fast path | Fixed disks are read directly by the decode thread | The abstraction must cost nothing for the common case |
| Network volumes mounted by the OS | Read through the same block reader as remote files | A sleeping share must never hold a decode thread |
| Engine to UI | Immutable snapshots plus a small event queue with one coalesced wake | No polling, no locks on the UI thread, zero wakeups when idle |
| Settings | TOML files, `toml` to read, `toml_edit` to write | Hand editable, comments survive |
| Crate split | 12 small library crates, heavy parts behind features | A check of the decoder does not build SSH or SQLite |

## 2. Time to first image

### 2.1 Reference case

- Machine (proposal): 4 to 6 core laptop CPU of 2021 or later, integrated GPU, 16 GB RAM, NVMe disk, 1920 x 1080 at 125%, Windows 11 with Defender on.
- File: 6000 x 4000 baseline JPEG, 4:2:0, 12 MB, with an EXIF thumbnail.
- Window: 1200 x 800 logical, so the picture area is about 1500 x 960 physical.
- Warm: the program and file are in the OS file cache. Cold: first start after boot.

### 2.2 Warm budget

Two threads work side by side. Times are from process start.

| UI thread | from | to | Decode thread | from | to |
| --- | --- | --- | --- | --- | --- |
| OS loader, runtime init | 0 | 8 | | | |
| Arguments, paths, single instance check | 8 | 10 | | | |
| Start decode thread, read `settings.toml` and `state.toml` | 10 | 14 | Open and read the file | 10 | 14 |
| Event loop, hidden window | 14 | 34 | Headers, EXIF, ICC, pick scale | 14 | 15 |
| | | | EXIF thumbnail decoded | 15 | 16 |
| GPU instance, adapter, device, surface | 34 | 104 | Scaled decode at 2/8, 1500 x 1000 | 16 | 106 |
| Image pipeline | 104 | 112 | Copy to staging buffer | 106 | 109 |
| Record upload and draw | 112 | 118 | | | |
| Wait for present, show window | 118 | 134 | | | |

Target: sharp picture at 134 ms, limit 150 ms. When the decode is late, the first frame shows the preview and the sharp picture replaces it in a later frame. A preview must be ready long before the GPU is, so the window never opens empty for a JPEG that carries one.

Cold budget: loader 60 ms, file read 30 ms, GPU device 200 ms, the rest as above. Preview at 300 ms, sharp picture under 400 ms. The UI spec asks for a preview at 250 ms cold, which depends on the GPU driver load. Experiment E2 decides whether that figure can stand.

The largest unknowns are GPU device creation and the scaled decode. Reduced-size decode saves the inverse transform and colour work but still reads every Huffman symbol, so the gain has a floor. E1 and E2 measure both before any other code is written.

Rules that produce the budget:

1. The expected picture size comes from `state.toml` (last window size, monitor scale). The decode thread does not wait for the window. A wrong guess costs one more decode.
2. Scale is the smallest n/8 whose output is at least the target size on both axes. The GPU reduces the rest with a mip chain.
3. Files up to 64 MB are read whole into memory. Memory mapping is avoided, since a file truncated during viewing would crash the process.
4. The device is created with the backend stored from the last run, so adapter enumeration runs once per machine.
5. The window is shown when the first frame is ready or after 100 ms, as the UI spec says, painted in the canvas colour.

### 2.3 What must wait until after the first paint

| Item | Starts |
| --- | --- |
| Folder listing | Right after the decode of the opened file is queued, on another thread, at lower priority. It does not hold the first frame |
| `catalogue.db`, `cache.db`, `thumbs.db` | 50 ms after first paint, or when the browser is shown |
| Log files | After first paint. Earlier events go to a memory buffer |
| Fonts | Only the interface font at weight 400 may load earlier. System fallback fonts load when a glyph needs them |
| Icon font, menus, palette | First use |
| libmpv | First video or audio file |
| tokio, TLS, SSH, keychain | First remote place |
| `fm-worker` | First file that needs it, or 1 s after first paint when the open folder contains such a format |
| 3D, 360 and flight pipelines | Idle time after first paint |
| Folder watcher | Before the listing starts, after first paint |
| Update check, any other network use | On user action |

A unit test holds this list: a `StartupGuard` records which subsystems have been initialised and the startup test fails when one appears before the `first_present` mark.

When the opened file is a video, first paint is the title strip and canvas plus a cached thumbnail when one exists, and libmpv loads in parallel with the GPU device.

### 2.4 Start order

1. Install the panic hook. Start the `tracing` memory buffer. Record `t0`.
2. Parse the command line with a hand written parser for plain file opens. `clap` lives in the separate command line program.
3. Resolve paths (section 13). Try the instance channel. If another instance takes the files, exit.
4. Spawn the focus decode thread with the first file.
5. Read settings and state.
6. Create the window and GPU device.
7. Draw. Mark `first_present`.
8. Spawn the general workers, the listing, then the watcher, databases and logs.

### 2.5 Single instance handoff

- Crate `fm-instance` on `interprocess` 2.4.11 (0BSD or Apache-2.0). Named pipe on Windows, Unix socket in `$XDG_RUNTIME_DIR` on Linux. macOS delivers files as Apple events, so the app shell passes them in and the socket serves `open -n` only.
- The channel name contains the user, the session and a hash of the data folder, so a portable copy and an installed copy stay apart.
- Message, `postcard` encoded: protocol version, working directory, files, flags, activation token (Wayland), time of the caller's start.
- The caller calls `AllowSetForegroundWindow` for the owner on Windows, sends, waits for one acknowledgement byte and exits. If there is no answer in 200 ms it opens a normal window.
- Explorer starts one process per selected file. The owner opens the first file at once, collects files that arrive within 150 ms of each other, and turns them into one set.

Budget for the second open: caller process 15 ms, handoff 2 ms, decode of a preview 6 ms, next frame 16 ms, so first pixels in about 40 ms and the sharp picture in about 120 ms. The UI spec target is 80 ms for first pixels.

## 3. Shared types

Crate `fm-core`. It has no I/O and no decoders, so every other crate can depend on it cheaply.

```rust
/// Stable for the life of an open set. Slots are never reused, a rename keeps the slot.
#[derive(Copy, Clone, Eq, PartialEq, Hash)]
pub struct ItemId { pub set: SetId, pub slot: u32 }

pub struct PlaceId(pub u32);              // 0 is the local machine

pub struct Location {
    pub place: PlaceId,
    pub path: VPath,                      // native bytes, '/' separated for remote places
    pub member: Option<MemberPath>,       // path inside an archive, one level only
}

/// Identifies one version of a file. Used in every cache key.
pub struct Version { pub size: Option<u64>, pub mtime_ns: Option<i64>, pub etag: Option<Arc<str>> }

pub struct SourceKey(pub [u8; 16]);       // BLAKE3 of place or volume id, path, version

pub enum MediaKind { Image, Video, Audio, Model, Splat, Archive, Document, Folder, Other }

pub enum PixelFormat {
    Rgba8, Rgb10A2, Rgba16, Rgba16F, Gray8, Gray16, GrayF32,
    Bc1, Bc3, Bc4, Bc5, Bc6h, Bc7,
}

pub enum Alpha { Opaque, Straight }

pub enum ColorInfo {
    Srgb,                                  // tagged or assumed, see `assumed`
    DisplayP3,
    Icc { profile: Arc<[u8]>, hash: u64 },
    Cicp { primaries: u8, transfer: u8, matrix: u8, full_range: bool },
}

pub struct PixelBuf {
    pub format: PixelFormat,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub alpha: Alpha,
    pub color: ColorInfo,
    pub color_assumed: bool,
    pub storage: PixelStorage,             // heap or shared memory, 64 byte aligned
}

pub struct Decoded {
    pub base: Arc<PixelBuf>,
    pub gain_map: Option<GainMap>,         // small picture plus parameters, joined in the shader
    pub second_eye: Option<Arc<PixelBuf>>, // MPO, spatial photos
    pub orientation: Orientation,          // applied by the renderer
    pub full_size: Size,                   // after orientation, of the file at full resolution
    pub quality: Quality,                  // Thumb, Preview, Fit, Full
}
```

Conventions the renderer can rely on:

- Pixel values are the file's own, with alpha straight. The colour profile travels beside them. The renderer premultiplies in its first pass.
- Orientation is never applied to full pictures on the CPU. A quarter turn of 96 MB costs more than a texture coordinate change.
- Thumbnails are the exception. They are oriented and converted to sRGB or Display P3, since they are redrawn thousands of times.
- `full_size` is always the true size, so a morph or a fit calculation from a thumbnail lands on the right pixel.
- Storage is allocated with `try_reserve_exact`. An allocation failure becomes an error in the viewer.

Cancellation is one type everywhere:

```rust
#[derive(Clone)]
pub struct Cancel(tokio_util::sync::CancellationToken);   // works without a tokio runtime

impl Cancel {
    pub fn is_cancelled(&self) -> bool;
    pub async fn cancelled(&self);
    pub fn child(&self) -> Cancel;
    pub fn on_cancel(&self, f: impl FnOnce() + Send + 'static);
}
```

## 4. Decoding

### 4.1 Traits

```rust
pub trait Decoder: Send + Sync {
    fn id(&self) -> DecoderId;                         // "jpeg.zune", part of thumbnail provenance
    fn formats(&self) -> &'static [FormatId];
    fn caps(&self) -> DecoderCaps;                     // SCALED, PREVIEW, REGION, TILES, FRAMES, PAGES, HDR, ISOLATE
    fn open(&self, src: Arc<dyn ByteSource>, ctx: &DecodeCtx) -> Result<Box<dyn ImageReader>, DecodeError>;
}

pub trait ImageReader: Send {
    fn info(&self) -> &ImageInfo;                      // size, depth, pages, frames, orientation, colour, has_gain_map
    /// Best stored preview with a long edge of at least `min_edge`, or the largest there is.
    fn preview(&mut self, min_edge: u32, ctx: &DecodeCtx) -> Result<Option<Decoded>, DecodeError>;
    fn decode(&mut self, req: &DecodeReq, ctx: &DecodeCtx) -> Result<Decoded, DecodeError>;
    fn frames(self: Box<Self>) -> Option<Box<dyn FrameReader>> { None }
    fn tiles(self: Box<Self>) -> Option<Box<dyn TileSource>> { None }
}

pub struct DecodeReq {
    pub page: u32,
    pub target: Target,
}
pub enum Target {
    Fit { width: u32, height: u32 },                   // at least this large, the decoder picks the nearest step
    Full,
    Region { rect: Rect, level: u8 },
}

pub struct DecodeCtx<'a> {
    pub cancel: &'a Cancel,
    pub limits: &'a Limits,
    pub progress: &'a dyn Fn(PartialImage),            // progressive scans, remote files only
}

pub enum DecodeError {
    Unsupported { format: FormatId, detail: Box<str> },
    NeedsCodec(Codec),                                 // HEVC on Windows without the extension
    Damaged { detail: Box<str>, partial: Option<Decoded> },
    TooLarge { needed: u64, allowed: u64 },
    Source(VfsError),
    Crashed,                                           // panic or worker death
    TimedOut,
    Cancelled,
}
```

`ByteSource` is the bridge to storage:

```rust
pub trait ByteSource: Send + Sync {
    fn len(&self) -> Option<u64>;
    fn version(&self) -> &Version;
    fn read_at(&self, offset: u64, buf: &mut [u8], cancel: &Cancel) -> Result<usize, VfsError>;
    fn whole(&self) -> Option<Bytes> { None }          // set when the file is already in memory
    fn local_path(&self) -> Option<&Path> { None }
}
```

An adapter `Seekable<'a>` gives `Read + Seek` for crates that need it. It checks the cancel token on each read, which makes decoders without a cancel hook stop at their next read. zune-jpeg has a hook of its own ([`set_cancel`](https://docs.rs/zune-jpeg/latest/zune_jpeg/struct.JpegDecoder.html), checked every 1024 MCUs by default), and so has heifer ([`DecodeControl`](https://docs.rs/heifer/latest/heifer/)).

### 4.2 Sniffing and the registry

`sniff(head: &[u8], name_hint: Option<&str>) -> Sniffed` reads the first 4 KiB and returns a `FormatId`. Write it ourselves, about 300 lines: `infer` 0.22.0 covers the common types but cannot tell CR2, NEF, DNG and plain TIFF apart, nor read HEIF brands, and we need both. The name decides only when the bytes are ambiguous (TIFF based RAW, OBJ, raw PCM, `.splat`).

During a folder listing the extension alone gives the kind. No file is opened for a listing. When the opened content disagrees with its extension, the item's kind is corrected in the store and an event is sent.

The registry maps `FormatId` to an ordered list of decoders. The first that opens the file wins, the next is tried on `Unsupported`, and the winner is remembered for the format during the session. Order is data in one table, so swapping zune-jpeg for turbojpeg is a one line change.

| Format | Decoder in the app | Worker decoder | Feature |
| --- | --- | --- | --- |
| JPEG | `zune-jpeg` | | always |
| PNG, APNG | `png` 0.18.1 | | always |
| GIF | `gif` 0.14.2 | | always |
| WebP | `image-webp` 0.2.5 | | always |
| BMP, ICO, TGA, PNM, QOI, HDR | `image` 0.25.10, default features off | | always |
| TIFF | `tiff` 0.11.3 | | `tiff`, on |
| AVIF | `heifer` 1.11.0, `avif` only | | `avif`, on |
| JPEG XL | `jxl` 0.8.0 | | `jxl`, on |
| SVG | | `resvg` 0.51.0 | `svg`, on in the worker |
| HEIC | `heifer` with `heic` | WIC on Windows, ImageIO on macOS, libheif when installed on Linux | `heic-rust`, off in official builds |
| RAW preview | own TIFF walk, then `zune-jpeg` | | always |
| RAW full | | `rawler` 0.8.0 | `raw`, on in the worker |
| EXR | `exr` 1.74.3 | | `exr`, on |
| PSD, DDS, KTX2, JPEG 2000 | v1, same traits | | `extra-formats` |

`heifer` is under three months old. It declares `forbid(unsafe_code)`, so a bug shows as a wrong picture or a panic. E8 compares it with libheif on real files.

resvg is pure Rust but goes to the worker because a deep or huge SVG can exhaust memory or the stack, and neither can be caught inside the app.

### 4.3 Stages

For the focused image the scheduler runs these in order and stops when the view needs no more:

1. Memory: anything already in the texture or decoded cache is shown at once.
2. Disk: a thumbnail from `thumbs.db`.
3. Embedded preview: EXIF thumbnail, then MPF or RAW preview when it is at least 640 px on the long edge. For JPEG, `kamadak-exif` 0.6.2 supplies the EXIF block and its thumbnail range. That version fixes a memory growth advisory, so set it as the minimum. The MPF index is read by our own parser.
4. Fit: decode at the canvas size.
5. Full: when zoom passes the fit resolution, when 100% is requested, or after 250 ms at rest on machines with 8 GB of RAM or more. The last case makes press and hold for 100% instant. It is dropped when the item loses focus.

A stage is skipped when the next one is expected within 30 ms. The expectation comes from a moving average of megapixels per second per decoder, kept in `state.toml`.

An EXIF thumbnail can be letterboxed or stale. If its aspect ratio differs from the picture by more than 2%, crop black bars when they are symmetric, else drop it. The first paint must have the final geometry.

Progressive JPEG gives no preview from a local file, because it decodes in one go. For a remote file, zune-jpeg's incremental mode renders completed scans, and `progress` delivers them at most 5 times per second.

### 4.4 Limits

```rust
pub struct Limits {
    pub max_side: u32,          // 1_000_000
    pub max_output_bytes: u64,  // min(512 MiB, a quarter of free RAM), 64 MiB for thumbnails
    pub max_input_bytes: u64,
    pub max_frames: u32,        // 100_000
    pub deadline: Instant,      // 10 s for an opened file, 2 s for a thumbnail
}
```

- Size is computed in `u64` with checked arithmetic from the header, before any allocation. Above the limit the job turns into a tiled open (section 7) or `TooLarge`.
- A global `MemBudget` holds bytes for running decodes. A job reserves its estimate first. The focus lane may exceed the budget by one image, other lanes wait.
- Each decode runs under `catch_unwind`. Release builds keep `panic = "unwind"`. Decode threads have 8 MiB stacks.
- A deadline cannot stop Rust code that never checks it. When a thread overruns by 5 s it is abandoned and replaced, at most twice per session. Files that crashed or overran are kept in a list for the session and are not retried by background lanes.

### 4.5 Threads

| Pool | Threads | Work |
| --- | --- | --- |
| Focus | 1, spawned at start | The item on screen only |
| General | clamp(physical cores - 1, 2, 6) | Neighbours, thumbnails, metadata |
| rayon global pool | logical cores, built on first use | Inside one decode or resize |
| Local listing | 1 per volume, on demand | `read_dir`, `stat` |
| Volume I/O | 2 per network or removable volume | Blocking reads that may hang |
| tokio | 2, on first remote use | Sockets, TLS, SSH |
| DB writers | 1 per database, on demand | Batched writes |
| Watcher | 1, owned by `notify` | Events |

The general pool runs below normal priority and the focus thread at normal priority. Thumbnail jobs take at most `general - 1` threads while the viewer is the active mode, so one is always free for a neighbour.

All threads block on a condition variable or a channel when there is nothing to do. The engine owns no periodic timer while idle, except the relisting timer of a visible network folder.

### 4.6 Demand and scheduling

```rust
pub struct Demand {
    pub rev: u64,
    pub mode: Mode,                                  // Viewer, Browser, Compare, Slideshow
    pub focus: SmallVec<[FocusItem; 4]>,             // one, or up to four in compare
    pub canvas: Size,                                // physical pixels
    pub nav: Nav,                                    // direction and items per second
    pub visible: SmallVec<[VisibleRange; 2]>,        // grid, filmstrip: rows on screen and thumbnail tier
    pub media_playing: bool,
}
pub struct FocusItem { pub item: ItemId, pub page: u32, pub need: FocusNeed }
pub enum FocusNeed { Fit, Full, Tiles { rect: Rect, level: u8 } }
```

The UI builds a new `Demand` when something changes and calls `engine.set_demand`. The scheduler computes the wanted jobs, keeps the ones already running, cancels the rest and starts the missing ones. Lanes, highest first:

| Lane | Viewer | Browser |
| --- | --- | --- |
| 0 | Focus preview | Focus preview (Look, or pointer press on a cell) |
| 1 | Focus fit | Visible thumbnails |
| 2 | Focus full or tiles | Focus fit |
| 3 | Next items | Thumbnails ahead in scroll direction |
| 4 | Previous items | Header data for visible items |
| 5 | Visible thumbnails (filmstrip) | Neighbours of the selected item |
| 6 | Thumbnails ahead | Thumbnails behind |
| 7 | Metadata for the open folder | Metadata for the open folder |
| 8 | Library indexing | Library indexing |

Inside a lane, jobs sort by distance from the focus or the viewport. Cancelled work stops at the next check. A network fetch that lost its last user continues for 300 ms, which covers the moment a prefetched item becomes the current one. If more than 80% has arrived it runs to the end.

Two requests for the same `(SourceKey, stage)` share one job. This is how the prefetcher, the viewer and the thumbnailer avoid reading a file twice.

### 4.7 Worker process

Program `fm-worker`, library `fm-isolate` for the host side and the protocol.

```rust
pub enum HostMsg {
    Hello { proto: u16, limits: WireLimits },
    Open { job: u32, format: FormatId, len: Option<u64> },
    Data { job: u32, offset: u64, len: u32, slot: u8 },     // bytes are in the input window
    Decode { job: u32, req: WireDecodeReq },
    Output { job: u32, handle: ShmHandle, len: u64 },
    Cancel { job: u32 },
    Close { job: u32 },
}
pub enum WorkerMsg {
    Ready { proto: u16, decoders: Vec<DecoderId>, sandbox: SandboxLevel },
    Need { job: u32, offset: u64, len: u32 },
    Info { job: u32, info: WireImageInfo },
    WantOutput { job: u32, bytes: u64, layout: WireLayout },
    Done { job: u32 },
    Failed { job: u32, error: WireDecodeError },
}
```

- Control messages are length prefixed `postcard` 1.2.0 over an inherited pipe or socket pair. A frame is at most 1 MiB.
- Input: the worker asks for byte ranges and the host copies them into a shared window of four 1 MiB slots. The same path serves local, remote and archive files, and the worker needs no file or network access.
- Output: the host creates the shared memory, checks the size against `Limits`, and passes the handle. Windows uses an unnamed section and `DuplicateHandle`. Linux uses `memfd` with the shrink seal set, so a hostile worker cannot truncate it under the host. macOS uses an unlinked `shm_open` object. Write this ourselves on `windows-sys` and `rustix`, about 250 lines: the `shared_memory` crate was last released in March 2022.
- The host copies the header values out of shared memory before checking them. Pixel bytes may change afterwards without harm.
- `WorkerDecoder` implements `Decoder` and hides all of this, so the registry and scheduler treat both kinds alike.
- One worker normally, two while thumbnails are made. Replace after a crash, a missed deadline or 500 files. End after 60 s without work.
- Restrictions follow 06, section 9.4: AppContainer plus a job object with a memory limit on Windows, `landlock` 0.4.8 and `seccompiler` 0.5.0 on Linux, App Sandbox entitlement on macOS. The level reached is shown on the diagnostics page.
- Windows OS codecs may need more access than an empty AppContainer gives. E4 tests WIC HEIC inside it. If it fails, that one decoder runs in a job object without the AppContainer.

`rawler`, `ufbx`, 7z extraction and later STEP use the same program. 3D parsers return a different payload (`Mesh`), which the rendering study defines. The transport stays the same.

## 5. Prefetch and memory caches

### 5.1 Prefetch policy

`Nav` holds the direction and the rate over the last four moves.

| State | Rate | Ahead | Behind | Quality |
| --- | --- | --- | --- | --- |
| Resting or stepping | under 2 per second | 3 | 2 | Fit |
| Moving | 2 to 8 per second | 4 | 1 | Fit |
| Key held | over 8 per second | 8 | 0 | Preview or thumbnail |
| Settled after a hold | 80 ms with no move | 3 | 2 | Fit, focus first |
| Remote, any | | 2 | 1 | Fetch original, decode at fit |
| Metered, video playing from the same server, battery saver | | 0 | 0 | |

- The focus fit decode always finishes, or is cancelled, before a neighbour starts on the same thread class.
- A change of direction reverses the list and keeps what is already decoded.
- An item is skipped when its estimated output is over an eighth of the cache or its input is over 200 MB.
- At either end of a set with wrapping on, the far end counts as a neighbour.
- Video and audio neighbours get a thumbnail and header data. Opening a player ahead is left to the video study.

### 5.2 Decoded image cache

- Budget: total RAM / 16, clamped to 128 MiB and 1 GiB. That is 512 MiB on 8 GB. A setting overrides it.
- Under memory pressure (free RAM below 10%, checked when a job reserves memory, so no timer) the budget halves until free RAM passes 20%.
- Key: `(SourceKey, page, quality, fit bucket)`. Fit buckets are the n/8 steps, so a small window change reuses the same decode.
- Eviction: pinned items never leave (the focus). Then the greatest distance from the focus leaves first, in the set on screen. Items of other sets leave by last use.
- About 200 lines of our own code. `moka` 0.12.16 and `quick_cache` 1.0.0 evict by frequency and recency, and distance is the signal that matters here.

### 5.3 Handoff to the GPU cache

The renderer owns textures and their budget. The engine decides what is worth uploading and fills the staging memory from its worker threads, so the UI thread only records copies.

```rust
/// Implemented by the renderer. Called from decode threads.
pub trait Uploader: Send + Sync {
    fn limits(&self) -> GpuLimits;                     // max side, formats, texture budget
    fn begin(&self, desc: &TextureDesc) -> Result<Box<dyn UploadLease>, UploadBusy>;
    fn resident(&self, key: &SurfaceKey) -> bool;
    fn retire(&self, keys: &[SurfaceKey]);
}
pub trait UploadLease: Send {
    fn stride(&self) -> u32;                           // 256 byte aligned rows
    fn bytes(&mut self) -> &mut [u8];                  // mapped staging memory, write only
    fn finish(self: Box<Self>);                        // queues the copy and wakes the UI
}
```

- Before the device exists, `begin` returns `UploadBusy::NotReady` and the engine keeps the CPU buffer. It retries when the renderer calls `engine.gpu_ready(uploader)`.
- After `finish`, the CPU copy of a neighbour becomes first in line for eviction. Laptops with integrated graphics share one memory, and two copies waste it.
- The CPU copy of the focus stays while a pixel tool needs it. Otherwise it follows the same rule.
- The renderer reports texture eviction with `engine.texture_evicted(key)`. If the CPU copy is gone too, the item is decoded again when next wanted.
- Budget split for the renderer (proposal): 256 MiB for neighbours on integrated GPUs, 1 GiB on discrete ones, plus the focus.
- Tests use a `HeadlessUploader` that writes into plain memory.

## 6. Disk caches

### 6.1 Thumbnail store

SQLite's own tests read 10 KB blobs about 5 times faster than files on Windows 10 through plain SQL ([source](https://sqlite.org/fasterthanfs.html)), and its guidance puts the crossover near 100 KB, with 8192 or 16384 byte pages for large blobs ([source](https://sqlite.org/intern-v-extern-blob.html)). A 320 px JPEG is about 20 KB.

| | SQLite blobs | One file per thumbnail |
| --- | --- | --- |
| Read of a 200 cell screen | One query over an open file | 200 opens, each seen by a virus scanner |
| Write | One transaction per batch | Create, write, rename for each |
| Delete by place, by age | One statement | Walk the tree |
| Damage | One damaged file loses the cache, which is rebuilt | Loses one thumbnail |
| Space given back | Needs incremental vacuum | At once |
| Shared with other programs | No | Yes with the freedesktop layout |

Pick SQLite. Research 03 proposed files for thumbnails and originals together. This splits them: thumbnails as blobs, originals as files.

```sql
/* thumbs.db: page_size 16384, WAL, synchronous NORMAL, auto_vacuum INCREMENTAL */
CREATE TABLE thumb (
  key       BLOB NOT NULL,        /* SourceKey, 16 bytes */
  tier      INTEGER NOT NULL,     /* 0: 320 px, 1: 640 px */
  codec     INTEGER NOT NULL,     /* 0: JPEG, 1: WebP lossless */
  space     INTEGER NOT NULL,     /* 0: sRGB, 1: Display P3 */
  w INTEGER NOT NULL, h INTEGER NOT NULL,
  full_w INTEGER, full_h INTEGER,
  origin    INTEGER NOT NULL,     /* embedded, decoded, server, system */
  maker     INTEGER NOT NULL,     /* thumbnailer version */
  place     INTEGER NOT NULL,
  used_day  INTEGER NOT NULL,
  data      BLOB NOT NULL,
  PRIMARY KEY (key, tier)
) WITHOUT ROWID;
CREATE INDEX thumb_age ON thumb(used_day);
CREATE TABLE failed (key BLOB PRIMARY KEY, reason INTEGER, maker INTEGER) WITHOUT ROWID;
```

`WITHOUT ROWID` stores the blob in the key's tree. E5 compares it with a rowid table plus an index, and the faster one stays.

- Tiers are 320 and 640 px on the long edge. 320 covers the default 160 px cell at 200% scale and the largest 320 px cell at 100%. 640 is made only when a cell needs it.
- Encoding: `jpeg-encoder` 0.7.1 at quality 85. Pictures with alpha use lossless WebP through `image-webp`. JPEG decodes fastest with the decoder already linked. The encoder's licence adds the IJG terms, so `deny.toml` needs `IJG` in its list.
- Resize: decode at the smallest JPEG scale that is at least twice the tier, then `fast_image_resize` 6.2.0 with Lanczos3, premultiplied, in linear light. The profile is applied with `moxcms` 0.9.3. The result is sRGB, or Display P3 when the source gamut is wider than sRGB, so a morph from thumbnail to picture shows no colour jump.
- HDR sources store their SDR rendition.
- Key: BLAKE3 of volume id or place id, path relative to it, size, and mtime or ETag, cut to 16 bytes. A content hash would need the whole file. The volume id keeps thumbnails of a USB disk valid when its drive letter changes. A rename or move made inside FastMedia rewrites the key.
- No size, or neither date nor ETag: keep in memory only.
- Limit 1 GB, as in the UI spec. When the file passes it, rows with the oldest `used_day` go until 90% is reached, then `incremental_vacuum` runs in steps of 200 pages. `used_day` is written at most once a day per row, in batches.
- Local and remote share the table. A place marked "do not keep on disk" bypasses it. Removing a place deletes its rows.
- On Linux, `~/.cache/thumbnails` is read before decoding a local file. Writing there is left for later, since it means a second encode in PNG.

Source order for one thumbnail: memory, `thumbs.db`, system cache (Linux), server thumbnail, embedded preview of at least the tier size, scaled decode. An embedded preview smaller than the tier is shown at once and replaced when the lane is idle.

Files that exist only as cloud placeholders are never opened for a thumbnail. On Windows the listing already carries the recall attributes. They keep the type icon until opened.

### 6.2 Remote originals

- Folder `cache/originals/ab/<key hex>`. Written as `.part`, renamed when complete. Default limit 5 GB (UI spec), one file at most an eighth of it.
- Index table `original(key, place, size, used_at, pinned)` in `cache.db`. "Keep offline" sets `pinned`, and pinned files do not count toward eviction.
- Video is not stored here unless pinned.
- Folder permissions are owner only.
- At startup idle time, files without a row and rows without a file are removed.

### 6.3 Tile pyramids

Folder `cache/tiles/<key hex>.fmt`, one file per image, limit 4 GB. Section 7 has the layout.

### 6.4 Decoded previews

There is no disk cache of screen sized decodes. A scaled 24 MP decode is expected to cost about 90 ms, and a cached 2048 px JPEG would still cost a read and a decode of about 15 ms while doubling writes. Revisit it for RAW files without a large preview.

## 7. Tiled and very large images

Tiles are used when any of these holds:

- One side exceeds the GPU texture limit reported by the renderer.
- The picture has more than 100 megapixels, or more than 500 MB decoded.
- The decoded size exceeds `max_output_bytes`.

A 45 MP camera file has 8256 px on its long side, above wgpu's default limit of 8192. The renderer must request the adapter's real limit, or ordinary photos fall into the slow path.

```rust
pub trait TileSource: Send + Sync {
    fn geometry(&self) -> TileGeometry;               // full size, levels, tile 512, overlap 2
    fn cost(&self) -> TileCost;                       // Random, Sequential
    fn read_tile(&self, level: u8, x: u32, y: u32, ctx: &DecodeCtx) -> Result<PixelBuf, DecodeError>;
}
```

| Source | Path |
| --- | --- |
| Tiled or stripped TIFF with overviews | Direct. `tiff` reads single chunks and can jump between directories ([docs](https://docs.rs/tiff/latest/tiff/decoder/struct.Decoder.html)) |
| Tiled TIFF without overviews | Level 0 direct, other levels built once |
| HEIC and AVIF grids | `heifer` region decode, which reads only the tiles that intersect |
| Baseline JPEG | One pass with zune-jpeg's row output, building all levels, written to the pyramid file |
| Progressive JPEG | Its coefficients must stay in memory for the whole picture. Up to the memory limit do the same pass, above it show a reduced decode and say so |
| PNG, WebP | One pass by rows for PNG. WebP is at most 16383 px per side, so it decodes whole |
| Deep Zoom, IIIF, slides, COPC | Later, same trait |

Overlap of 2 px on each side lets the renderer use bicubic sampling without reading a neighbour tile.

Pyramid file: header, tiles compressed with `lz4_flex` in write order, index at the end. LZ4 is picked because tiles are read back during panning, where decode speed matters more than size. The file is usable while it is being written, from the coarse preview down, through an index held in memory.

Tile requests come through `FocusNeed::Tiles`. The scheduler loads the visible tiles at the wanted level, then one ring around them, then the next coarser level. Tiles share the decoded cache, limited to half of it.

Deep files (over 10 minutes of building at the measured rate, or a pyramid over the cache limit) show the reduced picture with a "Load full detail" button.

## 8. Animated images

```rust
pub trait FrameReader: Send {
    fn info(&self) -> &AnimInfo;                      // size, loop count, frame count when known
    /// Fully composed frame, disposal applied.
    fn next(&mut self, ctx: &DecodeCtx) -> Result<Option<Frame>, DecodeError>;
    fn rewind(&mut self) -> Result<(), DecodeError>;
    fn checkpoint(&self) -> Option<Checkpoint>;
    fn restore(&mut self, c: &Checkpoint) -> Result<(), DecodeError>;
}
pub struct Frame { pub index: u32, pub start: Duration, pub delay: Duration, pub pixels: Arc<PixelBuf> }
```

- One decode thread per playing image, taken from the focus lane. It stays 8 frames ahead and stops when the image is hidden or paused.
- Cache: when all composed frames fit in 128 MiB, keep them, so the second loop costs nothing. Otherwise keep a ring of 8 ahead and 4 behind.
- Backward steps outside the ring restore the nearest checkpoint. Checkpoints hold the canvas every k frames, with k chosen so that all of them stay under 64 MiB.
- Delays of 10 ms or less become 100 ms, which browsers do for GIF (unverified for every browser).
- The first frame goes through the normal stages, so an animated file opens as fast as a still.
- The engine supplies frames with start times. The clock belongs to the UI, and the renderer asks for `frame_at(t)`. Under reduced motion the UI never starts the clock.

## 9. Folders and listing

### 9.1 Listing

- Local: `std::fs::read_dir`. On Windows it uses `FindFirstFileExW` with basic info ([source](https://github.com/rust-lang/rust/blob/master/library/std/src/sys/fs/windows.rs)), and each entry already has size, dates and attributes, so no file is opened. On Linux and macOS an entry has name and type only. Size and date need one `stat` each, which runs in a second pass, visible rows first, unless the sort order needs them all.
- Batches: the first at 256 entries or 10 ms, whichever comes first, then at 1,000, 4,000, 16,000 and 64,000 entries, then every 100,000. Growing steps keep the total sorting work linear in practice.
- The watcher starts first, then the listing, then queued watcher events are applied. This closes the gap in which a new file would be missed.
- For an image opened from the OS, the listing runs after the decode has been queued. Next and previous pressed before it ends are queued for up to 1 s. After that they move inside the entries found so far, and the counter reads `37 / 412+`.
- Estimated time for 100,000 local entries on Windows: 60 to 150 ms to list and 40 ms to sort. E6 measures it, also on an SMB share.
- "Include subfolders" uses the same lister with a queue of folders and four in flight. `dua-core` waits for the storage analyser.

### 9.2 Entry store

```rust
pub struct EntryStore {                 // append only columns, one per open set
    names: NameArena,                   // native bytes, offsets in a Vec<u32>
    size: Vec<u64>, mtime_ns: Vec<i64>,
    kind: Vec<MediaKind>, flags: Vec<EntryFlags>, parent: Vec<u32>,
}
pub struct SetSnapshot {                // immutable, shared with the UI
    pub id: SetId, pub rev: u64,
    pub state: ListState,               // Listing { found }, Complete, Partial(VfsError), Stale { checked }
    store: Arc<StoreView>,
    order: Arc<[u32]>,                  // slot numbers in display order after filter and sort
    rank: Arc<[u32]>,                   // slot to position, u32::MAX when filtered out
}
```

About 70 bytes per entry including the name, so 100,000 entries take 7 MB plus 0.8 MB per snapshot. Deleted entries keep their slot and get a flag. The store is compacted when a set is reopened.

The virtual grid, list and filmstrip read from this trait:

```rust
pub trait GridSource {
    fn rev(&self) -> u64;
    fn len(&self) -> usize;
    fn item_at(&self, index: usize) -> ItemId;
    fn index_of(&self, item: ItemId) -> Option<usize>;
    fn row(&self, item: ItemId) -> Row<'_>;           // name, kind, size, date, flags, no allocation
    fn details(&self, item: ItemId) -> Option<Arc<ItemDetails>>;   // dimensions, length, rating, when known
}
```

Every call is a memory read. Nothing in it blocks, so the UI can call it inside a frame.

### 9.3 Sorting

- Default order is natural by name. Each name gets a byte key once: characters folded to lower case, runs of digits written as length then digits. Comparing keys is a byte compare, so sorting needs no parsing in the comparator. Names that compare equal fall back to their raw bytes.
- `natord` is from 2015 and compares without keys. `icu_collator` 2.4.1 has numeric ordering and correct language rules, at the cost of collation data in the binary. Add it later as the setting "Sort names by language".
- Explorer order on Windows (v1) uses `StrCmpLogicalW`. Microsoft warns that its results can change between releases ([docs](https://learn.microsoft.com/en-us/windows/win32/api/shlwapi/nf-shlwapi-strcmplogicalw)), so use it only for matching Explorer.
- Other keys: date, size, type, dimensions, taken date, rating. A key that is not known yet sorts last, and the order is published again when the values are complete, never row by row.
- Large sorts use rayon's parallel stable sort on the listing thread.
- Refreshes append or patch. When the user has scrolled or selected, additions from a refresh wait and an event `PendingAdditions { count }` is sent for the "4 new items" button.

### 9.4 Watching

`notify` 9.0.1 (CC0-1.0), without recursion, on each open folder and on pinned library folders.

| Case | Limit | Handling |
| --- | --- | --- |
| Windows, local | Buffer overflow loses all details. notify uses 64 KiB buffers and reports a rescan flag ([source](https://github.com/notify-rs/notify/blob/main/notify/src/windows.rs)) | Relist and diff |
| Windows, SMB | Buffers over 64 KB fail over the network ([Microsoft](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-readdirectorychangesw)), and notify stays at the limit. Some servers support no notifications | Watch, plus relist when the window gains focus |
| Linux, local | inotify watch count per user | One watch per open folder |
| NFS, some FUSE mounts, WSL paths | May send no events at all ([notify docs](https://docs.rs/notify/latest/notify/)) | Timed relist |
| macOS | FSEvents roots are capped, 21 for a soft limit of 256 file descriptors (same docs) | At most 8 watches. Use one common parent for library folders |
| Remote places | No events in the first version | Relist on focus and on F5 |

Timed relist: every 30 s while the folder is on screen and the window has focus, only if the last listing took under 500 ms, else on focus only. `PollWatcher` is unsuitable, since it reads the attributes of every file on each scan.

Events are collected for 100 ms, then only the named paths are checked and patched in one snapshot. "Include subfolders" over more than 500 folders is not watched and refreshes on focus.

The file on screen gets special care: when it changes on disk, wait until its size and date are equal in two checks 200 ms apart, then reload with the same zoom.

## 10. Storage layer

### 10.1 Trait

Modelled on Wharf's interface and the sketch in 03, with three changes: listings are streams, reads go through an opened file, and thumbnails, search and archives are separate traits.

```rust
#[async_trait]
pub trait Storage: Send + Sync {
    fn place(&self) -> PlaceId;
    fn caps(&self) -> Caps;                            // flags as in 03, plus LOCAL_PATH and STABLE_MTIME
    fn tuning(&self) -> Tuning;

    fn list(&self, dir: &VPath, opts: ListOpts, cancel: Cancel) -> BoxStream<'static, Result<ListPage, VfsError>>;
    async fn stat(&self, path: &VPath, cancel: &Cancel) -> Result<Entry, VfsError>;
    async fn open(&self, path: &VPath, known: Option<&Entry>, cancel: &Cancel)
        -> Result<Arc<dyn RemoteFile>, VfsError>;
    fn local_path(&self, path: &VPath) -> Option<PathBuf> { None }

    async fn write(&self, path: &VPath, src: Body, opts: WriteOpts, cancel: &Cancel) -> Result<Entry, VfsError>;
    async fn rename(&self, from: &VPath, to: &VPath, replace: bool) -> Result<(), VfsError>;
    async fn delete(&self, path: &VPath, recursive: bool) -> Result<(), VfsError>;
    async fn mkdir(&self, path: &VPath) -> Result<(), VfsError>;
    async fn copy(&self, from: &VPath, to: &VPath) -> Result<(), VfsError>;
    // the five write calls default to Err(Unsupported)

    fn thumbnails(&self) -> Option<&dyn ServerThumbs> { None }
    fn search(&self) -> Option<&dyn ServerSearch> { None }
}

#[async_trait]
pub trait RemoteFile: Send + Sync {
    fn size(&self) -> Option<u64>;                     // from the listing when known, no extra request
    fn version(&self) -> &Version;
    async fn read_at(&self, offset: u64, len: u32, cancel: &Cancel) -> Result<Bytes, VfsError>;
}

pub struct ListPage { pub entries: Vec<Entry>, pub rights: Option<FolderRights>, pub total: Option<u64> }
pub struct Tuning {
    pub reopen_cost: u64,          // copyparty, WebDAV, S3: 512 KiB. SMB: 1 MiB. SFTP: 4 MiB. FTP: 16 MiB
    pub max_range: u32,            // 4 MiB for HTTP
    pub in_flight: u16,            // SFTP 64, SMB 4, HTTP 2
}
```

`async-trait` 0.1.95 is used because the trait must be stored as `Arc<dyn Storage>`. Its one allocation per call is nothing beside a network round trip.

`LocalStorage` implements the trait by handing work to the listing and volume threads and awaiting a `tokio::sync::oneshot`, which needs no runtime. Sync callers use `futures_lite::future::block_on`.

`STABLE_MTIME` is absent for servers that round or invent dates. Without it and without an ETag, nothing from that place is kept on disk between sessions.

### 10.2 Errors

```rust
pub struct VfsError { pub kind: VfsErrorKind, pub place: PlaceId, pub path: Option<VPath>, pub source: Option<BoxError> }

pub enum VfsErrorKind {
    NotFound, AlreadyExists, NotAFolder, IsAFolder, NameNotAllowed,
    PermissionDenied, ReadOnly, NoSpace, Busy,
    Offline, TimedOut, ConnectionLost, ServerError(u16), RateLimited { retry_after: Option<Duration> },
    AuthNeeded, AuthFailed, TrustNeeded(Box<Challenge>), TrustChanged(Box<Challenge>),
    Changed,                    // size, date or ETag differs from the opened version
    CrossesVolumes, NoAtomicReplace, CloudPlaceholder,
    TooLarge, Unsupported, Protocol, Cancelled,
}
impl VfsErrorKind { pub fn retry(&self) -> Retry; }     // Never, Soon, AfterReconnect, AfterUser
```

- Reads and listings with `Retry::Soon` are repeated at 0.5, 1 and 2 s. Writes are never repeated automatically.
- `AfterReconnect` hands the place to its connection state machine. Jobs for it wait in the queue while the item is wanted.
- `AfterUser` stops all work for the place until the user signs in or accepts a key.

### 10.3 Connections

```rust
pub enum ConnState { Idle, Connecting, Online, Slow { since: Instant }, Offline { retry_at: Instant },
                     NeedsSignIn, TrustProblem(Box<Challenge>) }
```

- One `PlaceSession` per place, owned by `fm-net`, built on first use. Creating it never touches the network.
- Retry delays are 2, 5, 10, 20 and then 60 s, only while the place is on screen or has transfers, as the UI spec says.
- Each session has permits by class: 2 for listing and stat, 12 for thumbnails, 2 for originals, 2 for media. A thumbnail storm can then never delay the picture or the film. Low numbers for S3 and FTP come from `Tuning`.
- HTTP places share one `reqwest` 0.13.5 client per place, since certificate pins differ per place.
- SFTP uses `russh` 0.67.1 and `russh-sftp` 4.0.0. Its raw session takes `read(&self, handle, offset, len)` ([source](https://github.com/AspectUnk/russh-sftp/blob/master/src/client/rawsession.rs)), so a fixed pipeline of positioned reads works as in Wharf. Media opens a second SSH connection.
- Idle sessions close after 5 minutes.
- Use `aws-lc-rs` as the one crypto provider for rustls and russh.

### 10.4 How a remote file reaches a decoder

`BlockFile` sits between `RemoteFile` and everything that reads.

```rust
pub struct BlockFile { /* file, block map, ranges in flight, waiters, spill file */ }

impl BlockFile {
    pub fn prefetch(&self, plan: ReadPlan);            // Head, Whole, Range, Sequential
    pub fn available(&self, r: Range<u64>) -> bool;
    pub fn progress(&self) -> Progress;
}
impl ByteSource for BlockFile { /* waits on a condvar until blocks arrive, wakes on cancel */ }
```

- Block size 64 KiB. Requests are made of whole blocks and grow 64 KiB, 512 KiB, then double to `max_range`. A backward jump or a gap larger than `reopen_cost` resets the growth.
- An async task on tokio fills blocks. Decode threads wait on a condition variable, so no decoder ever runs inside the runtime and no runtime thread ever decodes.
- One `BlockFile` exists per open file version. The viewer, the prefetcher, the metadata reader and the thumbnailer share it and its bytes.
- Memory: 64 MiB for all image files together. A file expected to exceed 16 MiB spills to its `.part` file. When the last block arrives the file joins the originals cache.
- For thumbnails and headers the plan is `Head(128 KiB)`, then ranges the decoder asks for. Files under 512 KiB are fetched whole.
- `Changed` is raised when a reply carries another ETag, date or total size than the opened version. The file is dropped and reopened once.
- OS mounted network volumes and removable disks use the same `BlockFile` with a `RemoteFile` whose reads run on the volume threads. The kind of volume comes from `GetDriveTypeW`, `statfs` or the macOS mount flags.

### 10.5 How a remote file reaches libmpv

```rust
pub trait MediaStream: Send {                          // one per open player stream
    fn size(&self) -> Option<u64>;
    fn seek(&mut self, pos: u64) -> Result<u64, VfsError>;     // cheap, no request
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, VfsError>;   // blocks, short reads allowed
    fn canceller(&self) -> StreamCanceller;            // Send + Sync, never blocks
    fn stats(&self) -> StreamStats;                    // cached ranges, rate, waiting since
}
engine.open_media(item) -> Result<MediaInput, VfsError>
pub enum MediaInput { LocalPath(PathBuf), Stream { url: String, version: Version } }
```

- Files on local disks go to libmpv as a path.
- Others get a URL such as `fastmedia://17`. The number is a key in a table of prepared streams. The video layer registers the protocol and forwards open, read, seek, size, close and cancel to `MediaStream`.
- The header [`stream_cb.h`](https://github.com/mpv-player/mpv/blob/master/include/mpv/stream_cb.h) allows short reads, requires blocking when no data is ready, seeks to 0 after opening, forbids calls into libmpv from a callback, and calls cancel from another thread. The trait matches those rules. The header still marks the API as unstable, so the binding stays in one file.
- `libmpv2` 7.0.1 has no cancel callback, so the video layer uses raw bindings loaded with `libloading` 0.9.1.
- The media block cache is separate: first 2 MiB and last 1 MiB pinned, 16 MiB in between. Read ahead beyond that belongs to mpv's own demuxer cache.
- `waveform`, embedded cover and header readers open their own `BlockFile` view in a lower permit class and stop while the player waits for data.

### 10.6 Credentials and trust

- One random 32 byte master key in the OS store, account `fastmedia/master-1`. Secrets are rows encrypted with XChaCha20-Poly1305 (`chacha20poly1305` 0.11.0), random 24 byte nonce, with place id, field name and format version as associated data. A row copied to another place fails to decrypt.
- `keyring` is pinned to 4.2.0 behind a small `MasterKeyStore` trait, because version 5 changes how stores are selected. Ask for local persistence on Windows.
- Without an OS store: keep passwords for the session only, or use a passphrase through `argon2` 0.6.0. Portable mode uses the passphrase file. Plain text is never written.
- Secrets live in `Zeroizing` buffers and have no `Debug` output.
- `Challenge { host, port, kind, fingerprint, previous }` serves TLS and SSH. Storage refuses, the UI shows it, the answer is saved as a pin, and the session is rebuilt.

### 10.7 Archives as folders

- `ArchiveStorage` implements `Storage` over any `ByteSource`. A `Location` with `member` set opens the archive and then the member. One level only: an archive inside an archive opens in its own set after extraction to the cache.
- ZIP and CBZ: `zip` 9.10.1 on the `Seekable` adapter. Listing costs two ranged reads on a server. Stored members map straight to a sub range, deflated ones are unpacked in memory when under 64 MB, else to the cache folder.
- 7Z: `sevenz-rust2` 0.30.0 in the worker, solid blocks unpacked once to a cache folder limited to 1 GiB.
- TAR: `tar` with cached offsets.
- RAR stays out of official builds. An installed `7z` or `unrar` program is used when found. Research 05 prefers `unrar-rs`, but its UnRAR term conflicts with the free signing plan in 06.
- Limits: 100,000 members, 200:1 ratio over the first 100 MB, 8 GB unpacked, names cleaned of `..`, drive letters and absolute paths.
- Archives are read only in the first version.

## 11. Catalogue and databases

### 11.1 Choice

`rusqlite` 0.44.0 with `bundled`. `sqlx` 0.9.1 brings an async runtime and compile time checked queries that need a database at build time, and SQLite work is blocking either way.

Bundling matters for a second reason. SQLite 3.7.0 to 3.51.2 has a rare WAL corruption bug when two connections write or checkpoint at the same moment. It is fixed from 3.51.3 ([source](https://sqlite.org/wal.html)). rusqlite 0.44.0 bundles 3.55.0. A Linux package that links the system library must check `sqlite3_libversion_number` at start and refuse older ones.

### 11.2 Files

| File | Content | Loss |
| --- | --- | --- |
| `data/catalogue.db` | Ratings, marks, keywords, collections, places, secrets, pins, history, progress, folder views, undo journal | User data. Backed up |
| `cache/cache.db` | Metadata, header data, search index, originals index, listings of remote folders | Rebuilt |
| `cache/thumbs.db` | Thumbnails | Rebuilt |

Settings are not in a database.

### 11.3 Access

- Helper crate `fm-db`: open, pragmas, migrations, one writer thread per file, read connections.
- Writes are closures sent to the writer thread. It groups what arrives within 50 ms into one transaction, at most 500 operations. A caller that needs the result gets a oneshot.
- Reads use up to 3 read only connections per file. `Connection` cannot be shared between threads at once, so each borrow takes one from a small pool.
- The UI thread never touches a connection. It reads snapshots.
- `journal_mode=WAL`. `synchronous=FULL` for the catalogue, where writes are rare and matter. `NORMAL` for the caches, where a power cut may lose the last batch. `busy_timeout=2000`. A passive checkpoint runs after a large batch, and `TRUNCATE` on exit.
- WAL does not work over a network file system (same SQLite page). When the data folder is on a network volume, use `journal_mode=TRUNCATE`.
- Long read transactions are forbidden, since they stop checkpoints. Results are copied out in pages of 1,000 rows.

### 11.4 Migrations

`PRAGMA user_version` and an ordered list of SQL files compiled in, about 60 lines, run in one transaction. `rusqlite_migration` 2.9.0 would work but adds a second release to wait for with each rusqlite update. Before a catalogue migration, `VACUUM INTO` writes `catalogue.v3.bak`, and the last two are kept. A newer version than the program knows opens read only with a notice. The two cache files are deleted and rebuilt in that case.

### 11.5 Schema sketch

```sql
/* catalogue.db */
CREATE TABLE place(
  id INTEGER PRIMARY KEY, kind TEXT NOT NULL, name TEXT NOT NULL, position INTEGER,
  config TEXT NOT NULL,                    /* JSON without secrets */
  keep_on_disk INTEGER NOT NULL DEFAULT 1, created_at INTEGER, used_at INTEGER);
CREATE TABLE place_secret(place_id INTEGER, field TEXT, nonce BLOB, data BLOB, PRIMARY KEY(place_id, field));
CREATE TABLE trust_pin(place_id INTEGER, host TEXT, port INTEGER, kind TEXT, fingerprint BLOB,
  accepted_at INTEGER, PRIMARY KEY(place_id, host, port, kind));

CREATE TABLE item(                         /* only files the user gave something to */
  id INTEGER PRIMARY KEY, place_id INTEGER NOT NULL, volume TEXT,
  dir BLOB NOT NULL, name BLOB NOT NULL, member BLOB,
  size INTEGER, mtime_ns INTEGER, quick_hash BLOB,
  marked INTEGER NOT NULL DEFAULT 0, stars INTEGER, pick INTEGER, label INTEGER, note TEXT,
  changed_at INTEGER NOT NULL, missing_since INTEGER);
CREATE UNIQUE INDEX item_path ON item(place_id, ifnull(volume,''), dir, name, ifnull(member, x''));
CREATE INDEX item_hash ON item(quick_hash);
CREATE TABLE keyword(id INTEGER PRIMARY KEY, parent_id INTEGER, name TEXT NOT NULL);
CREATE TABLE item_keyword(item_id INTEGER, keyword_id INTEGER, PRIMARY KEY(item_id, keyword_id));
CREATE TABLE collection(id INTEGER PRIMARY KEY, name TEXT, kind INTEGER, query TEXT);
CREATE TABLE collection_item(collection_id INTEGER, item_id INTEGER, position REAL,
  PRIMARY KEY(collection_id, item_id));

CREATE TABLE progress(item_id INTEGER PRIMARY KEY, position_ms INTEGER, duration_ms INTEGER,
  page INTEGER, finished INTEGER, seen_at INTEGER);
CREATE TABLE history(id INTEGER PRIMARY KEY, place_id INTEGER, dir BLOB, last_name BLOB,
  position INTEGER, total INTEGER, opened_at INTEGER);
CREATE TABLE pinned(place_id INTEGER, dir BLOB, position INTEGER, PRIMARY KEY(place_id, dir));
CREATE TABLE folder_view(place_id INTEGER, dir BLOB, sort TEXT, descending INTEGER, tier INTEGER,
  PRIMARY KEY(place_id, dir));
CREATE TABLE item_view(item_id INTEGER PRIMARY KEY, json TEXT);     /* projection, up axis, units */
CREATE TABLE journal(id INTEGER PRIMARY KEY, group_id INTEGER, at INTEGER, op TEXT, undo TEXT, state INTEGER);

/* cache.db */
CREATE TABLE meta(key BLOB PRIMARY KEY, place_id INTEGER, dir_hash BLOB, name TEXT,
  width INTEGER, height INTEGER, orientation INTEGER, taken_at INTEGER, tz INTEGER,
  camera TEXT, lens TEXT, focal REAL, aperture REAL, shutter REAL, iso INTEGER,
  lat REAL, lon REAL, duration_ms INTEGER, codec TEXT, audio TEXT, title TEXT, artist TEXT, album TEXT,
  projection INTEGER, stereo INTEGER, hdr INTEGER, xmp_rating INTEGER, state INTEGER, maker INTEGER) WITHOUT ROWID;
CREATE VIRTUAL TABLE search USING fts5(name, keywords, note, tokenize='trigram');
CREATE TABLE original(key BLOB PRIMARY KEY, place_id INTEGER, size INTEGER, used_at INTEGER, pinned INTEGER);
CREATE TABLE listing(place_id INTEGER, dir BLOB, checked_at INTEGER, data BLOB, PRIMARY KEY(place_id, dir));
```

- Browsing writes nothing to `item`. The first mark, rating or saved position creates the row.
- Paths are BLOBs because Linux names need not be UTF-8.
- `quick_hash` is BLAKE3 over size plus the first and last 64 KiB. It relinks rows after a move outside the app, as described in 05.
- `listing.data` is the `EntryStore` of a remote folder, `postcard` encoded and LZ4 compressed, so a visited folder shows at once.
- FTS5 is compiled into rusqlite's bundled SQLite. Queries under 3 characters fall back to a scan.

## 12. Metadata

Crate `fm-meta`. It fills three levels, each a separate job:

| Level | Content | When | Reader |
| --- | --- | --- | --- |
| Header | Dimensions, orientation, colour profile, frame count | With every decode, for free | The decoder |
| Summary | Date, camera, lens, exposure, GPS, duration, codec, title, XMP rating | Lane 7, visible items first | `nom-exif` 3.8.2, `lofty` 0.26.0 for audio |
| Full | All fields for the info panel | When the panel is open and the item has rested for 100 ms | The above, XMP through `quick-xml` 0.43.0, video tracks from libmpv once open |

- The reader takes `ByteSource`. Most files need the first 128 KiB, some a second range. For remote places the summary level is off until the user turns it on for the place.
- Results go to `cache.db` in batches and to the open set through one snapshot per 100 ms.
- Summary work stops while a key is held, while a video starts, and on battery saver.
- `nom-exif` covers JPEG, HEIC, AVIF, PNG, TIFF, CR3, RAF, IIQ, MP4, MOV, MKV and WebM ([docs](https://docs.rs/nom-exif/latest/nom_exif/)). No thumbnail call is documented, which is why the start path uses `kamadak-exif`. In tests the two parsers check each other.
- Text fields are length limited (4 KiB per field, 1 MiB per file) and never interpreted.
- Writing XMP and orientation is a later module, `fm-meta::write`, with the rules in 05.

## 13. Settings, logs, crashes

### 13.1 Paths and portable mode

`fm-config::Paths` is the only code that knows folders. Order: `--data-dir`, `FASTMEDIA_DATA_DIR`, a writable `data` folder beside the program, then the system folders from 06. In portable mode everything is under `data/config`, `data/data`, `data/cache` and `data/logs`, and nothing touches the registry or keychain. The Windows layout uses `directories` 6.0.0, checked by tests.

### 13.2 Files

| File | Content | Written by |
| --- | --- | --- |
| `settings.toml` | `version = 1` and the sections of the UI spec | User and app |
| `keys.toml` | Preset name and overrides per context | User and app |
| `state.toml` | Window size and monitor, GPU backend, decode rates, last page | App, on exit and after changes settle for 2 s |

- Reading: `toml` 1.2.3 into structs with `#[serde(default)]`. Unknown keys are kept. A bad value falls back to its default, and the notice names the key and line.
- Writing: `toml_edit` 0.25.22 changes only the edited key, then temporary file, flush, rename.
- Schema changes are functions from version n to n + 1 on the TOML tree. The old file is saved as `settings.v1.bak`. Tests keep one file per released version.
- Settings are shared as `Arc<Settings>` in an `ArcSwap` (`arc-swap` 1.9.5). An edit from outside is picked up by a watch on the config folder and sent as `SettingsChanged { sections }`.

Keymap format:

```toml
version = 1
preset = "fastmedia"

[viewer]
"PageDown" = "nav.next"
"Ctrl+Shift+KeyL" = "view.zoom_lock"

[image]
"Digit1" = "view.fit.actual"
"x" = "none"
```

Names such as `KeyL` and `Digit1` mean the physical key, single characters mean the typed character. Command names are owned by the command registry in the app layer. This crate parses and merges bindings, and reports conflicts.

### 13.3 Logging

- `tracing` 0.1.45. Until first paint, events go into a fixed 256 KiB memory ring. Then the subscriber with `tracing-appender` 0.2.6 takes over, writes the ring and continues: daily files, 5 kept, level `info`.
- File names and server addresses appear only at `debug`, through a `Redacted<T>` wrapper. A test fails when an `info` event contains a path.
- `tracing-subscriber` is built without the regex filter to save size.
- A separate `Timeline` holds fixed marks (`t0`, `file_read`, `preview_ready`, `fit_ready`, `device_ready`, `first_present`) for the overlay and for `--timing-json`. It costs a clock read per mark and is always on.

### 13.4 Panics and crashes

- The panic hook writes `logs/crash-<time>.txt` with version, OS, thread, message, backtrace and the last 200 log events, then lets the panic unwind.
- A panic in a decode thread is caught, logged and shown as "This picture is damaged". A panic in another engine thread restarts that thread once, then marks the subsystem as failed and tells the UI.
- A breadcrumb file of 4 KiB, memory mapped, names the file key and decoder now running in the app process. It survives a native crash without disk writes per image. On the next start the same file is not opened in the background again.
- Native crash dumps (`crash-handler` 0.8.1, `minidumper` 0.11.0) come in v1, with `fm-worker` as the second process.
- Shutdown order: stop accepting demand, cancel all, wait up to 300 ms, checkpoint the databases, exit. A thread stuck on a dead share is left behind.

## 14. Engine and UI messaging

```rust
pub struct Engine { /* cheap to clone */ }

impl Engine {
    pub fn start(cfg: EngineConfig, wake: Arc<dyn Fn() + Send + Sync>) -> Engine;
    pub fn gpu_ready(&self, up: Arc<dyn Uploader>);

    // never block, callable from the UI thread
    pub fn set_demand(&self, d: Demand);
    pub fn send(&self, c: Command) -> OpId;
    pub fn snapshot(&self, set: SetId) -> Arc<SetSnapshot>;
    pub fn view(&self, item: ItemId) -> ItemView;       // best quality resident, progress, error, full size
    pub fn thumb(&self, item: ItemId, tier: Tier) -> ThumbState;
    pub fn drain(&self, out: &mut Vec<Event>);
}

pub enum Command {
    OpenFiles { files: Vec<PathBuf>, focus: usize },
    OpenFolder { at: Location, view: FolderView },
    SetSort { set: SetId, sort: Sort }, SetFilter { set: SetId, query: String },
    Refresh { set: SetId }, AcceptPending { set: SetId }, CloseSet(SetId),
    Rate { items: Vec<ItemId>, change: RatingChange },
    FileOp(FileOp), Undo, Redo, CancelOp(OpId),
    PlaceAdd(PlaceForm), PlaceTest(PlaceForm), PlaceTrust { place: PlaceId, accept: bool },
    SaveProgress { item: ItemId, position: Duration },
}

pub enum Event {
    SetChanged { set: SetId, rev: u64, change: SetChange },   // Appended, Patched, Reordered, State
    ItemReady { item: ItemId, quality: Quality },
    ItemFailed { item: ItemId, error: Arc<DecodeError> },
    ThumbsReady { set: SetId },                               // coalesced, the grid asks for what it draws
    DetailsReady { set: SetId },
    PendingAdditions { set: SetId, count: u32 },
    PlaceState { place: PlaceId, state: ConnState },
    OpProgress { op: OpId }, OpDone { op: OpId, result: OpResult },
    SettingsChanged(SettingsSections),
    Notice(Notice),
}
```

Delivery rules:

1. The wake closure is supplied by the shell and posts one message to the event loop, for example through winit's `EventLoopProxy`. It must be callable from any thread and must not block.
2. A flag records that a wake is pending. Further events set no new wake until `drain` runs, so 200 thumbnails cause one frame.
3. Events say that something changed. The data is in snapshots, so a lost or merged event does no harm. Progress events are merged per item.
4. The UI drains once at the start of a frame, reads snapshots, draws, and sends a new `Demand` if the view changed.
5. `set_demand` stores the value in a slot and signals the scheduler. When the UI sets it twice quickly, only the last counts.
6. Opening is two calls in one frame: the UI changes its counter and name at once from the snapshot, and sends the demand. It draws whatever `view()` offers. This gives the next frame response in the UI spec with no wait on the engine.
7. Channels are `crossbeam-channel` 0.5.17, unbounded, since volume is limited by merging.

For the morph described in 07, `view()` and `thumb()` return handles that keep their texture alive while held, so cache eviction cannot blank a flying picture. `ItemId` is the identity for `MorphEndpoint`. Pointer press on a cell sets the item as focus in the demand, which starts its decode before the click completes.

## 15. Engine crates

| Crate | Content | Depends on | Main external crates |
| --- | --- | --- | --- |
| `fm-core` | Types, `Cancel`, limits, sniffing, `ByteSource`, `Decoder` and `Storage` traits, errors | | `bytes`, `bitflags`, `thiserror`, `async-trait`, `tokio-util` (sync), `blake3` |
| `fm-config` | Paths, settings, keymap, state, log setup | `fm-core` | `serde`, `toml`, `toml_edit`, `tracing-subscriber`, `directories` |
| `fm-instance` | Single instance channel | | `interprocess`, `postcard` |
| `fm-decode` | In process decoders, registry, resize, animation, tile readers | `fm-core` | `zune-jpeg`, `png`, `gif`, `image-webp`, `image`, `fast_image_resize`, `moxcms`, optional `heifer`, `jxl`, `tiff`, `exr` |
| `fm-isolate` | Worker protocol, shared memory, host side, sandbox code | `fm-core` | `postcard`, `windows-sys`, `rustix`, `landlock`, `seccompiler` |
| `fm-worker` (program) | Decoders for untrusted or native code | `fm-core`, `fm-isolate`, `fm-decode` | `resvg`, `rawler`, `ufbx`, `sevenz-rust2`, `windows` |
| `fm-vfs` | `LocalStorage`, listing, entry store, sorting, watching, `BlockFile`, archives | `fm-core` | `notify`, `rayon`, `zip` |
| `fm-net` | Remote protocols, sessions, TLS and SSH trust, tokio runtime | `fm-core`, `fm-vfs` | `tokio`, `reqwest`, `rustls`, `russh`, `russh-sftp` |
| `fm-db` | SQLite helper, catalogue, cache tables, secrets, journal | `fm-core` | `rusqlite`, `keyring`, `chacha20poly1305` |
| `fm-cache` | Decoded cache, thumbnail store, originals, pyramids | `fm-core`, `fm-db` | `jpeg-encoder`, `lz4_flex` |
| `fm-meta` | EXIF, XMP, tags, media headers | `fm-core` | `nom-exif`, `kamadak-exif`, `lofty`, `quick-xml` |
| `fm-engine` | Scheduler, sets, prefetch, file operations, facade, events | all libraries above, `fm-net` optional | `crossbeam-channel`, `arc-swap`, `trash` |

Outside the shipped graph: `fm-testkit` (fake storage, headless uploader, corpus access), `fm-bench`, `xtask`, and `fuzz/` as its own workspace since it needs nightly.

The dependency graph has no cycle, and `fm-core` holds the traits, so `fm-decode`, `fm-vfs`, `fm-db`, `fm-net` and `fm-meta` compile in parallel. `fm-decode` does not know `fm-vfs`. It sees only `ByteSource`.

`fm-decode` gets the EXIF thumbnail through `kamadak-exif`, so that crate is a dependency of both `fm-decode` and `fm-meta`.

Features, set on `fm-engine` and passed down:

| Feature | Default | Brings |
| --- | --- | --- |
| `avif`, `jxl`, `tiff`, `exr` | on | Pure Rust decoders |
| `extra-formats` | off until v1 | PSD, DDS, KTX2, JPEG 2000 |
| `heic-rust` | off | HEVC decode through heifer. Never on in official builds |
| `worker` | on | `fm-isolate` |
| `net` | off | tokio and the shared network code |
| `copyparty`, `sftp`, `webdav`, `s3`, `smb`, `ftp` | off | One protocol each, each implies `net` |
| `archive` | on | ZIP |
| `sqlite-system` | off | Link the system SQLite, for distributions |

Release builds turn on `copyparty` and `sftp`. Local `cargo check` uses the defaults, so SSH, TLS and the C code of `aws-lc-rs` are not touched in daily work.

Compile time rules:

- `image`, `heifer`, `reqwest`, `tokio`, `windows-sys` and `tracing-subscriber` have default features off and list what they need.
- Derives of `serde` only in `fm-config`, `fm-isolate`, `fm-instance` and the listing cache.
- `fm-core` stays free of generics heavy APIs. Traits cross crate borders as `dyn`.
- One version of each crate in `[workspace.dependencies]`, with cargo-deny failing on duplicates of `windows-sys`, `rustix` and `zune-core` where avoidable.
- The bundled SQLite and `aws-lc-rs` are the only C code in the main build.
- Pin the toolchain in `rust-toolchain.toml`. The highest minimum among the chosen crates is 1.91 (`notify`). `sysinfo`, `parking_lot` 0.13 and `smallvec` 2 ask for more and are not needed here: total RAM is one OS call, `std::sync::Mutex` is enough, and `smallvec` 1 is current for our use.

`deny.toml` additions to the list in 06: `IJG`, and a clarification for `nom-exif`, which ships an MIT text through `license-file` and has no SPDX field.

## 16. Interfaces for the other two studies

### Rendering must

1. Implement `Uploader` and `UploadLease`, callable from decode threads, with mapped staging memory and 256 byte row alignment.
2. Report real GPU limits, the texture budget and evictions.
3. Accept every `PixelFormat` above, apply orientation, alpha and colour itself, and build mips for reduced drawing.
4. Join `base` and `gain_map` in the shader, and accept `second_eye`.
5. Draw tiles of 512 px with 2 px overlap at the level it asks for through `FocusNeed::Tiles`.
6. Consume animation frames by time and own the clock.
7. For video: take `MediaInput`, register the stream protocol, forward cancel, and load libmpv only when asked.
8. Deliver a render callback for 3D and video thumbnails: `fn render_thumb(&self, src: Arc<dyn ByteSource>, tier: Tier, ctx: &DecodeCtx) -> Result<Decoded, DecodeError>`. The engine schedules, stores and limits it to one at a time.
9. Define the `Mesh` payload that the worker returns for native 3D parsers.

### The app shell must

1. Call `fm-instance` and start the engine with the file before creating the window.
2. Supply a wake closure that is `Send + Sync`, does not block and works before the first frame.
3. Drain events once per frame, never wait on the engine, and draw from snapshots.
4. Send one `Demand` per change of focus, canvas size, visible range or mode, including pointer press on a cell.
5. Use `ItemId` as the identity in selection, morphs and accessibility.
6. Load no databases, fonts beyond the minimum, menus or network code before `first_present`, and call `Timeline::mark` at the agreed points.
7. Own command names, undo labels and all user facing text. The engine returns typed errors.
8. Allow `--exit-after-first-frame` and `--timing-json <file>`.

## 17. Tests

### 17.1 Unit and property tests

Run with cargo-nextest on all three systems.

- Natural sort keys: fixed cases, plus `proptest` 1.12.0 for total order and agreement with a slow reference comparator.
- Scheduler: a simulated clock and fake decoders. Checks lane order, cancellation, sharing of jobs, the 300 ms grace and that a held key never starts a fit decode.
- Snapshot diffing: random file events against a relist must give the same set.
- `BlockFile`: random reads over a fake server that delays, cuts, returns short data and changes version.
- Memory budget, eviction order, checked size arithmetic.
- Settings migrations with one stored file per version. Database migrations from each released schema.
- `StartupGuard` list from section 2.3.
- Idle test: open a picture, wait 2 s, and count wakes of engine threads for 5 s. The result must be 0.

### 17.2 Storage contract

One suite in `fm-testkit`, run against `LocalStorage`, `ArchiveStorage`, an in memory storage and every protocol: listing pages, unknown size, zero length files, odd names, ranges past the end, cancellation in the middle of a read, changed files, error mapping. Linux CI starts copyparty and OpenSSH in containers. `wiremock` 0.6.5 covers HTTP faults.

### 17.3 Golden images

- For each corpus file, compare the decode with a stored reference PNG. References are made in CI by a separate tool (libjpeg-turbo, libwebp, libheif, dav1d) and reviewed once.
- Pass: largest channel difference 2 and mean 0.5 for lossy formats, exact for lossless ones. JPEG scaled output compares against a scaled reference with a mean of 2.
- Thumbnails: size, orientation, colour space tag and mean difference.
- The metric is our own code. `dssim-core` is AGPL-3.0.
- `insta` 1.49.0 snapshots for metadata and for keymap merges.

### 17.4 Fuzzing

`cargo-fuzz` 0.13.2, nightly on Linux, 30 minutes shared by all targets: sniffing, MPF and RAW preview walk, each decoder entry with small limits, GIF and APNG composition, ZIP listing, copyparty JSON, SFTP names, worker protocol both ways, thumbnail blob header, pyramid file, settings and keymap parsing, search query parser. Every crash becomes a regression file.

### 17.5 Benchmarks

| Bench | Tool | Runs |
| --- | --- | --- |
| Decode 12, 24, 60 MP at full, 4/8, 2/8 | `criterion` 0.8.2 | By hand on the reference laptop, nightly in CI as a trend |
| Instruction counts of decode, resize, sort, thumbnail encode | `gungraun` 0.20.2 (the current name of iai-callgrind) | Pull requests on Linux, fails above 5% |
| Sort and snapshot of 100,000 and 1,000,000 entries | `criterion` | Nightly |
| Thumbnail store: write 10,000, read 200 | `criterion` | Nightly, all systems |
| Startup | `fm-bench startup` | Pull requests on Windows and Linux |

The startup benchmark runs the packaged release build 20 times with `--exit-after-first-frame --timing-json`, on the base commit and on the change, on the same runner, alternating. It fails when the median of any engine stage grows by more than 15% and 5 ms. Software rendering makes the GPU stages meaningless there, so they are recorded and not judged. Absolute budgets are checked on the reference laptop before a release and written to `docs/benchmarks/`.

### 17.6 Corpus

- `corpus/` in the repository, under 10 MB: small files made by us or CC0, one per format variant (progressive, CMYK, 16 bit, each orientation, ICC matrix and LUT, animated with each disposal mode, truncated, wrong extension, zip with `..` names). `corpus/index.toml` records origin, licence and expected properties.
- Large files (24 MP and 60 MP JPEG, RAW from several brands, HEIC, 1 gigapixel TIFF, long video) are assets of a `corpus-<n>` release, fetched by `cargo xtask fetch-corpus` with SHA-256 checks and cached in CI.
- Folder tests are generated: `cargo xtask make-folder --count 100000` creates hard links to a few small JPEGs.
- Contributed photos need written permission and have GPS data removed.

## 18. Build order

A task is sized for one session of one developer. Tasks inside a milestone can run in parallel where the crates differ. "Shell" and "render" tasks belong to the other studies and are listed where the engine depends on them.

### M0. Ground

| Task | Crate |
| --- | --- |
| Workspace, toolchain, lints, `deny.toml`, `ci.yml`, licences | root |
| Core types, `Cancel`, `Limits`, `ByteSource`, `Decoder`, errors, `Timeline` | `fm-core` |
| E1 decode benchmark, E2 startup skeleton | `fm-bench` |

### M1. Open one image fast, next and previous (first runnable build)

| Task | Crate |
| --- | --- |
| Sniffing, registry, JPEG with preview, scale, ICC, orientation, cancel | `fm-core`, `fm-decode` |
| PNG, WebP, GIF first frame, BMP and the small formats, limits, `catch_unwind`, first golden tests | `fm-decode` |
| Local listing, entry store, natural sort, snapshots, `GridSource` | `fm-vfs` |
| Scheduler, `Demand`, focus and general pools, facade, events, wake | `fm-engine` |
| Decoded cache, prefetch policy, `Uploader` handshake with the headless version | `fm-cache`, `fm-engine` |
| Paths, settings and state files, memory log buffer | `fm-config` |
| Single instance handoff | `fm-instance` |
| Window, canvas, keys, counter, `--timing-json` | shell, render |
| Startup benchmark in CI, `StartupGuard` | `fm-bench` |

Done when: a double click on a 24 MP JPEG shows it, arrows move through its folder, a folder of 100,000 files adds under 10 ms before the first picture, and CI records the stage times. In M1 `fm-cache` contains only the memory cache. Its disk part and the `fm-db` dependency arrive in M2, so SQLite is not built yet.

### M2. Browse a folder

| Task | Crate |
| --- | --- |
| SQLite helper, writer thread, pools, migrations | `fm-db` |
| Thumbnail store, encode, eviction, E5 | `fm-cache` |
| Thumbnail pipeline, colour conversion, two tiers, visible range lanes | `fm-decode`, `fm-engine` |
| Watching, relist, diff, pending additions | `fm-vfs` |
| Sort keys, filter by name and type | `fm-vfs` |
| Grid and filmstrip on `GridSource` | shell |

### M3. Keep what the user does

| Task | Crate |
| --- | --- |
| Catalogue schema, marks, progress, history, pinned folders, backups | `fm-db` |
| Rename, copy, move, trash behind a `Trash` trait, conflicts, undo journal | `fm-engine` |
| Summary and full metadata, `cache.db` | `fm-meta`, `fm-db` |
| Lossless rotate through the orientation value | `fm-meta` |
| Keymap files, settings reload, crash reports, log files | `fm-config` |

### M4. More pictures

| Task | Crate |
| --- | --- |
| Animation reader, frame cache, GIF, APNG, WebP | `fm-decode` |
| AVIF, JPEG XL, TIFF with pages | `fm-decode` |
| RAW embedded previews | `fm-decode` |
| EXR and gain map output | `fm-decode` |

### M5. Isolation

| Task | Crate |
| --- | --- |
| Protocol, shared memory, host, `WorkerDecoder`, crash and timeout handling | `fm-isolate`, `fm-worker` |
| SVG in the worker | `fm-worker` |
| HEIC through WIC and ImageIO, E8 | `fm-worker` |
| Restrictions per system, E4 | `fm-isolate` |

### M6. Remote, first service

| Task | Crate |
| --- | --- |
| `Storage` trait with streams, `LocalStorage` on it, contract suite | `fm-core`, `fm-vfs`, `fm-testkit` |
| `BlockFile`, network volumes moved onto it | `fm-vfs` |
| Runtime, sessions, permits, states, retry | `fm-net` |
| Places, secrets, pins, trust flow | `fm-db`, `fm-net` |
| copyparty: listing, ranges, thumbnails, login | `fm-net` |
| Originals cache, stored listings, offline opening | `fm-cache` |

### M7. SFTP and media streams

| Task | Crate |
| --- | --- |
| SFTP with agent, key files, `known_hosts`, read pipeline, E7 | `fm-net` |
| `MediaStream`, prepared streams, media block cache | `fm-engine`, `fm-vfs` |
| Stream callbacks in libmpv | render |
| Save a copy with progress and resume | `fm-engine` |

Local video needs only `MediaInput::LocalPath`, so the video work can start after M1 and does not wait for M7. 3D for GLB, OBJ, STL and PLY needs only `ByteSource` and can start after M1 too.

### M8. Large images

Tile traits and TIFF tiles, JPEG and PNG pyramids, pyramid cache (`fm-decode`, `fm-cache`), tile lanes (`fm-engine`), tile drawing (render).

### M9. Archives and search

ZIP and CBZ as folders, 7Z in the worker (`fm-vfs`, `fm-worker`). Query parser, FTS5 index, search across places, copyparty search (`fm-db`, `fm-engine`, `fm-net`).

### M10. Photographer features

Stars, labels, pick and reject, XMP reading and writing, RAW and JPEG pairing, RAW full decode, batch jobs (`fm-meta`, `fm-engine`, `fm-worker`).

The worker (M5) must come before M6 ships to users, because remote folders decode files nobody has opened by hand.

## 19. Risks and experiments

| Id | Question | Experiment | Decides |
| --- | --- | --- | --- |
| E1 | Is `zune-jpeg` fast enough? No timing figures are published for scaled decode, and NEON code on ARM needs checking in the released version | Decode 12, 24 and 60 MP files at full, 4/8 and 2/8 against `turbojpeg` 1.6.0 on x64 and ARM64 CI runners and the laptop | Over 1.3 times the time of turbojpeg at 2/8: add turbojpeg as an optional first decoder |
| E2 | Where does startup time go? | A 200 line program: window, device, one texture, marks. DX12 and Vulkan on Windows, Metal, Vulkan on Linux. Warm and cold, 20 runs | The 150 ms target, backend choice, whether the device or the decode is the longer path |
| E3 | Does warm start gain from a smaller binary, `+crt-static` or delay loading? | E2 with each option | Link settings |
| E4 | Worker cost and sandbox limits | Start time, round trip and 96 MB output on three systems, WIC HEIC inside an AppContainer | Whether pure Rust decoders also move to the worker, and how HEIC runs on Windows |
| E5 | Is SQLite the right thumbnail store? | 100,000 thumbnails of 20 KB: random read of 200, batch write, eviction and vacuum, against files, with Defender on, rowid table against `WITHOUT ROWID` | Store layout |
| E6 | Listing speed | 100,000 files on NVMe, USB, SMB and NFS, with and without attributes | Batch sizes, use of `getattrlistbulk` on macOS |
| E7 | SFTP throughput and cancel | 64 positioned reads in flight to OpenSSH and a NAS, cancel under load | Pipeline depth, number of sessions |
| E8 | Are `heifer` pictures correct? | 300 phone and camera files against libheif, AVIF against dav1d | Whether AVIF stays on heifer |
| E9 | Can CI see a 15% regression? | 20 pairs of runs of the same commit on GitHub runners | Threshold of the startup check |
| E10 | libmpv start and stream callbacks | Load time of the library, seek storm on a stream with 100 ms delay, cancel on a dead server | Whether audio needs a faster path |

Other risks:

- Several chosen crates are young or release often: `heifer`, `jxl`, `russh-sftp` 4, `keyring` 4 and 5, `lz4_flex` 1.0.0 (two days old). Each sits behind one of our traits or in one file, and versions are pinned.
- `trash` 5.4.2 is the last release of an archived project. The `Trash` trait limits the later replacement to one file per system.
- Progressive JPEGs over about 200 MP need more memory than we allow. The user gets a reduced picture.
- Rust code in the app process can still exhaust the stack or run forever. Moving formats into the worker is a registry change, so the choice stays open.
- Windows without the HEVC extension cannot show HEIC in official builds, not even its thumbnail, which is HEVC too. This is the most visible gap for iPhone users.

## 20. Where this differs from the research

| Research | Here | Reason |
| --- | --- | --- |
| 03: thumbnails as files | SQLite blobs | Section 6.1 |
| 02: AVIF through dav1d | `heifer` with `avif` only | No C toolchain in the main build |
| 03: thumbnails 512 MB, originals 2 GB | 1 GB and 5 GB | The UI spec is newer and user facing |
| 05: `unrar-rs` as an optional feature | No RAR code in official builds | Signing terms in 06 |
| 06: worker started after the first frame | Started on first need | Folders of JPEG and PNG never need it |
| 06: 512 MB cache | RAM / 16, from 128 MiB to 1 GiB | Same value at 8 GB, better fit elsewhere |

## 21. Open questions

1. Which machine is the reference laptop for the budgets?
2. HEIC on Windows without the Store extension: accept a message, or offer `heic-rust` as a separate download beside the full media library from 06?
3. Is it acceptable that a full resolution decode runs in the background after 250 ms at rest? It makes 100% instant and costs about 96 MB of texture memory per picture.
4. Should a new remote place keep pictures on disk by default? This file assumes yes, with a switch in the place dialog.
5. Should remote delete and rename be in M7 or wait for M10?
