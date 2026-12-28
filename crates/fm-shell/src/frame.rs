//! One frame from the redraw request to the present, in the order of 03 section 3.
//!
//! Acquiring the swapchain image can take most of a refresh. Input that arrives in that time would
//! be one frame late, so after a real wait the image is held and the window asks for a second
//! redraw. Every system delivers the queued input before that one. winit runs `about_to_wait`
//! right after a redraw without reading input, so drawing there would gain nothing.

use std::time::{Duration, Instant};

use fm_core::trace::{self, Stage};
use fm_core::{Mark, Size, Timeline};
use fm_gpu::{Acquired, FirstPipeline, Rect, SkipReason, TexturePool, wgpu};
use fm_scene::{FrameCx, Layer, Media, Next, Pane, Scene, ThumbFit, ThumbQuad};

use crate::event_loop::Shared;
use crate::host::{Below, Visible};
use crate::present::{FrameTimes, Presented};
use crate::redraw::{Dirty, Timer};
use crate::screen::{ScreenCx, ScreenOut};
use crate::settings;
#[cfg(feature = "automation")]
use crate::shot;
use crate::startup::{Gpu, Startup};
use crate::transition;
use crate::viewer::{self, SyncCx};
use crate::window::AppWindow;
use crate::{bench, browser};

/// A shorter wait for the swapchain image is no reason to read the input again.
const WORTH_HOLDING: Duration = Duration::from_millis(2);
/// Layers that nobody sees are freed after this time.
const RELEASE_AFTER: Duration = Duration::from_secs(5);
/// ProMotion displays fall back to a lower rate right after a flight without this.
const LINGER: Duration = Duration::from_millis(250);
/// Copies per frame, so that a large picture does not stop an animation.
const COPY_BYTES: u64 = 32 << 20;
/// The same for thumbnails, about 80 of 320 texels.
const THUMB_BYTES: u64 = 8 << 20;
const THUMB_TIME: Duration = Duration::from_millis(1);
/// For a folder that has just opened: a whole screen in one frame.
const NEW_THUMB_BYTES: u64 = 32 << 20;

/// The part of a frame that needs the image of the swapchain.
struct Target {
    texture: wgpu::SurfaceTexture,
    size: [u32; 2],
    waited: Duration,
}

#[derive(Clone, Copy)]
struct FrameTime {
    on_screen: Instant,
    /// A flight or drag is under way.
    moving: bool,
}

impl AppWindow {
    /// Draws one frame, or the first half of it.
    pub fn draw(&mut self, shared: &mut Shared, startup: &mut Startup) -> Presented {
        let begun = Instant::now();
        let size: [u32; 2] = self.window.inner_size().into();
        let (Some(gpu), Some(screen)) = (&mut shared.gpu, &mut self.screen) else {
            return Presented::NotReady;
        };
        if size.contains(&0) {
            screen.release();
            return Presented::NotReady;
        }
        let held = screen.held.take();
        let held = held.filter(|_| screen.surface.size() == size);
        let (texture, waited) = match held {
            Some(held) => held,
            None => match {
                let _step = bench::start::step("acquire");
                screen.acquire(&gpu.context, size)
            } {
                Acquired::Frame(texture) => {
                    let waited = begun.elapsed();
                    if self.shown && waited >= WORTH_HOLDING {
                        screen.held = Some((texture, waited));
                        self.window.request_redraw();
                        return Presented::Held;
                    }
                    (texture, waited)
                }
                Acquired::Skip(SkipReason::Occluded) => return Presented::Occluded,
                Acquired::Skip(SkipReason::Validation) => {
                    let problem = screen.surface.problem().map(ToString::to_string);
                    tracing::error!(?problem, "the window surface does not work");
                    return Presented::Lost;
                }
                Acquired::Skip(_) => return Presented::Busy,
            },
        };
        self.busy = 0;
        self.check_monitor();
        let moving = self.record(
            shared,
            startup,
            Target {
                texture,
                size,
                waited,
            },
        );
        let Some(gpu) = &shared.gpu else {
            return Presented::NotReady;
        };
        if !self.slow_queue && self.log.misses_frames(self.refresh) {
            tracing::info!("frames are missed, the swapchain queues one more");
            self.slow_queue = true;
            if let Some(screen) = &mut self.screen {
                screen.surface.set_frame_latency(&gpu.context, 2);
            }
        }
        if moving || !self.state.dirty.is_empty() {
            // Not left to `about_to_wait`, which Windows skips while the user moves the window.
            self.window.request_redraw();
        }
        if self.first {
            startup.ask_for_detail(self.viewport());
            startup.progress()
        } else {
            Presented::Picture
        }
    }

