use egui::{Frame, Margin, Response, Shadow, Tooltip};

use super::{Text, last_input_was_key};
use crate::theme::{SHADOW, TextRole, TextStyle, Theme, radius, space};

/// Names a control, with the key that does the same. For a switched off control pass the reason.
/// It shows after the pointer has rested for 500 ms, and at once when the keyboard gets there.
pub fn tooltip(response: &Response, text: &str, key: Option<&str>) {
    let by_key = response.has_focus() && last_input_was_key(&response.ctx);
    let tooltip = if by_key {
        return tooltip_now(response, text, key);
    } else if response.enabled() {
        Tooltip::for_enabled(response)
    } else {
        Tooltip::for_disabled(response)
    };
    show(tooltip, response, text, key);
}

/// Without waiting for the pointer.
#[doc(hidden)]
pub fn tooltip_now(response: &Response, text: &str, key: Option<&str>) {
    let ctx = response.ctx.clone();
    let tooltip = Tooltip::always_open(ctx, response.layer_id, response.id, response);
    show(tooltip, response, text, key);
}

fn show(mut tooltip: Tooltip<'_>, response: &Response, text: &str, key: Option<&str>) {
    // Room for the focus ring.
    tooltip.popup = tooltip.popup.gap(space::S8).frame(frame(response));
    tooltip.show(|ui| {
        // Otherwise the row is as high as a button.
        ui.spacing_mut().interact_size.y = 0.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::S12;
            let text = Text::new(text).style(TextStyle::Small);
            if key.is_some() {
                ui.add(text);
            } else {
                // Long names of files need more than one line.
                ui.add(text.wrap());
            }
            if let Some(key) = key {
                let key = Text::new(key).style(TextStyle::Small);
                ui.add(key.role(TextRole::Muted));
            }
        });
    });
}

fn frame(response: &Response) -> Frame {
    // As high as one line at most, see `SHADOW`.
    let shadow = Shadow { blur: 24, ..SHADOW };
    Theme::of(&response.ctx)
        .raised(Margin::symmetric(space::S8 as i8, space::S4 as i8))
        .corner_radius(radius::CONTROL)
        .shadow(shadow)
}
