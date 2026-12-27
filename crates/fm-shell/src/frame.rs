//! One frame from the redraw request to the present, in the order of 03 section 3.
//!
//! Acquiring the swapchain image can take most of a refresh. Input that arrives in that time would
//! be one frame late, so after a real wait the image is held and the window asks for a second
//! redraw. Every system delivers the queued input before that one. winit runs `about_to_wait`
//! right after a redraw without reading input, so drawing there would gain nothing.

use std::time::{Duration, Instant};

use fm_core::Size;
use fm_gpu::{Acquired, FirstPipeline, Rect, SkipReason, TexturePool, wgpu};
use fm_scene::{FrameCx, Layer, Media, MediaSurface, Next, Pane, Scene};

use crate::event_loop::Shared;
use crate::host::Visible;
use crate::present::{FrameTimes, Presented};
use crate::redraw::{Dirty, Timer};
use crate::screen::{RenderCx, ScreenCx, ScreenOut};
use crate::startup::{Gpu, Startup};
use crate::viewer;
use crate::window::AppWindow;

/// A shorter wait for the swapchain image is no reason to read the input again.
const WORTH_HOLDING: Duration = Duration::from_millis(2);
/// Layers that nobody sees are freed after this time.
const RELEASE_AFTER: Duration = Duration::from_secs(5);
/// ProMotion displays fall back to a lower rate right after a flight without this.
const LINGER: Duration = Duration::from_millis(250);
/// Copies per frame, so that a large picture does not stop an animation.
const COPY_BYTES: u64 = 32 << 20;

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
            None => match screen.acquire(&gpu.context, size) {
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
        let size = Size::new(size[0], size[1]);
        if self.first {
            startup.ask_for_detail(size);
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
        let extent = Size::new(size[0], size[1]);
        let mut dirty = std::mem::take(&mut self.state.dirty);
        let now = Instant::now();
        let on_screen = now + self.refresh;
        let step = self.clock.begin(on_screen, dirty.contains(Dirty::FLIGHT));
        let Some(format) = self.screen.as_ref().map(|screen| screen.surface.format()) else {
            return false;
        };
        let render = RenderCx {
            gpu: &gpu.context,
            shaders: &gpu.shaders,
            format,
        };
        viewer::sync(&mut self.state, engine, Some(render));
        // What it changes in the interface belongs to this frame.
        dirty |= self.state.dirty & Dirty::UI;
        self.state.dirty -= Dirty::UI;

        let pooled = match &gpu.pool {
            Some(pool) => !self.first || startup.is_pooled(&**pool),
            None => !self.first || !startup.has_picture(),
        };
        let layered = pooled && self.compositor.is_some() && self.ui.is_some();
        if layered {
            let scale = self.scale();
            if let (Some(compositor), Some(ui)) = (&mut self.compositor, &mut self.ui) {
                compositor.set_scale(scale);
                let lost = compositor.resize(&gpu.context, size);
                if lost {
                    ui.host.invalidate();
                }
                if lost || dirty.intersects(Dirty::UI) {
                    counters.passed();
                    self.lay_out(engine, step.dt, now);
                }
            }
        }

        let view = texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .context
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        if let Some(pool) = &gpu.pool {
            *uploads = pool.record(&gpu.context, &mut encoder, COPY_BYTES);
            if *uploads {
                self.state.dirty |= Dirty::MEDIA;
            }
        }
        let next = if layered {
            let time = FrameTime {
                on_screen,
                moving: dirty.contains(Dirty::FLIGHT),
            };
            self.compose(gpu, startup, encoder, &view, size, time)
        } else {
            // A picture that is on its way into the pool keeps the first pipeline in use.
            gpu.context.queue.submit([encoder.finish()]);
            self.draw_first(gpu, startup, &view, extent);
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

        if let Some(screen) = &self.screen {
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
        });
        self.send_demand(engine);
        moving
    }

    fn draw_first(&self, gpu: &mut Gpu, startup: &Startup, view: &wgpu::TextureView, size: Size) {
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
            self.first,
        );
    }

    /// One pass of egui, and what it asks for.
    fn lay_out(&mut self, engine: &fm_engine::Engine, dt: f32, now: Instant) {
        let system_buttons = self.system_buttons();
        let Some(ui) = &mut self.ui else { return };
        let mut input = ui.input.take_egui_input(&self.window);
        input.predicted_dt = if dt > 0.0 {
            dt
        } else {
            self.refresh.as_secs_f32()
        };
        let cx = ScreenCx {
            engine,
            window: &self.state,
            theme: &self.theme,
            scale: egui_winit::pixels_per_point(ui.host.ctx(), &self.window),
            system_buttons,
            now,
        };
        let (out, notice) = (&mut self.out, self.notice.as_deref());
        let pass = ui.host.run(input, |ui| {
            *out = ScreenOut::default();
            viewer::draw(ui, &cx, out);
            if let Some(notice) = notice {
                show_notice(ui, notice);
            }
        });
        ui.input.handle_platform_output(&self.window, pass.platform);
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
        let commands = std::mem::take(&mut self.out.commands);
        self.run(engine, commands, now);
    }

    /// Paints the layers that have changed, prepares the media and records the final pass.
    fn compose(
        &mut self,
        gpu: &Gpu,
        startup: &Startup,
        mut encoder: wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        size: [u32; 2],
        time: FrameTime,
    ) -> Next {
        let (canvas, area, scale) = (self.canvas(), self.viewport(), self.scale());
        let browser = self.shows_browser();
        let (Some(compositor), Some(ui), Some(screen)) =
            (&mut self.compositor, &mut self.ui, &self.screen)
        else {
            return Next::Idle;
        };
        let context = &gpu.context;
        let mut next = Next::Idle;
        let mut surface: Option<&dyn MediaSurface> = None;
        if let (Some(media), Some(pool)) = (&mut self.state.viewer.view, &gpu.pool) {
            let media = media.surface();
            next = media.prepare(&mut FrameCx {
                gpu: context,
                encoder: &mut encoder,
                textures: &**pool as &TexturePool,
                viewport: area,
                scale,
                time: time.on_screen,
                moving: time.moving,
            });
            surface = Some(media);
        }
        let visible = Visible {
            browser,
            chrome: ui.host.has_chrome(),
        };
        let mut buffers = ui
            .host
            .paint(context, &mut encoder, compositor, size, canvas, visible);
        if !ui.host.hidden(visible).any() {
            self.timers.clear(Timer::Release);
        } else if !self.timers.is_set(Timer::Release) {
            self.timers
                .set(Timer::Release, Instant::now() + RELEASE_AFTER);
        }

        let pane = surface.map(|surface| [Pane { area, surface }]);
        let quad = startup_quad(self.first, startup, size);
        let media = match (&pane, &quad) {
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
                scrim: 0.0,
                media,
                chrome: visible.chrome,
            },
        );
        buffers.push(encoder.finish());
        context.queue.submit(buffers);
        next
    }

    /// Frees the textures of hidden layers.
    pub fn release_layers(&mut self) {
        let browser = self.shows_browser();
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
        let Some(mut demand) = viewer::demand(&self.state, canvas) else {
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

fn startup_quad(first: bool, startup: &Startup, size: [u32; 2]) -> Option<fm_scene::MediaQuad> {
    first
        .then(|| startup.quad(Size::new(size[0], size[1])))
        .flatten()
}

/// A text in the middle of the canvas. The error page of the viewer replaces it.
fn show_notice(ui: &egui::Ui, text: &str) {
    let width = ui.ctx().content_rect().width() * 0.8;
    egui::Area::new(egui::Id::unique("notice"))
        .anchor(
            egui::Align2::CENTER_BOTTOM,
            [0.0, -fm_ui::theme::space::S24],
        )
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_max_width(width);
                ui.label(text);
            });
        });
}
