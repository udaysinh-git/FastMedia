//! When the controller shows, and the small text at the upper left after a key or the wheel.

// Only films call all of it, and only scripts ask for the parts.
#![cfg_attr(not(all(feature = "video", feature = "automation")), allow(dead_code))]

use fm_core::tune;
use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use egui::{Context, Id, Order, pos2, vec2};
use fm_gpu::Rect;
use fm_motion::{Curve, Eased, Step, tokens};
use fm_ui::controller::{
    self, Control, ControlAction, ControlButton, ControllerModel, ControllerOutput,
};
use fm_ui::t;
use fm_ui::theme::{Icon, icon, space};
use fm_ui::widgets::text_plate;

use super::Wake;
use crate::commands::{self, Command, CommandState, NOT_YET, StateCx, title_id};
use crate::input::Keymap;
use crate::screen::{ScreenCx, ScreenOut};

const READOUT: Duration = Duration::from_millis(800);
const TEXT: Duration = Duration::from_secs(2);
/// The time label while a film plays. No other part of the interface moves by itself.
const TICK: Duration = Duration::from_millis(250);
/// Points between the bar and the edges of the picture.
const MARGIN: f32 = space::S12;
/// The pointer calls the controller from this height above the lower edge: the bar with its margin
/// and 24 more.
const ZONE: f32 = 88.0 + MARGIN + space::S24;
/// In full screen the pointer has to touch the edge, and to stay there for a moment. Then it is on
/// its way to the bar and not to the picture.
const EDGE: f32 = 4.0;
const EDGE_REST: Duration = Duration::from_millis(80);

/// What a key or the wheel has changed. The text has the present value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Readout {
    Volume,
    Speed,
    Time,
    Audio,
    /// What [`Controls::tell`] was given.
    Text,
}

/// What plays, for one frame.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Playing {
    /// A film or a song is in the viewer, or something else with a controller.
    pub any: bool,
    /// Nothing lies under the controller, so it stays.
    pub is_sound: bool,
    pub runs: bool,
    pub position: Duration,
    pub full_screen: bool,
}

pub(crate) struct Controls {
    /// The last movement of the pointer near the lower edge, or a click on the picture.
    called: Option<Instant>,
    /// By key, until the key is pressed again.
    pinned: bool,
    shown: bool,
    opacity: Eased,
    /// Position and time of the last pass that wrote it.
    written: (Duration, Option<Instant>),
    readout: Option<(Readout, Instant)>,
    text: String,
    /// The upper edge of the zone, in physical pixels.
    zone: Option<f32>,
    /// The same for the edge of a full screen.
    edge: Option<f32>,
    /// Since when the pointer is at that edge.
    at_edge: Option<Instant>,
    /// The time under the pointer, over the timeline.
    pub hover: Cell<Option<Duration>>,
    /// From the last pass of egui, in physical pixels.
    area: Cell<Option<Rect>>,
    parts: Cell<Parts>,
    menus: RefCell<Vec<(String, Rect)>>,
    busy: Cell<bool>,
}

/// For scripts, which cannot know where the parts are.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Parts {
    pub timeline: Option<Rect>,
    pub play: Option<Rect>,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            called: None,
            pinned: false,
            shown: false,
            opacity: Eased::new(0.0, 0.0, Duration::ZERO, Curve::Linear),
            written: (Duration::ZERO, None),
            readout: None,
            text: String::new(),
            zone: None,
            edge: None,
            at_edge: None,
            hover: Cell::default(),
            area: Cell::default(),
            parts: Cell::default(),
            menus: RefCell::default(),
            busy: Cell::default(),
        }
    }
}

impl Controls {
    /// Shows it for a while, for instance after a click on the picture.
    pub fn call(&mut self, now: Instant) {
        self.called = Some(now);
    }

    pub fn toggle(&mut self) {
        self.pinned = !self.pinned;
        if !self.pinned {
            self.called = None;
        }
    }

    pub fn is_pinned(&self) -> bool {
        self.pinned
    }

    pub fn is_shown(&self) -> bool {
        self.shown
    }

    pub fn read_out(&mut self, what: Readout, now: Instant) {
        self.readout = Some((what, now));
    }

    /// Shows any text in the place of a readout. Set `Dirty::CHROME` too.
    pub fn tell(&mut self, text: String, now: Instant) {
        self.text = text;
        self.read_out(Readout::Text, now);
    }

