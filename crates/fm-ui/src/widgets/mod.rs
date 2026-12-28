//! Buttons, fields, the controls of forms, texts, tooltip, menu, notice, dialog and the page
//! without media, one file per component.
//!
//! Every component reads the theme of its context (see [`Theme::apply`]) and the surface it stands
//! on (see [`on_surface`](crate::theme::on_surface)), so a screen names no colours and no sizes.
//! States follow the pointer and the keys at once. Fades come from outside as an opacity.

mod button;
mod capture;
mod dialog;
mod field;
mod keycap;
mod line;
mod list;
mod menu;
mod message;
mod notice;
mod number;
mod path;
mod plate;
mod search;
mod sections;
mod segments;
mod slider;
mod swatches;
mod text;
mod ticks;
mod toggle;
mod tooltip;

use egui::{
    Align, Context, CornerRadius, Id, Key, Modifiers, Painter, Rect, Response, Stroke, StrokeKind,
    Ui,
};

use crate::theme::{ControlState, RING, Theme, radius, surface};

pub use button::{Button, IconButton};
pub use capture::{Captured, KeyCapture};
pub use dialog::{Dialog, DialogButton};
pub use field::{Select, TextField, check, side_by_side};
pub use keycap::{KeyCap, KeyCapAction, key_name};
pub use list::{ListAction, ListReply, OrderedList};
pub use menu::{ItemState, Menu, MenuEntry, MenuItem};
pub use message::Message;
pub use notice::{Notice, NoticeEvent, Notices};
pub use number::NumberField;
pub use path::{PathAction, PathField};
pub use plate::{plate, text_plate};
pub use search::SearchField;
pub use sections::{Section, SectionList};
pub use segments::Segments;
pub use slider::{Slider, SliderReply};
pub use swatches::{Swatch, Swatches};
pub use text::{NameLabel, Text};
pub use ticks::TickList;
pub use toggle::Toggle;
pub use tooltip::{tooltip, tooltip_now};

/// Shows a control in a state that it is not in, for the pages of the gallery.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[doc(hidden)]
pub enum Preview {
    #[default]
    Live,
    Hover,
    Pressed,
    Focus,
    /// What is typed or set does not fit.
    Error,
}

/// What a control of a form gives back in each pass.
#[derive(Debug)]
pub struct Reply<T> {
    /// That of the part which takes the focus, so a row can hand it over with `request_focus`.
    pub response: Response,
    /// What the user wants, once. The caller keeps the present value and draws with it.
    pub value: Option<T>,
}

fn state(response: &Response, preview: Preview) -> ControlState {
    match preview {
        Preview::Hover => ControlState::Hover,
        Preview::Pressed => ControlState::Pressed,
        Preview::Focus | Preview::Error => ControlState::Rest,
        Preview::Live if response.is_pointer_button_down_on() => ControlState::Pressed,
        Preview::Live if response.hovered() => ControlState::Hover,
        Preview::Live => ControlState::Rest,
    }
}

/// Whether the focus ring shows: a control has the focus and the last input was a key.
fn shows_focus(response: &Response, preview: Preview) -> bool {
    preview == Preview::Focus || response.has_focus() && last_input_was_key(&response.ctx)
}

pub(crate) fn last_input_was_key(ctx: &Context) -> bool {
    #[derive(Clone, Copy, Default)]
    struct LastInput {
        pass: u64,
        key: bool,
    }
    let pass = ctx.cumulative_pass_nr();
    let id = Id::unique("fm-ui last input");
    let mut last: LastInput = ctx.data(|data| data.get_temp(id)).unwrap_or_default();
    if last.pass != pass {
        last.pass = pass;
        ctx.input(|input| {
            for event in &input.events {
                match event {
                    egui::Event::Key { pressed: true, .. } => last.key = true,
                    egui::Event::PointerButton { .. } | egui::Event::Touch { .. } => {
                        last.key = false;
                    }
                    _ => {}
                }
            }
        });
        ctx.data_mut(|data| data.insert_temp(id, last));
    }
    last.key
}

/// How often a key was pressed in this pass. It is taken out of the input, so nothing around the
/// control acts on it.
fn presses(ui: &Ui, key: Key) -> usize {
    ui.input_mut(|input| input.count_and_consume_key(Modifiers::NONE, key))
}

/// The ring outside a control, with corners that follow those of the control.
fn focus_ring(ui: &Ui, rect: Rect, color: egui::Color32) {
    ring(ui, rect, radius::CONTROL, color);
}

/// The same for a control with another radius.
fn ring(ui: &Ui, rect: Rect, radius: f32, color: egui::Color32) {
    let radius = CornerRadius::same((radius + RING) as u8);
    let stroke = Stroke::new(RING, color);
    let ring = rect.expand(RING);
    // The ring may reach over the edge of a tight container.
    let painter = ui.painter();
    let clip = painter.clip_rect().expand(2.0 * RING);
    painter
        .with_clip_rect(clip)
        .rect_stroke(ring, radius, stroke, StrokeKind::Outside);
}

pub(crate) fn accent(ui: &Ui) -> egui::Color32 {
    Theme::of(ui.ctx()).on(surface(ui)).accent
}

/// A line between groups.
fn separator(painter: &Painter, theme: &Theme, rect: Rect) {
    let stroke = Stroke::new(theme.line_width(), theme.color.line);
    painter.hline(rect.x_range(), rect.center().y, stroke);
}

/// A row of buttons in the middle or at the right. Its width is known after the first pass, which
/// egui repeats when it was wrong.
fn aligned_row<R>(ui: &mut Ui, align: Align, contents: impl FnOnce(&mut Ui) -> R) -> R {
    let id = ui.scope_id().with("row width");
    let width: f32 = ui.data(|data| data.get_temp(id)).unwrap_or(0.0);
    let (inner, used) = ui
        .horizontal(|ui| {
            let room = (ui.available_width() - width).max(0.0);
            // Not `add_space`, which would count as an item and add the space between items.
            // The row keeps the whole width behind its left edge, or a wrong first width would cut
            // the texts and never grow.
            let left = (room * align.to_factor()).floor();
            let rect = ui.max_rect().translate(egui::vec2(left, 0.0));
            let row = ui.scope_builder(egui::UiBuilder::new().max_rect(rect), contents);
            (row.inner, row.response.rect.width())
        })
        .inner;
    if (used - width).abs() > 0.5 {
        ui.data_mut(|data| data.insert_temp(id, used));
        ui.ctx().request_discard("a new row of buttons");
    }
    inner
}
