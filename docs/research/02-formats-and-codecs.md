# Formats and codecs: what to support and how to decode it

Checked on 2026-12-27. Crate versions, licences and release dates come from the crates.io API on that day. Native library versions come from the GitHub releases API. Nothing here was compiled or benchmarked for this document: speed figures are quoted from the projects themselves. "Unverified" marks a claim with no source read for it, usually general knowledge that needs a test.

## 1. Recommended stack

| Media | Main path | Fallback | Why |
|---|---|---|---|
| Common stills | `image` 0.25 with `zune-jpeg`, `png`, `gif`, `image-webp`, `tiff`, `exr`, `qoi` | `turbojpeg` for JPEG if benchmarks demand it | Pure Rust, permissive licences, no C toolchain |
| HEIC | A pure Rust decoder behind a trait: `heifer` or `heic-rs` | `libheif-rs` with libde265 | No C build, but all the pure Rust options are months old |
| AVIF | `dav1d` through `image`'s `avif-native` feature, or `heifer` | `libavif` | dav1d is the proven AV1 decoder |
| JPEG XL | `jxl` (jxl-rs) | `jxl-oxide` | Used in Chrome and Firefox |
| Camera RAW | Embedded JPEG first, then `rawler` | `rsraw` (LibRaw) | The preview is what makes RAW browsing instant |
| SVG, PDF, comics | `resvg`, `hayro`, `zip` and `unrar` | `pdfium-render` | Small and easy to ship |
| Video | libmpv, LGPL build, rendered to a texture | FFmpeg direct, later and only if libmpv blocks us | Playback, sync, subtitles, HDR and hardware decode already work |
| Audio | libmpv for playback, `symphonia` for waveforms, `lofty` for tags | `symphonia` plus `cpal` for playback | One clock, one volume control, every codec |
| 3D | `gltf`, `ufbx`, `tobj`, `stl_io`, `ply-rs-bw`, `threemf2`, drawn with wgpu | `asset-importer` (Assimp) for rare formats | Dedicated loaders are smaller and better than Assimp for the common formats |
| Colour | `moxcms` | `lcms2` as the reference in tests | Pure Rust and already a dependency of `image` |

## 2. Still images

### 2.1 Everyday formats

Build column: "easy" means `cargo build` works with no extra tools. "Medium" means a C or C++ compile that `cc` or CMake handles. "Hard" means external libraries have to be found, built or bundled on each OS.

