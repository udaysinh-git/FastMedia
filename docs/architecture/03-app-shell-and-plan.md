# App shell, workspace and build plan

Date: 2026-12-27. Status: design. Nothing here has been compiled or measured. Millisecond, size and memory figures are budgets or estimates until the prototype named beside them has run. Rust blocks are sketches of shape, and names of external calls have to be checked when the code is written.

Scope: the toolkit, the window and event loop, app state, commands, input, components, animation, accessibility, languages, UI tests, the Cargo workspace, CI and the order of work. `01-core-engine.md` owns decoding, listing, caches and storage. `02-rendering.md` owns the GPU device, the frame and all media drawing. Section 14 lists where the three files disagreed and which rule now holds.

Versions, licences and issue states were read from crates.io and GitHub on the date above.

## 1. Decisions

| Topic | Decision | Reason |
| --- | --- | --- |
| Toolkit | egui 0.38.1 through `egui-winit` and `egui-wgpu`, without `eframe` | It draws into textures we own on our device, and nothing else in Rust does that with AccessKit and a permissive licence in a released version |
| wgpu | 30.0.2 | The only version that egui, the splat crate and our resize needs all accept |
| winit | 0.30.13 | egui-winit 0.38.1 requires it, and 0.31 is still in beta |
| Event loop | Our own `ApplicationHandler` in `fm-shell` | We need raw input first, our own frame order and our own present |
| First image | Drawn by `fm-gpu` with one pipeline, before egui exists | Toolkit start must not add to the 134 ms budget |
| Frame | The two layer frame of 02: browser texture, media, chrome texture | A video frame or a flight then costs no UI layout |
| UI contexts | One `egui::Context` per window, its draw list split in two by a marker | One focus order and one accessibility tree per window |
| Grid pictures | Drawn by `fm-scene` in instances, laid out by our own grid | 100,000 items cost what the visible cells cost |
| State | Plain structs owned by the UI thread, changed only by commands and engine events | No shared locks, and every change can be replayed in a test |
| Commands | One registry, one file per area, every action has a name | Keys, mouse, menus, palette and the macOS menu bar read the same list |
| Components | All widgets come from `fm-ui`, and screens may not style egui themselves | Many developers produce one look |
| Animation | Own crate `fm-motion`, springs with an exact step | Few lines, testable without GPU, same result at every refresh rate |
| Languages | Fluent files, `fluent-bundle` | Plurals and gender are handled in the text file |
| Window frame on Windows | Keep the native frame styles and subclass the window | winit has no hook for the maximise button, which snap layouts need |
| Dialogs | `rfd` for open, save and folder, everything else inside the window | Native pickers know the user's places |
| Rust | 1.101.0 pinned, edition 2024, `rust-version` equal to the pin | One compiler for everyone means one cache and no second CI job |
| Licence | MIT OR Apache-2.0 | Matches egui, wgpu and the splat crate |
| Remote order | Worker isolation ships before any remote place | Remote folders decode files nobody chose to open |

## 2. Toolkit

### Candidates

