//! Labels with values, as the info panel shows them, and the histogram of a picture.

use egui::{Mesh, Rect, Role, Sense, Shape, Ui, WidgetInfo, pos2, vec2};

use crate::text_id;
use crate::theme::{TextStyle, Theme, radius, space, surface};

/// Points.
const LABEL: f32 = 96.0;
const HISTOGRAM: f32 = 64.0;
/// Seconds that a value reads `Copied`.
const COPIED: f64 = 1.0;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Fact {
    pub label: String,
    pub value: String,
}

/// One group of rows. A click on a value copies it.
pub fn facts(ui: &mut Ui, group: &[Fact]) {
    for fact in group {
        row(ui, fact);
    }
}

fn row(ui: &mut Ui, fact: &Fact) {
    let color = Theme::of(ui.ctx()).on(surface(ui));
    let id = ui.scope_id().with(("fact", &fact.label));
    let now = ui.input(|input| input.time);
    let copied: Option<f64> = ui.data(|data| data.get_temp(id));
    let left = copied.map_or(0.0, |at| at + COPIED - now);
    let said = text_id!("kit-copied").text();
    let value = if left > 0.0 { &said } else { &fact.value };
    let width = ui.available_width();
    let style = TextStyle::Small;
    let label = style.line(&*fact.label, color.text_secondary, LABEL - space::S8);
    let label = ui.painter().layout_job(label);
    let value = style.lines(value, color.text, (width - LABEL).max(LABEL));
    let value = ui.painter().layout_job(value);
    let height = label.size().y.max(value.size().y) + space::S4;
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    response.widget_info(|| {
        let text = format!("{}: {}", fact.label, fact.value);
        WidgetInfo::labeled(Role::Button, true, text)
    });
    if response.hovered() || response.has_focus() {
        let row = rect.expand2(vec2(space::S8, 0.0));
        ui.painter().rect_filled(row, radius::CONTROL, color.hover);
    }
    let top = rect.top() + space::S2;
    ui.painter()
        .galley(pos2(rect.left(), top), label, color.text_secondary);
    ui.painter()
        .galley(pos2(rect.left() + LABEL, top), value, color.text);
    if response.clicked() {
        ui.ctx().copy_text(fact.value.clone());
        ui.data_mut(|data| data.insert_temp(id, now));
        ui.ctx().request_repaint();
    } else if left > 0.0 {
        let left = std::time::Duration::from_secs_f64(left);
        ui.ctx().request_repaint_after(left);
    }
}

/// How often each brightness occurs, from black at the left to white at the right. `counts` go from
/// 0 to 1.
pub fn histogram(ui: &mut Ui, counts: &[f32], name: &str) {
    let color = Theme::of(ui.ctx()).on(surface(ui));
    let size = vec2(ui.available_width(), HISTOGRAM);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Image, true, name));
    let wide = rect.width() / counts.len().max(1) as f32;
    let mut mesh = Mesh::default();
    for (index, count) in (0u16..).zip(counts) {
        let left = rect.left() + wide * f32::from(index);
        let top = rect.bottom() - rect.height() * count.clamp(0.0, 1.0);
        let bar = Rect::from_min_max(pos2(left, top), pos2(left + wide, rect.bottom()));
        mesh.add_colored_rect(bar, color.text_secondary);
    }
    ui.painter().add(Shape::mesh(mesh));
    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        egui::Stroke::new(1.0, color.line),
    );
}