    /// Steps, lays out, records and presents. Returns whether the next refresh needs a frame too.
    fn record(&mut self, shared: &mut Shared, startup: &mut Startup, target: Target) -> bool {
        let work = Instant::now();
        let Shared {
            gpu: Some(gpu),
            engine,
            counters,
            uploads,
            ..
        } = shared
        else {
            return false;
        };
        let Target { texture, size, .. } = target;
        let mut dirty = std::mem::take(&mut self.state.dirty);
        let now = Instant::now();
        let on_screen = now + self.refresh;
        let mut step = self.clock.begin(on_screen, dirty.contains(Dirty::FLIGHT));
        self.wheeled = false;
        let maximized = self.window.is_maximized();
        if maximized != self.state.viewer.maximized {
            self.state.viewer.maximized = maximized;
            self.state.dirty |= Dirty::CHROME;
        }
        let mut encoder = gpu
            .context
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        // Before the viewer and the layout, so that this frame can draw what has come. The first
        // view of a picture is made only when its texture is there, and no other frame would follow
        // to look again.
        if let Some(pool) = &gpu.pool {
            let _copying = trace::span(Stage::Copy);
            let _step = bench::start::step("copy");
            let is_new = self.state.browser.is_new(now);
            let (most, time) = if is_new {
                (NEW_THUMB_BYTES, None)
            } else {
                (THUMB_BYTES, Some(THUMB_TIME))
            };
            startup.mailbox.records_uploads();
            let thumbs_wait = pool.record_thumbs(&gpu.context, most, time);
            *uploads = pool.record_pictures(&gpu.context, &mut encoder, COPY_BYTES) || thumbs_wait;
            if *uploads {
                self.state.dirty |= Dirty::MEDIA;
            }
            // A pass is worth it only for a cell that has waited for one of them.
            let waits = self.state.browser.waits_for_textures();
            let has_new = self.painted.0 != pool.thumb_revision();
            self.painted.0 = pool.thumb_revision();
            if waits && has_new && self.shows_browser() {
                dirty |= Dirty::BROWSER;
            }
        }
        let copied = work.elapsed();
        let mut layered = false;
        // A pass that opens or closes an item shows it in this same frame.
        for again in [false, true] {
            let mode = self.state.mode;
            let sides = size.map(|side| side as f32);
            // The pinned panels decide how much room the media has.
            let scale = self.scale();
            viewer::edges::step(&mut self.state, sides, scale, step, now);
            let viewport = self.viewport();
            let cx = SyncCx {
                engine,
                textures: gpu.pool.as_deref(),
                viewport,
                scale,
                canvas: self.canvas(),
                step,
                now,
            };
            let syncing = bench::start::step("sync");
            let wake = viewer::sync(&mut self.state, &cx);
            browser::sync(&mut self.state, engine, sides, scale);
            let cx = transition::SyncCx {
                engine,
                gpu: &gpu.context,
                textures: gpu.pool.as_deref(),
                viewport,
                height: sides[1],
                scale,
                step,
                plate: self.theme.color.panel.to_array(),
            };
            transition::sync(&mut self.state, &cx);
            drop(syncing);
            // The viewer does not move the grid behind it.
            let rest = self.state.browser.rests_at();
            let rest = rest.filter(|_| self.shows_browser());
            self.timers
                .put(Timer::Viewer, wake.into_iter().chain(rest).min());
            self.set_title();
            if self.first && self.state.viewer.view.is_some() {
                self.first = false;
                startup.forget();
            }
            // What it changes in the interface belongs to this frame.
            dirty |= self.state.dirty & Dirty::UI;
            self.state.dirty -= Dirty::UI;

            let pooled = match &gpu.pool {
                Some(pool) => !self.first || startup.is_pooled(&**pool),
                None => !self.first || !startup.has_picture(),
            };
            layered = pooled && self.compositor.is_some() && self.ui.is_some();
            if layered && let (Some(compositor), Some(ui)) = (&mut self.compositor, &mut self.ui) {
                compositor.set_scale(scale);
                let lost = compositor.resize(&gpu.context, size);
                if lost {
                    ui.host.invalidate();
                }
                if lost || dirty.intersects(Dirty::UI) {
                    counters.passed();
                    let textures = gpu.pool.as_deref();
                    let is_behind = self.sees_browser() && !self.shows_browser();
                    if is_behind && (self.state.flights.take_back() || lost) {
                        self.lay_out_behind(engine, textures, now);
                    }
                    let _step = bench::start::step("lay_out");
                    self.lay_out(engine, textures, step.dt, now);
                }
            }
            if again || self.state.mode == mode {
                break;
            }
            step.dt = 0.0;
        }

        let laid_out = work.elapsed();
        let view = texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        if let Some(pool) = &gpu.pool {
            let is_old = self.state.viewer.panels.is_old(pool.thumb_revision());
            if layered && !self.shows_browser() && is_old {
                self.state.dirty |= Dirty::CHROME;
            }
        }
        let next = if layered {
            let time = FrameTime {
                on_screen,
                // Without what has come to its end in this frame, so that the picture settles.
                moving: self.state.dirty.contains(Dirty::FLIGHT),
            };
            let _step = bench::start::step("compose");
            self.compose(engine, gpu, startup, encoder, &view, size, time)
        } else {
            // A picture that is on its way into the pool keeps the first pipeline in use.
            gpu.context.queue.submit([encoder.finish()]);
            self.set_first_strip();
            self.draw_first(gpu, startup, &view, size);
            Next::Idle
        };
        if let Some(pool) = &gpu.pool {
            pool.submitted(&gpu.context);
        }

        if dirty.contains(Dirty::FLIGHT) && cfg!(target_os = "macos") {
            self.timers.set(Timer::Linger, now + LINGER);
        }
        self.timers.put(
            Timer::Media,
            match next {
                Next::At(at) => Some(at),
                Next::Idle | Next::Now => None,
            },
        );
        let moving = next == Next::Now
            || self.state.dirty.contains(Dirty::FLIGHT)
            || self.timers.is_set(Timer::Linger);
        if moving {
            self.state.dirty |= Dirty::MEDIA;
        } else if self.state.dirty.is_empty() {
            self.clock.sleep();
        }

        let submitted = work.elapsed();
        if let Some(screen) = &self.screen {
            let _step = bench::start::step("present");
            self.window.pre_present_notify();
            screen.surface.present(&gpu.context, texture);
        }
        self.log.push(FrameTimes {
            waited: target.waited,
            work: work.elapsed(),
            presented: Instant::now(),
            input: self.input.take(),
            moving: !self.state.dirty.is_empty(),
            resized: std::mem::take(&mut self.resized),
            #[cfg(feature = "automation")]
            cause: dirty,
        });
        self.send_demand(engine);
        if layered {
            Timeline::global().mark(Mark::InterfacePresent);
            if bench::start::is_on() && self.shows_browser() {
                bench::start::presented(engine, self.demand.as_ref(), &self.out);
            }
        }
        if trace::is_on() {
            let demand = self.demand.as_ref();
            let steps = [copied, laid_out, submitted, work.elapsed()];
            bench::window::presented(engine, demand, &self.out, steps, self.refresh);
        }
        moving
    }

