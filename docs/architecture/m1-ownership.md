# M1 ownership

Who writes what in M1, on top of the interfaces of M1.0. The build plan is 03 section 15. The doc comment of each type is its contract.

Paths without a leading folder are below `crates/`. A trailing `/` means the folder with everything in it.

| Task | Owns | Implements | Consumes | Accepted when CI shows |
| --- | --- | --- | --- | --- |
| M1.1 Decoders, wave 1 | `fm-decode/`, `corpus/`, `fm-bench/benches/decode.rs` | `fm_core::{Decoder, ImageReader}` per format, `fm_decode::{Prepared, resize}` | `fm_color::{Converter, ColorSource, Layout, Output}` (M1.4), `fm_core::{UploadLease, UploadFormat, TextureAlpha, Limits}` | Golden tests, damaged files give errors and no panic |
| M1.2 Listing, wave 1 | `fm-vfs/`, `fm-bench/benches/listing.rs` | `fm_vfs::{LocalLister, known_files, arrange, open_local}`, `fm_core::StoreView` | `fm_core::{SetSnapshot, GridSource, Row, Sort, ByteSource, Cancel}`, `fm_vfs::{Lister, ListRequest, FolderView}` | Sort property tests, 100,000 generated files listed under the benchmark limit |
| M1.3 Scheduler, wave 1 | `fm-engine/`, `fm-cache/`, `fm-testkit/src/uploader.rs` | `fm_engine::Engine` with `Command`, `Event`, `ItemView`, `ThumbState`; the headless `Uploader` | `fm_core::{Demand, Uploader, UploadLease, SurfaceKey, SetSnapshot, StartupGuard}`, `fm_vfs::{Lister, known_files, arrange, open_local}` (M1.2), `fm_decode::{open, Prepared, resize}` (M1.1) | Simulated clock tests, held key starts no full decode |
| M1.4 Colour and canvas, wave 1 | `fm-color/`, `fm-canvas/` | `fm_color::Converter`, `fm_canvas::{ViewTransform, ImageCanvas, add_shaders}`, `fm_scene::MediaSurface` for `ImageCanvas` | `fm_scene::{SurfaceStore, SurfaceFrame, FrameCx, DrawCx, Next}`, `fm_gpu::{GpuContext, ShaderLibrary, DisplayTransform}` | References at 25, 100, 200, 300, 800 and 4800% |
| M1.5 Staging and scene, wave 1 | `fm-gpu/`, `fm-scene/`, `fm-gpu-test/` | `fm_gpu::TexturePool` as `fm_core::Uploader` and `fm_scene::SurfaceStore`, `fm_scene::{Compositor, add_shaders}`, drawing of `MediaQuad` | `fm_core::{TextureDesc, SurfaceKey, UploadError, Cancel}`, `fm_scene::MediaSurface` | 24 MP pattern arrives intact, text over picture reference |
| M1.6 Motion, wave 1 | `fm-motion/` | `fm_motion::{Spring, Animated, Eased, Follow, MotionClock}`, `tokens` | Nothing | Same end value at 60, 120 and 240 steps, speed continuous after a new target |
| M1.7 Kit base, wave 1 | `fm-ui/` except `src/controller.rs`, `/locales/en/kit.ftl`, `/xtask/src/{check_text,gen_icons,gen_text}.rs` | `fm_ui::theme::{Theme, Colors, install_fonts}`, `fm_ui::widgets`, `fm_ui::text` with the macro `t!`, the gallery example | `fm_motion::{Animated, Eased, tokens}` (M1.6), `fm_ui::TextId`, all of `/locales/en/` for reading | Contrast test, gallery snapshots, kittest names |
| M1.8 Host, wave 1 | `fm-shell/src/{host/,frame.rs,window.rs,event_loop.rs,present.rs,redraw.rs,startup.rs,state.rs,lib.rs}`, `fm-shell/tests/idle.rs`, `/apps/fastmedia/src/main.rs` | The loop that calls every hook below, `EguiHost`, `fm_gpu::PoolHooks` | `fm_scene::{Compositor, Layer, Scene, Media, Pane, MediaSurface}` and `fm_gpu::TexturePool` (M1.5), `fm_engine::Engine` (M1.3), `fm_motion::MotionClock` (M1.6), `fm_ui::theme` (M1.7), hooks for wave 2: `input::Router`, `commands::run`, `viewer::{draw, event, sync, demand}`, `open::place_open`, `script::Script`, `fm_platform::{install, window_attributes, attach_frame}` | Marker test, video style redraw runs no egui pass, idle test |
| M1.9 Commands and input, wave 2 | `fm-shell/src/input/`, `fm-shell/src/commands/{mod,app,window}.rs`, `fm-shell/src/state.rs`, `fm-config/`, `/locales/en/{app,window}.ftl` | `input::Router`, `commands::{run, parse}`, the registry and the default keymap, `fm_config::{Paths, Settings, State}`, the order of Esc over `state::Layer` | `commands::{CommandDef, CommandCx, StateCx, Request, Contexts}`, `media::{PointerEvent, PointerKind}`, `screen::Regions`, `fm_ui::text` | Keymap snapshot, conflict report, gesture tests with a fake clock |
| M1.10 Viewer screen, wave 2 | `fm-shell/src/viewer/`, `fm-shell/src/commands/{nav,view,image}.rs`, `fm-shell/src/script.rs`, `/locales/en/{nav,view,image}.ftl`, and from M1.8 `fm-shell/src/{host/,frame.rs,window.rs,event_loop.rs,present.rs,redraw.rs,startup.rs,lib.rs}`, `fm-shell/tests/idle.rs` | `media::MediaView` as `ImageView` and `MessageView`, `viewer::{draw, event, sync, demand}`, `script::Script` | `fm_engine::{Engine, ItemView, Event}`, `fm_canvas::{ImageCanvas, FitMode, ViewTransform}`, `screen::{ScreenCx, ScreenOut, RenderCx}`, `fm_ui::{widgets, ControllerModel}`, `commands::CommandDef`, `fm_config::ViewerSettings` | Script opens a folder, moves, zooms, wraps at the end. Snapshots of strip and states |
| M1.11 Windows frame, wave 2 | `fm-platform/src/windows/` | `install`, `window_attributes`, `attach_frame` for Windows, `fm_platform::WindowFrame` | `fm_platform::{StripLayout, StripButton, PlatformEvent, EventSink}` | Test sends `WM_NCHITTEST` for each zone and compares the answers. Hardware check on Windows 10 and 11 |
| M1.12 macOS and Linux frame, wave 2 | `fm-platform/src/{macos,linux}/`, `/packaging/{macos,linux}/` | The same functions and `set_menu` for macOS and Linux, `fm_platform::WindowFrame` | `fm_platform::{StripLayout, PlatformEvent, EventSink, MenuItem}` | Bundle opened with `open -a` shows the file, X11 run under xvfb |
| M1.13 Instance, wave 2 | `fm-instance/`, `fm-shell/src/{open.rs,args.rs}`, `/apps/fastmedia/` | The channel of `fm-instance`, `open::place_open` | `open::{OpenRequest, WindowSummary, Placement}`, `state::{Mode, Origin}`, `fm_config::{Paths, OpenRule}` | Two processes, five files arrive as one set |
| M1.14 Benchmarks, wave 2 | `fm-bench/` except the two files above, `/.github/workflows/{nightly,advisories}.yml`, `fm-core/src/startup.rs` | `fm_core::StartupGuard`, the start-up comparison and the decode trend | `fm_core::{Timeline, Mark, Subsystem}`, the timing file of `fastmedia` | A build slowed on purpose is reported |