Research 07 listed ten options. These did not survive its checklist: GPUI 0.3.0 (drawing external GPU content is [still an open issue](https://github.com/zed-industries/gpui/issues/14), updated 20 December), Masonry and Xilem 0.5.0 (custom wgpu textures open, minimum Rust 1.100), Freya, Dioxus Native and Makepad. Four remain.

Scores run from 0 (blocks us) to 3 (works today).

| Requirement | egui 0.38.1 | iced 0.14.0 | Slint 1.19.1 | Own layer on wgpu |
| --- | --- | --- | --- | --- |
| Shares our device, draws into our texture | 3, `Renderer::render` takes any pass | 2, possible by using `iced_wgpu` directly | 2, behind an unstable feature | 3 |
| Media and morph between UI layers | 3, with the split in section 3 | 1, layers are internal | 1, before and after hooks only | 3 |
| Zero frames at rest | 3, we decide when it runs | 3 | 3 | 3 |
| Custom title strip, native snap | 2, ours to write in every option | 2 | 2 | 2 |
| Several windows on one device | 3, one context each | 3 | 2 | 3 |
| Grid of 100,000 items | 3, we lay out visible cells only | 2 | 2 | 3 |
| Text quality and shaping | 2, harfrust shaping, grey antialiasing | 3, cosmic-text | 3 | 1, to be written |
| Input methods | 3, much improved from 0.34 to 0.38 | 2 | 3 | 0, to be written |
| Right to left text | 1, bidirectional text incomplete ([issue 1016](https://github.com/emilk/egui/issues/1016)) | 2 | 2 | 1 |
| AccessKit | 3, built in, custom nodes allowed | 0, draft pull request 3111 | 3 | 1, tree is ours to build |
| Raw input before the toolkit | 3 | 2 | 1 | 3 |
| Scale per monitor | 3 | 3 | 3 | 2 |
| Start cost | 2, moved to frame 2 | 2 | 2 | 3 |
| Compile time and size | 3 | 2 | 1, own compiler and language | 3 |
| Releases and API stability | 1, a breaking release every 6 to 10 weeks | 1, no release for a year | 3 | 3 |
| wgpu 30 | 3 | 0, on wgpu 27 | 2, 29 or 30 | 3 |
| Licence with our terms | 3 | 3 | 0, GPL, commercial, or a royalty free licence that is not OSI approved | 3 |
| Consistent code from many developers | 3 with our kit, plain functions | 2 | 2, second language | 1, everyone extends the framework |

iced drops out on wgpu 27 and missing accessibility. Slint drops out on its licence: the free option requires an attribution widget and is not OSI approved, which also breaks the signing terms in research 06. An own layer fits the frame best and would spend months on text fields, input methods, menus and accessibility before the first useful screen.

Pick: egui, with our own window loop, frame and component kit.

### What we give up

1. Correct mixed left to right and right to left text, and mirrored layout. File names in Arabic and Hebrew show with system fonts, but mixed lines can be ordered wrongly until [pull request 8577](https://github.com/emilk/egui/pull/8577) or its successor lands. The kit takes `start` and `end` instead of left and right, so mirroring can be added in one crate.
2. A retained tree. Each drawn frame rebuilds the visible interface. Section 3 keeps that away from video and flights.
3. A stable API. Only `fm-ui` and the host module of `fm-shell` may use egui types that are not plain geometry, so an upgrade touches two crates. Upgrade every second release at most, in its own pull request.
4. Menus and tooltips that leave the window. They are clamped inside it. At the 480 x 320 minimum the context menu scrolls.
5. The newest winit. File drops on native Wayland, pinch on Wayland and dragging files out on Linux wait for winit 0.31 or a carried patch.
6. Native looking widgets. The design does not want them.

### Versions and when to move

| Crate | Pin | Move when |
| --- | --- | --- |
| wgpu | `=30.0.2` | [Issue 11502](https://github.com/gfx-rs/wgpu/issues/11502) is fixed in a release (its fix, pull request 11559, was closed unmerged on 24 December) and egui-wgpu accepts 31 |
| wgpu-3dgs-viewer | `=0.8.0` | With wgpu. 0.8.0 needs wgpu 30 and glam 0.33, 0.9.0 needs wgpu 31 and glam 0.34 |
| egui family | `=0.38.1` | Second release after this one, or when it brings bidirectional text |
| winit | `=0.30.13` | egui-winit moves. Today that is draft pull request 7731 |

wgpu 31 rebuilds the swapchain at every resize step: 116 ms on D3D12 against 9 ms on 30.0.2. Going to 31 for a newer splat crate would make every window resize stutter. Version 0.8.0 of the splat crate reads SPZ up to version 3. SPZ 4 files show the message for an unsupported version until the move.

## 3. One frame

02 defines the passes. This section says how egui fits into them.

### The marker split

egui emits one list of shapes per run, sorted by order: `Background`, `Middle`, `Foreground`, `Tooltip`. The rule for screens:

- The browser draws only in the background layer.
- Everything of the viewer, the edge panels, menus, dialogs, notices and tooltips lives in an `egui::Area` of order `Middle` or higher.
- After the browser has drawn, the host adds one marker, a paint callback with a private type, to the background layer.

`FullOutput::shapes` then has the form browser, marker, chrome. The host splits at the marker, tessellates the halves and paints each into its texture.

```rust
pub struct EguiHost {
    ctx: egui::Context,
    winit: egui_winit::State,
    browser: egui_wgpu::Renderer,      // two renderers, since one renderer owns
    chrome: egui_wgpu::Renderer,       // one vertex buffer per submit
    last_browser: Vec<ClippedShape>,   // skip painting when nothing changed
}

pub struct UiFrame {
    pub browser: Option<PaintList>,    // None: the texture is still valid
    pub chrome: Option<PaintList>,
    pub regions: Regions,              // canvas, cells, cover, waveform, in physical px
    pub wants_frame_at: Option<Instant>,
}
```

Font textures are uploaded to both renderers. That costs a few megabytes and saves patching egui. Both layers use `Rgba8Unorm`, which makes egui write sRGB encoded premultiplied values, as 02 asks.

Two contexts per window were considered. They would need two focus orders, two accessibility trees and a rule for which one gets each key.

### Pictures inside egui layers

The filmstrip, album covers and waveform sit between a panel's plate and its text. They use an egui paint callback that calls `fm-scene`, so they are drawn in list order inside the same pass. The adapter is about 60 lines in `fm-shell::host::media_slot`. Grid cells do not need it: `fm-scene` draws them first and egui adds names and outlines on top with `LoadOp::Load`.

### Frame order

```rust
fn redraw(&mut self, w: WindowId) {
    let now = self.clock.begin(self.windows[w].predicted_present());
    self.engine.drain(&mut self.events);          // once per frame
    self.apply_events_and_commands();
    let moving = self.windows[w].motion.step(now); // panels, flight, scroll
    if self.windows[w].ui_dirty { self.run_egui(w); }
    self.send_demand_if_changed(w);
    self.compositor.render(w, &self.scene(w));     // 02, passes 1 to 10
    self.windows[w].window.pre_present_notify();
    self.compositor.present(w);
    self.schedule(w, moving);
}
```

02 wants input read after the swapchain image has arrived. winit delivers events only between callbacks, so a frame has two steps: `RedrawRequested` acquires the image and returns, queued input is delivered, and `about_to_wait` records and presents. While Windows runs its own loop for a move or resize, both steps happen inside `RedrawRequested`. Prototype P4 compares this with the simple order. If the gain is under 2 ms, use the simple order.

`ui_dirty` is set by input over the interface, engine events that touch visible state, a running panel animation and egui's own repaint request. A video frame sets only `MEDIA`. The timeline position is redrawn at most ten times a second while the controller is visible.

### First picture

| Frame | Contents | Needs |
| --- | --- | --- |
| 1 | Canvas colour and the picture, title strip as a plain bar | `fm-gpu`, `first.wgsl` |
| 2 | Name, counter, window buttons | egui context, Source Sans 3 weight 400 |
| 3 and later | Hidden controls ready, weight 600, icon font, menus, remaining pipelines | Idle time |

1. `main` runs the start order of 01, section 2.4: hook, arguments, instance channel, decode thread, settings.
2. A GPU thread creates instance, adapter, device and the first pipeline. The surface is created on the main thread once the hidden window exists.
3. A third thread builds `egui::Context`, parses the weight 400 font and runs one empty pass, so the first real pass does not pay for it.
4. The window is shown with frame 1, or after 100 ms with the canvas colour.
5. Window buttons work from frame 1, because the title strip hit test belongs to `fm-platform`.

The fonts are linked into the program. Reading them costs no file access. Do not draw the first picture through GDI or a CPU blit unless P1 shows a warm GPU device needing more than 90 ms. That is the same limit as in 02.

## 4. Event loop and windows

### Loop

```rust
pub enum UserEvent {
    EngineWake, VideoFrame(WindowId), GpuLost,
    OpenFiles(OpenRequest),                    // instance channel or macOS
    MenuCommand(CommandId, WindowId),
    Accessibility(accesskit_winit::Event),
    PrefsChanged(SystemPrefs),                 // theme, contrast, reduced motion
}
```

- One thread owns windows, state and egui. All other threads reach it through `EventLoopProxy::send_event`.
- The control flow is `Wait`, or `WaitUntil` with the nearest deadline from a small timer list (tooltip delay, panel hide, notice end, caret, next animation frame of a GIF). `Poll` is not used.
- `request_redraw` is called when `Dirty` is set or a motion value moves. A counter of presented frames is exposed to tests, and the idle test expects it to stay the same for five seconds.
- When a window move or resize starts, end every flight. This follows research 07.
- On macOS keep presenting for 250 ms after a flight, then stop.
- With NVIDIA drivers from 595 up to, not including, 620.85.02 on Wayland, use `Mailbox`. FIFO can freeze after idle there ([egui pull request 9358](https://github.com/emilk/egui/pull/9358)).

### Windows and opening rules

All windows share the engine, GPU device, command registry and settings. Each has its own egui context, mode, set, selection and undo focus. The table "Which mode opens" in the UI spec is implemented as one pure function:

```rust
fn place_open(req: &OpenRequest, windows: &[WindowSummary], prefs: &OpenPrefs) -> Placement;
// Placement::New { mode }, Placement::Reuse(WindowId)
```

Window size, position, monitor and maximised state go to `state.toml` per launch mode. On restore, clamp the rectangle to a monitor that exists. Wayland gives no positions, so only size and state are kept there.

### Per system

| Topic | Windows | macOS | Linux |
| --- | --- | --- | --- |
| Title strip | Subclass in `fm-platform`: `WM_NCCALCSIZE` removes the caption, `WM_NCHITTEST` returns `HTCAPTION`, `HTMAXBUTTON` and resize borders, non client mouse messages drive our buttons | Transparent title bar with full size content, traffic lights moved to 12 px | Server decorations if offered, else our buttons on the side the desktop uses |
| Open file events | Instance channel of `fm-instance`, files collected for 150 ms | Our own `NSApplicationDelegate` with `application:openURLs:`, set after `EventLoop::new`. Wait up to 30 ms for it before showing Library | Instance channel, `%F` passes all files |
| Menus | In window | `muda` 0.22.3 menu bar built from the registry | In window |
| Drag out | `drag` 2.2.0 | `drag` 2.2.0 | After winit 0.31. The crate needs GTK on Linux |
| Drop in | winit | winit | X11 through winit, Wayland later |
| Clipboard | `arboard` for text and picture, `CF_HDROP` in `fm-platform` | `arboard`, file URLs in `fm-platform` | `arboard`, `text/uri-list` in `fm-platform` |
| Bring to front | `AllowSetForegroundWindow` by the caller | System | Activation token passed over the channel |
| Media keys | `souvlaki` 0.9.3 | same | same |

winit's window decorations stay on under Windows. That keeps snap, the shadow, Alt+Space and the maximise animation. The hit test needs the strip's button rectangles, which `fm-shell` hands to `fm-platform` after each layout.

## 5. State, modes and focus

```rust
pub struct App {
    engine: Engine, gpu: GpuContext, windows: SlotMap<WindowKey, WindowState>,
    registry: &'static Registry, keymap: Arc<Keymap>, settings: Arc<Settings>,
    clock: MotionClock, notices: Notices,
}

pub struct WindowState {
    mode: Mode,                     // Browser, Viewer { from: Origin }, Look
    set: SetId, focus: Option<ItemId>, selection: Selection,
    browser: BrowserState,          // place, scroll, layout, history
    viewer: ViewerState,            // surface, fit, full screen, status line
    edges: [EdgePanel; 4],          // hidden, hover, by key, pinned
    layers: LayerStack,             // what Esc removes next
    flight: FlightCoordinator,
    host: EguiHost,
}
```

State changes in three places only: `apply(Command)`, `apply(engine::Event)` and `step(now)`. Screens read state, return a list of commands and never change state while drawing. This rule makes screens testable with a fixture and keeps parallel work apart.

- Browser and viewer read the same `SetSnapshot`, sort order and selection from the engine.
- Esc pops `LayerStack` in the spec's order: menu or dialog, tool, pinned panel focus, full screen, viewer. `Origin` decides whether the last step shows the browser or closes the window.
- Focus uses egui's own order inside a region. F6 moves between regions, which each screen registers in order. Overlays opened by focus stay until focus leaves.
- Edge panels are one component with a state machine that takes pointer position, time and window state. It has no drawing code, so zones, 80 ms delay, 300 ms hide and pins are unit tested.

### Routing between media types

```rust
pub trait MediaView {
    fn kind(&self) -> MediaKind;
    fn surface(&mut self) -> &mut dyn MediaSurface;       // from fm-scene
    fn context(&self) -> ContextSet;                      // image, video, model, panorama
    fn command(&mut self, c: &Command, cx: &mut ViewCx) -> Handled;
    fn pointer(&mut self, e: &PointerEvent, cx: &mut ViewCx) -> Handled;
    fn controller(&self) -> ControllerModel;              // data for the bottom bar
}
```

`viewer::open(item)` picks the implementation from the engine's `MediaKind` and sniffed type: `ImageView`, `VideoView`, `AudioView`, `ModelView`, `PanoramaView`, or `MessageView` for errors and unknown files. Moving to the next item drops the old view after the new one has drawn, so the canvas never goes blank between types. A video view keeps one player for the window and loads the next file into it.

## 6. Commands, keys and mouse

```rust
pub struct CommandDef {
    pub name: &'static str,               // "nav.next", used in keys.toml, never translated
    pub contexts: Contexts,
    pub repeat: Repeat,                   // Allowed, Ignored
    pub menu: Option<MenuPath>,
    pub run: fn(&mut CommandCx) -> Outcome,
    pub state: fn(&StateCx) -> CommandState, // Enabled, Checked(bool), Disabled(reason text id)
}
```

- Titles come from the language files as `cmd-nav-next`, plus the English title for palette search.
- One file per area in `fm-shell/src/commands/`: `app`, `window`, `nav`, `view`, `image`, `playback`, `model`, `browse`, `files`, `places`, `edit`. Each exports a slice. `mod.rs` joins them and is written once in M1, so parallel tasks do not meet there.
- A binding is a command name with an optional argument after a space: `"Right" = "playback.seek 5"`. `fm-config` treats the value as text, and the registry checks it.
- A test fails when a command has no title, no context, or neither a menu entry nor a palette entry. Another test loads the default keymap and compares it with the tables in the UI spec, stored as a snapshot.
- Undo labels come from the command that caused the change.

### Input path

```
winit event
  1 title strip and window rules            fm-platform
  2 open menu, dialog, focused text field   egui only
  3 active tool or drag on the canvas       MediaView::pointer
  4 keymap in the current contexts          command
  5 everything left                         egui
```

- Contexts are searched from specific to general: tool, compare, model, panorama, playback, image, viewer, browser, everywhere.
- A binding by physical key (`KeyL`, `Digit1`) is tested after a binding by typed character. With an input method composing, no key reaches step 4.
- egui's own zoom keys and clipboard shortcuts are switched off. Ours go through commands.
- Mouse buttons 1 to 5, double click, hold, and wheel directions with modifiers are bindings of the same kind: `"Mouse4" = "nav.previous"`, `"Ctrl+WheelUp" = "view.zoom_in"`.
- winit reports Windows wheel deltas as fractions of a line. Add them until one full notch and move at most one item per displayed frame, as the spec says.
- Click, hold (180 ms) and drag (4 px) are decided by one recogniser in `fm-shell::input::gesture`, driven by event times so that tests can feed it.

## 7. Theme and components

`fm-ui` depends on egui, `fm-motion` and `fm-core`. It does not know the engine. Components take plain data and return what the user did.

### Theme

```rust
pub struct Theme { pub color: Colors, pub kind: ThemeKind }       // light, dark, high contrast
pub enum Surface { Window, Overlay }                              // overlays use the dark column
pub enum TextStyle { Title, State, Body, BodyStrong, Small, Figure }
pub mod space { pub const S2: f32 = 2.0; /* 4, 8, 12, 16, 24, 32, 48 */ }
pub mod radius { pub const MEDIA: f32 = 0.0; pub const COVER: f32 = 2.0;
                 pub const CONTROL: f32 = 4.0; pub const FLOAT: f32 = 8.0; }
```

- Every value of the UI spec, section 11, exists once, in `fm-ui/src/theme/`. A test computes the contrast ratios the spec states.
- `clippy.toml` in `fm-shell` forbids `Color32::from_rgb`, `RichText::size`, `Ui::spacing_mut` and `egui::Button::new`. A screen that needs something new adds it to the kit.
- Source Sans 3 is registered as two families, regular and strong. Weight 600 is added after the first picture. Fallback fonts come from the system through `egui_system_font_provider`, asked for when a glyph is missing.
- Phosphor regular and fill are linked as TTF files. `xtask gen-icons` writes the constants for the icons in use (`icon::PLAY`) from the font's own list, and the generated file is checked in. Icons draw as text in their own family.
- Middle truncation that keeps the extension is one function with a width cache keyed by text, style and width.
- UI scale multiplies the monitor scale inside egui only. The canvas works in physical pixels, so 100% zoom stays exact.

### Components

| Component | Notes |
| --- | --- |
| Button, icon button, field, checkbox, slider, select, segmented choice | Accessible name is a required argument. Heights from the density setting |
| Virtual grid | Layout is arithmetic on index, column count and cell size in `f64`. Handles arrows, page keys, type to find, rectangle selection. Emits visible cell rectangles for `fm-scene` |
| Virtual list | Fixed row height of 28, sortable columns, same selection code as the grid |
| Filmstrip | Prefix sums of cell widths, updated from known picture sizes. The current item stays centred |
| Places sidebar | Tree on the virtual list. Children load through commands |
| Path bar | Buttons for each part, turns into a text field with Ctrl+L |
| Edge panel | State machine from section 5, pin, resize, spring from `fm-motion` |
| Info panel | Label and value rows, click copies, histogram drawn as an egui mesh |
| Controller bar | Takes a `ControllerModel`: groups of command names, sliders and one timeline |
| Timeline | Chapters, cached ranges, A-B points. Hover asks for a preview frame and shows the nearest one that is ready |
| Command palette | Matches word starts, then subsequences, over an index built at first use. Opens within one frame |
| Settings page | Rows generated from a table of setting descriptions: key, control, text id. Search uses the same table |
| Notices | One queue per window, undo button, polite announcement |
| Context menu | Built from command names. Shows keys and disabled reasons |
| Dialog | Title, body, up to three buttons, first focus and Esc result required |
| Tooltip | 500 ms, at once on keyboard focus, shows the key |
| Empty and error states | One component with icon, title, text and up to two commands |

`fm-ui` has a gallery example that shows every component in both themes, both densities and three scales. Its pictures are the snapshot tests.

## 8. Motion

### Springs

`fm-motion` has no dependency. All springs use the exact solution, so 60 steps of 16.7 ms and 240 steps of 4.2 ms end in the same place.

```rust
#[derive(Clone, Copy)]
pub struct Spring { pub response: f32, pub damping: f32 }   // seconds, ratio

impl Spring {
    /// x is value minus target. Returns the new x and velocity.
    pub fn step(self, x: f32, v: f32, dt: f32) -> (f32, f32) {
        let w = std::f32::consts::TAU / self.response;
        if self.damping >= 1.0 {                              // critical
            let e = (-w * dt).exp();
            let b = v + w * x;
            return ((x + b * dt) * e, (v - w * b * dt) * e);
        }
        let z = self.damping;
        let wd = w * (1.0 - z * z).sqrt();
        let e = (-z * w * dt).exp();
        let (s, c) = (wd * dt).sin_cos();
        let b = (v + z * w * x) / wd;
        (e * (x * c + b * s), e * ((b * wd - z * w * x) * c - (x * wd + z * w * b) * s))
    }
}

pub struct Animated { pub value: f32, pub velocity: f32, pub target: f32, pub spring: Spring }
impl Animated {
    pub fn set_target(&mut self, t: f32) { self.target = t; } // place and speed carry on
    pub fn snap(&mut self, t: f32) { self.value = t; self.target = t; self.velocity = 0.0; }
    pub fn step(&mut self, dt: f32, rest: Rest) -> bool;      // true while moving
}

pub struct Rest { pub distance: f32, pub speed: f32 }         // PX: 0.25 and 5.0
pub struct Eased { from: f32, to: f32, elapsed: f32, duration: f32, curve: Curve }
/// Zoom steps: value approaches target with a 40 ms time constant, in log2 of the zoom.
pub struct Follow { pub value: f64, pub target: f64, pub tau: f32 }
```

Values with other units, such as opacity or log zoom, pass their own `Rest`.

### Clock

```rust
pub struct MotionClock { last: Option<Instant>, interval: Duration, speed: f32, mode: MotionMode }
pub enum MotionMode { On, Reduced, Off }

impl MotionClock {
    /// One time for the whole frame. After idle the step is one refresh interval.
    /// During a flight a step is at most two intervals.
    pub fn begin(&mut self, predicted_present: Instant, in_flight: bool) -> Step;
}
```

- `speed` is the setting from 0.5 to 2. A developer value of 0.1 exists behind `--motion-speed`.
- The mode follows the system through `mundy` 0.2.3 unless the user picks one. `Reduced` replaces movement by an 80 ms fade and lets direct dragging through. `Off` also removes the fades.
- Motion only steps while something moves. The clock reports `Step::idle()` otherwise and the window sleeps.

`tokens.rs` holds every number from research 07, section 9, by name: `OPEN` 0.28 / 1.0, `CLOSE` 0.24 / 1.0, `RELEASE` 0.30 / 0.85, `FIT` 0.18 / 1.0, `PANEL_IN` 0.18 / 1.0, `REFIT` 0.22 / 1.0, `COMPARE` 0.24 / 1.0, `CAMERA` 0.30 / 1.0, `REORDER` 0.18 / 1.0, `BLEND` 80 ms, `PANEL_OUT` 100 ms, `CLOSE_FADE` 120 ms, `ZOOM_TAU` 40 ms.

### Transition coordinator

The coordinator lives in `fm-shell::transition`. It has at most one flight per window and holds `SurfaceFrame` handles, which keep textures alive.

```rust
pub enum Phase { Idle, Opening, Dragging, Settling, Closing }

pub struct Flight {
    item: ItemId, phase: Phase,
    centre: [Animated; 2], width: Animated, crop: [Animated; 4], radius: Animated,
    frame: SurfaceFrame, next: Option<(SurfaceFrame, Eased)>,
}

pub trait MorphEndpoint {
    fn rect_for(&self, item: ItemId) -> Option<Rect>;          // physical px, None gives the fade
    fn content_rect_for(&self, item: ItemId) -> Option<Rect>;
    fn frame_for(&self, item: ItemId) -> Option<SurfaceFrame>;
    fn reveal(&mut self, item: ItemId);
    fn set_hidden(&mut self, item: Option<ItemId>);
}

impl FlightCoordinator {
    pub fn open(&mut self, item: ItemId, from: &mut dyn MorphEndpoint, to: &mut dyn MorphEndpoint);
    pub fn close(&mut self, item: ItemId, from: &mut dyn MorphEndpoint, to: &mut dyn MorphEndpoint);
    pub fn step(&mut self, s: Step, ends: &Endpoints) -> Option<FlightDraw>; // MediaQuad and scrim
    pub fn finish(&mut self);
}
```

The grid, list, filmstrip, audio bar and canvas implement `MorphEndpoint`. The target rectangle is read again on each frame, so a resize or late layout moves the target.

| During | Event | Result |
| --- | --- | --- |
| Opening | Esc or back | Target becomes the cell. Place and speed carry on |
| Opening | Next, previous | Flight ends at once, then a cut to the new item |
| Opening | Any other command | Runs normally |
| Closing | Open the same item | Target becomes the canvas |
| Closing | Open another item | First flight ends, a new one starts |
| Any | Press on the flying picture | `Dragging` from its current place |
| Any | Window move, minimise, scale change, lost device | Flight ends at its target |

State, focus, counter and accessibility tree switch on the first frame of a flight. During opening the browser texture stays as it was and is only repainted when a thumbnail arrives. During closing the browser takes input and repaints like normal. Textures for the flight come from 02: `MediaSurface::frame()` for images, video, covers, 3D and splats alike, so the coordinator has no media specific code.

## 9. Changes to ui-spec.md

For the agent that edits the spec. Section numbers are those of `docs/design/ui-spec.md`.

| Where | Change |
| --- | --- |
| 1, principle 4 | Replace "Nothing moves the media except the user." with "Nothing moves the media except the user. Opening, closing, zooming and changing the layout are the user's actions, and the media may move to its new place because of them." Keep the second sentence |
| 1, Excluded | Remove "springs". Replace "scaling on hover" with "scaling on hover, movement that overshoots after a click, stretching or distorting media" |
| 3, reason for one window | Replace "one window makes it a single frame change with nothing to place, focus or lose behind another window" with "one window lets the chosen frame grow into the viewer and return to its place, with nothing to place, focus or lose behind another window. The new mode takes input from the first frame" |
| 3, after "scrolls it into view only if it is off screen." | Add "The scroll is instant and happens before the closing movement starts. The item's place in the grid stays empty while the item is open or moving." |
| 3, Window rules, third rule | Add "The first frame shows the media and a plain title strip. Names and buttons join on the next frame." |
| 3, Title strip per OS, Linux | Add "Dropping files on a native Wayland window arrives with a later window library release." |
| 7, Listing and files | Replace "Each step swaps without a fade or a change of position." with "Each step swaps without a change of position. A step that arrives while the item is still moving blends over 80 ms, and later steps swap without a fade." |
| 9, Trackpad | Add "A two finger swipe down or a pinch in below the fitted size closes the item, on systems that report gesture start and end." |
| 9, Touch | Add "Swipe down closes a fitted item." |
| 12, opening text | Replace "Durations are maximums. Values live in one file." with "Motion shows where an item came from and where it went. It never delays input: the new state is active on the first frame, and every movement can be interrupted, reversed or skipped. Spring values are given as response in seconds and damping ratio. Values live in one file." |
| 12, "Never animated" paragraph | Replace with the two paragraphs below |
| 12, reduced motion paragraph | Replace with the paragraph below |
| 12, Latency targets | Replace the row "Browser from viewer" with three rows: "Open or close, first movement: next displayed frame", "Browser usable after closing starts: next displayed frame, with cached thumbnails", "Opening morph: no missed frame in 95% of openings on the reference machine at 120 Hz" |
| 13, Appearance | Add "motion (follow the system, on, reduced, off), animation speed 0.5x to 2x, morph when opening with a key" |
| 14 | Add "Overlay layer above the browser and below the viewer controls, frame callback with predicted display time, same texture handles in cells, flight and canvas" |
| 16 | Remove decisions 2 and 4: marks live in the local catalogue (01), and video ships in the base download with an LGPL libmpv loaded on demand (02) |

New rows and replacements for the table in section 12:

| What | Duration | Easing |
| --- | --- | --- |
| Browser to viewer, Look | Spring 0.28 | damping 1.0 |
| Viewer to browser | Spring 0.24 | damping 1.0 |
| Viewer to browser without a place to return to | 120 ms, scale to 0.94 with a fade | ease out |
| Entering and leaving full screen | 0 (the OS may animate its own window) | none |
| Fit mode change, 100% toggle | Spring 0.18 | damping 1.0 |
| Wheel or key zoom step | 95% in 120 ms, retargets at once | exponential |
| Hold for 100% | 0 | none |
| Edge panel in | Spring 0.18, slides 16 px with a fade | damping 1.0 |
| Edge panel out | 100 ms fade, slides 8 px | ease out |
| Reordering by drag | Spring 0.18 | damping 1.0 |
| 3D preset views and focus | Spring 0.30 | damping 1.0 |
| Thumbnail to full picture, video or 3D view while moving | 80 ms blend | linear |
| Media refit after pinning a panel | Spring 0.22 | damping 1.0 |
| Enter and leave compare | Spring 0.24 | damping 1.0 |
| Release after dragging an item away | Spring 0.30, starts at the pointer's speed | damping 0.85 |

The first four rows replace "Browser to viewer and back, entering full screen". Rows five to seven replace "Fit mode change, 100% toggle, zoom step". "Item to item in the viewer: 0" stays.

Text for "Never animated":

> Never animated: the change from one item to the next, thumbnails arriving, list changes after a refresh, counters, scrubbing, anything on launch. Movement after a click or key does not overshoot. Movement after a throw may overshoot slightly. A movement that is reversed or redirected continues from its current place and speed.
>
> Opening morph: the thumbnail itself moves from its place in the grid to the fitted place in the viewer, above both. The grid fades to the canvas colour behind it. Larger versions of the picture replace the thumbnail as they arrive, and the movement never waits for them. Next, previous or any other command during the movement takes effect at once.

Text for reduced motion:

> With reduced motion set in the OS, items open and close with an 80 ms fade and no movement. Zoom, fit, panel and 3D view changes are immediate, other fades take 80 ms, and smooth scrolling is off. 3D animation and animated images start paused. Direct dragging still follows the pointer.

The rule that settles 02's last open question: opening and closing use the morph, input goes to the new mode from the first frame, and item to item stays a cut.

## 10. Accessibility and languages

### AccessKit

- `accesskit_winit` 0.34.3 starts with the window but builds a tree only after a screen reader asks. Start it after the first present.
- Widgets of the kit get their nodes from egui. The canvas and the grid add their own through `Context::accesskit_node_builder`.
- Canvas: role image, label from file name, size and description. Value text carries zoom and page.
- Grid: role list box with row and column counts and the total. Only visible cells and the focused cell have nodes, each with its position in the set (`37 of 412`). Moving focus with the keyboard scrolls first, so the focused node always exists.
- One live region per window. Item changes wait 300 ms and only the last is spoken. Errors are spoken at once.
- Node ids of cells are hashes of `ItemId`, so a refresh does not move the reader's focus.
- The kittest suite fails when an interactive widget has no name.
- Manual checks with Narrator, VoiceOver and Orca are part of M6, since no CI test covers what a reader says.

### Languages

- `locales/<lang>/<area>.ftl`, with the same areas as the command files. English is linked in. Others load from the program folder after the first frame.
- `fluent-bundle` 0.16.0 with `fluent-langneg` 0.14.2 and `sys-locale` 0.3.2. A macro `t!("viewer-last-item")` checks ids at compile time against the English files through a table made by `xtask gen-text`.
- `xtask check-text` fails on missing ids, unknown ids and differing arguments.
- A developer language `xx` lengthens every text by 40% and is used in snapshots to find clipped labels.
- Sizes, dates and times are formatted in one module with the system's regional settings.
- Scripts beyond Latin, Greek and Cyrillic draw with system fonts. Translations into Arabic and Hebrew wait for bidirectional text in egui.

### Scale and contrast

UI scale runs from 75% to 200% in steps of 5 on top of the monitor scale. The layout chooses the narrow browser by logical width, so 200% in a small window takes that path without extra rules. The high contrast theme follows the system setting and swaps the `Colors` table, the line width and overlay opacity.

## 11. UI tests

| Level | Needs | Runs on | Covers |
| --- | --- | --- | --- |
| Pure logic | Nothing | All three systems, each push | Springs, clock, edge panel and gesture machines, grid layout, selection, keymap, `place_open`, Esc order, coordinator with a fake endpoint |
| Component and screen queries | egui on the CPU, no GPU | All three, each push | `egui_kittest` finds widgets by role and name, clicks, types and checks the returned commands |
| Snapshots | lavapipe | Linux only, each push | Gallery and main screens at scale 1 and 2, both themes, language `xx` |
| Composed frames | lavapipe and WARP, `fm-gpu-test` | Linux and Windows, when rendering or shell code changes | Browser, scrim, flight at five positions, chrome |
| Whole program | WARP, lavapipe, Metal | All three, each push to `main` and labelled pull requests | `--exit-after-first-frame`, `--script <file>` that replays named commands, idle frame count |

- Snapshots are taken on one system with one driver, because fonts and drivers differ by a few levels elsewhere. The limit is kittest's default threshold. The approved pictures are updated by a workflow run with an `update-snapshots` input, which commits to the pull request branch, so nobody needs a GPU driver that matches CI.
- `--script` makes the program testable without a pointer: `open corpus/a.jpg; wait idle; run nav.next; expect counter "2 / 5"`. It exists only with the `automation` feature.
- Window snap, traffic lights, drag and drop, input methods and real refresh rates cannot be checked on hosted runners. `docs/testing/manual.md`, written in M6, holds that list.

## 12. Workspace

### Crates

Names follow 01 and 02. New here: `fm-model`, `fm-motion`, `fm-ui`, `fm-platform`, `fm-shell`, `fastmedia`, `fastmedia-cli`.

| Crate | Purpose | Depends on (ours) | Main external crates |
| --- | --- | --- | --- |
| `fm-core` | Types, traits, errors, cancel, timeline marks | | `bytes`, `bitflags`, `thiserror`, `async-trait`, `tokio-util`, `blake3` |
| `fm-color` | Curves, matrices, ICC, tone curves on the CPU | | `moxcms`, `glam` |
| `fm-motion` | Springs, clock, tokens | | |
| `fm-config` | Paths, settings, keymap files, state, logs | `fm-core` | `serde`, `toml`, `toml_edit`, `directories`, `tracing-subscriber` |
| `fm-instance` | Single instance channel | | `interprocess`, `postcard` |
| `fm-decode` | Still picture decoders and resize | `fm-core`, `fm-color` | `zune-jpeg`, `png`, `gif`, `image-webp`, `fast_image_resize`, `kamadak-exif` |
| `fm-isolate` | Worker protocol, shared memory, sandbox | `fm-core` | `postcard`, `windows-sys`, `rustix` |
| `fm-worker` (program) | Decoders for risky formats | `fm-core`, `fm-isolate`, `fm-decode` | `resvg`, `rawler`, `ufbx` |
| `fm-vfs` | Local files, listing, sorting, watching, archives | `fm-core` | `notify`, `rayon`, `zip` |
| `fm-net` | copyparty, SFTP and later protocols | `fm-core`, `fm-vfs` | `tokio`, `reqwest`, `rustls`, `russh`, `russh-sftp` |
| `fm-db` | SQLite, catalogue, journal, secrets | `fm-core` | `rusqlite`, `keyring` |
| `fm-cache` | Memory cache, thumbnail store, originals | `fm-core`, `fm-db` (feature `disk`) | `jpeg-encoder` |
| `fm-meta` | EXIF, XMP, tags | `fm-core` | `nom-exif`, `lofty`, `quick-xml` |
| `fm-model` | 3D scene and splat data, importers, camera maths. No GPU | `fm-core` | `gltf`, `mikktspace`, `meshopt`, `stl_io`, `tobj`, `ply-rs-bw`, `glam` |
| `fm-engine` | Scheduler, sets, prefetch, file operations, events | All engine crates above | `crossbeam-channel`, `arc-swap`, `trash` |
| `fm-gpu` | Device, surface, staging, budget, shader library, first pipeline | `fm-core`, `fm-color` | `wgpu`, `windows`, `ash` |
| `fm-scene` | Frame passes, `MediaQuad`, layers, thumbnails, waveform | `fm-gpu`, `fm-color` | |
| `fm-canvas` | Image canvas, tiles, compare, panorama | `fm-scene` | |
| `fm-mpv-sys` | libmpv binding | | `libloading` |
| `fm-video` | Player, frame port, interop, frame extractor | `fm-scene`, `fm-mpv-sys` | `windows`, `ash`, `objc2` |
| `fm-3d` | Mesh renderer and thumbnails | `fm-scene`, `fm-model` | |
| `fm-splat` | Splat renderer | `fm-3d` | `wgpu-3dgs-viewer` |
| `fm-ui` | Theme, fonts, icons, text, components | `fm-core`, `fm-motion` | `egui`, `egui_system_font_provider`, `fluent-bundle` |
| `fm-platform` | Title strip, open events, menus, drag out, file clipboard, associations, system preferences | `fm-core` | `winit`, `windows`, `objc2`, `muda`, `drag`, `ashpd`, `mundy`, `souvlaki` |
| `fm-shell` | Event loop, state, commands, screens, coordinator, egui host | All above except programs | `egui-winit`, `egui-wgpu`, `accesskit_winit`, `rfd`, `arboard` |
| `fastmedia` (program) | `main`, start order, manifest, icon, features | `fm-shell`, `fm-engine`, `fm-instance` | `embed-manifest` |
| `fastmedia-cli` (program) | Scripts and batch commands | `fm-engine` | `clap` |
| `fm-testkit`, `fm-gpu-test`, `fm-bench` | Fakes, headless device, benchmarks. Never shipped | as needed | `proptest`, `nv-flip`, `criterion` |
| `xtask` | Native libraries, icons, text tables, corpus, packages | | `sha2`, `ureq`, `zip` |

`fuzz/` is its own workspace on nightly. `fm-shell`, `fm-ui` and `fm-platform` have no media decoders, and `fm-engine` has no GPU or UI crate below it. An `xtask check-deps` step reads `cargo metadata` and fails if that changes.

### Features

Set on `fastmedia` and passed down.

| Feature | Default | In releases | Brings |
| --- | --- | --- | --- |
| `video` | off | on | `fm-video` |
| `model3d` | off | on | `fm-3d`, importers |
| `splat` | off | on after X9 of 02 | `fm-splat`, implies `model3d` |
| `copyparty`, `sftp` | off | on | `fm-net`, tokio, TLS, SSH |
| `avif`, `jxl`, `tiff`, `exr`, `archive`, `worker` | on | on | As in 01 |
| `heic-rust`, `extra-formats`, `sqlite-system` | off | off | As in 01 |
| `shader-reload`, `gpu-trace`, `automation` | off | off | Development and CI |
| `full` | off | used by release builds | `video`, `model3d`, `splat`, `copyparty`, `sftp` |

### Root manifest

```toml
[workspace]
resolver = "3"
members = ["crates/*", "apps/*", "xtask"]
default-members = ["apps/fastmedia"]
exclude = ["fuzz"]

[workspace.package]
version = "0.1.0"
edition = "2024"
rust-version = "1.101"
license = "MIT OR Apache-2.0"
repository = "https://github.com/udaysinh-git/FastMedia"

[workspace.dependencies]
# interface
egui = { version = "=0.38.1", default-features = false }
egui-winit = { version = "=0.38.1", default-features = false, features = ["accesskit", "wayland", "x11"] }
egui-wgpu = { version = "=0.38.1", default-features = false }
egui_system_font_provider = "=0.38.1"
egui_kittest = { version = "=0.38.1", features = ["wgpu", "snapshot"] }
winit = { version = "=0.30.13", default-features = false, features = ["rwh_06", "x11", "wayland", "wayland-dlopen"] }
accesskit = "0.25.2"
accesskit_winit = "0.34.3"
raw-window-handle = "0.6.2"
rfd = "0.18.0"
arboard = "3.7.0"
muda = "0.22.3"
drag = "2.2.0"
mundy = "0.2.3"
souvlaki = "0.9.3"
fluent-bundle = "0.16.0"
fluent-langneg = "0.14.2"
unic-langid = "0.9.6"
sys-locale = "0.3.2"
# gpu, named by fm-gpu only
wgpu = { version = "=30.0.2", default-features = false, features = ["std", "parking_lot", "wgsl"] }
glam = "0.33"
bytemuck = "1.25.2"
wgpu-3dgs-viewer = "=0.8.0"
moxcms = "0.9.3"
# platform
windows = "0.62.2"
windows-sys = "0.61.2"
objc2 = "0.6.5"
objc2-app-kit = "0.3.2"
ashpd = "0.14.3"
libloading = "0.9.1"
interprocess = "2.4.11"
# engine
zune-jpeg = "0.5.19"
fast_image_resize = "6.2.0"
kamadak-exif = "0.6.2"
rusqlite = { version = "0.44.0", features = ["bundled"] }
notify = "9.0.1"
rayon = "1.12.0"
crossbeam-channel = "0.5.17"
arc-swap = "1.9.5"
blake3 = "1.8.9"
tokio = { version = "1.55.0", default-features = false }
tokio-util = { version = "0.7.20", default-features = false }
reqwest = { version = "0.13.5", default-features = false }
rustls = "0.23.49"
russh = "0.67.1"
russh-sftp = "4.0.0"
keyring = "4.2.0"
gltf = "1.4.1"
lofty = "0.26.0"
trash = "5.4.2"
# general
serde = { version = "1.0.230", features = ["derive"] }
toml = "1.2.3"
toml_edit = "0.25.22"
directories = "6.0.0"
thiserror = "2.0.24"
tracing = "0.1.45"
tracing-subscriber = { version = "0.3.24", default-features = false }
bitflags = "2.13.2"
bytes = "1.12.2"
smallvec = "1"
async-trait = "0.1.95"
pollster = "1.0.3"
clap = { version = "4.6.10", features = ["derive"] }
# tests and tools
insta = "1.49.0"
proptest = "1.12.0"
criterion = "0.8.2"
tempfile = "3.27.0"
sha2 = "0.11.3"
ureq = "3.6.1"
zip = "9.10.1"
embed-manifest = "1.5.1"
```

`fm-gpu` turns on `dx12` and `vulkan` on Windows, `metal` on macOS, and `vulkan` and `gles` on Linux. The winit and egui feature names were read from their manifests, the wgpu names come from 02. `windows` stays at 0.62, since wgpu-hal 30 and egui 0.38 use it and the interop calls exchange its types. `glam` stays at 0.33 to match the splat crate.

### Toolchain, lints, formatting

```toml
# rust-toolchain.toml
[toolchain]
channel = "1.101.0"
components = ["rustfmt", "clippy"]
profile = "minimal"
```

The technical minimum is 1.95, set by egui. `rust-version` still equals the pin, because an older compiler that nobody tests is a promise we would break. Raise both in one pull request, about every second Rust release.

```toml
[workspace.lints.rust]
unsafe_code = "deny"
unsafe_op_in_unsafe_fn = "deny"
unused_must_use = "deny"

[workspace.lints.clippy]
all = { level = "warn", priority = -1 }
unwrap_used = "warn"
dbg_macro = "warn"
todo = "warn"
print_stdout = "warn"
undocumented_unsafe_blocks = "deny"
await_holding_lock = "deny"
```

- Crates that may allow unsafe code: `fm-gpu`, `fm-video`, `fm-mpv-sys`, `fm-platform`, `fm-isolate`, `fm-instance`. `xtask check-deps` holds this list.
- CI runs clippy with warnings as errors. Local runs only warn.
- `rustfmt.toml` holds `max_width = 100` and `use_field_init_shorthand = true`. Everything else is the default.

### Profiles

```toml
[profile.release]
opt-level = 3
lto = "thin"
codegen-units = 1
panic = "unwind"              # the engine catches decoder panics
debug = "line-tables-only"
split-debuginfo = "packed"
strip = "none"                # release.yml stores the symbols, then strips

[profile.package]             # package.yml, start-up and frame tests
inherits = "release"
lto = "off"
codegen-units = 16

[profile.dev]
debug = "line-tables-only"

[profile.dev.package]         # tests that decode pictures need these fast
zune-jpeg = { opt-level = 3 }
png = { opt-level = 3 }
fast_image_resize = { opt-level = 3 }
moxcms = { opt-level = 3 }
```

Size is left at `opt-level = 3`, since pixel loops matter more than a few megabytes. Compare `"s"` for `fm-shell` and `fm-ui` in M6.

### Keeping local checks small

Developers run `cargo check`, `cargo fmt` and tests of small crates. Everything else goes to CI.

```toml
# .cargo/config.toml in the user's home folder, never in the repository
[build]
jobs = 3
target-dir = "F:/cargo-target/fastmedia"
```

- Check one crate: `cargo check -p fm-ui`. Never use `--workspace` or `--all-features` locally.
- The default features leave out video, 3D, splats, tokio, TLS and SSH. A plain check of `fastmedia` still builds wgpu, egui and SQLite once.
- `fm-motion`, `fm-core`, `fm-config`, `fm-vfs`, `fm-model` and `fm-color` do not touch wgpu or egui.
- All worktrees share one target folder. Cargo locks it, so two agents on one machine wait for each other and never run two builds at once. That is wanted on 16 GB.
- Set `rust-analyzer.check.command` to `check`, limit it to the open crate, and turn it off while agents work.
- After a pull from `main`, only changed crates are checked again, since dependency versions are locked.

## 13. GitHub Actions

Create these in M0: `ci.yml` and `package.yml`. `media-libs.yml` comes with M3, `nightly.yml` with M1, `advisories.yml` with M1, `release.yml` with M6.

### ci.yml

| Job | Runner | Steps |
| --- | --- | --- |
| `changes` | `ubuntu-slim` | Compares paths, sets `rust`, `gpu` and `docs` outputs |
| `quick` | `ubuntu-slim` | `cargo fmt --check`, `cargo deny check`, `xtask check-deps`, `xtask check-text` |
| `linux` | `ubuntu-24.04` | clippy with `full` and all targets, nextest, kittest and snapshots on lavapipe |
| `windows` | `windows-2025` | `cargo check` with `full`, nextest, composed frames on WARP |
| `macos` | `macos-26` | `cargo check` with `full`, nextest |
| `smoke` | `windows-2025`, `ubuntu-24.04`, `macos-26` | Builds `fastmedia` with the dev profile and opens three corpus files with `--exit-after-first-frame` |
| `ci-ok` | `ubuntu-slim` | Needs all jobs. The only required check |

```yaml
name: ci
on:
  pull_request:
  push: { branches: [main] }
permissions: { contents: read }
concurrency:
  group: ci-${{ github.ref }}
  cancel-in-progress: ${{ github.event_name == 'pull_request' }}
env:
  CARGO_INCREMENTAL: 0
  CARGO_PROFILE_DEV_DEBUG: line-tables-only
  RUSTFLAGS: -D warnings
jobs:
  linux:
    needs: changes
    if: needs.changes.outputs.rust == 'true'
    runs-on: ubuntu-24.04
    timeout-minutes: 30
    steps:
      - uses: actions/checkout@<commit of v7.0.1>
      - run: sudo apt-get update && sudo apt-get install -y libwayland-dev libxkbcommon-dev libdbus-1-dev libmpv2 xvfb
      - uses: Swatinem/rust-cache@2201cc584a476d1b508be977bbe4b7d1c7a52e9c # v2.9.3
        with:
          shared-key: linux
          save-if: ${{ github.ref == 'refs/heads/main' }}
      - uses: taiki-e/install-action@<commit of v2.91.10>
        with: { tool: nextest@0.9.154 }
      - run: cargo xtask fetch-native mesa-ci
      - run: cargo clippy --workspace --all-targets --features fastmedia/full --locked
      - run: cargo nextest run --workspace --features fastmedia/full --locked
      - if: failure()
        uses: actions/upload-artifact@<commit of v7.0.2>
        with: { name: snapshots-linux, path: "**/snapshots/**/*.new.png", retention-days: 3 }
  ci-ok:
    if: always()
    needs: [changes, quick, linux, windows, macos, smoke]
    runs-on: ubuntu-slim
    steps:
      - if: contains(needs.*.result, 'failure') || contains(needs.*.result, 'cancelled')
        run: exit 1
```

`rustup` on the runners reads `rust-toolchain.toml`, so no toolchain action is needed. A job skipped by the path filter counts as success in `ci-ok`. The Linux package names are to be confirmed in M0.1.

### package.yml

- Runs on pushes to `main`, on pull requests with the label `build`, and by hand with an `os` input.
- Matrix: `windows-2025` x64, `macos-26` arm64, Linux x64 in an `ubuntu:22.04` container on `ubuntu-24.04`. ARM64 for Windows and Linux joins in `nightly.yml`.
- Steps: fetch native libraries, `cargo build --profile package --features full`, collect files into `FastMedia-<version>-<os>-<arch>`, zip or tar, upload with `retention-days` 3 for pull requests and 7 for `main`.
- A second job on a clean `windows-2025` runner downloads the zip and opens the corpus files, which finds missing DLLs.
- The start-up benchmark of 01 compares this build with the base commit.

### Caching

One cache per system, about 1.5 GB, written only from `main`. clippy, tests and smoke share the `shared-key`. Package builds use a second key and are saved only by pushes to `main`. Native libraries are cached by the hash of `native/lock.toml`. Together this stays under the 10 GB limit.

### libmpv

`native/lock.toml` lists URL, size and SHA-256 for each file. `cargo xtask fetch-native <set>` downloads, checks and unpacks into `target/native/`. The program loads the library at run time, so checks, clippy and most tests need no download.

| System | Development and first releases | Later |
| --- | --- | --- |
| Windows x64, ARM64 | LGPL libmpv archives of mpv's own 0.42.0 release | Own build if the codec question in research 06, section 2.5 asks for it |
| Linux | `libmpv2` package for tests, own LGPL build in the 22.04 container for the AppImage | The library in the Flatpak |
| macOS arm64 | Own Meson build in `media-libs.yml`, published as assets of a `media-libs-<date>` release | same |

The zhongfly builds of research 06 stay as a second source in a comment of the lock file. The official archive is preferred because the mpv project publishes it with each release.

## 14. Reconciling the three studies

| Topic | 01 | 02 | Rule |
| --- | --- | --- | --- |
| Premultiplied alpha | Decoders give straight alpha, renderer premultiplies | Decode threads write premultiplied rows | Decoders give straight alpha. The conversion step on the decode thread, which uses `fm-color` and writes into staging memory, premultiplies |
| Colour conversion | Renderer applies the profile | `moxcms` on decode threads | The same conversion step does it. `PixelBuf` keeps the file's own values for the colour picker |
| Thumbnail sizes | Tiers 320 and 640 on disk | Texture buckets 128, 256, 512, 640 | Both. The engine decodes the stored tier with reduced scale and resizes to the bucket. `thumb()` takes a bucket |
| Tile border | 2 px | 4 px | 4 px, as the constant `fm_core::TILE_BORDER` |
| 3D data | Payload defined by the renderer | `Scene` in the renderer, filled by engine importers | New crate `fm-model` without GPU code, used by both |
| Uploader | Trait implemented by the renderer | Staging pool | Trait in `fm-core`, implementation in `fm-gpu`, headless version in `fm-testkit` |
| Full picture request | 250 ms at rest | 300 ms at rest | 250 ms, decided by the engine alone |
| Milestone names | M0 to M10 | A to F | This file's M0 to M6. Section 15 names the older ids |
| Experiment names | E1 to E10 | X1 to X9, with some mentions of E1, E6 and E7 that mean X1, X6 and X7 | E, X and P (this file) keep their letters |
| Cell drawing | Grid asks for thumbnails it draws | Renderer draws plates and thumbnails | As in 02. `fm-ui` computes layout, `fm-scene` draws pictures |
| Splat licence and version | Not covered | 0.8.0 | 0.8.0, agreed |
| `rust-version` | 1.91 | Not covered | 1.101 |

## 15. Build plan

### Rules for parallel work

1. A task owns the folders and files listed. It changes no others. If it needs a change elsewhere, that is a separate small pull request, merged first.
2. The root `Cargo.toml`, `Cargo.lock`, `ci.yml` and `deny.toml` belong to the coordinator. M0.1 lists all dependencies of the plan in the workspace table, and each crate's manifest names only what its code uses.
3. On a conflict in `Cargo.lock`, take the version from `main` and run `cargo metadata --format-version 1`. It adds what is missing and updates nothing else. Never run `cargo update` in a task.
4. Interfaces come before code: the first pull request of each milestone holds only traits, types and stubs in the crates that meet. The sketches in the three architecture files are the starting point.
5. One branch and one worktree per task. Each task ends with green `ci-ok`, tests for its rules, and texts and commands in its own area files.
6. Four tasks at a time at most. A wave says what must be merged first, so a wave with eight tasks is worked off by four agents in two rounds. CI allows 20 jobs, five of them on macOS.
7. Tasks marked "hardware" need a person's machine for the last check. They merge when CI is green and keep an open issue until the report exists.

### M0: skeleton, green CI, one picture in a window

M0.1 runs alone. M0.2 to M0.5 run in parallel. M0.6 joins them.

| Task | Owns | Work | Accepted when CI shows |
| --- | --- | --- | --- |
| M0.1 Workspace | Root files, `.github/workflows/ci.yml`, `deny.toml`, `native/`, `corpus/` with three pictures, a manifest and stub for every crate, `xtask` (`check-deps`) | Section 12 and 13 as files. Licence texts. Stubs hold the shared types named in 01, 02 and here | `ci-ok` green on three systems. A test pull request with a format error is red |
| M0.2 Core and first decoders | `crates/fm-core`, `crates/fm-decode`, `crates/fm-testkit` | Types, `Cancel`, `Limits`, `ByteSource`, `Timeline`, sniffing, JPEG with EXIF thumbnail and reduced scale, PNG | Unit tests, golden tests on the corpus, a cancelled decode returns within one band |
| M0.3 Device and first pipeline | `crates/fm-gpu`, `crates/fm-gpu-test` | 02 tasks A1, A4, A5: device by backend order, surface, `ShaderLibrary`, `first.wgsl`, headless test device | Reference picture equal on lavapipe and WARP, shader test fails on a broken shader |
| M0.4 Window and loop | `crates/fm-shell`, `crates/fm-platform`, `apps/fastmedia` | Start order, hidden window, wake, redraw rules, `--exit-after-first-frame`, `--timing-json`, manifest. Uses a generated picture until M0.6 | Program starts, presents one frame and exits with code 0 on three systems. Idle test counts no frames for 5 s |
| M0.5 Packages | `.github/workflows/package.yml`, `packaging/`, `xtask/src/package.rs` | Zip, tar and unsigned app bundle, clean runner test | Three artifacts, and the zip starts on a clean Windows runner |
| M0.6 Join | `crates/fm-shell/src/startup.rs`, `apps/fastmedia/src/main.rs`, smoke job | Decode thread, GPU thread and window side by side, picture fitted in the window | `fastmedia a.jpg --exit-after-first-frame` works on three systems, screenshot equals the reference on lavapipe, timing file has all six marks |

After M0.6 a person runs the package build 20 times on the reference laptop. This is experiment E2, X1 and P1 in one.

### M1: viewer

M1.0 is one small pull request with the interfaces: `Demand`, snapshots, events, `Uploader`, `SurfaceFrame`, `MediaQuad`, `MediaSurface`, `MediaView`, `CommandDef`, empty command and text files for every area. Then two waves.

| Task | Wave | Owns | Work | Accepted when CI shows |
| --- | --- | --- | --- | --- |
| M1.1 Decoders | 1 | `fm-decode` | WebP, GIF first frame, BMP and small formats, limits, orientation, ICC through `fm-color`, benchmark E1 | Golden tests, damaged files give errors and no panic |
| M1.2 Listing | 1 | `fm-vfs` | Local lister, natural sort, entry store, snapshots | Sort property tests, 100,000 generated files listed under the benchmark limit |
| M1.3 Scheduler | 1 | `fm-engine`, `fm-cache` | Pools, `Demand`, prefetch, memory cache, events and wake | Simulated clock tests, held key starts no full decode |
| M1.4 Colour and canvas | 1 | `fm-color`, `fm-canvas` | 02 tasks A6 to A9: transform, filters, mips, pixel grid, checkerboard, matrix profiles | References at 25, 100, 200, 300, 800 and 4800% |
| M1.5 Staging and scene | 1 | `fm-gpu`, `fm-scene` | A2, A3, B1, B2: staging pool, two layers, final pass, `MediaQuad` | 24 MP pattern arrives intact, text over picture reference |
| M1.6 Motion | 1 | `fm-motion` | Section 8 springs, clock, tokens | Same end value at 60, 120 and 240 steps, speed continuous after a new target |
| M1.7 Kit base | 1 | `fm-ui` (`theme`, `widgets`, `text`, gallery) | Tokens, fonts, icons, buttons, tooltip, menu, notice, dialog, truncation | Contrast test, gallery snapshots, kittest names |
| M1.8 Host | 1 | `fm-shell/src/{host,frame,window}` | egui on frame 2, marker split, repaint rules, several windows, lost device | Marker test, video style redraw runs no egui pass, idle test |
| M1.9 Commands and input | 2 | `fm-shell/src/{input,commands/mod.rs,commands/app.rs}`, `fm-config` | Registry, contexts, default keymap, gestures, settings and state files | Keymap snapshot, conflict report, gesture tests with a fake clock |
| M1.10 Viewer screen | 2 | `fm-shell/src/viewer`, `commands/{nav,view,image}.rs` | `ImageView`, title strip contents, counter, fit modes, zoom, pan, hold, full screen, status line, error states | Script opens a folder, moves, zooms, wraps at the end. Snapshots of strip and states |
| M1.11 Windows frame | 2 | `fm-platform/src/windows` | Subclass, snap, borders, dark frame. Hardware check on Windows 10 and 11 | Test sends `WM_NCHITTEST` for each zone and compares the answers |
| M1.12 macOS and Linux frame | 2 | `fm-platform/src/{macos,linux}` | Traffic lights, open events, menu bar, decorations, activation token | Bundle opened with `open -a` shows the file, X11 run under xvfb |
| M1.13 Instance | 2 | `fm-instance`, `fm-shell/src/open.rs` | Channel, collection of files, `place_open` | Two processes, five files arrive as one set |
| M1.14 Benchmarks | 2 | `fm-bench`, `.github/workflows/{nightly,advisories}.yml` | Start-up comparison, decode trend, `StartupGuard` | A build slowed on purpose is reported |

Milestone check: a double click on a 24 MP JPEG shows it, arrows move through 1,000 files, and the timing report from the reference laptop is under 150 ms warm or names the stage that is over.

### M2: browser

M2.0 holds interfaces: `MorphEndpoint`, grid data, catalogue calls, file operation calls.

| Task | Wave | Owns | Work | Accepted when CI shows |
| --- | --- | --- | --- | --- |
| M2.1 Database | 1 | `fm-db` | SQLite helper, writer thread, migrations, catalogue with marks and progress | Migration and crash tests |
| M2.2 Thumbnail store | 1 | `fm-cache` | Tiers, encode, eviction, E5 | Eviction test, nightly benchmark |
| M2.3 Grid and list components | 1 | `fm-ui/src/{grid,list,filmstrip}` | Layout, keys, selection, rectangle selection | 100,000 fake items: layout under 1 ms per frame in the benchmark, selection property tests |
| M2.4 Thumbnail drawing | 1 | `fm-scene`, `fm-gpu/src/budget.rs` | B3, B4: array pages, upload limits, budget | Reference picture, budget never exceeded |
| M2.5 Coordinator | 1 | `fm-shell/src/transition` | Phases, interruption table, frame log | Each row of the table as a test with a fake clock |
| M2.6 Thumbnail pipeline | 2 | `fm-engine/src/thumbs`, `fm-decode/src/thumb.rs` | Lanes by visible range, buckets, cancel | Scrolled past rows are cancelled |
| M2.7 Browser screen | 2 | `fm-shell/src/browser` except `morph.rs`, `commands/browse.rs` | Header, path bar, sort, filter, status bar, Look, empty states | Script test and snapshots at three widths |
| M2.8 Edge panels and filmstrip | 2 | `fm-ui/src/edge.rs`, `fm-shell/src/viewer/edges.rs` | Four edges, pins, filmstrip in the viewer | State machine tests, snapshots |
| M2.9 Morph | 2 | `fm-shell/src/viewer/morph.rs`, `browser/morph.rs` | Endpoints for grid, list, filmstrip and canvas, blend, scrim, drag away | Composed frames at five positions, reverse in flight, reduced motion. Hardware: P3 |
| M2.10 Watching and places | 3 | `fm-vfs`, `fm-shell/src/sidebar.rs`, `commands/places.rs` | Watcher, pending additions, places tree, pinned folders | Random file events equal a relist |
| M2.11 File actions | 3 | `fm-engine/src/ops`, `commands/files.rs`, `fm-platform/src/clipboard` | Copy, move, rename, trash, undo, tag, drag out, clipboard | Undo tests on three systems |
| M2.12 Info panel and metadata | 3 | `fm-meta`, `fm-shell/src/info.rs` | EXIF, XMP, histogram | Metadata snapshots |
| M2.13 Palette, keys, settings | 3 | `fm-ui/src/{palette,settings}.rs`, `fm-shell/src/{palette,settings}.rs`, `fm-config` | Palette, key list, rebinding, settings page, presets | A key change survives a restart, preset snapshots |

`fm-vfs` and `fm-engine` appear in two waves, never twice in one.

Milestone check: 100,000 files scroll with under 4 ms of CPU per frame in the log, a click opens with the morph, Esc in flight reverses it, and nothing is drawn at rest.

### M3: video and audio

| Task | Wave | Owns | Work | Accepted when CI shows |
| --- | --- | --- | --- | --- |
| M3.1 Native libraries | 1 | `native/`, `.github/workflows/media-libs.yml`, `xtask/src/native.rs` | Lock file, fetch, macOS and Linux builds | Hash check fails on a changed file, library loads on three systems |
| M3.2 Binding and player | 1 | `fm-mpv-sys`, `fm-video/src/player` | D1, D2 | Generated clip plays, pauses and seeks |
| M3.3 Frame port and software path | 1 | `fm-video/src/{port,software}` | D3, D4 | Frame numbers match |
| M3.4 Timeline and controller | 1 | `fm-ui/src/{timeline,controller}.rs` | Components with fake data | Snapshots, keyboard seek, announced time |
| M3.5 Video view | 2 | `fm-shell/src/viewer/video.rs`, `commands/playback.rs` | D5, tracks, speed, resume, wheel rule, media keys | Script plays a clip, flight reference with a playing clip |
| M3.6 Audio view | 2 | `fm-shell/src/viewer/audio.rs`, `fm-ui/src/audio.rs` | Cover, queue, browser audio bar | Script and snapshots |
| M3.7 Windows interop | 2 | `fm-video/src/interop/windows.rs` | D6. Hardware: X2 | Pattern through WARP if it allows sharing, fallback chosen when it fails |
| M3.8 Linux interop | 2 | `fm-video/src/interop/linux.rs` | D7. Hardware: X3 | Builds, fallback test |
| M3.9 macOS interop | 2 | `fm-video/src/interop/macos.rs` | D8. Hardware: X4 | Builds, fallback test |
| M3.10 Preview frames | 3 | `fm-video/src/extract.rs`, `fm-engine/src/media_thumbs.rs` | D9, X6 | Known frame returned for a time |
| M3.11 Animated images | 3 | `fm-decode/src/anim`, `fm-canvas/src/anim.rs` | GIF, APNG, WebP, B6 | Timing test with a fake clock |

Run X2 in the first week of M3, before the video view depends on hardware frames.

Milestone check: a 1080p H.264 file plays with its controller, opens and closes with the morph while playing, and a machine without interop still plays on the software path.

### M4: remote places

M4.1 and M4.2 can start during M3, since they share no files with it.

| Task | Wave | Owns | Work | Accepted when CI shows |
| --- | --- | --- | --- | --- |
| M4.1 Worker | 1 | `fm-isolate`, `fm-worker` | Protocol, shared memory, timeouts, SVG | Killed worker gives an error state, next file opens |
| M4.2 Sandbox | 2 | `fm-isolate/src/sandbox` | Limits per system, E4, HEIC through the system | Worker cannot open a file or socket in a test |
| M4.3 Storage and blocks | 1 | `fm-vfs`, `fm-testkit/src/storage` | Streams, `BlockFile`, contract suite | Suite passes on local, memory and faulty storage |
| M4.4 Network base and copyparty | 2 | `fm-net/src/{runtime,session,copyparty}` | Runtime, permits, retry, listing, ranges, server thumbnails, login | Suite against copyparty in a container |
| M4.5 SFTP | 3 | `fm-net/src/sftp` | Agent, keys, host keys, read pipeline, E7 | Suite against OpenSSH in a container |
| M4.6 Places and secrets | 2 | `fm-db/src/places`, `fm-engine/src/places` | Keychain, trust, stored listings, originals cache | Restart keeps places, no secret in any file |
| M4.7 Add a place and states | 3 | `fm-shell/src/places`, `commands/places.rs` | Dialog, trust questions, connection states, fetch line, cache marks, transfers | Snapshots of every state, script against a fake server |
| M4.8 Media streams | 3 | `fm-video/src/stream.rs`, `fm-engine/src/media_stream.rs` | Stream callbacks for libmpv, seek, cancel, E10 | Clip seeks over a slow fake server and closes at once |

Milestone check: a copyparty folder of 1,000 pictures opens, scrolls, morphs and works again offline for cached files. The same test passes over SFTP.

### M5: 3D and panoramas

M5.1 to M5.3 can start after M2.

| Task | Wave | Owns | Work | Accepted when CI shows |
| --- | --- | --- | --- | --- |
| M5.1 Importers | 1 | `fm-model` | glTF, GLB, OBJ, STL, PLY, camera, simplified mesh | Khronos samples give the expected counts, fuzz targets |
| M5.2 Renderer base | 1 | `fm-3d` | E1, E2, E4 of 02, section 15 | Reference pictures |
| M5.3 Panorama | 1 | `fm-canvas/src/panorama`, `fm-shell/src/viewer/panorama.rs` | F1 to F3 of 02 | References for each projection |
| M5.4 Materials and animation | 2 | `fm-3d/src/{material,anim}` | E3, E5, E6 | Sample models, frame at a fixed time |
| M5.5 Model view | 2 | `fm-shell/src/viewer/model.rs`, `commands/model.rs` | Orbit, presets, shading, environments, figures | Script and snapshots, morph with a model |
| M5.6 Large models and thumbnails | 3 | `fm-3d/src/{lod,thumb}`, `fm-engine/src/model_thumbs.rs` | E7, E8 | Generated 20 million triangle mesh loads inside the budget |
| M5.7 Splats | 3 | `fm-splat` | E9 of 02. Hardware: X9 | Small scene on lavapipe |

### M6: packaging and polish

| Task | Wave | Owns | Work | Accepted when CI shows |
| --- | --- | --- | --- | --- |
| M6.1 Windows installer | 1 | `packaging/windows`, `fm-platform/src/windows/assoc.rs` | Inno Setup per user, associations, portable zip, removal | Silent install, open by association, uninstall leaves no keys |
| M6.2 macOS app | 1 | `packaging/macos` | dmg, `Info.plist`, signing order, ad hoc signature | `otool` check finds no outside paths, app opens a file |
| M6.3 Linux packages | 1 | `packaging/linux` | AppImage, tar, desktop file, Flatpak manifest | AppImage runs in a clean container |
| M6.4 Release | 2 | `.github/workflows/release.yml`, `about.toml` | Draft release, checksums, attestations, licence notices | A test tag gives a full draft |
| M6.5 Library and first run | 1 | `fm-shell/src/library`, `browser/empty.rs` | Continue, pinned, recent, presets row, first notice | Script and snapshots |
| M6.6 Image editing | 2 | `fm-engine/src/edit`, `fm-shell/src/viewer/tools`, `commands/edit.rs` | Rotate, flip, crop, resize, save with backup | Lossless rotate keeps pixels, crash in a save keeps the old file |
| M6.7 Accessibility and languages | 2 | `locales/`, `fm-ui` fixes, `docs/testing/manual.md` | Reader checks, high contrast, two translations | `check-text`, snapshots in `xx` and high contrast |
| M6.8 More pictures | 1 | `fm-decode` | AVIF, JPEG XL, TIFF, EXR, RAW previews | Golden tests |
| M6.9 Large images and colour | 2 | `fm-canvas/src/tiles`, `fm-decode/src/tiles`, `fm-gpu/src/color` | C1 to C5, tile source | 100,000 px picture pans without holes. Hardware: X7 |
| M6.10 Speed and size | 3 | Fixes in agreed crates | Start-up, memory, flight log on three machines | Targets of the UI spec, or a listed exception |

First public release: M3 complete plus M6.1 to M6.5 for local files. Remote places follow after M4, 3D after M5. Compare, slideshow options, batch rename, ratings filter, search and HDR on Linux come after 1.0.

### Where the older ids went

| Here | 01 | 02 |
| --- | --- | --- |
| M0, M1 | M0, M1 | A, B1, B2 |
| M2 | M2, M3 | B3, B4, B5 (in M1.8) |
| M3 | M4 animation | B6, D |
| M4 | M5, M6, M7 | stream callbacks |
| M5 | after M1 | E, F1 to F3 |
| M6 | M4 rest, M8 | C |
| After 1.0 | M9, M10 | F4, F5 |

## 16. Prototypes and risks

| Id | Question | Method | If it fails |
| --- | --- | --- | --- |
| P1 | Is the first picture under 150 ms warm, with egui joining on frame 2? | M0.6 build, 20 runs warm and cold, with E2 and X1 | DXIL built in CI, then the CPU first frame |
| P2 | Does the Windows subclass give snap layouts, Alt+Space, borders and touch with winit 0.30? | Small window program before M1.11, on Windows 10 and 11 at 100 and 150% | Patch winit in a fork with one added hook |
| P3 | Does a morph over 500 real thumbnails miss no frame at 120 and 240 Hz, and is the app idle afterwards? | M2.9 with the frame log and PresentMon | Latency 2 in flights, frozen browser texture also while closing |
| P4 | Does acquiring first and drawing in `about_to_wait` lower drag latency? | M1.8, measured with input timestamps in the log | Simple order |
| P5 | Does the marker split keep order for menus, tooltips and nested areas, and do two renderers stay in step with font updates? | Test page in M1.8 | One renderer with a patched `render` that takes a range |
| P6 | Is a grid frame of 200 cells with names under 2 ms of CPU? | M2.3 benchmark on the laptop | Draw names from cached galleys, then as textures per row |
| P7 | How do Arabic, Hebrew, Hindi, Chinese and emoji names look with system fonts? | Snapshot page in M1.7 | Shape file names with a separate text crate and draw them as pictures |
| P8 | Does resizing stay smooth on D3D12 with wgpu 30 and our two layers? | M1.8, drag the border for ten seconds and read the log | Reallocate layers in steps of 128 px |
| P9 | Does Wayland with NVIDIA drivers wake again after an hour idle? | Run by hand on one machine | `Mailbox` for all NVIDIA drivers |

Risks without an experiment:

- egui changes often. Exact pins, two crates that use it, and upgrades in their own pull request limit the work. If the project stopped, the kit's component interfaces could be drawn by another layer, because screens never see egui painting calls.
- egui can grow slower with more text. [Issue 8093](https://github.com/emilk/egui/issues/8093) reports a layout regression. The nightly benchmark of the gallery shows a change after each upgrade.
- winit 0.31 will change window, drag and input events. Only `fm-shell::window`, `fm-shell::input` and `fm-platform` name winit types.
- Four agents can produce four styles. The kit, the `clippy.toml` list, the gallery snapshots and one reviewer for `fm-ui` hold it together.
- CI time grows with each crate. If `ci-ok` passes 15 minutes on a warm cache, move Windows and macOS tests that do not touch the platform to `nightly.yml`.
- libmpv's licence and codec set still need the owner's decision before the first public package.

## 17. Open questions

1. Which machines are the reference: one laptop with an Intel or AMD integrated GPU, one NVIDIA card under Linux, one Mac with Apple silicon?
2. Is a first public release without correct mixed right to left text acceptable?
3. Which application id: `io.github.udaysinh_git.FastMedia`, or a domain the owner controls? It cannot change after the first Flatpak or macOS release.
4. Does the first download contain all FFmpeg decoders, or the reduced set of research 06, section 2.5?
5. Is Windows 10 a supported system? P2 costs more if it is.
6. Is a video cap of 1080p acceptable on machines without interop, as 02 asks?
