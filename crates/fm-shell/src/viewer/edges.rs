//! The panels at the edges of the viewer: the filmstrip above, the tools at the left and the facts
//! at the right. `fm_ui::edge` decides when they show. This file gives them the window, their
//! contents and the thumbnails.

use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use egui::{Context, Id, Order, Sense, Ui, pos2, vec2};
use fm_core::{GridSource as _, ItemId, MediaKind, SetSnapshot, SurfaceKey, VisibleRange};
use fm_engine::ItemView;
use fm_gpu::{GpuContext, Rect, TexturePool};
use fm_motion::Step;
use fm_scene::{ThumbDraw, ThumbFit, ThumbPainter, ThumbQuad};
use fm_ui::edge::{self, EdgeCx, Edges, FILMSTRIP, Place, Shown, Side};
use fm_ui::filmstrip::{Filmstrip, FrameLook};
use fm_ui::t;
use fm_ui::theme::{Surface, Theme, space};

use super::{Facts, strip};
use crate::browser::{bucket, thumb};
use crate::commands::{self, Command, CommandState, Contexts, StateCx};
use crate::host::media_slot::media_slot;
use crate::info;
use crate::input::Keymap;
use crate::redraw::Dirty;
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::{Mode, WindowState};

/// The longest side of a frame in the filmstrip, in points.
const FRAME: f32 = 128.0;

/// The actions that stand in the tools panel, group by group.
const TOOLS: &[&[&str]] = &[
    &["image.rotate_left", "image.rotate_right"],
    &["view.zoom_in", "view.zoom_out"],
    &[
        "view.fit.actual",
        "view.fit.shrink",
        "view.fit.all",
        "view.fit.fill",
        "view.fit.width",
        "view.fit.height",
    ],
    &["window.full_screen", "view.browser"],
];

#[derive(Default)]
pub(crate) struct Panels {
    pub edges: Edges,
    /// A button of the pointer is down.
    pressed: bool,
    /// Physical pixels per point in the last frame.
    scale: f32,
    pub(super) wake: Option<Instant>,
    /// From the last pass of egui.
    busy: Cell<bool>,
    strip: RefCell<Filmstrip>,
    /// The frames on screen in points, with their positions in the set.
    frames: RefCell<Vec<(ItemId, egui::Rect)>>,
    visible: RefCell<Option<VisibleRange>>,
    quads: RefCell<Vec<ThumbQuad>>,
    painter: Option<ThumbPainter>,
    /// Drawn in the pass of egui.
    ready: Arc<Mutex<Option<ThumbDraw>>>,
    /// The user drags the edge of the info panel to here.
    info_width: Cell<Option<f32>>,
    /// Of the thumbnails in `ready`.
    revision: Option<u64>,
}

/// The name of a panel in commands and scripts.
pub(crate) fn parse(name: &str) -> Option<Side> {
    match name {
        "filmstrip" => Some(Side::Top),
        "tools" => Some(Side::Left),
        "info" => Some(Side::Right),
        _ => None,
    }
}

impl Panels {
    /// Whether a pointer at this place in physical pixels needs a frame.
    pub fn notices(&self, at: Option<[f32; 2]>, scale: f32) -> bool {
        self.edges.notices(at.map(|[x, y]| pos2(x, y) / scale))
    }

    pub fn holds(&self, [x, y]: [f32; 2], scale: f32) -> bool {
        self.edges.holds(pos2(x, y) / scale)
    }

    /// A button of the pointer went down or up.
    pub fn press(&mut self, down: bool) {
        self.pressed = down;
    }

    /// Lets the media go around the pinned panels. In physical pixels.
    pub fn cut(&self, region: Rect, scale: f32) -> Rect {
        let [top, left, right] = self.edges.insets().map(|inset| (inset * scale).round());
        Rect::new(
            region.x + left,
            region.y + top,
            (region.width - left - right).max(1.0),
            (region.height - top).max(1.0),
        )
    }

    /// The thumbnails that the filmstrip asks for.
    pub fn visible(&self) -> Option<VisibleRange> {
        self.visible.borrow().clone()
    }