    /// Returns true when it has to appear.
    pub fn pointer_moved(&mut self, at: [f32; 2], now: Instant) -> bool {
        if let Some(edge) = self.edge.filter(|_| !self.shown) {
            let was_there = self.at_edge.is_some();
            let is_there = at[1] >= edge;
            self.at_edge = is_there.then(|| self.at_edge.unwrap_or(now));
            return is_there && !was_there;
        }
        if self.zone.is_none_or(|zone| at[1] < zone) {
            return false;
        }
        self.called = Some(now);
        !self.shown
    }

    pub fn parts(&self) -> Parts {
        self.parts.get()
    }

    /// The button of a menu in the bar.
    pub fn menu(&self, title: &str) -> Option<Rect> {
        let menus = self.menus.borrow();
        let found = menus.iter().find(|(name, _)| name == title);
        found.map(|(_, rect)| *rect)
    }

    /// The pointer calls it below this line, in physical pixels.
    pub fn zone(&self) -> Option<f32> {
        self.edge.filter(|_| !self.shown).or(self.zone)
    }

    /// Points that notices have to leave free at the lower edge.
    pub fn height(&self) -> f32 {
        if self.shown {
            88.0 + MARGIN
        } else {
            space::S24
        }
    }

    /// Once per frame, before the pass of egui. Returns whether the interface has to be drawn
    /// again, and whether the next frame is needed as well.
    pub(super) fn step(
        &mut self,
        playing: Playing,
        pointer: Option<[f32; 2]>,
        region: Rect,
        scale: f32,
        cx: (Instant, Step),
        wake: &mut Wake,
    ) -> (bool, bool) {
        let (now, step) = cx;
        let before = (self.opacity.value(), self.shown);
        self.zone = playing
            .any
            .then_some(region.y + region.height - ZONE * scale);
        self.edge =
            (playing.any && playing.full_screen).then_some(region.y + region.height - EDGE * scale);
        self.at_edge = self
            .at_edge
            .filter(|_| self.edge.is_some() && pointer.is_some());
        if let Some(since) = self.at_edge
            && wake.over(since, EDGE_REST, now)
        {
            self.called = Some(now);
            self.at_edge = None;
        }
        let had_readout = self.readout.is_some();
        let over = pointer
            .zip(self.area.get().filter(|_| self.shown))
            .is_some_and(|([x, y], area)| {
                (area.x..area.x + area.width).contains(&x)
                    && (area.y..area.y + area.height).contains(&y)
            });
        let stays = self.pinned || playing.is_sound || self.busy.get() || over;
        let recent = !stays
            && self
                .called
                .is_some_and(|called| !wake.over(called, tune::HIDE_CONTROLS.seconds(), now));
        let wanted = playing.any && (stays || recent);
        if !playing.any {
            self.called = None;
            self.readout = self.readout.filter(|(what, _)| *what == Readout::Text);
            self.opacity = Eased::new(0.0, 0.0, Duration::ZERO, Curve::Linear);
        } else if wanted {
            // It appears at once.
            self.opacity = Eased::new(1.0, 1.0, Duration::ZERO, Curve::Linear);
        } else if self.shown {
            let length = step.mode.fade_length(tokens::CLOSE_FADE);
            self.opacity.retarget(0.0, length);
        }
        self.shown = wanted;
        let fades = self.opacity.step(step.fade());
        if let Some((what, since)) = self.readout {
            let length = match what {
                Readout::Text => TEXT,
                _ => READOUT,
            };
            if wake.over(since, length, now) {
                self.readout = None;
            }
        }

        let mut changed = before != (self.opacity.value(), self.shown)
            || fades
            || had_readout != self.readout.is_some();
        if playing.any && (self.opacity.value() > 0.0 || self.readout.is_some()) {
            let (position, at) = self.written;
            let next = at.map(|at| at + TICK);
            let is_due = next.is_none_or(|next| next <= now);
            // A seek shows at once.
            let jumped = playing.position < position || playing.position > position + 4 * TICK;
            let moved = playing.position != position;
            changed |= jumped || moved && (is_due || !playing.runs);
            if changed || is_due {
                self.written = (playing.position, Some(now));
            }
            if playing.runs {
                wake.at(self.written.1.map(|at| at + TICK));
            }
        } else {
            self.written.1 = None;
        }
        (changed, fades)
    }
}

