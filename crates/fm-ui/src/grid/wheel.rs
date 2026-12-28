//! The wheel over the grid.

use egui::{Event, MouseWheelUnit, Rect, Ui};

use super::{GridOut, GridState};

impl GridState {
    pub(super) fn wheel(&mut self, ui: &Ui, area: Rect, out: &mut GridOut) {
        if !ui.rect_contains_pointer(area) {
            return;
        }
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
            (input.smooth_scroll_delta().y, notches, at)
        });
        if notches != 0.0 {
            out.resize = at.map(|at| (notches.signum() as i32, at));
        }
        if delta != 0.0 {
            self.scroll_to(self.scroll - f64::from(delta));
        }
    }
}