    /// Thumbnails have come or gone since the filmstrip was drawn.
    pub fn is_old(&self, revision: u64) -> bool {
        self.visible.borrow().is_some() && self.revision.is_some_and(|known| known != revision)
    }

    /// Brings the thumbnails of the last pass to the GPU, before the interface is painted.
    pub fn prepare(
        &mut self,
        painter: &ThumbPainter,
        gpu: &GpuContext,
        size: [u32; 2],
        pool: &TexturePool,
    ) {
        if self.visible.borrow().is_none() {
            if self.revision.take().is_some() {
                *self.ready.lock().unwrap_or_else(PoisonError::into_inner) = None;
            }
            return;
        }
        let painter = self.painter.get_or_insert_with(|| painter.another(gpu));
        let (draw, _) = painter.prepare(gpu, size, pool, &self.quads.borrow());
        *self.ready.lock().unwrap_or_else(PoisonError::into_inner) = Some(draw);
        self.revision = Some(pool.thumb_revision());
    }

    pub fn device_lost(&mut self) {
        self.painter = None;
        self.revision = None;
        *self.ready.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// A place in physical pixels where the pointer calls this panel.
    #[cfg(feature = "automation")]
    pub fn caller(&self, side: Side) -> [f32; 2] {
        let at = self.edges.caller(side) * self.scale;
        [at.x, at.y]
    }

    /// The middle of an item in the filmstrip, in physical pixels.
    #[cfg(feature = "automation")]
    pub fn frame_of(&self, item: ItemId) -> Option<[f32; 2]> {
        let frames = self.frames.borrow();
        let (_, rect) = frames.iter().find(|(known, _)| *known == item)?;
        let at = rect.center() * self.scale;
        Some([at.x, at.y])
    }

    /// The names of the open panels.
    #[cfg(feature = "automation")]
    pub fn names(&self) -> String {
        let names = [
            (Side::Top, "filmstrip"),
            (Side::Left, "tools"),
            (Side::Right, "info"),
        ];
        let open = names.iter().filter(|(side, _)| self.edges.is_open(*side));
        let open: Vec<_> = open.map(|(_, name)| *name).collect();
        if open.is_empty() {
            "none".into()
        } else {
            open.join(", ")
        }
    }
}

/// Once per frame, before anyone asks for the area of the media. `size` is in physical pixels.
pub(crate) fn step(window: &mut WindowState, size: [f32; 2], scale: f32, step: Step, now: Instant) {
    let title = strip::height(scale) / scale;
    let viewer = &mut window.viewer;
    let place = Place {
        size: vec2(size[0], size[1]) / scale,
        title,
        has_title: viewer.options.strip && !window.full_screen,
        full_screen: window.full_screen,
    };
    // The system watches the buttons of the strip, and the pointer has not left them.
    let pointer = match viewer.hover {
        Some(_) => viewer.pointer.map(|pointer| pointer.at),
        None => viewer.pointer_at(),
    };
    let panels = &mut viewer.panels;
    panels.scale = scale;
    if let Some(width) = panels.info_width.take() {
        panels.edges.set_info_width(width);
    }
    let done = panels.edges.step(&EdgeCx {
        now,
        step,
        place,
        pointer: pointer.map(|[x, y]| pos2(x, y) / scale),
        active: matches!(window.mode, Mode::Viewer { .. }),
        free: !panels.pressed,
        busy: panels.busy.get(),
    });
    panels.wake = done.wake;
    if done.changed {
        window.dirty |= Dirty::CHROME;
    }
    if done.refit {
        window.dirty |= Dirty::MEDIA;
    }
    if done.moving {
        window.dirty |= Dirty::FLIGHT;
    }
}

/// Returns true when the title strip was drawn with the filmstrip.
pub(super) fn show(
    ctx: &Context,
    cx: &ScreenCx<'_>,
    item: &ItemView,
    facts: &Facts,
    out: &mut ScreenOut,
) -> bool {
    let panels = &cx.window.viewer.panels;
    let has_title = cx.window.viewer.options.strip && !cx.window.full_screen;
    let top = panels.edges.shown(Side::Top);
    match &top {
        Some(shown) => panel(ctx, "filmstrip", shown, |ui| {
            filmstrip(ui, cx, shown, !has_title, facts, out);
        }),
        None => {
            *panels.visible.borrow_mut() = None;
            panels.quads.borrow_mut().clear();
            panels.frames.borrow_mut().clear();
        }
    }
    if let Some(shown) = panels.edges.shown(Side::Left) {
        panel(ctx, "tools", &shown, |ui| tools(ui, cx, &shown, out));
    }
    if let Some(shown) = panels.edges.shown(Side::Right) {
        panel(ctx, "info", &shown, |ui| {
            let title = t!("info-title");
            let pin = edge::side_panel(ui, shown.rect, &title, shown.pinned, |ui| {
                info::show(ui, cx, item, facts);
            });
            if pin.clicked() {
                out.commands.push(pin_command("info"));
            }
            if let Some(width) = edge::info_handle(ui, shown.rect) {
                panels.info_width.set(Some(width));
                ui.ctx().request_repaint();
            }
        });
    }
    let was_busy = panels.busy.replace(ctx.egui_is_using_pointer());
    if was_busy && !panels.busy.get() {
        // The next frame decides whether a panel leaves.
        ctx.request_repaint();
    }
    top.is_some() && !has_title
}

fn pin_command(name: &str) -> Command {
    Command {
        arg: Some(name.into()),
        ..Command::new("view.pin_panel")
    }
}

/// One that fades out lets the pointer through.
fn panel(ctx: &Context, name: &str, shown: &Shown, contents: impl FnOnce(&mut Ui)) {
    egui::Area::new(Id::unique(("edge panel", name)))
        .order(Order::Foreground)
        .fixed_pos(shown.rect.min)
        .constrain(false)
        .fade_in(false)
        .interactable(shown.live)
        .show(ctx, |ui| {
            ui.set_opacity(shown.opacity);
            ui.set_clip_rect(shown.rect);
            ui.allocate_rect(shown.rect, Sense::click());
            contents(ui);
        });
}

fn filmstrip(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    shown: &Shown,
    with_title: bool,
    facts: &Facts,
    out: &mut ScreenOut,
) {
    let area = shown.rect.with_min_y(shown.rect.bottom() - FILMSTRIP);
    edge::sheet(ui, shown.rect, shown.pinned, |ui| {
        if with_title {
            let title = shown.rect.with_max_y(area.top());
            let on = if shown.pinned {
                Surface::Window
            } else {
                Surface::Overlay
            };
            let mut theme = Theme::of(ui.ctx()).as_ref().clone();
            theme.color = theme.on(on);
            strip::contents(ui, cx, &theme, title, facts, out);
            // The window does not move in full screen, so the pointer stays with the panel.
            let end = out.strip.buttons.iter().map(|(_, rect)| rect.width).sum();
            let on_left = cx.ends.buttons_on_left;
            out.strip.interactive = vec![fm_platform::StripRect {
                x: if on_left { end } else { 0.0 },
                y: 0.0,
                width: title.width() * cx.scale - end,
                height: title.height() * cx.scale,
            }];
        }
        let set = cx.window.set.and_then(|set| cx.engine.snapshot(set));
        if let Some(set) = set {
            frames(ui, cx, area, shown.opacity, &set, out);
        }
        let pin = pos2(
            area.right() - space::S8 - 12.0,
            area.top() + space::S8 + 12.0,
        );
        if edge::pin_button(ui, pin, shown.pinned).clicked() {
            out.commands.push(pin_command("filmstrip"));
        }
    });
}

fn frames(
    ui: &mut Ui,
    cx: &ScreenCx<'_>,
    area: egui::Rect,
    opacity: f32,
    set: &SetSnapshot,
    out: &mut ScreenOut,
) {
    let panels = &cx.window.viewer.panels;
    let edge = FRAME * cx.scale;
    let thumb = |item: ItemId| thumb(cx.engine, cx.textures, item, edge, cx.scale);
    let look = |item: ItemId| {
        let found = thumb(item);
        let shape = found.map(|(_, shape)| shape).or_else(|| {
            let size = set.details(item)?.dimensions?;
            Some([size.width as f32, size.height as f32])
        });
        FrameLook {
            aspect: shape
                .filter(|[width, height]| *width > 0.0 && *height > 0.0)
                .map(|[width, height]| width / height),
            ready: found.is_some(),
        }
    };
    let window = ui.ctx().content_rect();
    let ready = Arc::clone(&panels.ready);
    let mut strip = panels.strip.borrow_mut();
    let done = strip.show(ui, area, set, cx.window.focus, &look, |frames| {
        let quad = |key: SurfaceKey, rect: egui::Rect| {
            let rect = rect * cx.scale;
            ThumbQuad {
                key: Some(key),
                cell: Rect::new(
                    rect.left().round(),
                    rect.top().round(),
                    rect.width().round(),
                    rect.height().round(),
                ),
                fit: ThumbFit::Cover,
                radius: 0.0,
                opacity,
                placeholder: [0; 4],
            }
        };
        let quads = frames.iter();
        let quads = quads.filter_map(|(item, rect)| Some(quad(thumb(*item)?.0, *rect)));
        *panels.quads.borrow_mut() = quads.collect();
        // The viewport covers the window, since the places are those in the window.
        Some(media_slot(window, move |pass, _| {
            let ready = ready.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(draw) = &*ready {
                draw.record(pass);
            }
        }))
    });
    *panels.visible.borrow_mut() = Some(VisibleRange {
        set: set.id,
        set_rev: set.rev,
        items: done.visible,
        bucket: bucket(edge),
    });
    *panels.frames.borrow_mut() = done.frames;
    if let Some(index) = done.chosen {
        out.commands.push(Command {
            arg: Some(index.to_string().into()),
            ..Command::new("nav.go_to")
        });
    }
}

fn tools(ui: &mut Ui, cx: &ScreenCx<'_>, shown: &Shown, out: &mut ScreenOut) {
    let viewer = &cx.window.viewer;
    let view = viewer.view.as_ref();
    let contexts = view.map_or(Contexts::empty(), |view| view.contexts());
    let contexts = contexts | Contexts::VIEWER | Contexts::EVERYWHERE;
    let set = cx.window.set.and_then(|set| cx.engine.snapshot(set));
    let row = set.as_ref().zip(cx.window.focus);
    let kind = row.and_then(|(set, item)| Some(set.row(item)?.kind));
    let has_camera = matches!(kind, Some(MediaKind::Image | MediaKind::Video));
    let state = StateCx {
        engine: cx.engine,
        window: cx.window,
    };
    let title = t!("view-tools");
    let pin = edge::side_panel(ui, shown.rect, &title, shown.pinned, |ui| {
        let mut is_first = true;
        for group in TOOLS {
            let applies = |name: &str| {
                let is_view = name.starts_with("view.zoom") || name.starts_with("view.fit");
                let def = commands::find(name)?;
                (def.contexts.intersects(contexts) && (has_camera || !is_view)).then_some(def)
            };
            let rows: Vec<_> = group.iter().filter_map(|name| applies(name)).collect();
            if rows.is_empty() {
                continue;
            }
            if !std::mem::take(&mut is_first) {
                ui.add_space(space::S16);
            }
            for def in rows {
                let on = match (def.state)(&state) {
                    CommandState::Enabled => None,
                    CommandState::Checked(on) => Some(on),
                    CommandState::Disabled(_) => continue,
                };
                let title = fm_ui::text::format(&commands::title_id(def.name), &[]);
                let command = Command::new(def.name);
                // A wheel is no key, and digits are named after their place on the keyboard.
                let key = Keymap::current()
                    .keys_of(&command)
                    .map(|key| key.to_string())
                    .find(|key| !key.contains("Wheel"))
                    .map(|key| key.replace("Digit", ""));
                if edge::tool_row(ui, &title, key.as_deref(), on).clicked() {
                    out.commands.push(command);
                }
            }
        }
    });
    if pin.clicked() {
        out.commands.push(pin_command("tools"));
    }
}
