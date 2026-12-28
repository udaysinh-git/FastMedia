//! Panels at the edges of the viewer: when they come and go, where they lie, and their frame.
//!
//! [`Edges`] knows no input and no window. It gets the pointer and the time once per frame and says
//! when it wants the next one, so a panel at rest costs nothing.

use fm_core::tune;
use std::time::{Duration, Instant};

use egui::{
    CursorIcon, Pos2, Rect, Response, Role, Sense, Ui, UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};
use fm_motion::{Animated, Curve, Eased, MotionMode, Rest, Step, tokens};

use crate::text_id;
use crate::theme::{
    ControlKind, ControlState, Surface, TextStyle, Theme, icon, on_surface, radius, space, surface,
};
use crate::widgets::{IconButton, Text};

/// Points. The filmstrip has the title strip above it.
pub const FILMSTRIP: f32 = 96.0;
pub const TOOLS: f32 = 240.0;
pub const INFO: f32 = 320.0;
/// The narrowest and the widest info panel, which the user drags.
const INFO_WIDTHS: [f32; 2] = [280.0, 480.0];
/// The edge of a panel that the pointer can take hold of.
const HANDLE: f32 = 6.0;

/// The pointer calls a panel from this strip at the edge, in full screen and in a window.
const ZONE: [f32; 2] = [24.0, 4.0];
const LEAVE: Duration = Duration::from_millis(300);
/// A panel stays while the pointer is this near.
const NEAR: f32 = space::S24;
/// The pointer calls nothing for this long after full screen has begun.
const QUIET: Duration = Duration::from_millis(500);
const SLIDE_IN: f32 = 16.0;
const SLIDE_OUT: f32 = 8.0;
const HEADER: f32 = 44.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
    /// The filmstrip.
    Top,
    /// The tools.
    Left,
    /// The info panel.
    Right,
}

impl Side {
    pub const ALL: [Self; 3] = [Self::Top, Self::Left, Self::Right];
}

/// The window in points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    pub size: Vec2,
    /// Height of the title strip.
    pub title: f32,
    /// The title strip always shows. Otherwise it comes with the filmstrip.
    pub has_title: bool,
    pub full_screen: bool,
}

impl Place {
    fn top(&self) -> f32 {
        if self.has_title { self.title } else { 0.0 }
    }

    /// What a pinned panel takes from the media.
    fn depth(&self, side: Side) -> f32 {
        match side {
            Side::Top => self.title - self.top() + FILMSTRIP,
            Side::Left => TOOLS,
            Side::Right => INFO,
        }
    }

    fn zone(&self, at: Pos2) -> Option<Side> {
        let zone = ZONE[usize::from(self.full_screen)];
        let below = at.y - self.top();
        if !tune::EDGE_PANELS.is_on() || below < 0.0 || at.y > self.size.y {
            None
        } else if below < zone {
            Some(Side::Top)
        } else if (0.0..zone).contains(&at.x) {
            Some(Side::Left)
        } else if (self.size.x - zone..=self.size.x).contains(&at.x) {
            Some(Side::Right)
        } else {
            None
        }
    }
}

/// Why an unpinned panel is open.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Open {
    #[default]
    No,
    /// By the pointer, until it leaves.
    Pointer,
    /// By key, until the key is pressed again.
    Key,
}

#[derive(Clone, Debug)]
struct Panel {
    open: Open,
    /// In a window and in full screen.
    pinned: [bool; 2],
    /// The pointer is away since then.
    away: Option<Instant>,
    shown: bool,
    /// Points on the way in.
    slide: Animated,
    opacity: Eased,
    /// It slides on the way out too.
    moves: bool,
    /// What it takes from the media.
    inset: Animated,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            open: Open::No,
            pinned: [false; 2],
            away: None,
            shown: false,
            slide: Animated::new(0.0, tokens::PANEL_IN),
            opacity: still(0.0),
            moves: false,
            inset: Animated::new(0.0, tokens::REFIT),
        }
    }
}

fn still(value: f32) -> Eased {
    Eased::new(value, value, Duration::ZERO, Curve::Linear)
}