    fn draw_first(
        &self,
        gpu: &mut Gpu,
        startup: &Startup,
        view: &wgpu::TextureView,
        size: [u32; 2],
    ) {
        let Some(screen) = &self.screen else { return };
        let format = screen.surface.format();
        if gpu.pipeline.format() != format {
            match FirstPipeline::new(&gpu.context, &gpu.shaders, format) {
                Ok(pipeline) => gpu.pipeline = pipeline,
                Err(error) => {
                    tracing::error!(%error, "no pipeline for the format of the window");
                    return;
                }
            }
        }
        startup.draw_first(
            gpu,
            view,
            size,
            screen.surface.display(),
            self.canvas(),
            self.first
                .then(|| (self.viewport(), self.state.viewer.fit())),
        );
    }

    /// The grid behind a flight into the viewer, without the cell that flies. It stays as it is
    /// until the picture has landed and gets no input.
    fn lay_out_behind(
        &mut self,
        engine: &fm_engine::Engine,
        textures: Option<&TexturePool>,
        now: Instant,
    ) {
        let ends = self.strip_ends();
        let Some(ui) = &mut self.ui else { return };
        let mut input = ui.input.take_egui_input(&self.window);
        // They belong to the viewer.
        ui.input.egui_input_mut().events = std::mem::take(&mut input.events);
        let mut browser = std::mem::take(&mut self.state.browser);
        let mut focus = self.state.focus;
        let cx = ScreenCx {
            engine,
            textures,
            window: &self.state,
            theme: &self.theme,
            scale: egui_winit::pixels_per_point(ui.host.ctx(), &self.window),
            ends,
            now,
        };
        let out = &mut self.out;
        ui.host.run(input, |ui| {
            *out = ScreenOut::default();
            browser::draw(ui, &cx, &mut browser, &mut focus, out);
        });
        self.state.browser = browser;
    }

