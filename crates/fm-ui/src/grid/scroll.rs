//! The scroll bar at the right of the grid.

use egui::{Rect, Ui, pos2};

use super::GridState;
use crate::theme::{Theme, space};

/// For the pointer around the bar.
pub(super) const ROOM: f32 = 12.0;
const LEAST: f32 = 32.0;

impl GridState {
    pub(super) fn scroll_bar(&mut self, ui: &Ui, area: Rect, bar: &egui::Response) {
        let most = self.layout.max_scroll();
        if most <= 0.0 {
            return;
        }
        let height = f64::from(area.height());
        let handle = (height * height / (height + most)).max(f64::from(LEAST));
        let way = (height - handle).max(1.0);
        if bar.drag_started()
            && let Some(at) = bar.interact_pointer_pos()
        {
            let jump = ui.input(|input| input.modifiers.shift);
            self.press_track(f64::from(at.y - area.top()), handle, height, jump);
        }
        if bar.dragged() {
            let delta = f64::from(bar.drag_delta().y);
            self.scroll_to(self.scroll + delta * most / way);
        }
        let theme = Theme::of(ui.ctx());
        let held = bar.hovered() || bar.dragged();
        let (width, color) = if held {
            (space::S8, theme.color.line_strong)
        } else {
            (space::S4, theme.color.pressed)
        };
        let top = area.top() + (self.scroll / most * way) as f32;
        let right = area.right() - space::S2;
        let rect = Rect::from_min_max(pos2(right - width, top), pos2(right, top + handle as f32));
        ui.painter().rect_filled(rect, width / 2.0, color);
    }

    /// The button went down at `at` below the upper end of the track. Beside the handle that goes
    /// one page, or with `jump` to this place. All in points.
    fn press_track(&mut self, at: f64, handle: f64, height: f64, jump: bool) {
        let most = self.layout.max_scroll();
        let way = (height - handle).max(1.0);
        let top = self.scroll / most * way;
        if jump {
            self.scroll_to((at - handle / 2.0) / way * most);
        } else if at < top {
            self.scroll_to(self.scroll - height);
        } else if at > top + handle {
            self.scroll_to(self.scroll + height);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::GridLayout;

    #[test]
    fn a_press_beside_the_handle_goes_one_page() {
        let mut grid = GridState::default();
        let layout = GridLayout {
            len: 1000,
            edge: 96.0,
            width: 700.0,
            height: 400.0,
        };
        grid.set_layout(layout, None);
        let most = layout.max_scroll();
        grid.press_track(300.0, 40.0, 400.0, false);
        assert_eq!(grid.scroll(), 400.0);
        grid.press_track(300.0, 40.0, 400.0, false);
        assert_eq!(grid.scroll(), 800.0);
        grid.press_track(0.0, 40.0, 400.0, false);
        assert_eq!(grid.scroll(), 400.0);
        // On the handle nothing moves.
        grid.press_track(400.0 / most * 360.0 + 1.0, 40.0, 400.0, false);
        assert_eq!(grid.scroll(), 400.0);
        grid.press_track(200.0, 40.0, 400.0, true);
        assert!((grid.scroll() - most / 2.0).abs() < 0.001);
        grid.press_track(400.0, 40.0, 400.0, true);
        assert_eq!(grid.scroll(), most);
    }
}