pub(crate) fn button(command: &'static str, icon: Icon) -> ControlButton {
    ControlButton {
        command,
        icon,
        title: fm_ui::text::format(&title_id(command), &[]),
        key: Keymap::current()
            .keys_of(&Command::new(command))
            .next()
            .map(|key| key.to_string()),
        large: false,
        on: None,
    }
}

/// Its command does something. The buttons of others come with their commands.
fn is_built(control: &Control, cx: &ScreenCx<'_>) -> bool {
    let (Control::Button(button) | Control::Extra(button)) = control else {
        return true;
    };
    let cx = StateCx {
        engine: cx.engine,
        window: cx.window,
    };
    let state = commands::find(button.command).map(|def| (def.state)(&cx));
    state != Some(CommandState::Disabled(NOT_YET))
}

pub fn show(ctx: &Context, cx: &ScreenCx<'_>, region: Rect, out: &mut ScreenOut) {
    let viewer = &cx.window.viewer;
    let controls = &viewer.controls;
    let mut done = ControllerOutput::default();
    let mut area = None;
    let opacity = controls.opacity.value();
    let mut model = match &viewer.view {
        Some(view) if opacity > 0.0 => view.controller(),
        _ => ControllerModel::default(),
    };
    model.controls.retain(|control| is_built(control, cx));
    #[cfg(feature = "video")]
    if let Some(line) = &mut model.timeline {
        line.model.preview = viewer.parts.previews.show(ctx, controls.hover.get());
    }
    if !model.is_empty() {
        let icon = if cx.window.full_screen {
            icon::CORNERS_IN
        } else {
            icon::CORNERS_OUT
        };
        let full_screen = button("window.full_screen", icon);
        let icon = if controls.pinned {
            icon::PUSH_PIN_FILL
        } else {
            icon::PUSH_PIN
        };
        let mut pin = button("view.controller", icon);
        pin.title = if controls.pinned {
            t!("kit-unpin")
        } else {
            t!("kit-pin")
        };
        pin.on = Some(controls.pinned);
        model.controls.push(Control::Extra(pin));
        model.controls.push(Control::Button(full_screen));
        let points = 1.0 / cx.scale;
        let width = (region.width * points - 2.0 * MARGIN).clamp(0.0, controller::WIDTH);
        let left = ((region.x + region.width / 2.0) * points - width / 2.0).round();
        let bottom = (region.y + region.height) * points - MARGIN;
        let at = pos2(left, (bottom - model.height()).round());
        let shown = egui::Area::new(Id::unique("controller"))
            .order(Order::Middle)
            .fixed_pos(at)
            .constrain(false)
            .fade_in(false)
            .show(ctx, |ui| {
                ui.set_opacity(opacity);
                controller::controller(ui, &model, width)
            });
        done = shown.inner;
        area = Some(egui::Rect::from_min_size(at, vec2(width, model.height())));
    }
    let pixels = |rect: egui::Rect| {
        let rect = rect * cx.scale;
        Rect::new(rect.left(), rect.top(), rect.width(), rect.height())
    };
    controls.area.set(area.map(pixels));
    controls.parts.set(Parts {
        timeline: done.timeline.map(pixels),
        play: done.play.map(pixels),
    });
    if controls.hover.replace(done.hover) != done.hover {
        // The picture for this time is asked for in the next frame.
        ctx.request_repaint();
    }
    let menus = done.menus.into_iter();
    let menus = menus.map(|(title, rect)| (title, pixels(rect)));
    controls.menus.replace(menus.collect());
    if controls.busy.replace(done.busy) && !done.busy {
        // The next frame decides when it leaves.
        ctx.request_repaint();
    }
    let command = |action: ControlAction| Command {
        arg: action.arg.map(Into::into),
        ..Command::new(action.command)
    };
    out.commands.extend(done.actions.into_iter().map(command));
}