    /// One pass of egui, and what it asks for.
    fn lay_out(
        &mut self,
        engine: &fm_engine::Engine,
        textures: Option<&TexturePool>,
        dt: f32,
        now: Instant,
    ) {
        let ends = self.strip_ends();
        let on_page = self.state.page.is_open();
        let in_browser = self.shows_browser() && !on_page;
        let below = self.contexts_below();
        let mut palette = std::mem::take(&mut self.state.palette);
        // While the pass runs, parts of the state are elsewhere.
        palette.prepare(&self.state, engine, below, self.router.keymap());
        let mut page = std::mem::take(&mut self.state.page);
        let Some(ui) = &mut self.ui else {
            self.state.page = page;
            self.state.palette = palette;
            return;
        };
        // They remember what was pressed, and everything else only reads the state.
        let notices = std::mem::take(&mut self.state.viewer.notices);
        let mut browser = std::mem::take(&mut self.state.browser);
        let mut focus = self.state.focus;
        let mut input = ui.take_input(&self.window);
        input.predicted_dt = if dt > 0.0 {
            dt
        } else {
            self.refresh.as_secs_f32()
        };
        // egui has not seen how the pointer moved over the picture.
        if in_browser
            && let Some([x, y]) = self.state.viewer.pointer_at()
            && !input.events.iter().any(is_move)
        {
            let at = egui::pos2(x, y) / egui_winit::pixels_per_point(ui.host.ctx(), &self.window);
            if ui.host.ctx().pointer_latest_pos() != Some(at) {
                input.events.insert(0, egui::Event::PointerMoved(at));
            }
        }
        let cx = ScreenCx {
            engine,
            textures,
            window: &self.state,
            theme: &self.theme,
            scale: egui_winit::pixels_per_point(ui.host.ctx(), &self.window),
            ends,
            now,
        };
        let (out, mut notices) = (&mut self.out, notices);
        // The layer of the browser may still be seen behind a flight.
        let grid = (std::mem::take(&mut out.thumbs), out.grid.take());
        ui.host.keep_browser = !in_browser;
        let mut pressed = None;
        // egui may ask for the pass again, and only the first one has the input. What that one asks
        // for stays.
        let mut kept = Vec::new();
        out.commands.clear();
        out.notices.clear();
        out.resize = None;
        let passing = bench::start::step("pass");
        let pass = ui.host.run(input, |ui| {
            kept.append(&mut out.commands);
            *out = ScreenOut {
                notices: std::mem::take(&mut out.notices),
                resize: out.resize.take(),
                ..ScreenOut::default()
            };
            if on_page {
                settings::draw(ui, &cx, &mut page, out);
            } else if in_browser {
                browser::draw(ui, &cx, &mut browser, &mut focus, out);
            } else {
                viewer::draw(ui, &cx, out);
            }
            palette.draw(ui.ctx());
            let above = cx.window.viewer.controls.height();
            pressed = pressed.or(notices.show(ui.ctx(), above));
        });
        drop(passing);
        kept.retain(|command| !out.commands.contains(command));
        out.commands.splice(0..0, kept);
        ui.host.keep_browser = false;
        // What lay under the pointer may have closed.
        let pointer = ui.host.ctx().pointer_latest_pos();
        let any_layer = in_browser || on_page || palette.is_open();
        ui.over = ui.over && pointer.is_some_and(|at| ui.host.covers(at, any_layer));
        if !in_browser {
            (out.thumbs, out.grid) = grid;
        }
        self.state.viewer.notices = notices;
        self.state.browser = browser;
        self.state.focus = focus;
        self.requests.append(&mut page.requests);
        for (notice, command) in page.said.drain(..) {
            self.state.offers.say(notice, command);
            self.state.dirty |= Dirty::CHROME;
        }
        self.state.page = page;
        self.state.palette = palette;
        let output = bench::start::step("platform output");
        ui.input.handle_platform_output(&self.window, pass.platform);
        drop(output);
        match pass.again {
            Some(Duration::ZERO) => {
                self.timers.clear(Timer::Ui);
                self.state.dirty |= Dirty::CHROME;
            }
            again => self
                .timers
                .put(Timer::Ui, again.and_then(|after| now.checked_add(after))),
        }
        self.set_strip();
        if let Some((steps, keep)) = self.out.resize.take()
            && browser::resize(&mut self.state, steps as isize, keep)
        {
            browser::keep_view(&self.state.browser);
        }
        for notice in std::mem::take(&mut self.out.notices) {
            self.state.viewer.say(notice);
            self.state.dirty |= Dirty::CHROME;
        }
        let mut commands = std::mem::take(&mut self.out.commands);
        commands.extend(pressed.and_then(|event| self.state.offers.pressed(event)));
        let _step = bench::start::step("commands");
        self.run(engine, commands, now);
        self.serve_palette(engine, now);
    }