## Shared files

These belong to the coordinator. A task that needs a change asks for a small commit of its own that is merged first.

- `Cargo.toml`, `Cargo.lock`, `deny.toml`, `.github/workflows/ci.yml`, the manifests of `fm-shell`, `fm-platform`, `fm-testkit` and `fm-bench`
- `fm-core/` except `src/startup.rs`
- `fm-shell/src/{media,screen}.rs`, `fm-shell/src/commands/def.rs`
- `fm-platform/src/{lib,strip}.rs`, `fm-ui/src/controller.rs`

The manifest of every other crate belongs to the owner of the crate. The dependencies of M1 are already in place, so removing one is fine and adding one changes the lock file, which goes through the coordinator.

The command and text files of `playback`, `model`, `browse`, `files`, `places` and `edit` exist, stay empty in M1 and have no owner until M2, M3 and M5.

## How the stubs behave

Stubs do nothing and never panic. They return an error, `None` or an empty value, and motion jumps to its target. A caller therefore compiles and runs before the other side is merged, and shows nothing new.

- M1.8 keeps `Startup` and `FirstPipeline` for the picture until `TexturePool` and `Compositor` of M1.5 are on `main`. The stub of `Compositor::render` draws nothing, and the smoke job compares a screenshot.
- M1.10 moves the first picture from `Startup` to `Engine` and `ImageView`. Nobody does that in wave 1.
- M1.1 can test `Prepared` with a profile only when `Converter` of M1.4 is on `main`. A small `UploadLease` in its own tests is enough for the rest.
- M1.3 builds a `SetSnapshot` for its tests from a small `StoreView` of its own.
- A subsystem that starts after the first picture calls `StartupGuard::started`. This holds for the listing, fonts, log files and later pipelines in M1.

## Differences from the architecture files

- `UploadLease::write` takes finished rows and copies them. 01 lends a `&mut [u8]` of mapped memory, which wgpu 30 does not allow: its view is write only. Bands of any height go through the same call, and a full staging pool blocks it.
- `Engine::set_demand` takes a `ViewId`. With several windows, "only the last counts" has to hold for each window.
- `ItemView` and `ThumbState` name a `SurfaceKey` in place of a handle, because `fm-engine` has no GPU crate below it. `SurfaceStore::frame` gives the `SurfaceFrame`, which keeps the texture alive.
- `Event::SetOpened` and `Event::OpenFailed` are new. Without them the caller of `OpenFiles` never learns the `SetId`.
- `SetSnapshot` and `GridSource` are in `fm-core`, since `fm-ui` reads them and may not depend on `fm-vfs`. The accessors of the snapshot are complete. `item_at` and `row` return an `Option`.
- `Orient` of 02 is `fm_core::Orientation`, and `AlphaMode` is `fm_core::TextureAlpha`. `SurfaceFrame` also carries the device generation.
- `CommandDef` has a field `palette`, which the test in 03 section 6 needs. `MediaView::context` is `contexts` and returns `Contexts`.
- `fm-scene` depends on `fm-core`, and `fm-canvas` on `fm-core`, `fm-color` and `fm-gpu`, beyond the table in 03 section 12.
- `locales/en/kit.ftl` is an extra area for texts that belong to `fm-ui` itself.
- `commands/window.rs` and `script.rs` have no owner in the plan. They went to M1.9 and M1.10.
- `mundy`, `rfd`, `arboard` and `souvlaki` are pinned in the workspace and used by no crate yet, because no task of M1 names them.
- AccessKit is not connected to the window yet: `egui-winit` has no `accesskit` feature and `fm-shell` no `accesskit_winit`. Its Linux part needs `zbus` 5, which has the open advisory RUSTSEC-2026-0724, and `cargo deny` fails on it. Widgets still get their names, since `egui_kittest` reads them from egui.
