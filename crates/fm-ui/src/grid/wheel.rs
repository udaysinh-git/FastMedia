//! The wheel over the grid.

use egui::{Event, MouseWheelUnit, Rect, Ui};
use fm_core::tune;

use super::{GridOut, GridState};

impl GridState {
    pub(super) fn wheel(&mut self, ui: &Ui, area: Rect, out: &mut GridOut) {
        if !ui.rect_contains_pointer(area) {
            return;
        }
        let line = ui
            .ctx()
            .options(|options| options.input_options.line_scroll_speed);
        let (delta, notches, at) = ui.input(|input| {
            let mut notches = 0.0;
            for event in &input.events {
                if let Event::MouseWheel {
                    unit: MouseWheelUnit::Line,
                    delta,
                    modifiers,
                    ..
                } = event
                    && modifiers.command
                {
                    notches += delta.y;
                }
            }
            let at = input.pointer.latest_pos();
            let delta = if tune::MOVE_SCROLL.is_on() {
                input.smooth_scroll_delta().y
            } else {
                whole(&input.events, line, area.height())
            };
            (delta, notches, at)
        });
        if notches != 0.0 {
            out.resize = at.map(|at| (notches.signum() as i32, at));
        }
        if delta != 0.0 {
            self.scroll_to(self.scroll - f64::from(delta));
        }
    }
}

/// The way of the wheel in points, without the glide of egui.
fn whole(events: &[Event], line: f32, page: f32) -> f32 {
    let ways = events.iter().map(|event| match event {
        Event::MouseWheel {
            unit,
            delta,
            modifiers,
            ..
        } if !modifiers.command => match unit {
            MouseWheelUnit::Point => delta.y,
            MouseWheelUnit::Line => delta.y * line,
            MouseWheelUnit::Page => delta.y * page,
        },
        _ => 0.0,
    });
    ways.sum()
}
