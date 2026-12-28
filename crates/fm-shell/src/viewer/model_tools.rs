//! The bar of a model, and lengths on it. Sections and parts are for batches 22 and 23.

use egui::{Align2, Color32, Id, LayerId, Order, Painter, Pos2, Stroke, Ui, pos2, vec2};
use fm_3d::{Lighting, Shading};
use fm_config::Settings;
use fm_core::FormatId;
use fm_gpu::Rect;
use fm_model::glam::{Vec2, Vec3};
use fm_model::{Aabb, Unit, length_text};
use fm_ui::controller::{Control, ControlAction, ControlMenu, ControllerModel};
use fm_ui::t;
use fm_ui::theme::{Icon, Surface, TextStyle, Theme, icon, radius, size, space};
use fm_ui::widgets::MenuEntry;

use super::controls::button;
use super::model::{ModelStage, unit_name};
use crate::commands::Command;
use crate::input::Keymap;
use crate::keep;
use crate::screen::{ScreenCx, ScreenOut};
use crate::state::Mode;

type Entry = MenuEntry<ControlAction>;

/// An edge of the box that is shorter on screen has no length, in points.
const SHORTEST: f32 = 32.0;

/// What the user has said about the folder comes first, then the settings and the format.
pub(super) fn unit(
    stage: &ModelStage,
    file: &std::path::Path,
    settings: &Settings,
) -> Option<Unit> {
    let kept = stage
        .folder()
        .and_then(|folder| keep::read(|state| state.progress.unit(folder).and_then(Unit::named)));
    let known = stage.chosen.or(kept);
    known
        .or_else(|| Unit::named(&settings.text("model.unit")))
        .or_else(|| {
            let format = FormatId::from_name(&file.to_string_lossy());
            // The standard of glTF says metres. The other formats say nothing.
            matches!(format, Some(FormatId::Glb | FormatId::Gltf)).then_some(Unit::Metre)
        })
}

fn entry(action: ControlAction, title: String) -> Entry {
    let command = Command {
        arg: action.arg.clone().map(Into::into),
        ..Command::new(action.command)
    };
    let key = Keymap::current().keys_of(&command).next();
    // Digits are named after their place on the keyboard.
    let key = key.map(|key| key.to_string().replace("Digit", ""));
    let entry = MenuEntry::item(action, title);
    match key {
        Some(key) => entry.key(key),
        None => entry,
    }
}

/// From left to right: surface, light, wireframe, ground and measuring, then view, size, a picture
/// of the model and the way back.
pub(super) fn bar(stage: &ModelStage) -> ControllerModel {
    let look = &stage.look;
    let switch = |command: &'static str, icon: Icon, on: bool| {
        let mut button = button(command, icon);
        button.on = Some(on);
        Control::Button(button)
    };
    let shadings = [
        (
            "material",
            Shading::Material,
            t!("set-model-shading-material"),
        ),
        ("clay", Shading::Clay, t!("set-model-shading-clay")),
        ("normals", Shading::Normals, t!("set-model-shading-normals")),
        ("checker", Shading::Checker, t!("set-model-shading-checker")),
    ];
    let shadings = shadings.into_iter().map(|(word, one, title)| {
        entry(ControlAction::with("model.shading", word), title).checked(one == look.shading)
    });
    let lights = [
        ("studio", Lighting::Studio, t!("set-model-light-studio")),
        (
            "daylight",
            Lighting::Daylight,
            t!("set-model-light-daylight"),
        ),
        (
            "overcast",
            Lighting::Overcast,
            t!("set-model-light-overcast"),
        ),
        ("side", Lighting::Side, t!("set-model-light-side")),
    ];
    let lights = lights.into_iter().map(|(word, one, title)| {
        entry(ControlAction::with("model.environment", word), title).checked(one == look.lighting)
    });
    let menu = |title: String, icon: Icon, entries: Vec<Entry>| {
        Control::Menu(ControlMenu {
            slider: None,
            text: title.clone(),
            title,
            icon: Some(icon),
            entries,
        })
    };
    ControllerModel {
        timeline: None,
        controls: vec![
            menu(t!("model-shading"), icon::CUBE, shadings.collect()),
            menu(t!("model-light"), icon::SUN, lights.collect()),
            Control::Gap,
            switch("model.wireframe", icon::POLYGON, look.wireframe),
            switch("model.ground_grid", icon::GRID_NINE, look.grid),
            switch("model.measure", icon::RULER, stage.measures),
            Control::Extra(button("model.up_axis", icon::ARROW_LINE_UP)),
            Control::Fill,
            menu(t!("model-view"), icon::EYE, views(stage)),
            menu(t!("model-size"), icon::RESIZE, sizes(stage)),
            Control::Extra(button("model.save_view", icon::CAMERA)),
            Control::Button(button("model.reset", icon::ARROW_COUNTER_CLOCKWISE)),
        ],
    }
}

