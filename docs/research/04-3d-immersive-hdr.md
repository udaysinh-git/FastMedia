# 3D, immersive and HDR viewing

Research date: 2026-12-27. Crate versions and dates come from the crates.io API on that day. Star counts come from the GitHub API. Nothing was compiled or run. "Unverified" marks a claim that rests on general knowledge or on a source that did not settle it. "Own estimate" marks arithmetic or judgement made here.

This file covers what the viewing experience should include. File parsers and codec choices are in `02-formats-and-codecs.md`.

Priorities follow file 01: MVP is the first public release, v1 the first full release, later means after v1, skip means decline.

Cost letters are relative, because there is no code to base a schedule on:

- S: a shader change, a toggle or a panel on code that already exists.
- M: a new module with its own tests, contained in one place.
- L: a new subsystem, a new rendering technique, or work that repeats per operating system.

## 1. Main findings

1. Microsoft removed 3D Viewer from its Store at the start of July 2026. Installed copies keep working and cannot be reinstalled once removed (https://www.neowin.net/news/microsoft-removes-3d-viewer-from-the-store-ending-new-installs/). The suggested replacement is the Babylon.js Sandbox in a browser (https://winbuzzer.com/2026/02/05/microsoft-removes-3d-viewer-app-store-xcxwbn/). Windows users now lack a default way to look at a GLB or STL file, which raises the value of 3D in FastMedia.
2. A wgpu splat renderer that needs no game engine exists: `wgpu-3dgs-viewer` 0.9.0, released 2026-12-25, MIT or Apache-2.0, built for wgpu 31, reads PLY, SPZ and `.splat` through its core crate (https://github.com/LioQing/wgpu-3dgs-viewer). File 02 named the Bevy one as the most mature found and advised writing our own. Try this crate first.
3. glTF now carries splats. `KHR_gaussian_splatting` is in the ratified list of the registry (https://github.com/KhronosGroup/glTF/blob/main/extensions/README.md). A GLB file can therefore be a mesh, a splat scene or both.
4. SPZ changed format. Version 4 uses zstd streams, versions 1 to 3 are gzip (https://github.com/nianticlabs/spz). A reader needs both.
5. HDR photos cost less than expected once frames are textures. A gain map photo is an 8-bit image, a small second image and one shader formula. HDR output differs per system and needs testing on real monitors, which is the expensive part.
6. wgpu has a trap on Windows. Its docs say 1.0 in linear scRGB is SDR white (https://github.com/gfx-rs/wgpu/blob/trunk/wgpu-types/src/surface.rs). Microsoft says 1.0 is 80 nits on an HDR display, with the SDR white level usually near 200 nits, and that the app must do the scaling (https://learn.microsoft.com/en-us/windows/win32/direct3darticles/high-dynamic-range). See section 7.3.
7. On Linux, wgpu can request HDR10 where the driver offers it and reports nothing about the display's brightness (same wgpu source). FastMedia would need its own Wayland code to do HDR well there.
8. Apple spatial video needs changes below FastMedia. FFmpeg decodes both views of MV-HEVC and returns only the base view by default (https://github.com/FFmpeg/FFmpeg/blob/master/doc/decoders.texi). Through libmpv it will show as a normal 2D video.
9. A JPEG with a Multi-Picture segment may be a stereo pair or an Ultra HDR photo. Both use the same container. Check for a gain map before offering a 3D view.

## 2. What existing 3D viewers offer

| Viewer | Worth copying | Source |
|---|---|---|
| Sketchfab | Model Inspector on one key. Steps through base colour, metalness, roughness, occlusion, normal, emission and opacity. Matcap, wireframe, vertex normals, UV checker. 2D texture view beside the 3D view | https://sketchfab.com/blogs/community/inspect-models-and-textures-like-never-before/ and https://sketchfab.com/blogs/community/5-feature-easter-eggs-on-sketchfab/ |
| model-viewer | Neutral environment, exposure, soft ground shadow with intensity and softness, turntable, material variants, animation choice with 300 ms crossfade, dimensions in metres, screenshot. Default tone mapping is Khronos PBR Neutral | https://modelviewer.dev/docs/ (attribute text read from https://github.com/google/model-viewer/blob/master/packages/modelviewer.dev/data/docs.json) |
| F3D | Previous and next file, grid with automatic unit, edges, armature, scene hierarchy panel, normal glyphs, HDRI with blurred skybox, ambient occlusion, point sprites, depth view, cameras from the file, screenshots with a transparent background | https://github.com/f3d-app/f3d/blob/master/doc/user/03-OPTIONS.md and https://github.com/f3d-app/f3d/blob/master/doc/user/04-INTERACTIONS.md |
| Blender viewport | Solid mode with studio lights or matcaps, custom matcaps, cavity shading, X-ray, HDRI preview mode | https://docs.blender.org/manual/en/5.2/editors/3dview/display/shading.html (read through search extracts) |
| MeshLab | Point to point measuring, slicing with export of the section, mapping of scalar values to colour | https://en.wikipedia.org/wiki/MeshLab and https://vcg-legacy.isti.cnr.it/Publications/2008/CCCDGR08/MeshLabEGIT.final.pdf (read through search extracts) |
| three.js editor | Shading menu with realistic, solid, normals and wireframe, and a camera list. Imports 3DS, 3DM, 3MF, AMF, DAE, FBX, GLB, KMZ, LDraw, OBJ, PCD, PLY, STL, USD, VOX, VRML and XYZ | https://github.com/mrdoob/three.js/tree/dev/editor/js |
| Babylon Sandbox | Drag and drop with a full inspector. Lists glTF, STL, OBJ and Babylon importers | https://babylonjs.com/specifications/ |
| macOS Preview | Free rotation, exact rotation and size values, export. Limited functions for SceneKit and COLLADA files | https://support.apple.com/guide/preview/prvw9zyuz8m/mac |
| Windows 3D Viewer | Built-in animations, lighting themes and shading modes (unverified, from memory) | |

Apple's controls for animated models in macOS Quick Look were not found. One report says the Babylon Sandbox cannot open STL (https://dev.to/josh_green_dev/microsoft-3d-viewer-dies-july-1-the-stl-gap-nobody-is-talking-about-2580), while Babylon's own page lists an STL importer. Neither was tested.

F3D is the closest match in spirit. It lacks a grid browser, remote places and image quality tools, and it already does 3D thumbnails. FastMedia's advantage would be the shared window and keys.

## 3. 3D model features

### 3.1 Materials and light

| Feature | Priority | Reason | Main cost |
|---|---|---|---|
| Metallic roughness PBR, with base, normal, occlusion and emissive maps | MVP | Every GLB file expects it | M. Tangent generation with `mikktspace` 0.3.0 when the file has none, and correct sRGB handling |
| Image based light with a neutral studio environment | MVP | A metal model is black without it | M. Prefilter four 256 px cube maps at build time and ship them |
| Tone mapping: Khronos PBR Neutral | MVP | Base colours stay true. ACES and AgX lose saturation, which model-viewer reports as the common complaint (https://modelviewer.dev/examples/tone-mapping) | S. The formula is published (https://github.com/KhronosGroup/ToneMapping/tree/main/PBR_Neutral) |
| Exposure keys | MVP | Many exports are too dark | S |
| Alpha blend, mask and double-sided | MVP | Leaves, glass and hair look broken otherwise | S for sorting per object. Order-independent transparency is M and can wait |
| Vertex colours | MVP | Scans and voxel exports rely on them | S |
| `KHR_texture_transform`, `KHR_materials_unlit`, `KHR_materials_emissive_strength`, `KHR_mesh_quantization` | MVP | Common in real files, small shader work | S each |
| Lights stored in the file (`KHR_lights_punctual`) | v1 | Blender exports carry them | S. Keep them off when an environment is on, with a toggle (own judgement) |
| Clearcoat, sheen, specular, IOR, iridescence, anisotropy | v1 | Used by product models | M in total. Extra shader variants raise start time, so compile on demand |
| Transmission, volume and dispersion | v1 for transmission, later for the rest | Glass bottles are a frequent demo file | M. Needs a copy of the scene behind the glass with a mip chain |
| Material variants | v1 | One menu, ratified extension | S |
| Load a custom `.hdr` or `.exr` as environment | v1 | F3D users drop files for this, and the image decoders exist | M. Prefilter at run time in compute |
| Show environment as background, plain or blurred | v1 | Expected with custom environments | S |
| AgX, ACES and none as choices | v1 | Artists compare against their tool | S |
| Subsurface scattering, path tracing, Gaussian blur effects | Skip | Renderer territory. F3D does path tracing through OSPRay | L |

PBR Neutral outputs only the SDR range in Rec. 709. On an HDR display, 3D content should stay at SDR white in v1. An HDR version of the operator can come later.

### 3.2 Ground, shadow and grid

| Feature | Priority | Reason | Main cost |
|---|---|---|---|
| Soft contact shadow on a ground plane | v1 | Models look like they float without it | S to M. Render depth from below, blur it, cache it until the model moves |
| Grid with unit label | MVP | Already in the UI spec, gives scale | S |
| Axis triad in a corner | v1 | Helps with files that load on their side | S |
| Self shadowing from one light | v1 | Shape reads better for STL parts | M. One shadow map with bias tuning |
| Screen-space ambient occlusion | v1 | Large help for untextured CAD and STL | M |
| Baked shadow plane detection | Later | model-viewer hides these planes from framing | S |

### 3.3 Inspection modes

The UI spec has Material, Clay, Normals and UV checker, plus a wireframe overlay. Keep those and add the rows below.

| Feature | Priority | Reason | Main cost |
|---|---|---|---|
| Clay, normals, UV checker, wireframe overlay | MVP | Spec already, cheap, and shows most export faults | S. wgpu's line polygon mode is a native-only feature and lines are 1 px. Barycentric lines in the shader look better and need unshared vertices or a storage buffer read |
| Matcap, 4 built in | v1 | Standard in Sketchfab and Blender. Reads shape without lighting setup | S |
| Single channel view: base colour, roughness, metalness, normal, occlusion, emissive, opacity | v1 | Sketchfab's most useful idea, a few lines in the same shader | S |
| Face orientation (front one colour, back another) | v1 | Flipped faces are the most common STL and FBX fault (unverified frequency) | S |
| Vertex and face normal lines | Later | F3D has it. Few viewers need it | S |
| UV layout in a 2D pane, over the texture | v1 | Reuses the image canvas | M |
| Texture list, each opened in the image viewer | v1 | Unusual in a desktop viewer, and the image viewer is already there | S |
| Texel density heat map, overdraw view | Later | Game artists only | S |
| X-ray | Later | Blender users know it | S |
| Colour by scalar field | Later | MeshLab and F3D serve this | M |

### 3.4 Animation

| Feature | Priority | Reason | Main cost |
|---|---|---|---|
| Node and skeletal animation, clip menu, timeline, speed | MVP if 3D ships there | Animated characters are a main use of GLB | M. Skin in a compute pass or the vertex shader. Bounding boxes must follow the pose for framing |
| Morph targets | MVP | Faces look frozen without them | S after skinning, with a storage buffer for targets |
| FBX animation through `ufbx` | v1 | Mixamo and game files | S. ufbx evaluates curves |
| `KHR_animation_pointer` (animated materials) | Later | Ratified and rare | S |
| Show skeleton | v1 | F3D offers it, helps with broken rigs | S |
| Vertex cache formats such as Alembic | Later | Film pipelines, large files, C++ library | L |
| Crossfade between clips | Later | A nicety | S |

An animated model redraws on every display frame. Everything else in the 3D view should draw on demand, as the UI spec says.

### 3.5 Scene, measuring and cutting

| Feature | Priority | Reason | Main cost |
|---|---|---|---|
| Bounds in file units, vertex, triangle, mesh, material and texture counts | MVP | First question for a 3D print or game asset | S |
| Draw calls, texture memory and frame time | v1 | Developers want it. The info panel exists | S |
| Unit choice when the file has none | v1 | STL and OBJ store no unit, so a label in mm would be a guess. 3MF stores one (unverified in detail) and model-viewer treats glTF as metres | S. Store the choice per extension |
| Cameras stored in the file, listed in a menu | v1 | Authors frame their own views | S |
| Scene tree with hide, isolate and focus | v1 | Needed to look inside an assembly | M. Virtual tree, picking, selection outline |
| Click a part to see its name and material | v1 | Pairs with the tree | S. Picking through an ID target or a ray test against a triangle tree |
| Point to point distance | v1 | F3D users ask for measuring (file 01). 3D print users need it | M. Snap to vertex and edge, labels, unit conversion |
| Angle, radius, face area, wall thickness | Later | CAD territory | M |
| Section plane, one axis with a slider | v1 | See inside a print or a building | S for clipping, M with filled caps. Caps need a stencil pass and a closed mesh |
| Volume and watertight check for STL | Later | Slicers do it. Volume is one sum over triangles | S |
| Exploded view | Later | Works only on files with separate parts, and automatic directions are often poor | S for a radial version |
| Editing, export, repair, simplify | Skip | File 01 rules out editors | L |

### 3.6 Capture and thumbnails

| Feature | Priority | Reason | Main cost |
|---|---|---|---|
| Thumbnails of 3D files in the grid | MVP if 3D ships there | A sheet of identical icons is useless for a print library | M. Off-screen render, one worker, disk cache |
| Save or copy the view as PNG, transparent option | v1 | F3D has both. Same command as the video frame | S |
| Turntable, on a key | v1 | Expected for presentation. Off by default, since it uses GPU time | S |
| Turntable export to video or GIF | Later | Needs an encoder | M |
| Higher resolution capture, up to 8192 px | Later | Tiles or one large target | S |
| Reload when the file changes, keeping the camera | v1 | Artists keep the viewer open while exporting | S. The folder watcher exists |

Rules for thumbnails (own proposal):

- Prefer an image already in the file: 3MF often holds a PNG, .blend and some USDZ files hold a preview (unverified for USDZ).
- Render at 512 px with the same framing and neutral light as the viewer, at half resolution textures.
- Skip files over 200 MB on disk or 20 million triangles until the user opens them. After that, store the frame that was shown.
- Never render more than one model at a time, and pause while a video plays or a model is open.
- For remote files, use an embedded preview only.

### 3.7 Large models and textures

wgpu's default limits are 8192 px per texture side, 256 MiB per buffer and 128 MiB per storage binding (https://github.com/gfx-rs/wgpu/blob/trunk/wgpu-types/src/limits.rs). Ask the adapter for its real limits at start, or large scans will fail validation.

Arithmetic for one 4096 x 4096 texture with mips: about 85 MiB as RGBA8 and 21 MiB as BC7. A model with 20 such textures needs 1.7 GiB uncompressed (own estimate).

| Feature | Priority | Reason | Main cost |
|---|---|---|---|
| Texture size cap by GPU memory, with a notice and "Load full size" | MVP | Prevents the worst crash. Start at 4096 px and halve until the scene fits half of free memory (own proposal) | S |
| Missing textures: neutral grey, a notice and a list of names | MVP | In the UI spec. A magenta marker is useful as a setting | S |
| Look for missing textures next to the file and in `textures`, ignoring case | MVP | FBX and OBJ files often store paths from the author's disk | S |
| Progressive load: geometry first in clay, then textures | v1 | First pixels fast, and it suits remote files | M |
| Indexing, vertex cache order and 32-byte vertices through `meshopt` 0.7.0 | v1 | STL stores every vertex three or more times | S. Run in the background after first paint |
| Frustum culling, instancing (`EXT_mesh_gpu_instancing`) | v1 | CAD exports have thousands of small parts | M |
| Split meshes above the buffer limit | v1 | Scans over about 8 million vertices at 32 bytes pass 256 MiB | S |
| Simplified proxy while orbiting | Later | Keeps a 50 million triangle scan usable on a laptop GPU | M. `meshopt` has simplification |
| Meshlets with culling | Later | wgpu 30 completed mesh shaders on Metal and DX12 (https://github.com/gfx-rs/wgpu/blob/trunk/CHANGELOG.md) | L |
| Continuous level of detail in the style of Nanite | Skip until users bring such files | Bevy's docs say its version needs preprocessing, uses much more memory and is slower on simple scenes (https://docs.rs/bevy_pbr/latest/src/bevy_pbr/meshlet/mod.rs.html). A viewer opens a file once | L |
| 3D Tiles streaming | Skip | Geographic data, a different product | L |

### 3.8 glTF compression

| Item | Priority | Route | Cost |
|---|---|---|---|
| Draco | v1 | `draco-core` 2.7.1, pure Rust, Apache-2.0, active (https://github.com/Filyus/draco-rust) | M. The `gltf` crate leaves the extension to us |
| `EXT_meshopt_compression` | v1 | `meshopt` 0.7.0, small C++ build | S |
| KTX2 with Basis | v1 | `basisu_c_sys` 0.9.1 (2026-09-21) is newer than `basis-universal` 0.3.1 (2023-11-02) named in file 02 (https://github.com/beicause/basisu_c_sys) | M. C++ build. Transcode to BC7 on desktop GPUs and ASTC on Apple Silicon |
| WebP textures | MVP | The image decoder exists | S |

`draco-gltf` 0.13.0 loads whole glTF scenes, including Draco, and updates often. `gltf` 1.4.1 dates from 2024-05-10. Compare them before writing extension code on the older crate. A file that lists an unsupported entry under `extensionsRequired` should name it in the error message.

## 4. Point clouds and Gaussian splats

### 4.1 Point clouds

| Feature | Priority | Reason | Main cost |
|---|---|---|---|
| PLY points with colour, drawn as round sprites | v1 | Same file extension as meshes, so users will open them | S |
| Point size: fixed pixels or real size, on two keys | v1 | F3D has both | S |
| Eye-dome lighting | v1 | Gives depth to clouds without normals. Known from CloudCompare and Potree (unverified) | S. A screen-space pass |
| LAS, LAZ, E57, PCD | v1 for LAS and LAZ, later for the rest | Drone and survey users. Crates are listed in file 02, `pcd-rs` 0.13.0 exists for PCD | M. 64-bit coordinates must be shifted to a local origin first |
| Colour by height, intensity and class | v1 with LAS | Survey files often have no RGB | S |
| Random thinning to a point budget | v1 | Opens any size at reduced density | S |
| Octree streaming, COPC over HTTP ranges | Later | Billion-point files | L. COPC already contains the tree, so start there |

At 16 bytes per point, 100 million points need 1.5 GiB of GPU memory (own estimate). Set the default budget near 20 million points.

### 4.2 Splat file types

| File | What it is | Priority | Route |
|---|---|---|---|
| `.ply` | Uncompressed training output. 62 floats per splat, 248 bytes, with full harmonics (own arithmetic from the usual property list) | v1 | `wgpu-3dgs-viewer` or `ply-rs-bw` |
| `.compressed.ply` | PlayCanvas packing inside PLY, detected by its properties | v1 | Own reader, S |
| `.splat` | Fixed records without harmonics | v1 | `wgpu-3dgs-core`, or our own reader, S |
| `.spz` | About 10 times smaller than PLY. Version 4 is zstd, 1 to 3 gzip. Right, up, back axes by default (https://github.com/nianticlabs/spz) | v1 | `wgpu-3dgs-core` 0.9.0 lists versions 1 to 4 as supported (https://github.com/LioQing/wgpu-3dgs-core/blob/master/src/source_format/spz.rs). The `spz` crate 0.0.6 dates from 2025-12-23 |
| `.sog` | Zip or folder with `meta.json` and lossless WebP images, 15 to 20 times smaller than PLY. The current specification is version 3, and version 2 is documented apart (https://developer.playcanvas.com/user-manual/gaussian-splatting/formats/sog/) | v1 | Own reader, M. The zip and WebP decoders exist |
| GLB with `KHR_gaussian_splatting` | Ratified. The base extension has no compression, and an SPZ based one is a draft (https://digitalproduction.com/2026/02/04/gltf-learns-to-splat-without-losing-the-plot.md) | v1 | In our glTF loader, S to M |
| `.ksplat` | Format of one three.js viewer, which has seen no push since 2025-10-19 (https://github.com/mkkellogg/GaussianSplats3D) | Later | Own reader, M |
| Streamed SOG, `.rad`, LCC | Level of detail sets for very large scenes | Later | L |

SplatTransform (MIT) reads all of these except `.rad` and is the best reference for a reader (https://github.com/playcanvas/splat-transform). It also lists the header comments that mark antialiased and 2DGS training, which change how splats must be drawn.

### 4.3 Renderers to study

| Project | State | Use |
|---|---|---|
| `wgpu-3dgs-viewer` | 0.9.0, 2026-12-25, wgpu 31 | Candidate dependency. Culling, radix sort, indirect draw, compressed buffers, several models, splat, ellipse and point modes. It follows wgpu releases closely, which ties our upgrades to its schedule |
| web-splat | 316 stars, Apache-2.0, pushed 2026-10-23 | Port of the Fuchsia radix sort to wgpu. Claims over 200 fps on an RTX 3090 and about 130 fps on a Radeon R9 380 at 1200 x 799 (https://github.com/KeKsBoTer/web-splat, self-reported) |
| Brush | 5,614 stars, Apache-2.0 | Training plus viewer in Rust. Plays zipped splat sequences (https://github.com/ArthurBrussee/brush). Too large to embed |
| Spark | 4,207 stars, MIT | Mixes splats and meshes. Builds level of detail in 1 to 3 seconds per million splats, up to about 30 million (https://sparkjs.dev/docs/lod-getting-started/) |
| SuperSplat | 10,895 stars, MIT | Editor. Reference for how users expect to orient and crop (https://github.com/playcanvas/supersplat) |
| gsplat.js, GaussianSplats3D | MIT | Sort on the CPU. The second documents artifacts when the camera moves fast, for that reason |

### 4.4 Sorting and memory

Splats blend back to front, so order must change with the camera. The glTF extension defines sorting by distance from splat to camera and suggests a radix sort (https://github.com/KhronosGroup/glTF/tree/main/extensions/2.0/Khronos/KHR_gaussian_splatting).

- Sort on the GPU with a radix sort in compute, each time the camera moves. Skip it when the view is still.
- Keep a CPU sort for adapters where the compute path fails. Software adapters are the likely case.
- Blend in the colour space the file states. Most training blends in display-encoded values, so blending in the app's linear FP16 target gives wrong edges. Draw splats to their own 8-bit or FP16 target in that space, then convert.
- Meshes and splats in one scene need the mesh depth first, then splats tested against it.

GPU memory per splat with third order harmonics, own estimate: about 120 bytes with half floats, about 40 bytes with 8-bit harmonics. Add 16 bytes for sort keys and indices.

| Splats | PLY on disk | GPU, half float | GPU, 8-bit harmonics |
|---|---|---|---|
| 1 million | 248 MB | 136 MB | 56 MB |
| 6 million | 1.5 GB | 0.8 GB | 0.34 GB |
| 20 million | 5 GB | 2.7 GB | 1.1 GB |

GaussianSplats3D stops at about 16 million splats without harmonics, 11 million with first order and 8 million with second order, because of how it packs textures. Default to 8-bit harmonics, drop the harmonics when memory is short, and say so in a notice.

### 4.5 Splat viewing features

| Feature | Priority | Reason | Main cost |
|---|---|---|---|
| Orbit, pan, dolly, focus on double click | v1 | Same controls as models. Picking uses the splat with most opacity along the ray | S |
| Fly mode, WASD plus mouse look | v1 | Captured rooms are viewed from inside, where orbiting fails | S. The UI spec leaves out walk mode. This is a reason to add it for splats and point clouds only |
| Flip up axis, remembered per file | v1 | PLY files from training usually load upside down | S |
| Point and ellipse display | Later | Comes with the crate, useful for makers | S |
| Harmonics on or off, splat count | v1 | Speed control and information | S |
| Crop box, floater removal, editing | Skip | SuperSplat does this | L |
| Animated splats | Later | Few files, no common format | L |

## 5. CAD and other 3D formats

| Format | Verdict | Rust route | Cost and risk |
|---|---|---|---|
| STEP | Later, optional component | Parsing: `step-io` 0.4.0 (MIT or Apache-2.0, 2026-11-26) reads faces, edges, assemblies and units, and calls itself experimental (https://github.com/elgar328/step-io). It gives exact surfaces, so we must still turn them into triangles. Full route: OpenCASCADE through `occt-sys` 7.8.1 or `cadrum` 0.9.3 (https://github.com/lzpel/cadrum) | L. OpenCASCADE is a large C++ build under LGPL 2.1 with an exception. Ship it as a download that runs in its own process |
| IGES | Later, only with OpenCASCADE | No crate named `iges` exists. A wider search was not made | S once OpenCASCADE is there |
| USD, USDZ | Later, first in line | `openusd` 0.9.0 with `openusd-schemas` for geometry, shading and skeletons (https://github.com/mxpv/openusd). API still changing | M for USDZ from Apple tools, L for studio scenes |
| .blend | Later: embedded preview, plus "convert with installed Blender" | Preview needs a small reader. `blend` 0.9.0 reads raw structures and is maintained without active development | S for the preview. Skip native geometry, because modifiers and node materials would be missing and the result would mislead |
| COLLADA | Later | `dae-parser` 0.11.0, last release 2024-10-04 | M. Old format, still found on model sites |
| VRM | v1 as plain glTF, avatar features later | A VRM file is a GLB. VRM 1.0 adds toon materials, spring bones and expressions (https://github.com/vrm-c/vrm-specification/tree/master/specification/VRMC_vrm-1.0). Only a Bevy plugin was found | S to open. M for toon shading |
| MagicaVoxel `.vox` | Later | `dot_vox` 5.2.0, MIT | S. Make faces with a greedy mesher |
| Minecraft schematics, other voxels | Skip | Needs game assets | M |
| 3DS, LWO, X, 3DM, Alembic | Later, through a plugin | `asset-importer` (Assimp) for the first three | M |
| VRML, X3D, AMF, KMZ | Skip | Few files in use (unverified) | M |
| IFC buildings | Skip | A viewer needs its data tree and heavy geometry work | L |
| G-code | Later | 3D print users keep these beside STL files. Lines per layer with a slider | M. No crate was checked |

STEP is the most likely request, because F3D and EyeCanSee both open it. Put it behind the same plugin boundary as Assimp so that the base download stays small.

## 6. Stereo and immersive media

### 6.1 One model for all layouts

Describe every frame with two independent values and let one shader handle all cases:

- Packing: mono, side by side, top and bottom, right eye first, half or full width, two separate images.
- Projection: flat, equirectangular with crop bounds, half equirectangular (180), cube map in 3 x 2, 6 x 1 or equi-angular layout, fisheye, mesh.

FFmpeg uses the same split. Its spherical types are equirectangular, cube map, tile, half equirectangular, rectilinear, fisheye and parametric immersive (https://github.com/FFmpeg/FFmpeg/blob/master/libavutil/spherical.h).

### 6.2 Detection

Read in this order and stop at the first match. The first five are facts from the file and may switch the view on their own. The last two only produce the notice in the UI spec.

| Order | Signal | Details |
|---|---|---|
| 1 | MP4 `sv3d` and `st3d` boxes | `st3d`: 0 mono, 1 top-bottom, 2 left-right, 3 custom, 4 right-left. `equi` holds crop bounds as 0.32 fixed point. `prhd` holds the starting pose (https://github.com/google/spatial-media/blob/master/docs/spherical-video-v2-rfc.md) |
| 2 | Matroska `Projection` and `StereoMode` | Numbers differ from MP4: `StereoMode` 1 is left-right and 3 is top-bottom (same document). Map them through one table with tests |
| 3 | Apple `vexu` box | Holds eye views, projection, camera baseline and disparity adjustment. FFmpeg parses it, including the `eyes`, `cams` and `cmfy` children (https://github.com/FFmpeg/FFmpeg/blob/master/libavformat/mov.c) |
| 4 | GPano XMP in photos | `ProjectionType` plus cropped area and full panorama sizes. A partial panorama gives its place in the full sphere (https://developers.google.com/streetview/spherical-metadata) |
| 5 | GImage XMP, MPO, JPS, HEIC stereo group | See 6.3 |
| 6 | File name parts `_360`, `_180`, `_sbs`, `_tb`, `_LR`, `_OU` | Hint only |
| 7 | Exact 2:1 shape above 4000 px wide | Hint only. Many normal banners are 2:1 |

libmpv does not hand over projection data as a property (unverified). Read the boxes with a small parser of our own before playback. `re_mp4` 0.6.0 (MIT, 2026-11-27) is a base. The crop bounds are needed even when mpv knows the stereo layout.

Remember a manual choice per file, and offer "use for this folder".

### 6.3 Formats

| Content | Priority | Reason | Main cost |
|---|---|---|---|
| Equirectangular 360 photo | v1 | Phones, drones and 360 cameras. One fragment shader | S. Images above the GPU limit need tiles |
| Equirectangular 360 video | v1 | Same shader on the video texture | S once frames are textures. 7680 x 3840 fits the 8192 limit |
| 180 photo and video, side by side | v1 | Main VR camera format | S |
| Partial panorama from a phone | v1 | GPano crop values place it. Show flat by default when it covers under 180 degrees | S |
| Cube map, 6 faces or 3 x 2 | v1 | Game and render output | S |
| Equi-angular cube map | Later | Downloads from video sites (unverified) | S |
| Fisheye and dual fisheye | Later | Raw camera files. Needs lens values and stitching for a good result | M, stitching L |
| Side by side and top-bottom, flat | v1 | Common for films and photos | S |
| MPO | v1 | 3D cameras. FFmpeg 9.1 added a demuxer (https://github.com/FFmpeg/FFmpeg/blob/master/Changelog), and our own parser is small | S. See the Ultra HDR warning in section 1 |
| JPS and stereo PNG | v1 | Same as side by side with a different extension | S |
| VR180 and Cardboard photos | v1 | The left eye is the normal image. The right eye is base64 data in extended XMP, sometimes with audio (https://developers.google.com/vr/reference/cardboard-camera-vr-photo-format.md) | S to M. Extended XMP spans segments |
| Apple spatial photo | v1 if the HEIC crate gives both images, else later | iPhone files. A HEIC with a stereo pair group (https://developer.apple.com/documentation/imageio/writing-spatial-photos.md) | S after decode. `heifer` lists support, unverified |
| Apple spatial video | Plays in 2D from the MVP, both eyes later | Needs both views from libmpv. A search of mpv's FFmpeg decoder file found no view handling | L: an mpv patch, or a second decode path through FFmpeg. One tester found iPhone files not fully conformant (https://ffmpeg.org/pipermail/ffmpeg-devel/2024-September/333465.html, as summarised by search) |
| Apple Immersive Video | Skip | Parametric projection and a dedicated camera | L |
| Depth photos with parallax | Later | HEIC portrait depth is present in many iPhone photos | M |

`stereo-img` is a good test reference. It lists 180, side by side, interlaced, JPS, stereo PNG, MPO, HEIC, depth photos and Leia files, with a table of cameras tested (https://github.com/steren/stereo-img).

### 6.4 Output and controls

| Feature | Priority | Reason | Main cost |
|---|---|---|---|
| Left eye, right eye, swap | v1 | The usual wish is to see the file as one normal picture | S |
| Anaglyph, red-cyan with reduced ghosting | v1 | Cheap glasses, one matrix per eye | S. Offer Dubois matrices (unverified source) and plain grey |
| Side by side for free viewing, cross-eyed or parallel | v1 | No equipment needed, stereo photographers use it | S |
| Flicker between eyes | v1 | Shows depth without glasses, like a wiggle GIF | S. Off under reduced motion |
| Interlaced rows, checkerboard | Later | Old 3D monitors. Needs exact pixel placement in full screen | S |
| Horizontal shift between eyes | v1 | Fixes uncomfortable depth | S |
| Drag to look, wheel for field of view, compass, recentre | v1 | In the UI spec | S |
| Roll correction and pose from metadata | v1 | Drone photos can be tilted | S |
| Little planet view | v1 | Popular, and it is only a different projection | S |
| Hotspots and virtual tours | Skip | Separate product | L |
| Export the current 360 view as a flat image | v1 | Same command as save frame | S |
| 360 thumbnails: show a flat crop from the middle | Later | Easier to recognise than a warped strip | S |

Sampling: a 90 degree view of a 7680 px panorama uses only 1920 source pixels across, so a 4K window shows a soft picture. This is a limit of the file. Use bicubic sampling, build mips to stop shimmer near the poles, and wrap horizontally at the seam. Choose mip levels by hand at the seam, or a thin line appears.

### 6.5 Headset output through OpenXR

Recommendation: later, as an optional component, after 360 and stereo work on a flat screen.

- `openxr` 0.23.0 (2026-12-06, MIT or Apache-2.0) is active and well used.
- wgpu has the needed entry points: `Instance::from_raw`, `device_from_raw` and `texture_from_raw` in its Vulkan backend, and `Adapter::create_device_from_hal` (https://github.com/gfx-rs/wgpu/tree/trunk/wgpu-hal/src/vulkan). It also has multiview on Vulkan, DX12 and Metal (https://github.com/gfx-rs/wgpu/blob/trunk/CHANGELOG.md).
- The known example of joining the two is Vulkan only and has not been updated since November 2022 (https://github.com/philpax/wgpu-openxr-example).
- OpenXR decides which Vulkan device and extensions to use, so the headset session must exist before the device does. FastMedia's main device may be DX12 on Windows. A second device, or a second process that opens the same file, avoids touching the main window's start-up.
- The audience is small. In November 2026 about 1.58 percent of Steam users had a headset in use (https://vr.org/articles/steam-frame-november-survey-8-76-percent-vr-share-falls-1-58-2026).
- macOS has no usable OpenXR runtime for this (unverified).

Cost: L. It needs headset input, a menu inside the headset, 72 to 120 Hz pacing, and test hardware. The first useful version would be 180 and 360 video plus stereo photos with play, pause, seek and next.

To keep the door open, give every projection shader a view matrix and an eye index as inputs, and avoid assuming one camera per window.

## 7. HDR and wide colour

### 7.1 Input types

| Input | Meaning of the numbers | Priority | Handling |
|---|---|---|---|
| Ultra HDR JPEG | SDR picture plus gain map | v1 | Marked by `hdrgm:Version` in XMP. Prefer ISO 21496-1 metadata when both exist (https://developer.android.com/media/platform/hdr-image-format) |
| ISO 21496-1 gain maps in HEIC, AVIF, JPEG XL | Same idea, and the base may be the HDR image | v1 | Same shader, with the weight reversed when the base is HDR |
| Apple gain map in older HEIC | Same idea, different formula and tags | v1 | Read from auxiliary image and maker note. Details unverified. tev supports it and can serve as reference |
| HEIC, AVIF, PNG and JPEG XL in PQ | Absolute nits | v1 | Apply the PQ curve in the shader. Place reference white at 203 nits, the BT.2408 value (unverified here) |
| The same in HLG | Relative to display peak | v1 | Apply the HLG system curve for the target peak |
| OpenEXR, Radiance HDR | Scene light, no fixed white | v1 | 1.0 is SDR white, plus exposure. Read chromaticities from the header |
| JPEG XR | Windows HDR screenshots, scRGB | Later | No Rust decoder was checked. Game players have many of these files (unverified) |
| RAW | Scene light | Later | After full RAW decode |
| HDR10, HLG and Dolby Vision video | | v1 | libmpv maps it. See 7.5 |

Gain map formula from the Android page, per channel in linear light:

```
weight = clamp((log2(display_boost) - capacity_min) / (capacity_max - capacity_min), 0, 1)
log_boost = mix(gain_min, gain_max, pow(map, 1 / gamma))
hdr = (sdr + offset_sdr) * exp2(log_boost * weight) - offset_hdr
```

`display_boost` is HDR peak divided by SDR white. On an SDR screen it is 1, the weight is 0 and the SDR picture appears unchanged. That makes gain map photos correct on SDR displays with no tone mapping at all.

Memory: a 24 MP photo takes 96 MB as RGBA8 and 192 MB as RGBA16F. Keeping the SDR picture and a quarter size map (1.5 MB) as separate textures and joining them in the shader avoids the larger form (own arithmetic). Store PQ sources as 10-bit `Rgb10a2Unorm`, also 96 MB.

### 7.2 Showing HDR on an SDR screen

| Feature | Priority | Reason | Main cost |
|---|---|---|---|
| Automatic tone mapping for PQ, HLG and EXR | v1 | Dark or washed out HDR pictures are a repeated complaint (file 01) | M |
| Use the SDR rendition from a gain map | v1 | Made by the camera, better than any curve | S |
| Exposure slider in stops with a reset, keys `E` style steps of 0.5 | v1 | tev uses 0.5 stop steps. Needed for EXR | S |
| Choice of curve: Automatic, Clip, Reinhard, ACES, AgX | Automatic and Clip v1, the rest later | Most people should never see the menu | S |
| Local tone mapping | Skip | Editor feature and easy to do badly | L |

Automatic curve: a BT.2390 style roll-off on the brightest channel or on luminance, with the peak measured from the image. Microsoft's sample takes the 99.99th percentile of a histogram, computed at half size, in place of the single brightest pixel (https://learn.microsoft.com/en-us/windows/win32/direct3darticles/high-dynamic-range). Do the same in one compute pass and cache the number with the thumbnail.

Convert wide gamut to the display gamut after the curve. Desaturate toward luminance to avoid hue shifts from clipping.

3D uses PBR Neutral, photos and video use the roll-off. Keep them as separate functions, because PBR Neutral assumes Rec. 709 input.

### 7.3 HDR output per system

wgpu 30 and later take an explicit colour space, and `Auto` never picks HDR (https://wgpu.rs/doc/src/wgpu/documentation/color/hdr_surfaces.rs.html). wgpu does no tone mapping and writes no HDR metadata.

| System | Surface | Display data | Notes | Priority |
|---|---|---|---|---|
| Windows | `Rgba16Float` with `ExtendedSrgbLinear`, DX12 | Peak, full-frame peak, minimum and SDR white in nits, through DXGI | Microsoft recommends FP16 scRGB for general apps. HDR10 saves memory and requires an opaque full HDR path | v1 |
| macOS | `Rgba16Float` with `ExtendedSrgbLinear` or `ExtendedDisplayP3`, Metal | Current, potential and reference headroom. No nits | 1.0 is SDR white. Headroom changes with brightness and battery. It reads 1.0 until some window asks for EDR (https://developer.apple.com/documentation/appkit/nsscreen/maximumextendeddynamicrangecolorcomponentvalue) | v1 |
| Linux, Wayland | `Bt2100Pq` or scRGB where the Vulkan driver lists it | None from wgpu | See below | Later |
| Linux, X11 | SDR | None | No HDR path known (unverified) | Skip |

Windows scaling, own reading of both documents: on a display in HDR mode, multiply linear values where 1.0 means SDR white by `sdr_white_nits / 80` before writing scRGB. On an SDR display with Advanced Color, 1.0 already means display white, so do not scale. Without this step photos and interface look dim beside other windows. DXGI cannot tell a plain SDR display from an SDR display with Advanced Color, so that check needs the Windows App SDK or another Windows call. Test this first on real hardware.

Linux status:

- The Wayland colour management protocol was released in wayland-protocols 1.41 (https://phoronix.com/news/Wayland-Protocols-1.41). Mutter merged it for GNOME 48 (https://www.phoronix.com/news/GNOME-wp_color_management_v1). wlroots 0.20 and Sway 1.12 have it (https://www.phoronix.com/news/wlroots-0.20-Sway-1.12-rc1, https://phoronix.com/news/sway-1.12-released). KWin supports HDR. Its exact protocol version was found only in an unofficial blog.
- Forum posts say Mesa 25.1 exposes the HDR colour spaces without an extra layer, and that NVIDIA's 595 driver works for some users with washed-out colours for others (https://forums.developer.nvidia.com/t/595-release-feedback-discussion/362561). No release note was found for either.
- mpv's newest release notes say it now sets colour through the Wayland protocol and no longer through Vulkan (https://github.com/mpv-player/mpv/blob/master/RELEASE_NOTES). FastMedia can do likewise: `SurfaceColorSpace::PassThrough` in wgpu 31 exists for this, and the protocol also reports the display's brightness (unverified in detail).

Cost: Windows M, macOS M, Linux L. All three need a person with the right monitor.

### 7.4 HDR viewing features

| Feature | Priority | Reason | Main cost |
|---|---|---|---|
| Toggle HDR and SDR rendition of the same photo | v1 | Every photographer wants to compare them. Lightroom has an SDR preview | S |
| Brightness limit for HDR: full, limited, off | v1 | Chrome, Edge and Safari have the CSS values `no-limit`, `constrained` and `standard` (https://developer.mozilla.org/en-US/docs/Web/CSS/dynamic-range-limit). Some people find HDR too bright | S |
| Grid thumbnails always SDR | v1 | A sheet of glowing thumbnails is unusable, and it keeps the cache at 8 bits | S |
| Interface drawn at SDR white | v1 | Text at 1000 nits hurts | S |
| Info panel: type, peak in nits or stops, gain map present, current headroom, "shown in HDR" or "tone mapped" | v1 | Users cannot otherwise tell whether HDR works | S |
| Overlay that colours each stop above SDR white | v1 | Lightroom calls it Visualize HDR (https://helpx.adobe.com/lightroom-classic/desktop/process-and-develop-photos/hdr-output.html). HDR + WCG Image Viewer has a luminance heat map (https://github.com/13thsymphony/HDRImageViewer) | S |
| Histogram with a line at SDR white and one mark per stop above | v1 | Same idea as Lightroom | S after the histogram |
| Show what clips on this display | v1 | Common in photo tools | S |
| Force colour space (treat as PQ, HLG, sRGB, linear) | v1 | HDR + WCG Image Viewer has it for files without tags | S |
| Gain map shown on its own | Later | Developers and curious photographers | S |
| Save a tone mapped SDR copy | v1 | Sharing | S |
| Save as Ultra HDR | Later | Needs an encoder and care with metadata | M |
| Expand SDR photos to HDR | Skip | Changes the author's picture | M |
| HDR slideshow with even brightness between photos | Later | Jumps between SDR and HDR pictures are unpleasant | M |

Moving from an SDR photo to an HDR one must not reconfigure the surface, since that can flash. Keep one FP16 surface for the whole session when the display supports HDR, and use an 8-bit or 10-bit sRGB surface otherwise. A 3840 x 2160 FP16 buffer is 66 MB, twice the 8-bit size, times 2 or 3 buffers.

Re-read `display_hdr_info` when the window moves, resizes or gets a display change message. On macOS also poll about twice a second while an HDR picture is shown, because headroom moves with brightness (own proposal). Redraw only when the value changes by more than 2 percent.

### 7.5 HDR video through libmpv

- The Direct3D 11 render target can be RGB10A2 or RGBA16F, and sRGB formats are refused (https://github.com/mpv-player/mpv/blob/master/include/mpv/render_d3d11.h).
- Tell mpv the target with `target-prim`, `target-trc` and `target-peak`. Ask for BT.2020 PQ or linear output with the peak from `display_hdr_info`, then convert in our last pass. mpv's own swapchain hints do not apply, since FastMedia owns the surface.
- mpv has per-frame peak detection and a choice of curves (https://github.com/mpv-player/mpv/blob/master/DOCS/man/options.rst). Many of the finer options work only with `gpu-next`. Whether the render API uses that renderer is unverified. Check it before promising Dolby Vision quality.
- The software backend warns that HDR conversion may not work (https://github.com/mpv-player/mpv/blob/master/include/mpv/render.h). Show SDR and say so when that fallback is active.
- Do the tone mapping once. Either mpv maps to the display peak or we do.

## 8. Specialist viewing on the same engine

| Feature | Priority | Reason | Main cost |
|---|---|---|---|
| Pixel inspector: position, stored value, display value, hex | v1 | Developers, photographers and pixel artists. Show the value from the file before colour conversion | S. Keep source values on the CPU or read back one pixel |
| Average over 3 x 3, 5 x 5 or 11 x 11 | v1 | Single pixels are noisy | S |
| Copy the value under the pointer | v1 | Small and often used | S |
| Channel view: R, G, B, A, luminance | v1 | oculante and tev have it. One shader switch | S |
| Histogram: luminance, RGB, linear or log height | v1 | Already planned | S. Compute shader, a few ms (unverified) |
| Clipping marks for highlights and shadows | v1 | Two comparisons in the shader | S |
| EXR layers and channel groups in a list with search | v1 | Render passes are the main reason to open an EXR. tev groups `R,G,B` automatically and lets the user ungroup | M. Decode layers on demand, as files can hold 50 or more |
| False colour for one channel (Turbo, Viridis, grey), with minimum and maximum | v1 | Depth and scientific data | S |
| Positive and negative view (green and red) | Later | tev uses it for signed data and differences | S |
| Normalise to the range of the image | v1 | Depth passes look plain white otherwise. tev does this on `N` | S |
| NaN and infinity marked | v1 with EXR | Finds render faults | S |
| Cryptomatte picking | Later | Compositors use dedicated tools. IDs must skip colour conversion | M |
| Deep EXR | Skip | Needs flattening. Show a clear message | L |
| Waveform, RGB parade and vectorscope | Later | Video graders have better tools. The compute code is close to the histogram | M |
| A/B wipe with a draggable line | v1 | Best way to judge two exports of one picture | S. Two textures, one shader |
| Hold to flip between A and B | v1 | In the UI spec as `O` | S |
| Difference with gain, and error metrics (absolute, squared, relative) | Difference v1, metrics later | tev has five metrics | S |
| Structural metrics such as SSIM or FLIP | Later | Codec testers only | M |
| Wipe between two videos | Later | Two synced players | L |
| Images above the GPU limit, tiled with a pyramid | v1 | Scans, maps and panoramas | L. See file 02 section 8 |
| Deep Zoom (`.dzi`) and IIIF | Later | Same tile cache with a different source, and it suits remote places. No Rust reader was found, the `dzi` crate 0.3.0 writes them | M |
| Whole slide images | Later | `wsi-rs` 0.9.3 (2026-12-27, MIT or Apache-2.0) reads several scanner formats without OpenSlide (https://docs.rs/crate/wsi-rs/latest). State that it is not for diagnosis | M |
| Window and level, stretch curves | Later, with FITS and DICOM | Same min and max control as false colour | S |
| Raw buffers with width, height and format typed in | Later | Developers inspecting dumps | S |

Design the tile cache as a trait with "levels, tile size, fetch tile". Large JPEG, pyramidal TIFF, Deep Zoom, IIIF and slides then share one path.

Do not run false colour, normalising or exposure on the CPU. All of them belong in one "display transform" uniform block that covers images, video frames and EXR layers. Changing it costs one redraw.

## 9. Shared engine work

These pieces carry most of the features above. Build them in this order.

1. Linear FP16 compositing with a last pass for encoding (MVP, already in file 02). Interface, media and 3D meet here.
2. Display transform block: exposure, offset, channel, curve, false colour, clipping marks. S after step 1.
3. Texture source type that covers one image, two eyes, base plus gain map, or tiles. M. If it starts as "one texture", stereo, gain maps and gigapixel images will each force a rewrite.
4. Mesh renderer with environment light. M to L.
5. Projection shader for 360, 180 and cube maps. S.
6. Off-screen rendering for thumbnails and capture. S.
7. Compute passes: histogram and peak, then splat sorting. M.
8. Surface manager per system for HDR. M per system.

Pipeline compilation can hurt start time. Create the image pipeline at launch and everything for 3D, splats and 360 on first use. Store the driver cache where wgpu offers one (support per backend is unverified).

Bad files are a real risk in this area. A small Draco, SPZ or glTF file can claim billions of elements. Check counts against file size before allocating, and run decoders under the same worker rules as images. SPZ's own library caps extension data and point counts at 1024 times the file size.

## 10. Recommended scope

| Area | MVP | v1 | Later | Skip |
|---|---|---|---|---|
| 3D models | If 3D stays in the MVP: GLB, OBJ, STL and PLY with PBR, neutral light, clay, normals, UV, wireframe, grid, animation, bounds, thumbnails | FBX, 3MF, Draco, meshopt, KTX2, contact shadow, matcap, channel views, scene tree, cameras, measuring, section plane, screenshots, turntable | USDZ, STEP plugin, exploded view, proxies, meshlets, VOX, Blender preview | Editing, path tracing, Nanite style detail, IFC |
| Points and splats | none | PLY, compressed PLY, `.splat`, SPZ, SOG, GLB splats, GPU sort, fly mode, LAS and LAZ up to a point budget | `.ksplat`, level of detail, COPC streaming, E57, PCD | Splat editing |
| Immersive | 2D playback of everything | 360, 180, cube map, side by side, top-bottom, MPO, VR180 photos, anaglyph, little planet | Spatial video in stereo, fisheye, OpenXR | Tours, Apple Immersive |
| HDR | FP16 pipeline, SDR output | Gain maps, PQ, HLG, EXR, tone mapping, HDR output on Windows and macOS, HDR and SDR toggle, stop overlay | Linux HDR, Ultra HDR export, JPEG XR | SDR to HDR expansion |
| Specialist | none | Pixel inspector, histogram, channels, EXR layers, false colour, wipe, difference, tiles | Waveform, vectorscope, Cryptomatte, Deep Zoom, slides, metrics | Deep EXR |

The costly items, most expensive first (own judgement):

1. OpenXR headset output.
2. Tiled images with a pyramid and disk cache.
3. HDR output, because each system behaves differently and needs its own monitor tests.
4. STEP, because of OpenCASCADE.
5. Both eyes of MV-HEVC video.
6. The PBR renderer with its long list of glTF extensions.
7. Splats, if `wgpu-3dgs-viewer` turns out unsuitable.

## 11. Changes to earlier documents

- File 01 puts 3D in v1 and 360 in later. File 02 puts four 3D formats in the MVP and 360 in v1. This file agrees with file 02 on 360. The 3D question is decision 1 below.
- File 02 section 5.1 should name `wgpu-3dgs-viewer` and the SPZ version 4 change.
- File 02 section 2.4 names `basis-universal` 0.3.1. `basisu_c_sys` 0.9.1 is newer.
- File 02 lists FFmpeg MV-HEVC support as unverified. It exists since FFmpeg 7.1, for two views, base view only by default.
- The UI spec leaves out walk mode. Allow fly mode for splats and point clouds.
- The UI spec's `M` cycle has four modes. With matcap and channel views it becomes too long, so keep the four on `M` and put channels in the shading menu.
- The UI spec has no control for exposure, HDR and SDR toggle, false colour or channel choice. They need keys in the image context. `E` is free there and `G` is taken by animation pause.
- The UI spec cycles cube map under `P`. Little planet should join that cycle.

## 12. Decisions needed

1. Does 3D ship in the MVP? The removal of 3D Viewer argues for it. The smallest useful version is GLB, STL, OBJ and PLY with thumbnails. It would delay image and video work.
2. Depend on `wgpu-3dgs-viewer`, copy parts of it, or write our own? It pins FastMedia to its wgpu version.
3. Is an optional download acceptable for STEP and Assimp formats? It needs a plugin boundary and a separate process.
4. Which HDR monitors and which Mac are available for testing? Without them, HDR output should be released as experimental and switched off by default.
5. Should HDR photos open at full brightness, or limited by default?
6. Should spatial video wait for upstream mpv, or should the project fund or write a patch?
7. Is headset output a goal at all? If so, the choice of Vulkan or DX12 on Windows matters earlier.
8. Which file unit should be assumed for STL and OBJ? Millimetres suits 3D printing and is wrong for many game files.

## 13. Not verified

- All memory and speed estimates, and any frame rate on our own machines.
- How `wgpu-3dgs-viewer` handles 10 million splats.
- wgpu's behaviour with scRGB on a Windows HDR display. The two documents disagree on the meaning of 1.0, and only a test settles it.
- libmpv: exposure of projection data, use of `gpu-next` in the render API, and any support for a second view.
- KWin, Mesa and NVIDIA HDR status from release notes. The Arch wiki page on HDR blocked reading.
- Apple's older gain map formula, and spatial photo support in `heifer`.
- Chrome's exact handling of PQ and HLG stills on SDR displays.
- Controls for animated USDZ files in macOS Quick Look, and features of the old Windows 3D Viewer.
- Which SPZ or SOG versions current capture apps write.