impl Panel {
    /// Points towards the edge.
    fn shift(&self) -> f32 {
        let out = if !self.shown && self.moves {
            SLIDE_OUT * (1.0 - self.opacity.value())
        } else {
            0.0
        };
        self.slide.value + out
    }

    fn aim(&mut self, shown: bool, mode: MotionMode) {
        if self.shown == shown {
            return;
        }
        let opacity = self.opacity.value();
        if shown {
            self.slide.value = if opacity > 0.0 {
                self.shift()
            } else {
                SLIDE_IN
            };
            self.slide.set_target(0.0);
            let length = mode.fade_length(tokens::BLEND);
            self.opacity = Eased::new(opacity, 1.0, length, Curve::Linear);
        } else {
            self.moves = mode == MotionMode::On;
            let length = mode.fade_length(tokens::PANEL_OUT);
            self.opacity = Eased::new(opacity, 0.0, length, Curve::EaseOut);
        }
        self.shown = shown;
    }

    fn jump(&mut self, shown: bool) {
        self.shown = shown;
        self.slide.snap(0.0);
        self.opacity = still(f32::from(u8::from(shown)));
    }
}

/// The three panels of a window.
#[derive(Clone, Debug, Default)]
pub struct Edges {
    panels: [Panel; 3],
    place: Place,
    /// The pointer rests in the zone of a panel.
    dwell: Option<(Side, Instant)>,
    quiet: Option<Instant>,
    /// The pointer was in this zone when the viewer opened, and did not go there to call a panel.
    stale: Option<Side>,
    seen: Seen,
    /// Of the info panel, when the user has chosen one.
    info: Option<f32>,
    /// Another one for the next frame.
    next_info: Option<f32>,
}

/// Where the pointer is, as far as a panel cares.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Seen {
    zone: Option<Side>,
    /// Near an open panel that would leave otherwise.
    near: [bool; 3],
}

/// What a frame passes to [`Edges::step`].
#[derive(Clone, Copy, Debug)]
pub struct EdgeCx {
    pub now: Instant,
    pub step: Step,
    pub place: Place,
    /// In points.
    pub pointer: Option<Pos2>,
    /// A viewer is on screen.
    pub active: bool,
    /// No button is down.
    pub free: bool,
    /// The interface is in use, so nothing leaves.
    pub busy: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EdgeStep {
    /// The panels look different from the last frame.
    pub changed: bool,
    /// The area of the media is another one.
    pub refit: bool,
    /// The next frame is needed as well.
    pub moving: bool,
    pub wake: Option<Instant>,
}

/// A panel for one pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    /// With its slide, in points.
    pub rect: Rect,
    pub opacity: f32,
    pub pinned: bool,
    /// Takes the pointer. One that fades out does not.
    pub live: bool,
}

impl Edges {
    fn mode(&self) -> usize {
        usize::from(self.place.full_screen)
    }

    pub fn is_pinned(&self, side: Side) -> bool {
        self.panels[side as usize].pinned[self.mode()]
    }

    pub fn is_open(&self, side: Side) -> bool {
        self.is_pinned(side) || self.panels[side as usize].open != Open::No
    }

    /// Esc closes it.
    pub fn is_open_by_key(&self) -> bool {
        self.panels.iter().any(|panel| panel.open == Open::Key)
    }

    pub fn close_unpinned(&mut self) {
        for panel in &mut self.panels {
            panel.open = Open::No;
        }
    }

    /// The key of a panel.
    pub fn toggle(&mut self, side: Side) {
        let mode = self.mode();
        let panel = &mut self.panels[side as usize];
        if panel.pinned[mode] || panel.open == Open::Key {
            panel.pinned[mode] = false;
            panel.open = Open::No;
        } else {
            self.open(side, Open::Key);
        }
    }

    /// The width of the info panel in points.
    pub fn info_width(&self) -> f32 {
        self.next_info.or(self.info).unwrap_or(INFO)
    }

    /// Holds from the next frame on.
    pub fn set_info_width(&mut self, width: f32) {
        let [least, most] = INFO_WIDTHS;
        self.next_info = Some(width.clamp(least, most));
    }