fn views(stage: &ModelStage) -> Vec<Entry> {
    let sides = [
        ("front", t!("model-front")),
        ("back", t!("model-back")),
        ("right", t!("model-right")),
        ("left", t!("model-left")),
        ("top", t!("model-top")),
        ("bottom", t!("model-bottom")),
    ];
    let sides = sides
        .into_iter()
        .map(|(word, title)| entry(ControlAction::with("model.view", word), title));
    let plain = |command, title| entry(ControlAction::new(command), title);
    let mut entries: Vec<Entry> = sides.collect();
    entries.extend([
        MenuEntry::Line,
        plain("model.perspective", t!("model-parallel")).checked(stage.look.camera.flat),
        plain("model.turntable", t!("model-turning")).checked(stage.turns),
        plain("model.up_axis", t!("cmd-model-up-axis")),
        MenuEntry::Line,
        plain("model.save_view", t!("cmd-model-save-view")),
        plain("model.copy_view", t!("cmd-model-copy-view")),
    ]);
    entries
}

fn sizes(stage: &ModelStage) -> Vec<Entry> {
    let units = Unit::ALL.map(|unit| {
        let action = ControlAction::with("model.unit", unit.word());
        entry(action, unit_name(Some(unit))).checked(stage.unit() == Some(unit))
    });
    let measure = entry(
        ControlAction::new("model.measure"),
        t!("model-show-lengths"),
    );
    vec![
        measure.checked(stage.measures),
        MenuEntry::SubMenu {
            title: t!("model-numbers-are"),
            entries: units.into(),
        },
    ]
}

/// In each pass of egui, over the picture.
pub(super) fn show(ui: &mut Ui, cx: &ScreenCx<'_>, _: &mut ScreenOut) {
    let window = cx.window;
    if window.mode == Mode::Browser || window.flights.is_active() {
        return;
    }
    let Some(stage) = window.viewer.model.stage() else {
        return;
    };
    if !stage.measures {
        return;
    }
    let ctx = ui.ctx();
    let area = ctx.content_rect().size() * cx.scale;
    let region = super::canvas_region(window, [area.x, area.y], cx.scale);
    let view = View {
        stage: &stage,
        region,
        scale: cx.scale,
    };
    let clip = egui::Rect::from_min_size(
        pos2(region.x, region.y) / cx.scale,
        vec2(region.width, region.height) / cx.scale,
    );
    let layer = LayerId::new(Order::Middle, Id::unique("model lengths"));
    let painter = ctx.layer_painter(layer).with_clip_rect(clip);
    view.draw_box(&painter);
    view.draw_line(&painter);
}

struct View<'a> {
    stage: &'a ModelStage,
    region: Rect,
    scale: f32,
}

