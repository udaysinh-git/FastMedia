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
        let (delta, step, at) = ui.input(|input| {
            let step = resizes(&input.events, line, &mut self.turned);
            let at = input.pointer.latest_pos();
            let delta = if tune::MOVE_SCROLL.is_on() {
                input.smooth_scroll_delta().y
            } else {
                whole(&input.events, line, area.height())
            };
            (delta, step, at)
        });
        if step != 0 {
            out.resize = at.map(|at| (step, at));
        }
        if delta != 0.0 {
            self.scroll_to(self.scroll - f64::from(delta));
        }
    }
}

/// The step to larger or smaller cells: one per notch with Ctrl, or for the same way on a trackpad.
/// `rest` is what is left for the next frame.
fn resizes(events: &[Event], line: f32, rest: &mut f32) -> i32 {
    let mut step = 0;
    for event in events {
        let Event::MouseWheel {
            unit,
            delta,
            modifiers,
            ..
        } = event
        else {
            continue;
        };
        if !modifiers.command {
            *rest = 0.0;
            continue;
        }
        let way = match unit {
            MouseWheelUnit::Point => delta.y / line.max(1.0),
            MouseWheelUnit::Line | MouseWheelUnit::Page => delta.y,
        };
        if *rest * way < 0.0 {
            *rest = 0.0;
        }
        *rest += way;
        // Three thirds are a little less than one.
        if rest.abs() > 0.999 {
            step = rest.signum() as i32;
            *rest = 0.0;
        }
    }
    step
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

#[cfg(test)]
mod tests {
    use egui::{Modifiers, TouchPhase, vec2};

    use super::*;

    fn turn(unit: MouseWheelUnit, y: f32) -> Event {
        Event::MouseWheel {
            unit,
            delta: vec2(0.0, y),
            phase: TouchPhase::Move,
            modifiers: Modifiers::COMMAND,
            source: egui::MouseWheelSource::Unknown,
        }
    }

    #[test]
    fn a_trackpad_changes_the_cells_as_a_wheel_does() {
        let mut rest = 0.0;
        let mut go = |unit, y| resizes(&[turn(unit, y)], 40.0, &mut rest);
        assert_eq!(go(MouseWheelUnit::Line, 1.0), 1);
        assert_eq!(go(MouseWheelUnit::Line, -2.0), -1, "one step each time");
        let small = [15.0, 15.0, 15.0, 15.0].map(|y| go(MouseWheelUnit::Point, y));
        assert_eq!(small, [0, 0, 1, 0]);
        assert_eq!(go(MouseWheelUnit::Point, -30.0), 0, "the other way");
        assert_eq!(go(MouseWheelUnit::Point, -10.0), -1);
    }
}