    fn depth(&self, side: Side) -> f32 {
        match side {
            Side::Right => self.info.unwrap_or(INFO),
            _ => self.place.depth(side),
        }
    }

    /// Which panels are pinned: above, left and right, each in a window and in full screen.
    pub fn pins(&self) -> [[bool; 2]; 3] {
        [Side::Top, Side::Left, Side::Right].map(|side| self.panels[side as usize].pinned)
    }

    /// Takes over what [`Self::pins`] has given.
    pub fn set_pins(&mut self, pins: [[bool; 2]; 3]) {
        for (side, pinned) in [Side::Top, Side::Left, Side::Right].into_iter().zip(pins) {
            self.panels[side as usize].pinned = pinned;
        }
    }

    pub fn toggle_pin(&mut self, side: Side) {
        let mode = self.mode();
        let panel = &mut self.panels[side as usize];
        panel.pinned[mode] = !panel.pinned[mode];
        panel.away = None;
        if panel.pinned[mode] {
            panel.open = Open::No;
        } else {
            self.open(side, Open::Pointer);
        }
    }

    /// Only one unpinned panel shows at a time.
    fn open(&mut self, side: Side, how: Open) {
        self.close_unpinned();
        let panel = &mut self.panels[side as usize];
        panel.open = how;
        panel.away = None;
    }

    fn rect(&self, side: Side) -> Rect {
        let Place { size, .. } = self.place;
        let top = self.place.top();
        let depth = self.depth(side);
        let below = top + self.panels[Side::Top as usize].inset.value;
        match side {
            Side::Top => Rect::from_min_size(pos2(0.0, top), vec2(size.x, depth)),
            Side::Left => Rect::from_min_max(pos2(0.0, below), pos2(depth, size.y)),
            Side::Right => Rect::from_min_max(pos2(size.x - depth, below), size.to_pos2()),
        }
    }

    /// For the pass of egui. `None` when there is nothing to draw.
    pub fn shown(&self, side: Side) -> Option<Shown> {
        let panel = &self.panels[side as usize];
        let opacity = panel.opacity.value();
        let way = match side {
            Side::Top => vec2(0.0, -1.0),
            Side::Left => vec2(-1.0, 0.0),
            Side::Right => vec2(1.0, 0.0),
        };
        (opacity > 0.0).then(|| Shown {
            rect: self.rect(side).translate(way * panel.shift()),
            opacity,
            pinned: self.is_pinned(side),
            live: panel.shown,
        })
    }

    /// What the panels take from the media in this frame, in points and in the order of
    /// [`Side::ALL`].
    pub fn insets(&self) -> [f32; 3] {
        [0, 1, 2].map(|side| self.panels[side].inset.value)
    }

    /// The same when nothing moves any more.
    pub fn settled_insets(&self) -> [f32; 3] {
        [0, 1, 2].map(|side| self.panels[side].inset.target)
    }

    /// The pointer is over an open panel.
    pub fn holds(&self, at: Pos2) -> bool {
        let is_over = |side: Side| self.is_open(side) && self.rect(side).contains(at);
        Side::ALL.into_iter().any(is_over)
    }

    /// A place of the pointer that calls the panel, for scripts.
    pub fn caller(&self, side: Side) -> Pos2 {
        let Place { size, .. } = self.place;
        let inside = ZONE[self.mode()] / 3.0;
        match side {
            Side::Top => pos2(size.x / 2.0, self.place.top() + inside),
            Side::Left => pos2(inside, size.y / 2.0),
            Side::Right => pos2(size.x - inside, size.y / 2.0),
        }
    }

    fn look(&self, at: Option<Pos2>) -> Seen {
        let Some(at) = at else {
            return Seen::default();
        };
        let zone = self.place.zone(at).filter(|side| !self.is_open(*side));
        let near = Side::ALL.map(|side| {
            self.panels[side as usize].open == Open::Pointer
                && self.rect(side).expand(NEAR).contains(at)
        });
        Seen {
            zone: zone.filter(|_| !self.holds(at)),
            near,
        }
    }

    /// Whether a pointer at this place needs a frame. The panels cost none otherwise.
    pub fn notices(&self, at: Option<Pos2>) -> bool {
        self.look(at) != self.seen
    }