/// `Volume 65%` at the upper left.
pub fn readout(ctx: &Context, cx: &ScreenCx<'_>, region: Rect) {
    let Some((what, _)) = cx.window.viewer.controls.readout else {
        return;
    };
    #[cfg(feature = "video")]
    let film = || cx.window.viewer.film.say(what);
    #[cfg(not(feature = "video"))]
    let film = || None;
    let text = match what {
        Readout::Text => Some(cx.window.viewer.controls.text.clone()),
        _ => film(),
    };
    let Some(text) = text else { return };
    egui::Area::new(Id::unique("viewer readout"))
        .order(Order::Middle)
        .fixed_pos(pos2(region.x, region.y) / cx.scale + vec2(MARGIN, MARGIN))
        .interactable(false)
        .fade_in(false)
        .show(ctx, |ui| {
            ui.set_max_width(region.width / cx.scale - 2.0 * MARGIN);
            text_plate(ui, &text);
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    const REGION: Rect = Rect {
        x: 0.0,
        y: 32.0,
        width: 1200.0,
        height: 768.0,
    };
    const FRAME: Step = Step {
        dt: 0.016,
        mode: fm_motion::MotionMode::On,
    };

    struct Bench {
        controls: Controls,
        start: Instant,
        playing: Playing,
    }

    impl Bench {
        fn new(runs: bool) -> Self {
            let mut bench = Self {
                controls: Controls::default(),
                start: Instant::now(),
                playing: Playing {
                    any: true,
                    runs,
                    ..Playing::default()
                },
            };
            assert_eq!(bench.at(0), ((false, false), None));
            bench
        }

        /// The frame after so many milliseconds, and when the next one is due.
        fn at(&mut self, ms: u64) -> ((bool, bool), Option<u128>) {
            let mut wake = Wake::default();
            let now = self.start + Duration::from_millis(ms);
            let cx = (now, FRAME);
            let done = self
                .controls
                .step(self.playing, None, REGION, 1.0, cx, &mut wake);
            let next = wake.0.map(|at| (at - self.start).as_millis());
            (done, next)
        }

        fn call(&mut self, ms: u64) -> bool {
            let now = self.start + Duration::from_millis(ms);
            self.controls.pointer_moved([600.0, 780.0], now)
        }
    }

    #[test]
    fn a_paused_film_asks_for_no_frames_after_the_fade() {
        let mut bench = Bench::new(false);
        let now = bench.start;
        assert!(!bench.controls.pointer_moved([600.0, 300.0], now));
        assert!(bench.call(100));
        assert_eq!(bench.at(100), ((true, false), Some(2100)));
        assert_eq!(bench.at(110), ((false, false), Some(2100)));
        assert_eq!(bench.at(2100).0, (true, true), "it fades");
        let mut frames = 0;
        while bench.at(2116 + 16 * frames).0.1 {
            frames += 1;
            assert!(frames < 20, "the fade has no end");
        }
        assert_eq!(bench.controls.opacity.value(), 0.0);
        assert_eq!(bench.at(5000), ((false, false), None));
    }

    #[test]
    fn a_full_screen_calls_it_from_its_edge_only() {
        let mut bench = Bench::new(false);
        bench.playing.full_screen = true;
        let mut at = |y: f32, ms: u64| {
            let mut wake = Wake::default();
            let now = bench.start + Duration::from_millis(ms);
            bench.controls.pointer_moved([600.0, y], now);
            let (pointer, cx) = (Some([600.0, y]), (now, FRAME));
            bench
                .controls
                .step(bench.playing, pointer, REGION, 1.0, cx, &mut wake);
            bench.controls.shown
        };
        assert!(!at(780.0, 0) && !at(780.0, 200), "above the edge");
        assert!(
            !at(799.0, 300) && !at(700.0, 350) && !at(799.0, 400),
            "it passes by"
        );
        assert!(at(799.0, 480));
        // On the way from the edge to the bar it stays.
        assert!(at(780.0, 2000) && at(780.0, 3000));
    }

    #[test]
    fn a_playing_film_moves_the_line_four_times_a_second() {
        let mut bench = Bench::new(true);
        bench.controls.toggle();
        assert_eq!(bench.at(0), ((true, false), Some(250)));
        bench.playing.position = Duration::from_millis(100);
        assert_eq!(bench.at(100), ((false, false), Some(250)));
        bench.playing.position = Duration::from_millis(250);
        assert_eq!(bench.at(250), ((true, false), Some(500)));
        bench.playing.position = Duration::from_secs(3);
        assert!(bench.at(260).0.0, "a seek");
    }

    #[test]
    fn a_readout_leaves_by_itself() {
        let mut bench = Bench::new(false);
        let now = bench.start;
        bench.controls.read_out(Readout::Volume, now);
        assert_eq!(bench.at(10).1, Some(800));
        assert_eq!(bench.at(800), ((true, false), None));
    }
}