impl View<'_> {
    /// In points of egui.
    fn place(&self, point: Vec3) -> Option<Pos2> {
        let size = Vec2::new(self.region.width, self.region.height);
        let at = self.stage.look.camera.project(point, size)?;
        Some(pos2(at.x + self.region.x, at.y + self.region.y) / self.scale)
    }

    fn text(&self, length: f32) -> String {
        t!(
            "model-length",
            length = length_text(length),
            unit = unit_name(self.stage.unit())
        )
    }

    fn draw_box(&self, painter: &Painter) {
        let bounds = &self.stage.look.bounds;
        if bounds.is_empty() {
            return;
        }
        let color = Theme::of(painter.ctx()).on(Surface::Overlay).text_secondary;
        let mut lengths: [Option<(f32, [Pos2; 2])>; 3] = [None; 3];
        for (axis, from, to) in edges(bounds) {
            let (Some(a), Some(b)) = (self.place(from), self.place(to)) else {
                continue;
            };
            line(painter, [a, b], color.gamma_multiply(0.6));
            // The one lowest on screen carries the length, and of the upright ones the one furthest
            // to the left.
            let rank = match axis {
                1 => -(a.x + b.x),
                _ => a.y + b.y,
            };
            if lengths[axis].is_none_or(|(best, _)| rank > best) {
                lengths[axis] = Some((rank, [a, b]));
            }
        }
        let sides = (bounds.max - bounds.min).to_array();
        for (length, found) in sides.into_iter().zip(lengths) {
            if let Some((_, [a, b])) = found
                && a.distance(b) >= SHORTEST
            {
                line(painter, [a, b], color);
                label(painter, a + (b - a) / 2.0, &self.text(length), false);
            }
        }
    }

    /// Between the two points that were clicked.
    fn draw_line(&self, painter: &Painter) {
        let accent = Theme::of(painter.ctx()).on(Surface::Overlay).accent;
        let root = self.stage.look.root;
        let ends = self.stage.ends.iter();
        let places = ends.filter_map(|end| self.place(root.transform_point3(*end)));
        let places: Vec<Pos2> = places.collect();
        if let ([a, b], [from, to]) = (places.as_slice(), self.stage.ends.as_slice()) {
            line(painter, [*a, *b], accent);
            label(
                painter,
                *a + (*b - *a) / 2.0,
                &self.text(from.distance(*to)),
                true,
            );
        }
        for place in places {
            painter.circle_filled(place, 4.5, Color32::from_black_alpha(160));
            painter.circle_filled(place, 3.5, accent);
        }
    }
}

/// With a dark edge, so that it shows on a light model too.
fn line(painter: &Painter, ends: [Pos2; 2], color: Color32) {
    painter.line_segment(ends, Stroke::new(3.0, Color32::from_black_alpha(90)));
    painter.line_segment(ends, Stroke::new(1.0, color));
}

/// `84.2 mm` on a small plate.
fn label(painter: &Painter, at: Pos2, text: &str, strong: bool) {
    let colors = Theme::of(painter.ctx()).on(Surface::Overlay).clone();
    let color = if strong { colors.accent } else { colors.text };
    let job = TextStyle::Figure.line(text, color, f32::INFINITY);
    let text = painter.layout_job(job);
    let plate = vec2(text.size().x + space::S12, size::PLATE - space::S4);
    let plate = Align2::CENTER_CENTER.anchor_size(at, plate);
    painter.rect_filled(plate, radius::CONTROL, colors.overlay);
    painter.galley(plate.center() - text.size() / 2.0, text, color);
}

/// The twelve edges of a box, with the number of their axis.
fn edges(bounds: &Aabb) -> impl Iterator<Item = (usize, Vec3, Vec3)> {
    let (min, max) = (bounds.min, bounds.max);
    (0..12).map(move |number| {
        let (axis, corner) = (number / 4, number % 4);
        let mut from = min;
        for (bit, side) in [(axis + 1) % 3, (axis + 2) % 3].into_iter().enumerate() {
            if corner >> bit & 1 == 1 {
                from[side] = max[side];
            }
        }
        let mut to = from;
        to[axis] = max[axis];
        (axis, from, to)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_has_twelve_edges() {
        let bounds = Aabb {
            min: Vec3::ZERO,
            max: Vec3::new(1.0, 2.0, 3.0),
        };
        let all: Vec<_> = edges(&bounds).collect();
        let length: f32 = all.iter().map(|(_, from, to)| from.distance(*to)).sum();
        assert_eq!((all.len(), length), (12, 24.0));
    }
}