    /// Once per frame, before the area of the media is asked for.
    pub fn step(&mut self, cx: &EdgeCx) -> EdgeStep {
        let state = |edges: &Self| {
            let looks = Side::ALL.map(|side| edges.shown(side));
            (looks, edges.insets())
        };
        let before = state(self);
        if let Some(width) = self.next_info.take() {
            self.info = Some(width);
            if self.is_pinned(Side::Right) {
                // The media stays at the edge that the pointer holds.
                self.panels[Side::Right as usize].inset.snap(width);
            }
        }
        let mut wake: Option<Instant> = None;
        let mut wake_at = |at: Instant| wake = Some(wake.map_or(at, |old| old.min(at)));
        let turned = self.place.full_screen != cx.place.full_screen;
        // The first frame, and the window itself jumps too.
        let jumps = turned || self.place.size == Vec2::ZERO || !cx.active;
        self.place = cx.place;
        if turned || !cx.active {
            self.quiet = cx.place.full_screen.then_some(cx.now + QUIET);
            self.dwell = None;
            self.close_unpinned();
        }

        let at = cx.pointer.filter(|_| cx.active);
        let zone = self.look(cx.pointer).zone;
        if jumps {
            self.stale = zone;
        } else if self.stale != zone {
            self.stale = None;
        }
        let mut zone = zone.filter(|_| at.is_some() && cx.free && self.stale.is_none());
        if let Some(until) = self.quiet.filter(|until| cx.now < *until) {
            if zone.take().is_some() {
                wake_at(until);
            }
        } else {
            self.quiet = None;
        }
        self.dwell = zone.map(|side| match self.dwell {
            Some((known, since)) if known == side => (side, since),
            _ => (side, cx.now),
        });
        if let Some((side, since)) = self.dwell {
            let due = since + tune::EDGE_DELAY.millis();
            if cx.now >= due {
                self.dwell = None;
                self.open(side, Open::Pointer);
            } else {
                wake_at(due);
            }
        }
        let seen = self.look(at);
        self.seen = seen;
        for (panel, near) in self.panels.iter_mut().zip(seen.near) {
            if panel.open != Open::Pointer || near || cx.busy {
                panel.away = None;
                continue;
            }
            let until = *panel.away.get_or_insert(cx.now) + LEAVE;
            if cx.now >= until {
                panel.away = None;
                panel.open = Open::No;
            } else {
                wake_at(until);
            }
        }

        let mut step = cx.step;
        if !tune::MOVE_PANELS.is_on() {
            step.mode = MotionMode::Off;
        }
        let mut moving = false;
        for side in Side::ALL {
            let (open, pinned) = (self.is_open(side), self.is_pinned(side));
            let inset = if pinned { self.depth(side) } else { 0.0 };
            let panel = &mut self.panels[side as usize];
            if jumps {
                panel.jump(open);
                panel.inset.snap(inset);
                continue;
            }
            panel.aim(open, step.mode);
            panel.inset.set_target(inset);
            moving |= panel.slide.step(step.movement(), Rest::PX);
            moving |= panel.opacity.step(step.fade());
            moving |= panel.inset.step(step.movement(), Rest::PX);
        }
        let after = state(self);
        EdgeStep {
            changed: before != after,
            refit: before.1 != after.1,
            moving,
            wake,
        }
    }
}

/// The left edge of the info panel. Returns the width that the user drags it to.
pub fn info_handle(ui: &Ui, rect: Rect) -> Option<f32> {
    let edge = Rect::from_center_size(rect.left_center(), vec2(HANDLE, rect.height()));
    let edge = edge.with_min_x(rect.left());
    let response = ui.interact(edge, ui.scope_id().with("info edge"), Sense::drag());
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
    }
    let at = response.interact_pointer_pos()?;
    response.dragged().then(|| rect.right() - at.x)
}

/// Fills `rect` in the colour of a panel, with the surface that its contents stand on.
pub fn sheet<R>(ui: &mut Ui, rect: Rect, pinned: bool, contents: impl FnOnce(&mut Ui) -> R) -> R {
    let on = if pinned {
        Surface::Window
    } else {
        Surface::Overlay
    };
    let color = Theme::of(ui.ctx()).on(on);
    let fill = if pinned { color.panel } else { color.overlay };
    ui.painter().rect_filled(rect, 0.0, fill);
    on_surface(ui, on, contents)
}