| Format | Best path | Version, last release | Licence | Build | Notes |
|---|---|---|---|---|---|
| JPEG | [`zune-jpeg`](https://crates.io/crates/zune-jpeg) | 0.5.19, 2026-12-23 | MIT/Apache/Zlib | Easy | Reduced-size decode at n/8 and progressive previews, see section 8. Its README puts it within about 10 ms of libjpeg-turbo ([source](https://github.com/etemesi254/zune-image/tree/dev/crates/zune-jpeg)). SIMD feature covers x86; check NEON coverage (unverified) |
| JPEG, alternative | [`turbojpeg`](https://crates.io/crates/turbojpeg) | 1.6.0, 2026-12-13 | Unlicense/MIT, library is BSD-style | Medium, needs CMake and NASM | libjpeg-turbo [3.2.2](https://github.com/libjpeg-turbo/libjpeg-turbo/releases). Also gives lossless rotate and crop |
| PNG, APNG | [`png`](https://crates.io/crates/png) | 0.18.1, 2026-02-14 | MIT/Apache | Easy | APNG frames are exposed |
| GIF | [`gif`](https://crates.io/crates/gif) | 0.14.2, 2026-04-09 | MIT/Apache | Easy | We composite frames and handle disposal and minimum delay |
| WebP, animated | [`image-webp`](https://crates.io/crates/image-webp) | 0.2.5, 2026-12-02 | MIT/Apache | Easy | Lossy, lossless, alpha and animation. 70 to 100 percent of libwebp speed ([README](https://github.com/image-rs/image-webp)) |
| TIFF, BigTIFF, multipage | [`tiff`](https://crates.io/crates/tiff) | 0.11.3, 2026-02-10 | MIT | Easy | BigTIFF, multipage and incremental decode are listed. The support table shows no palette entries, and all samples must have the same bit depth ([README](https://github.com/image-rs/image-tiff)) |
| BMP, ICO, TGA, PNM, QOI, Radiance HDR, farbfeld | [`image`](https://crates.io/crates/image) | 0.25.10, 2026-03-10 | MIT/Apache | Easy | All are in the default feature set ([README](https://github.com/image-rs/image)) |
| OpenEXR | [`exr`](https://crates.io/crates/exr) | 1.74.3, 2026-11-08 | BSD-3 | Easy | No unsafe code. DWAA/DWAB and deep data need checking (unverified) |
| SVG | [`resvg`](https://crates.io/crates/resvg) | 0.51.0, 2026-12-07 | Apache/MIT | Easy | Static SVG only: no scripts, events or animation ([README](https://github.com/linebender/resvg)). Re-render on zoom |

`image`'s own release notes say "many decoders will panic on malicious input" ([CHANGES.md](https://github.com/image-rs/image/blob/main/CHANGES.md)). Every decode should run on a worker thread under `catch_unwind`, with size and memory limits. A panic must show a "cannot open" state and leave the app running.

### 2.2 HEIC and HEIF

The options changed a lot in the second half of 2026. Several pure Rust HEVC still decoders now exist.

| Crate | First release, current | Licence | 12 MP photo, 10 threads | Gaps |
|---|---|---|---|---|
| [`heifer`](https://crates.io/crates/heifer) | 2026-10-08, 1.11.0 | MIT/Apache | 12 ms | Newest. Reads gain maps, depth, sequences, also AVIF |
| [`heic-rs`](https://crates.io/crates/heic-rs) | 2026-09-12, 0.2.0 | MIT/Apache | 16 ms | No AVIF, no sequences, no overlays |
| [`heic-decoder`](https://crates.io/crates/heic-decoder) | 0.1.1 | MIT/Apache | 32 ms | No gain maps, no B pictures |
| [`heif-oxide`](https://crates.io/crates/heif-oxide) | 2026-07-27, 0.4.0 | MIT/Apache | 50 ms | Always uses every core |
| [`heic`](https://crates.io/crates/heic) | 0.2.1 | AGPL-3.0 or commercial | 103 ms | Licence rules it out unless FastMedia is AGPL |
| [`libheif-rs`](https://crates.io/crates/libheif-rs) | 3.1.0, 2026-12-18 | MIT wrapper, LGPL-3.0 library | see below | Hard build: vcpkg on Windows, pkg-config on Linux. The embedded build does not include libde265 or libaom ([README](https://github.com/Cykooz/libheif-rs)) |

Timings are from [heifer's own benchmark](https://github.com/HarpeLm/Heifer/blob/HEAD/docs/BENCHMARKS.md) on an Apple M5, so treat the ranking with care. The same page gives, for the mean of five iPhone photos on 4-core Windows CI machines, 85 ms for heifer, 136 ms for heic-rs and 140 ms for libheif.

Put HEIC behind a `StillDecoder` trait and start with `heifer`. Before shipping, compare its output with libheif on a corpus of a few hundred real phone photos (iPhone, Samsung, Xiaomi, Sony, Canon HIF). Keep libheif as the planned replacement: a crate that is under three months old may stop being maintained.

Using the OS decoder is a third route. Windows needs the HEVC extension from the Store, which is a paid add-on and is not preinstalled ([Windows Latest](https://windowslatest.com/2025/07/16/can-you-get-hevc-codec-for-free-on-windows-11)). ImageIO on macOS decodes HEIC natively. Linux has no equivalent.

### 2.3 AVIF, JPEG XL, JPEG 2000

| Format | Best path | Version, last release | Licence | Build | Notes |
|---|---|---|---|---|---|
| AVIF still | `image` with `avif-native`, which uses [`dav1d`](https://crates.io/crates/dav1d) | 0.12.1, 2026-11-28 | MIT, library BSD-2 | Hard: dav1d uses Meson and NASM | Without this feature `image` can write AVIF and cannot read it (the feature "enables non-Rust dependencies" per the README) |
| AVIF, alternatives | `heifer` (`avif` feature); [`rav1d`](https://crates.io/crates/rav1d) 1.1.0; [`libavif`](https://crates.io/crates/libavif) 0.15.0 | rav1d last released 2025-05-07 | MIT/Apache; BSD-2; BSD-2 | Easy; NASM on x86; hard | heifer reports all 210 AV1 items of the av1-avif test set matching dav1d. Its AV1 speed against dav1d is unverified |
| Animated AVIF | `heifer` or libavif | | | | heifer documents image sequences. Test `.avis` timing and alpha |
| JPEG XL, incl. animation | [`jxl`](https://crates.io/crates/jxl) | 0.8.0, 2026-10-19 | BSD-3 | Easy | Decoder in Chrome and Firefox. Speed close to libjxl, better progressive rendering, lower memory ([README](https://github.com/libjxl/jxl-rs)). Pre-1.0 API |
| JPEG XL, alternative | [`jxl-oxide`](https://crates.io/crates/jxl-oxide) | 0.12.6, 2026-05-29 | MIT/Apache | Easy | Has crop regions and keyframe rendering |
| JPEG XL via libjxl | [`jpegxl-rs`](https://crates.io/crates/jpegxl-rs) | 0.17.0 | GPL-3.0-or-later | Hard | Avoid: the wrapper is GPL even though libjxl is BSD-3 |
| JPEG 2000 | [`hayro-jpeg2000`](https://crates.io/crates/hayro-jpeg2000) | 0.6.0, 2026-12-07 | Apache/MIT | Easy | Outputs 8-bit. Slower than OpenJPEG by a gap its author calls "not too large" ([README](https://github.com/LaurenzV/hayro/tree/main/hayro-jpeg2000)) |
| JPEG 2000, 16-bit | [`jpeg2k`](https://crates.io/crates/jpeg2k) with [`openjp2`](https://crates.io/crates/openjp2) | 0.11.0, 2026-11-13 | MIT/Apache, BSD-2 | Easy, openjp2 is a Rust port of OpenJPEG | Needed for scientific and archive files |

### 2.4 Editor and texture formats

| Format | Best path | State | Plan |
|---|---|---|---|
| PSD | [`zune-psd`](https://crates.io/crates/zune-psd) 0.5.2 (2026-12-23) or [`psd`](https://crates.io/crates/psd) 0.3.5 (2024-01-04) | Both partial. zune-psd reads the flattened image only, with no layers or blending ([README](https://github.com/etemesi254/zune-image/tree/dev/crates/zune-psd)). `psd` exposes layers and is little changed since 2024 | Show the flattened composite. If it is missing, show the embedded thumbnail resource. CMYK and Lab modes need testing |
| PSB | None found | PSB is PSD with wider length fields (unverified) | Patch zune-psd upstream or write a small reader for the composite |
| XCF | [`xcf`](https://crates.io/crates/xcf) 0.4.0 (2023-03-23) | Basic, 926 recent downloads. No composite is stored in XCF, so layers must be blended (unverified) | Later. Flatten normal-mode layers only and say so in the UI |
| DDS | [`image_dds`](https://crates.io/crates/image_dds) 0.7.2 with [`ddsfile`](https://crates.io/crates/ddsfile) 0.6.0 | BC1 to BC7 decode in safe Rust. Turn off the `encoding` feature to avoid the ISPC C++ dependency ([README](https://github.com/ScanMountGoat/image_dds)) | v1. Upload BCn blocks straight to the GPU where supported |
| KTX2 | [`ktx2`](https://crates.io/crates/ktx2) 0.5.0 | Parser only. Basis Universal data needs [`basis-universal`](https://crates.io/crates/basis-universal) 0.3.1 (C++, last release 2023-11-02) | v1, also needed for glTF textures |

### 2.5 Camera RAW

| Crate | Version, last release | Licence | Coverage | Build |
|---|---|---|---|---|
| [`rawler`](https://crates.io/crates/rawler) | 0.8.0, 2026-08-30 | LGPL-2.1 | CR2, CR3, CRW, NEF, NRW, ARW, SR2, RAF, ORF, RW2, PEF, SRW, 3FR, IIQ, ARI and others, plus DNG with LJPEG, lossy JPEG and JXL ([table](https://github.com/dnglab/dnglab)) | Easy, pure Rust. DNG with JXL loads libjxl at runtime |
| [`rsraw`](https://crates.io/crates/rsraw) | 0.1.1, 2026-03-21 | MIT wrapper; LibRaw is LGPL-2.1 or CDDL-1.0 ([COPYRIGHT](https://github.com/LibRaw/LibRaw/blob/master/COPYRIGHT)) | "400+ camera models" and demosaic, thumbnails incl. H.265 ([README](https://github.com/Hexilee/rsraw)) | Medium, LibRaw source is vendored |
| [`rawloader`](https://crates.io/crates/rawloader) | 0.37.2, 2026-08-15 | LGPL-2.1 | Older sibling of rawler | Easy |
| [`libraw-rs`](https://crates.io/crates/libraw-rs) | 0.0.4, 2021-02-02 | MIT/Apache | Abandoned | Skip |

rawler warns that its API is not stable and does not follow SemVer, and that Windows builds are untested by the project. Its `Decoder` trait has `preview_image`, `thumbnail_image` and `full_image` ([docs](https://docs.rs/rawler/latest/rawler/decoders/trait.Decoder.html)).

A viewer rarely needs its own demosaic. Show the embedded JPEG, offer "decode raw data" as an explicit action, and accept that our rendering will differ from the camera's. LibRaw 0.22.3 (2026-10-26) is the fallback for bodies rawler lacks.

### 2.6 Gain maps, science, documents

| Format | Best path | Notes |
|---|---|---|
| Ultra HDR JPEG | [`ultrahdr-core`](https://crates.io/crates/ultrahdr-core) 0.6.0, Apache-2.0 | Gain-map math and metadata with no codec ([README](https://github.com/imazen/ultrahdr)). Decode both JPEGs with zune-jpeg and apply the map in a shader so that headroom can change live. `ultrahdr-rs` adds a JPEG codec we do not need |
| HEIC and JXL gain maps | `heifer`; `jxl-gainmap` | heifer has `decode_hdr`. jxl-gainmap parses the `jhgm` box |
| FITS | [`fitsrs`](https://crates.io/crates/fitsrs) 0.4.1, Apache/MIT | Pure Rust image reader with new tile-compression support. [`fitsio`](https://crates.io/crates/fitsio) needs cfitsio. Needs a stretch control (linear, log, asinh) |
| DICOM | [`dicom-pixeldata`](https://crates.io/crates/dicom-pixeldata) 0.10.1, MIT/Apache | Active. Needs window and level controls. State in the UI that it is not for diagnosis |
| PDF | [`hayro`](https://crates.io/crates/hayro) 0.10.0, Apache/MIT | Pure Rust, active. Alternative: [`pdfium-render`](https://crates.io/crates/pdfium-render) 0.9.8 with a [prebuilt PDFium](https://github.com/bblanchon/pdfium-binaries/releases), about 4 MB compressed per platform. `mupdf` is AGPL-3.0: avoid |
| CBZ, CB7 | [`zip`](https://crates.io/crates/zip) 9.10.1, [`sevenz-rust2`](https://crates.io/crates/sevenz-rust2) 0.30.0 | Easy. Archives should behave like folders everywhere in the app |
| CBR | [`unrar`](https://crates.io/crates/unrar) 0.5.8 (C++) | UnRAR is free to use and may not be used to build a RAR compressor ([licence](https://github.com/muja/unrar.rs/blob/master/unrar_sys/vendor/unrar/license.txt)). That restriction is incompatible with the GPL (unverified, a widely held reading). Keep it optional |

## 3. Video

### 3.1 The backend decision

| | libmpv | FFmpeg direct | GStreamer | Platform APIs |
|---|---|---|---|---|
| Current version | mpv [0.42.0](https://github.com/mpv-player/mpv/releases), 2026-11-05 | [9.1](https://ffmpeg.org/download.html), 2026-11-20 | [1.28.10](https://gstreamer.freedesktop.org/download/), 2026-12 | OS version |
| Rust crate | [`libmpv2`](https://crates.io/crates/libmpv2) 7.0.1, LGPL-2.1 | [`ffmpeg-next`](https://crates.io/crates/ffmpeg-next) 9.1.0, [`ffmpeg-the-third`](https://crates.io/crates/ffmpeg-the-third) 6.0.0 (FFmpeg 9.0), [`rsmpeg`](https://crates.io/crates/rsmpeg) 0.18.0 (FFmpeg 8.0, last release 2025-08-24) | [`gstreamer`](https://crates.io/crates/gstreamer) 0.25.4, MIT/Apache | `windows` 0.101, `objc2-av-foundation` 0.3.2 |
| Codec coverage | All of FFmpeg | All of FFmpeg | Wide with the libav plugin | Narrow, see below |
| Work left for us | Texture hand-over, UI | Sync, seeking, audio output, subtitles, tone mapping, deinterlace, hardware paths on three OSes | Texture hand-over, plugin packaging, HDR | Three separate players, plus something else for MKV |
| HDR and Dolby Vision | In libplacebo, done | We write it or bind libplacebo | Partial (unverified) | OS handles it on macOS |
| Frame in wgpu | We share one RGB texture per OS | Decoder surface shared, we do YUV conversion | GL, D3D or DMA-BUF memory | Direct D3D11 texture or IOSurface |
| Download size, Windows x64 | [29.9 MB](https://github.com/zhongfly/mpv-winbuild/releases) for the LGPL dev archive (7z) | [84.7 MB](https://github.com/BtbN/FFmpeg-Builds/releases) for a full shared LGPL zip; a trimmed build is much smaller (unverified) | [507 MB](https://gstreamer.freedesktop.org/data/pkg/windows/1.28.10/msvc/) full installer; we would bundle a subset | 0 |
| Licence | LGPL-2.1+ when built with `-Dgpl=false` | LGPL-2.1+ by default | LGPL core, varied plugins | OS terms |

`ffmpeg-sidecar` 2.7.1 (MIT) runs the `ffmpeg` binary in another process and reads raw frames from a pipe. That suits conversion, thumbnails and crash isolation. It does not suit playback, because each frame crosses a pipe and hardware surfaces are lost.

`ffmpeg-next` describes itself as being in maintenance mode, though it was updated for FFmpeg 9.1 ([README](https://github.com/zmwangx/rust-ffmpeg)). If we go direct, `ffmpeg-the-third` or raw `sys` bindings are worth comparing.

Media Foundation natively lists 3GP, ASF, AVI, MP3, MP4/MOV and WAV containers, with H.264, H.263, MPEG-4 Part 2, WMV, MJPEG and DV video ([Microsoft](https://learn.microsoft.com/en-us/windows/win32/medfound/supported-media-formats-in-media-foundation)). MKV, HEVC, AV1 and VP9 are missing from that list. HEVC is a [Store extension](https://learn.microsoft.com/en-us/answers/a/12239982). Platform APIs alone cannot meet the "every format" goal.

Pure Rust video is not ready. [`gpu-video`](https://github.com/software-mansion/smelter/tree/HEAD/gpu-video) 0.5.0 decodes H.264 through Vulkan Video straight into wgpu textures, but HEVC and AV1 decode are listed as planned.

Recommendation: libmpv, behind a `VideoBackend` trait, loaded as a shared library the first time a video is opened. Loading it lazily keeps it out of image startup time.

### 3.2 Getting libmpv frames into wgpu

This is the main technical risk, and the situation improved in 2026. libmpv's render API draws into a target the app owns. The header on master lists three backends: Direct3D 11, OpenGL and software ([render.h](https://github.com/mpv-player/mpv/blob/master/include/mpv/render.h)). Direct3D 11 arrived in 0.42.0 ([API changes](https://github.com/mpv-player/mpv/blob/master/DOCS/client-api-changes.rst)).

| OS | Path | Hardware decode | Cost and risk |
|---|---|---|---|
| Windows | Create a D3D11 device and a shared texture with a keyed mutex. libmpv renders into it. Open it in wgpu with `texture_from_shared_handle` (Vulkan) or `OpenSharedHandle` plus `texture_from_raw` (DX12) | d3d11va decodes on the same device with no copy back ([render_d3d11.h](https://github.com/mpv-player/mpv/blob/master/include/mpv/render_d3d11.h)) | Good. RGBA8, RGB10A2 and RGBA16F targets work, so HDR works. `libmpv2-sys` was last released 2025-12-29, before this API existed, so we write a small binding |
| Linux | OpenGL through EGL, render to a DMA-BUF backed texture, import with wgpu's `texture_from_dmabuf_fd` | VAAPI and NVDEC work with the OpenGL backend | Medium. DRM modifiers and synchronisation need care. NVIDIA needs testing |
| macOS | OpenGL into an IOSurface-backed texture, wrap the IOSurface as a Metal texture | The mpv manual names VideoToolbox with `--vo=libmpv` only for iOS; IINA and others use it on macOS (unverified) | Highest risk. OpenGL is deprecated and stops at 4.1. One mpv issue shows [gpu-next losing HDR peak detection on GL 4.1](https://github.com/mpv-player/mpv/issues/12993) |
| Any | Software backend: libmpv writes RGB to memory, we upload it | Copy-back modes only | Works everywhere. Good as the first milestone and as the fallback. 4K60 will be heavy |

A Vulkan render backend is open as [mpv PR #18952](https://github.com/mpv-player/mpv/pull/18952), created 2026-12-05 and last updated 2026-12-11. An earlier attempt, [#18258](https://github.com/mpv-player/mpv/pull/18258), was closed. If it merges, Linux gets a direct path, and macOS may get one through MoltenVK, though wgpu's Metal backend would still need an import step. Do not plan the release around it.

wgpu has what we need on its side ([changelog](https://github.com/gfx-rs/wgpu/blob/trunk/CHANGELOG.md)):

- v30 (2026-07-01) added `vulkan::Device::texture_from_dmabuf_fd` and an `initial_state` argument on `create_texture_from_hal`.
- v31 (2026-12-04) generalised `texture_from_shared_handle`, and added NV12 and P010 on Metal and `Texture::mark_externally_initialized`.
- `texture_external` in WGSL exists since v27. It was DX12-only then; current backend support is unverified.

These calls live in `wgpu-hal`, which breaks its API in most releases. Keep all interop code in one crate per OS and pin wgpu.

Showing the video in a separate native child window (`--wid`) would avoid interop. It would also block overlays, transitions, 360 projection and our own HDR handling, so use it only as an emergency fallback.

### 3.3 Containers, codecs and hardware

| Item | Software decode in FFmpeg | Hardware path | Notes |
|---|---|---|---|
| MP4, MOV, MKV, WebM, AVI, TS, FLV | Yes | n/a | FFmpeg demuxers. mpv has its own MKV demuxer |
| H.264, HEVC, VP9, AV1 | Yes, AV1 through dav1d | D3D11VA, VAAPI, NVDEC, VideoToolbox, Vulkan Video. Actual support depends on the GPU | Build must include dav1d |
| VVC | Yes. Native decoder since 7.0, marked experimental then | VAAPI and QSV | Rare in the wild. Comes free with libmpv |
| ProRes, ProRes RAW | Yes | VideoToolbox; Vulkan compute in recent versions | 9.0 added ProRes RAW on VideoToolbox |
| DNxHD, DNxHR, MPEG-2, MPEG-4 Part 2, VC-1, Theora, DV | Yes | Some for MPEG-2 and VC-1 | Old formats need deinterlacing, which mpv handles |
| SRT, ASS, PGS, VobSub | libmpv with libass | n/a | Rust ASS support is weak: `libass` 0.2.0 dates from 2020 and `ass-core` 0.1.2 only parses. This is a strong reason to use libmpv |

VVC, ProRes and hardware entries come from the [FFmpeg changelog](https://github.com/FFmpeg/FFmpeg/blob/master/Changelog). mpv keeps hardware decoding off by default and whitelists codecs, and warns of driver crashes with some Intel and HEVC combinations ([manual](https://mpv.io/manual/master/#options-hwdec)). Set `hwdec=auto`, add a visible toggle, and remember a failure per GPU and codec so that a bad driver is only hit once. mpv 0.42 removed Vulkan decode from its safe list ([release notes](https://github.com/mpv-player/mpv/releases/tag/v0.42.0)).

| HDR type | Support through libmpv |
|---|---|
| HDR10, HLG | Tone mapping or passthrough in libplacebo |
| HDR10+ | Dynamic metadata handled in libplacebo (unverified in detail) |
| Dolby Vision profile 5 | Converted by libplacebo ([README](https://github.com/haasn/libplacebo)) |
| Dolby Vision profile 7 with enhancement layer | New in mpv 0.42 with `gpu-next` and libplacebo 7.387 |

Output is converted HDR10 or SDR. Sending real Dolby Vision to a display needs a licence and is out of scope.

### 3.4 Shipping it

| OS | Source of libmpv | Work |
|---|---|---|
| Windows x64, ARM64 | [zhongfly/mpv-winbuild](https://github.com/zhongfly/mpv-winbuild/releases) publishes daily `mpv-dev-lgpl` archives for both. Good for development | For releases, build from pinned commits ourselves so that we can publish matching source and are not tied to a third party's daily build |
| macOS arm64, x64 | No official LGPL library build found | Build in CI with mpv's Meson scripts, fix install names, sign every dylib and notarise |
| Linux | Distro `libmpv` for packages. Bundle for AppImage and Flatpak | Distro versions vary, and Debian and Ubuntu builds are GPL (unverified). Detect the API version at runtime |

GitHub's Windows 2025 image already has CMake 3.31, LLVM 20, vcpkg and MSYS2 ([image list](https://github.com/actions/runner-images/blob/main/images/windows/Windows2025-Readme.md)). NASM and Meson have to be installed in the job. Build libmpv in a separate workflow, cache the result as a release asset, and let normal builds download it.

## 4. Audio

| Format | `symphonia` 0.6.1 status | Other path | Plan |
|---|---|---|---|
| MP3, FLAC, Vorbis, WAV/PCM | Excellent, gapless | libmpv | MVP |
| ALAC, AIFF | Great | libmpv | MVP |
| AAC-LC | Great, no gapless | libmpv | MVP |
| HE-AAC, HE-AACv2 | Not started | libmpv | MVP through libmpv |
| Opus | Not in the main crate | libmpv, [`symphonia-adapter-libopus`](https://crates.io/crates/symphonia-adapter-libopus) 0.3.0, or pure Rust [`ropus`](https://crates.io/crates/ropus) 0.14.0 and [`opus-decoder`](https://crates.io/crates/opus-decoder) 0.1.1 | MVP through libmpv |
| WavPack, APE, Musepack, WMA, AC-3, DTS | WavPack not started, others absent | libmpv | MVP through libmpv |
| DSD (DSF, DFF) | Absent | libmpv decodes to PCM; mpv 0.42 adds DoP passthrough | v1 |
| Tracker modules (MOD, XM, S3M, IT) | Absent | libopenmpt (BSD-3), security release [0.8.11 on 2026-12-20](https://lib.openmpt.org/libopenmpt/); or [`xmrsplayer`](https://crates.io/crates/xmrsplayer) 0.15.0, MIT, pure Rust | Later. The Rust bindings for libopenmpt are years old, so write a thin one |

Status words are Symphonia's own ([README](https://github.com/pdeljanov/Symphonia)). It is MPL-2.0, reports speed within 15 percent of FFmpeg, and does not enable AAC, MP3, ALAC or MP4 by default.

Play audio through libmpv so that music and video share one clock, one device path and one volume control. Use `symphonia` to compute waveforms and [`lofty`](https://crates.io/crates/lofty) 0.26.0 for tags and cover art. If loading libmpv makes the first MP3 feel slow, move common formats to `symphonia` with [`cpal`](https://crates.io/crates/cpal) 0.18.2. Measure first.

## 5. 3D

| Format | Best path | Version, last release | Licence | Build | Notes |
|---|---|---|---|---|---|
| glTF, GLB | [`gltf`](https://crates.io/crates/gltf) | 1.4.1, 2024-05-10 | MIT/Apache | Easy | Stable but quiet. Draco, meshopt and Basis textures are not in its extension list ([README](https://github.com/gltf-rs/gltf)). Add [`draco-core`](https://crates.io/crates/draco-core) 2.7.1 (pure Rust, Apache-2.0) and [`meshopt`](https://crates.io/crates/meshopt) 0.7.0. `draco-gltf` 0.13.0 is a newer all-in-one loader to watch |
| OBJ | [`tobj`](https://crates.io/crates/tobj) | 4.0.5, 2026-08-02 | MIT | Easy | |
| FBX | [`ufbx`](https://crates.io/crates/ufbx) | 0.11.8, 2026-12-13 | MIT/Unlicense | Easy, one C file | Binary and ASCII from version 3000, skinning, animation, materials. Fuzzed ([README](https://github.com/ufbx/ufbx)). `fbxcel` stopped in 2022 |
| STL | [`stl_io`](https://crates.io/crates/stl_io) | 0.11.1, 2026-12-03 | MIT | Easy | Compute smooth normals ourselves |
| PLY | [`ply-rs-bw`](https://crates.io/crates/ply-rs-bw) | 4.0.1, 2026-07-24 | MIT | Easy | Detect mesh, point cloud or splat from the property names |
| 3MF | [`threemf2`](https://crates.io/crates/threemf2) 0.6.0 or [`threemf`](https://crates.io/crates/threemf) 0.8.1 | 2026-12-16, 2026-10-20 | MIT/Apache, 0BSD | Easy | Test files from Bambu Studio and PrusaSlicer |
| USD, USDZ | [`openusd`](https://crates.io/crates/openusd) | 0.9.0, 2026-11-20 | MIT | Easy | Pure Rust with composition, tested against the AOUSD spec, API still moving ([README](https://github.com/mxpv/openusd)). Pixar's C++ library is far heavier to ship |
| COLLADA | [`dae-parser`](https://crates.io/crates/dae-parser) | 0.11.0, 2024-10-04 | MIT/Apache | Easy | Parser only; we map geometry and materials |
| .blend | [`blend`](https://crates.io/crates/blend) | 0.9.0, 2026-07-29 | MIT | Easy | Reads raw memory blocks. Modifiers, node materials and geometry nodes are not evaluated. Show the embedded preview, and offer "convert with installed Blender" |
| LAS, LAZ, COPC, E57 | [`las`](https://crates.io/crates/las) 0.11.3, [`laz`](https://crates.io/crates/laz) 0.14.0, [`copc-rs`](https://crates.io/crates/copc-rs) 0.5.0, [`e57`](https://crates.io/crates/e57) 0.11.15 | 2025 to 2026-12 | MIT, Apache | Easy | Large clouds need an octree and streaming. COPC has one built in |
| Everything else (3DS, X, LWO, BVH) | [`asset-importer`](https://crates.io/crates/asset-importer) | 0.9.0, 2026-11-15 | MIT/Apache, Assimp BSD-3 | Medium, CMake and C++ | Assimp reads [over 40 formats](https://github.com/assimp/assimp). Optional plugin, later |

### 5.1 Gaussian splats

| File | Reader | Notes |
|---|---|---|
| .ply | `ply-rs-bw` | Large files, 250 bytes or so per splat with full spherical harmonics (unverified) |
| .splat | Write our own | Fixed 32-byte records, no harmonics (unverified) |
| .spz | [`spz`](https://crates.io/crates/spz) 0.0.6, marked work in progress | The [reference library](https://github.com/nianticlabs/spz) is MIT C++, reached v3.0.0 on 2026-05-05 and now needs zstd as well as zlib. The Rust crate dates from 2025-12, so support for newer files is unverified. Files are about 10 times smaller than PLY |

[`bevy_gaussian_splatting`](https://crates.io/crates/bevy_gaussian_splatting) 9.0.1 is the most mature Rust renderer found, and it requires Bevy. We should write a wgpu pass: compute-shader radix sort, then instanced quads. That is a contained piece of work and gives the app a feature few viewers have.

### 5.2 Stereo and 360

| Content | Decode | Display |
|---|---|---|
| SBS, top-bottom photo or video | Normal decoder | Shader picks the left eye, right eye, anaglyph or interlaced view. Read layout from metadata when present, then the file name, then let the user choose. mpv 0.42 reads the stereo layout from FFmpeg side data |
| MPO | Two JPEGs in one file, indexed by the MPF segment. No crate found, so write a parser and use `zune-jpeg` | Same shader. FFmpeg 9.1 added a JPEG Multi-Picture demuxer |
| Equirectangular 360 and 180 | Normal decoder. Detect from XMP GPano for photos, spherical metadata for video, or a 2:1 shape as a hint | Sphere projection in a fragment shader with yaw, pitch and field of view |
| Apple spatial photos | `heifer` lists spatial photo support | Later |
| MV-HEVC spatial video | FFmpeg multiview support (unverified) | Later |

FFmpeg's `vf_stereo3d` filter is [GPL only](https://github.com/FFmpeg/FFmpeg/blob/master/LICENSE.md), so an LGPL build lacks it. Doing the conversion in our shader avoids the problem and allows switching without a pipeline restart. This is another reason to take frames as textures.

## 6. Colour management and HDR output

| Library | Version, last release | Licence | Assessment |
|---|---|---|---|
| [`moxcms`](https://crates.io/crates/moxcms) | 0.9.3, 2026-12-11 | BSD-3/Apache | Pure Rust with RGB, CMYK, Lab, grey and many-ink profiles ([README](https://github.com/awxkee/moxcms)). `image` already uses it for CICP. Main choice |
| [`lcms2`](https://crates.io/crates/lcms2) | 6.3.0, 2026-11-18 | MIT | C library, the usual reference. Use in tests, and for soft proofing if moxcms falls short |
| [`qcms`](https://crates.io/crates/qcms) | 0.3.0, 2024-01-09 | MIT | Firefox's library. Narrower, and the crate is not updated often |

Proposed pipeline:

1. Decode to the file's native values and keep its ICC profile or CICP tags.
2. For matrix profiles, pass curves and a 3x3 matrix to the shader. For LUT profiles, bake a 33-point 3D LUT with moxcms once and cache it by profile hash.
3. Composite in linear FP16.
4. Encode for the surface in a last pass, including tone mapping.

The CPU then never converts full-size images, and changing monitor or exposure costs one redraw.

wgpu 30 added `SurfaceConfiguration::color_space`. Support by backend, from the [v30 changelog](https://github.com/gfx-rs/wgpu/blob/trunk/CHANGELOG.md):

| Colour space | Vulkan | DX12 | Metal |
|---|---|---|---|
| Linear scRGB (`Rgba16Float`) | Driver dependent | Yes | Yes |
| HDR10 PQ | Driver dependent | Yes | Yes |
| HLG | Driver dependent | No | Yes |
| Display P3 | Driver dependent | No | Yes |

wgpu does no tone mapping or gamut mapping and `Auto` never selects HDR ([HDR guide](https://wgpu.rs/doc/src/wgpu/documentation/color/hdr_surfaces.rs.html)). `Surface::display_hdr_info` reports peak brightness and headroom.

Windows has two modes. With Advanced Color off, the system does no conversion, and the app must read the monitor's ICC profile and convert. With it on, profile queries return "no profile", Windows converts for the display, and the app should output tagged scRGB ([Microsoft](https://learn.microsoft.com/en-us/windows/win32/wcs/advanced-color-icc-profiles)). Handle both, and re-check when the window changes monitor. Doing only one of these gives wrong colour on many machines.

On macOS use an extended linear or P3 surface and let the system match it. On Linux, HDR depends on a Wayland compositor with colour management and on the driver: ship SDR first.

For gain-map photos, scale the map by the live headroom. For tone mapping, note that `zentone` is AGPL-3.0; write our own BT.2390 or similar curve in WGSL.

## 7. Licensing and patents

This section is a reading of public terms and is not legal advice.

### 7.1 Copyright licences

| Component | Licence | What it means for us |
|---|---|---|
| libmpv with `-Dgpl=false` | LGPL-2.1+ | Ship as a separate shared library. mpv notes that the switch alone "does not in itself create a LGPLv2.1+ license grant" and that a GPL FFmpeg makes the whole result GPL ([Copyright](https://github.com/mpv-player/mpv/blob/master/Copyright)). LGPL mode loses X11 output, VDPAU, JACK, DVD and CDDA, most of which do not affect a render API user |
| FFmpeg | LGPL-2.1+ unless `--enable-gpl` | Follow the [checklist](https://ffmpeg.org/legal.html): no GPL or nonfree flags, dynamic linking, publish the exact source. libx264 and libx265 are GPL and only needed for encoding |
| rawler, rawloader, LibRaw | LGPL-2.1 (LibRaw also CDDL) | Rust links these statically. An open source app can comply because users can rebuild it, but the obligation must be stated |
| libheif, libde265 | LGPL-3.0 | Dynamic library |
| `symphonia` | MPL-2.0 | File-level copyleft, no problem |
| `heic`, `zentone`, `mupdf` | AGPL-3.0 | Avoid |
| `jpegxl-rs` | GPL-3.0-or-later | Avoid |
| UnRAR | Freeware with a field-of-use limit | Optional component |

The FastMedia repository has no licence file yet. MIT/Apache-2.0 fits the stack above provided libmpv stays a separate LGPL library. GPL-3.0 would let us use GPL mpv builds from distros and other packagers with less care, but would conflict with bundling UnRAR.

### 7.2 Patents

Free software licences do not cover codec patents.

| Codec | What was found |
|---|---|
| HEVC, VVC (pool formerly run by Via LA) | First 100,000 units free for one legal entity, then $0.20 to $0.30 per unit. [Access Advance bought the pool on 2025-12-15](https://www.via-la.com/licensing/hevc) |
| HEVC (HEVC Advance pool) | A 2016 policy waives royalties for software decoding in apps downloaded after a device is sold, and says software using an existing hardware decoder owes nothing. It named players such as VLC as likely covered, and does not bind other patent owners ([Streaming Media](https://www.streamingmedia.com/Articles/News/Online-Video-News/HEVC-Advance-Makes-Some-Software-Royalty-Free-114938.aspx)). Whether the policy is still in force is unverified |
| H.264 | Via LA pool still active. Terms for free decoders and remaining patent life are unverified |
| AAC | Via LA pool. Terms unverified |
| AV1, VP9, Opus, FLAC, JPEG XL | Offered as royalty-free by their authors. Third-party claims exist for AV1 (unverified) |

VideoLAN's position is that software is not patentable under French law ([VideoLAN wiki](https://wiki.videolan.org/Frequently_Asked_Questions)). A project based elsewhere cannot assume the same.

To limit the risk:

- Keep HEVC and VVC in a component that can be left out: the libmpv library and a cargo feature for HEIC.
- Prefer the hardware decoder where there is one.
- Leave out HEVC, H.264 and AAC encoders.
- Get advice before any paid version, preinstall deal or store release.

## 8. Fast paths

| Technique | Where | Detail |
|---|---|---|
| Embedded JPEG in RAW | `rawler` `preview_image`, `thumbnail_image` | Usually close to full size (unverified per brand). Read only the needed byte range, which matters on network drives |
| EXIF thumbnail | [`kamadak-exif`](https://crates.io/crates/kamadak-exif) 0.6.2 or [`nom-exif`](https://crates.io/crates/nom-exif) 3.8.2 | About 160x120, decoded in well under a millisecond (unverified). Good for the first paint of a grid. May be stale after edits, or letterboxed |
| HEIC thumbnail item | Container parse | Small HEVC image stored next to the main one. API support per crate needs checking. libheif has it |
| JPEG reduced-size decode | `zune-jpeg` `jpeg_set_scale`, n/8 for n from 1 to 7 ([docs](https://docs.rs/zune-jpeg/latest/zune_jpeg/)) | Built from the DCT coefficients. A 24 MP photo at 2/8 still fills a 1500 px view. libjpeg-turbo [offers the same idea](https://github.com/libjpeg-turbo/libjpeg-turbo) |
| Progressive preview | `zune-jpeg` incremental mode; `jxl` | zune-jpeg renders a full-frame preview after each scan. Useful for slow drives and remote servers. No gain for local files that decode in one go |
| JPEG 2000 reduced size | `hayro-jpeg2000` `target_resolution` | Uses the wavelet levels |
| TIFF tiles, strips and pyramids | `tiff` chunk decode | Decode only visible chunks. Use overview pages when present |
| HEIC and AVIF grids | Tile-level parallel decode | Tiles are independent, so decode visible ones first |
| SIMD resize | [`fast_image_resize`](https://crates.io/crates/fast_image_resize) 6.2.0 | 4928x3279 to 852x567 RGB on one AVX2 thread: 3.5 ms bilinear, 13.3 ms Lanczos3, against 78 ms and 174 ms in `image` ([README](https://github.com/cykooz/fast_image_resize)). It works in the encoded colour space unless told otherwise |
| GPU resize | Mipmaps plus a good shader filter | For display, skip CPU resize: upload once and scale on the GPU. Keep CPU resize for thumbnails and export |

`pic-scale` 0.7.18 is an alternative to `fast_image_resize` with AVX-512 and linear or perceptual spaces built in.

Gigapixel images need a tile cache: 512 px tiles, a mip pyramid, an upload budget per frame and a memory cap. GPU textures stop at 8192 or 16384 px per side on most hardware (unverified), so any image above that must be tiled even at modest file sizes. Baseline JPEG has no random access unless it contains restart markers. For very large JPEGs, stream rows once and write tiles to a disk cache.

Suggested open sequence for one image:

1. Read the header, dimensions, orientation and colour profile. Size the view.
2. Paint the best cached or embedded preview.
3. Decode at screen resolution and swap it in.
4. Decode full resolution only on zoom, or when idle.
5. Decode the next and previous images at screen resolution on background threads, and cancel them if the user moves on.

## 9. Build difficulty summary

| Dependency | Windows | Linux | macOS | Advice |
|---|---|---|---|---|
| Pure Rust crates | Easy | Easy | Easy | Default choice |
| `ufbx` | Easy | Easy | Easy | Compiled with `cc` |
| LibRaw through `rsraw`, UnRAR | Medium | Medium | Medium | C++ compile, sources vendored. `rsraw` uses bindgen, so CI needs libclang |
| `turbojpeg` | Medium | Medium | Medium | CMake and NASM |
| dav1d | Hard | Medium | Medium | Meson and NASM. On Linux and macOS a system package works for development |
| libheif with libde265 | Hard | Medium | Medium | vcpkg on Windows, which makes CI slow without a cache |
| PDFium | Easy | Easy | Easy | Download a prebuilt library and load it at runtime |
| libmpv with FFmpeg | Prebuilt for development, hard to build | Medium | Hard | Separate workflow with cached output |

An MVP with pure Rust stills, `ufbx` and a downloaded libmpv needs no C++ dependency in the main build.

## 10. Proposed tiers

### MVP

| Group | Formats | Reason |
|---|---|---|
| Stills | JPEG, PNG, GIF, APNG, WebP, animated WebP, BMP, ICO, TIFF, TGA, PNM, QOI, SVG | Pure Rust, covers most files people own |
| Phone photos | HEIC, AVIF | A viewer that cannot open iPhone photos will be uninstalled |
| RAW | CR2, CR3, NEF, ARW, DNG, RAF, ORF, RW2 through embedded previews | Large benefit for photographers at low cost. No demosaic yet |
| Video | Everything libmpv plays, SDR output, SRT, ASS and PGS subtitles | One dependency brings the full list |
| Audio | Everything libmpv plays | Same dependency |
| 3D | glTF, GLB, OBJ, STL, PLY meshes | Easy loaders, and they prove the renderer |
| Colour | ICC to sRGB or display profile, SDR | Wrong colour cannot be patched in later without redoing the pipeline |

If the MVP must be smaller, cut 3D first, then AVIF. Build the linear FP16 compositing step from the start even though output is SDR.

### v1

| Group | Formats | Reason |
|---|---|---|
| Stills | JPEG XL, JPEG 2000, OpenEXR, Radiance HDR, DDS, KTX2, PSD composite, multipage TIFF navigation, animated AVIF and JXL | Decoders exist, but each needs UI or test work |
| RAW | Full decode with `rawler` | Needs demosaic, white balance and a tone curve to look right |
| HDR | HDR10 and HLG video, Ultra HDR and HEIC gain maps, on Windows and macOS | wgpu support is new and needs testing on real monitors |
| Archives | CBZ, CB7, CBR | Archives as folders |
| 3D | FBX with animation, 3MF, Draco and meshopt glTF, point clouds up to memory size | |
| Splats | PLY, .splat, SPZ | Rare in general viewers and a clear reason to try FastMedia |
| Immersive | 360 photos and video, SBS and top-bottom stereo, MPO | Mostly shader work once frames are textures |
| Large images | Tiled viewing of huge TIFF and JPEG | |

### Later

| Formats | Reason |
|---|---|
| USD, USDZ, COLLADA, E57, COPC streaming | Libraries are still changing or the audience is small |
| .blend beyond preview, XCF, PSB, PSD layers | High effort, partial results |
| FITS, DICOM | Need special controls |
| PDF | Good viewers exist; `hayro` makes it cheap once wanted |
| Tracker modules, DSD passthrough | Small audience |
| Assimp formats | Large C++ dependency, best as a plugin |
| HDR on Linux, spatial video | Platform support is uneven |

## 11. Open decisions

1. Project licence: MIT/Apache-2.0 or GPL-3.0. It decides which mpv builds, UnRAR and decoders are allowed.
2. Whether official builds include HEVC (video and HEIC) by default, or fetch it on request.
3. Whether macOS can launch with OpenGL-based libmpv and SDR video, or should wait for a better path. A one-week test of all three interop paths would settle this and should come before the architecture is fixed.
4. Whether to trust a pure Rust HEIC decoder that is a few months old, or accept the libheif build cost from the start.
5. Whether decoding untrusted files runs in a separate process. It protects against C library bugs and costs startup time and complexity.
6. Whether `zune-jpeg` is fast enough. Benchmark it against `turbojpeg` on x64 and ARM64 with 12, 24 and 60 MP files, at full and reduced size.

## 12. Not verified

- Uncompressed size of libmpv, and its load time.
- Any speed figure on our target machines.
- The current text of the HEVC Advance software policy.
- H.264 and AAC terms for free software.
- VideoToolbox behaviour with libmpv's OpenGL backend on current macOS.
- Whether NVIDIA drivers accept the DMA-BUF path on Linux.
- PSD colour modes, EXR compression variants and SPZ versions supported by the crates listed.