    /// Paints the layers that have changed, prepares the media and records the final pass.
    #[expect(clippy::too_many_arguments, reason = "one step of a frame")]
    fn compose(
        &mut self,
        engine: &fm_engine::Engine,
        gpu: &Gpu,
        startup: &Startup,
        mut encoder: wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        size: [u32; 2],
        time: FrameTime,
    ) -> Next {
        let (canvas, area, scale) = (self.canvas(), self.viewport(), self.scale());
        let in_browser = self.shows_browser();
        let context = &gpu.context;
        let fit = self.state.viewer.fit();
        let mut next = Next::Idle;
        let mut film = None;
        if !in_browser && let (Some(media), Some(pool)) = (&mut self.state.viewer.view, &gpu.pool) {
            next = media.surface().prepare(&mut FrameCx {
                gpu: context,
                encoder: &mut encoder,
                textures: &**pool as &TexturePool,
                viewport: area,
                scale,
                time: time.on_screen,
                moving: time.moving,
            });
            film = media.quad();
        }
        if let Some(pool) = gpu.pool.as_deref().filter(|_| !in_browser) {
            transition::compose(&mut self.state, engine, pool, area);
        }
        let grid = self.out.grid.unwrap_or(area);
        self.flying = self.state.flights.flying(area, grid);
        let browser = in_browser || self.flying.is_some();
        let (Some(compositor), Some(ui), Some(screen)) =
            (&mut self.compositor, &mut self.ui, &self.screen)
        else {
            return Next::Idle;
        };
        let surface = match &mut self.state.viewer.view {
            Some(media) if !browser => Some(&*media.surface()),
            _ => None,
        };
        let visible = Visible {
            browser,
            chrome: ui.host.has_chrome(),
        };
        let [r, g, b, _] = self.theme.color.window.to_array();
        let backdrop = [r, g, b];
        let [r, g, b, a] = self.theme.color.panel.to_array();
        let quads: Vec<_> = self
            .out
            .thumbs
            .iter()
            .map(|(key, cell)| ThumbQuad {
                key: Some(*key),
                cell: *cell,
                // The cell has the shape of the picture, up to a pixel.
                fit: ThumbFit::Cover,
                radius: 0.0,
                opacity: 1.0,
                placeholder: [r, g, b, a],
            })
            .collect();
        if let (Some(painter), Some(pool)) = (&self.thumbs, gpu.pool.as_deref()) {
            let panels = &mut self.state.viewer.panels;
            panels.prepare(painter, context, size, pool);
        }
        let mut below = self
            .thumbs
            .as_mut()
            .zip(gpu.pool.as_deref())
            .map(|(painter, pool)| {
                if browser && self.painted.1 != self.out.thumbs {
                    self.painted.1.clone_from(&self.out.thumbs);
                    ui.host.repaint_browser();
                } else if browser {
                    // They are in use, so others make room for new ones.
                    pool.thumb_layers(self.out.thumbs.iter().map(|(key, _)| Some(*key)));
                }
                move |encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView| {
                    painter.draw(context, encoder, target, pool, Some(backdrop), grid, &quads);
                }
            });
        let below = below.as_mut().map(|below| below as Below<'_>);
        let mut buffers = ui.host.paint(
            context,
            &mut encoder,
            compositor,
            size,
            backdrop,
            visible,
            below,
        );
        if !ui.host.hidden(visible).any() {
            self.timers.clear(Timer::Release);
        } else if !self.timers.is_set(Timer::Release) {
            self.timers
                .set(Timer::Release, Instant::now() + RELEASE_AFTER);
        }

        let pane = surface.map(|surface| [Pane { area, surface }]);
        let quad = self.first.then(|| startup.quad(area, fit)).flatten();
        let media = match (&pane, film.as_ref().or(quad.as_ref())) {
            _ if let Some(flying) = &self.flying => Media::Flight(&flying.quad),
            (_, Some(quad)) if film.is_some() => Media::Flight(quad),
            (Some(panes), _) => Media::Surfaces(panes),
            // Not on its way anywhere, but a single quad all the same.
            (None, Some(quad)) => Media::Flight(quad),
            (None, None) => Media::None,
        };
        compositor.render(
            context,
            &mut encoder,
            view,
            screen.surface.display(),
            &Scene {
                canvas,
                browser: visible.browser,
                scrim: self.flying.as_ref().map_or(0.0, |flying| flying.scrim),
                media,
                chrome: visible.chrome,
            },
        );
        buffers.push(encoder.finish());
        context.queue.submit(buffers);
        next
    }

    /// The last frame once more, into a file.
    #[cfg(feature = "automation")]
    pub fn shoot(&mut self, shared: &Shared, file: &std::path::Path) -> Result<(), String> {
        let (canvas, area) = (self.canvas(), self.viewport());
        let browser = self.shows_browser() || self.flying.is_some();
        let size = self.window.inner_size().into();
        let (Some(gpu), Some(compositor), Some(ui), Some(screen)) =
            (&shared.gpu, &mut self.compositor, &self.ui, &self.screen)
        else {
            return Err("nothing is drawn yet".into());
        };
        let texture = shot::target(&gpu.context, size, screen.surface.format());
        let view = texture.create_view(&Default::default());
        let mut encoder = gpu
            .context
            .device
            .create_command_encoder(&Default::default());
        let view_shown = self.state.viewer.view.as_mut().filter(|_| !browser);
        let film = view_shown.as_ref().and_then(|view| view.quad());
        let surface = view_shown.map(|view| &*view.surface());
        let pane = surface.map(|surface| [Pane { area, surface }]);
        let scene = Scene {
            canvas,
            browser,
            scrim: self.flying.as_ref().map_or(0.0, |flying| flying.scrim),
            media: match (&film, &pane) {
                _ if let Some(flying) = &self.flying => Media::Flight(&flying.quad),
                (Some(quad), _) => Media::Flight(quad),
                (None, Some(pane)) => Media::Surfaces(pane),
                (None, None) => Media::None,
            },
            chrome: ui.host.has_chrome(),
        };
        let display = screen.surface.display();
        compositor.render(&gpu.context, &mut encoder, &view, display, &scene);
        gpu.context.queue.submit([encoder.finish()]);
        let shot = shot::read(&gpu.context, &texture)?;
        shot::save(file, &shot).map_err(|error| format!("{}: {error}", file.display()))
    }

    /// Frees the textures of hidden layers.
    pub fn release_layers(&mut self) {
        let browser = self.sees_browser();
        if let (Some(compositor), Some(ui)) = (&mut self.compositor, &mut self.ui) {
            let visible = Visible {
                browser,
                chrome: ui.host.has_chrome(),
            };
            let hidden = ui.host.hidden(visible);
            for (layer, hidden) in [
                (Layer::Browser, hidden.browser),
                (Layer::Chrome, hidden.chrome),
            ] {
                if hidden {
                    compositor.release(layer);
                    ui.host.released(layer);
                }
            }
        }
    }

    fn send_demand(&mut self, engine: &fm_engine::Engine) {
        let Rect { width, height, .. } = self.viewport();
        let canvas = Size::new(width as u32, height as u32);
        let demand = viewer::demand(&self.state, canvas);
        let demand = demand.or_else(|| browser::demand(&self.state, engine, canvas, self.scale()));
        let Some(mut demand) = demand else {
            return;
        };
        let last = self.demand.as_ref().map_or(0, |last| last.rev);
        demand.rev = last;
        if self.demand.as_ref() != Some(&demand) {
            demand.rev = last + 1;
            engine.set_demand(self.state.view, demand.clone());
            self.demand = Some(demand);
        }
    }
}

fn is_move(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::PointerMoved(_) | egui::Event::PointerGone
    )
}