/// The pin of a panel at this place.
pub fn pin_button(ui: &mut Ui, center: Pos2, pinned: bool) -> Response {
    let (icon, name) = if pinned {
        (icon::PUSH_PIN_FILL, text_id!("kit-unpin"))
    } else {
        (icon::PUSH_PIN, text_id!("kit-pin"))
    };
    let side = Theme::of(ui.ctx()).size(crate::theme::size::STRIP_BUTTON);
    let place = Rect::from_center_size(center, Vec2::splat(side));
    let name = name.text();
    ui.put(place, IconButton::new(icon, &name).small().on(pinned))
}

/// A side panel with its title, its pin and contents that scroll. Returns the pin.
pub fn side_panel(
    ui: &mut Ui,
    rect: Rect,
    title: &str,
    pinned: bool,
    contents: impl FnOnce(&mut Ui),
) -> Response {
    sheet(ui, rect, pinned, |ui| {
        let inside = rect.shrink2(vec2(space::S16, 0.0));
        let (head, body) = inside.split_top_bottom_at_y(rect.top() + HEADER);
        let line = TextStyle::BodyStrong.line_height();
        let line = Rect::from_center_size(head.center(), vec2(head.width(), line));
        let mut top = ui.new_child(UiBuilder::new().id_salt("title").max_rect(line));
        top.add(Text::new(title).style(TextStyle::BodyStrong));
        let half = crate::theme::size::STRIP_BUTTON / 2.0;
        let pin = pin_button(
            ui,
            pos2(rect.right() - space::S8 - half, head.center().y),
            pinned,
        );
        let mut body = ui.new_child(UiBuilder::new().id_salt("contents").max_rect(body));
        body.spacing_mut().item_spacing.y = 0.0;
        body.set_clip_rect(
            body.clip_rect()
                .intersect(body.max_rect().expand(space::S8)),
        );
        egui::ScrollArea::vertical()
            .auto_shrink([false; 2])
            .show(&mut body, |ui| {
                contents(ui);
                ui.add_space(space::S16);
            });
        pin
    })
}

/// A command in the tools panel: its title, and its key at the right.
pub fn tool_row(ui: &mut Ui, title: &str, key: Option<&str>, on: Option<bool>) -> Response {
    let theme = Theme::of(ui.ctx());
    let color = theme.on(surface(ui));
    let size = vec2(ui.available_width(), theme.row_height());
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| match on {
        Some(on) => WidgetInfo::selected(Role::Button, true, on, title),
        None => WidgetInfo::labeled(Role::Button, true, title),
    });
    let state = if response.is_pointer_button_down_on() || on == Some(true) {
        ControlState::Pressed
    } else if response.hovered() || response.has_focus() {
        ControlState::Hover
    } else {
        ControlState::Rest
    };
    let look = theme.control(surface(ui), ControlKind::Quiet, state);
    let row = rect.expand2(vec2(space::S8, 0.0));
    ui.painter().rect_filled(row, radius::CONTROL, look.fill);
    let line = |text: &str, color, width| {
        let job = TextStyle::Small.line(text, color, width);
        ui.painter().layout_job(job)
    };
    let mut room = rect.width();
    if let Some(key) = key {
        let galley = line(key, color.text_secondary, f32::INFINITY);
        room -= galley.size().x + space::S8;
        let at = pos2(
            rect.right() - galley.size().x,
            rect.center().y - galley.size().y / 2.0,
        );
        ui.painter().galley(at, galley, color.text_secondary);
    }
    let galley = line(title, look.text, room.max(0.0));
    let at = pos2(rect.left(), rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, look.text);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Bench {
        edges: Edges,
        start: Instant,
        pointer: Option<Pos2>,
        full_screen: bool,
    }

    impl Bench {
        fn new() -> Self {
            let mut bench = Self {
                edges: Edges::default(),
                start: Instant::now(),
                pointer: None,
                full_screen: false,
            };
            assert_eq!(bench.at(0), EdgeStep::default());
            bench
        }

        /// The frame after so many milliseconds.
        fn at(&mut self, ms: u64) -> EdgeStep {
            self.edges.step(&EdgeCx {
                now: self.start + Duration::from_millis(ms),
                step: Step {
                    dt: 0.016,
                    mode: MotionMode::On,
                },
                place: Place {
                    size: vec2(1200.0, 800.0),
                    title: 32.0,
                    has_title: !self.full_screen,
                    full_screen: self.full_screen,
                },
                pointer: self.pointer,
                active: true,
                free: true,
                busy: false,
            })
        }

        fn settle(&mut self, ms: u64) {
            for frame in 0..200 {
                if !self.at(ms + frame).moving {
                    return;
                }
            }
            panic!("the movement has no end");
        }
    }

    #[test]
    fn a_panel_comes_after_a_rest_at_the_edge_and_goes_with_the_pointer() {
        let mut bench = Bench::new();
        let start = bench.start;
        bench.pointer = Some(pos2(1190.0, 400.0));
        assert!(bench.edges.notices(bench.pointer));
        assert_eq!(bench.at(10).wake, Some(start + Duration::from_millis(90)));
        assert!(!bench.edges.is_open(Side::Right));
        assert!(bench.at(90).moving);
        bench.settle(100);
        assert!(bench.edges.is_open(Side::Right));
        assert_eq!(bench.at(1000), EdgeStep::default(), "no frame at rest");
        // Near enough, then away.
        bench.pointer = Some(pos2(870.0, 400.0));
        assert!(!bench.edges.notices(bench.pointer));
        bench.pointer = Some(pos2(600.0, 400.0));
        assert!(bench.edges.notices(bench.pointer));
        assert_eq!(
            bench.at(2000).wake,
            Some(start + Duration::from_millis(2300))
        );
        assert!(bench.at(2300).moving);
        assert!(!bench.edges.is_open(Side::Right));
        bench.settle(2310);
        assert_eq!(bench.edges.shown(Side::Right), None);
        assert_eq!(bench.at(3000), EdgeStep::default());
    }

    #[test]
    fn the_info_panel_has_the_width_of_the_user() {
        let mut bench = Bench::new();
        bench.edges.toggle_pin(Side::Right);
        bench.settle(0);
        bench.edges.set_info_width(400.0);
        assert!(bench.at(400).refit);
        assert_eq!(bench.edges.insets(), [0.0, 0.0, 400.0]);
        let shown = bench.edges.shown(Side::Right).unwrap();
        assert_eq!(shown.rect.width(), 400.0);
        bench.edges.set_info_width(5000.0);
        bench.at(420);
        assert_eq!(bench.edges.info_width(), 480.0);
    }

    #[test]
    fn a_pin_takes_space_and_belongs_to_the_window_or_full_screen() {
        let mut bench = Bench::new();
        bench.edges.toggle(Side::Right);
        bench.settle(0);
        assert!(bench.edges.is_open_by_key());
        assert_eq!(bench.edges.insets(), [0.0; 3]);
        bench.edges.toggle_pin(Side::Right);
        assert!(bench.at(300).refit);
        assert_eq!(bench.edges.settled_insets(), [0.0, 0.0, INFO]);
        bench.settle(310);
        assert_eq!(bench.edges.insets(), [0.0, 0.0, INFO]);
        bench.edges.toggle(Side::Left);
        assert!(bench.edges.is_open(Side::Right), "only unpinned ones leave");
        bench.full_screen = true;
        bench.at(900);
        assert!(!bench.edges.is_open(Side::Right));
        assert_eq!(bench.edges.insets(), [0.0; 3]);
        // The edge is quiet at first.
        bench.pointer = Some(pos2(600.0, 1.0));
        bench.at(1000);
        bench.at(1200);
        assert!(!bench.edges.is_open(Side::Top));
        bench.at(1400);
        bench.at(1480);
        assert!(bench.edges.is_open(Side::Top));
        bench.full_screen = false;
        bench.at(1500);
        assert!(bench.edges.is_open(Side::Right) && !bench.edges.is_open(Side::Top));
    }
}
