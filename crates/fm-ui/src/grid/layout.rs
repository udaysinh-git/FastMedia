use std::ops::Range;

use crate::theme::{TextStyle, space};
use fm_core::tune;

/// Between the frame and the name.
pub(super) const CAPTION_GAP: f32 = 6.0;
/// From this edge on, a cell has a second line below the name.
const TWO_LINES: f32 = 208.0;

/// Where the cells are. All of it is arithmetic on an index, so 100,000 items cost as much as ten.
///
/// Heights are `f64`, since a long folder is millions of points high. Everything is in points from
/// the upper left corner of the contents, which move with the scroll position.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GridLayout {
    pub len: usize,
    /// Side of the square that holds the picture of a cell.
    pub edge: f32,
    /// Of the area that shows the grid.
    pub width: f32,
    pub height: f32,
}

/// A movement of the focus.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Move {
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    First,
    Last,
}

impl Move {
    /// The words of the key file.
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "left" => Self::Left,
            "right" => Self::Right,
            "up" => Self::Up,
            "down" => Self::Down,
            "page_up" => Self::PageUp,
            "page_down" => Self::PageDown,
            "first" => Self::First,
            "last" => Self::Last,
            _ => return None,
        })
    }
}

impl GridLayout {
    pub fn columns(&self) -> usize {
        let room = self.width - 2.0 * space::S16 + space::S16;
        ((room / (self.edge + space::S16)) as usize).max(1)
    }

    pub fn has_two_lines(&self) -> bool {
        self.edge >= TWO_LINES && tune::CELL_NAMES.is_on()
    }

    /// From the upper edge of the picture square to the end of the text.
    pub fn cell_height(&self) -> f32 {
        if !tune::CELL_NAMES.is_on() {
            return self.edge;
        }
        let second = if self.has_two_lines() {
            TextStyle::Figure.line_height()
        } else {
            0.0
        };
        self.edge + CAPTION_GAP + TextStyle::Small.line_height() + second
    }

    fn row_height(&self) -> f64 {
        f64::from(self.cell_height() + space::S16)
    }

    fn rows(&self) -> usize {
        self.len.div_ceil(self.columns())
    }

    pub fn content_height(&self) -> f64 {
        if self.len == 0 {
            return 0.0;
        }
        self.rows() as f64 * self.row_height() + f64::from(space::S16)
    }

    pub fn max_scroll(&self) -> f64 {
        (self.content_height() - f64::from(self.height)).max(0.0)
    }

    /// From one column to the next. The room that is left goes between the columns.
    fn pitch(&self) -> f32 {
        let columns = self.columns();
        let least = self.edge + space::S16;
        if columns < 2 {
            return least;
        }
        ((self.width - 2.0 * space::S16 - self.edge) / (columns - 1) as f32).max(least)
    }

    /// The upper left corner of a cell.
    pub fn corner(&self, index: usize) -> (f32, f64) {
        let columns = self.columns();
        let x = space::S16 + (index % columns) as f32 * self.pitch();
        (x, self.row_top(index / columns))
    }

    fn row_top(&self, row: usize) -> f64 {
        f64::from(space::S16) + row as f64 * self.row_height()
    }

    /// Indices of the cells that are at least partly visible.
    pub fn visible(&self, scroll: f64) -> Range<usize> {
        let (first, end) = self.rows_between(scroll, scroll + f64::from(self.height));
        let columns = self.columns();
        (first * columns).min(self.len)..(end * columns).min(self.len)
    }

    /// The first row and the one after the last.
    fn rows_between(&self, top: f64, bottom: f64) -> (usize, usize) {
        let row = |y: f64| (y - f64::from(space::S16)) / self.row_height();
        let first = row(top).floor().max(0.0) as usize;
        let end = row(bottom).ceil().max(0.0) as usize;
        (first.min(end), end)
    }

    /// The cell at a point, text included. `None` between cells.
    pub fn index_at(&self, x: f32, y: f64) -> Option<usize> {
        let column = (x - space::S16) / self.pitch();
        let row = (y - f64::from(space::S16)) / self.row_height();
        if column < 0.0 || row < 0.0 || column as usize >= self.columns() {
            return None;
        }
        let index = row as usize * self.columns() + column as usize;
        let (left, top) = self.corner(index);
        let inside = x <= left + self.edge && y <= top + f64::from(self.cell_height());
        (inside && index < self.len).then_some(index)
    }

    /// The cells that a rectangle touches. Its corners may be in any order.
    pub fn touched(&self, from: (f32, f64), to: (f32, f64)) -> impl Iterator<Item = usize> + '_ {
        let (left, right) = (from.0.min(to.0), from.0.max(to.0));
        let (top, bottom) = (from.1.min(to.1), from.1.max(to.1));
        let columns = self.columns();
        let (first, end) = self.rows_between(top, bottom);
        let indices = first * columns..(end * columns).min(self.len);
        indices.filter(move |index| {
            let (x, y) = self.corner(*index);
            let across = x <= right && x + self.edge >= left;
            across && y <= bottom && y + f64::from(self.cell_height()) >= top
        })
    }

    /// The scroll position nearest to `scroll` that shows all of a cell.
    pub fn reveal(&self, index: usize, scroll: f64) -> f64 {
        let around = f64::from(space::S16);
        let top = self.corner(index).1 - around;
        let bottom = top + self.row_height() + around;
        let lowest = bottom - f64::from(self.height);
        // The upper edge wins in a window that is lower than a cell.
        scroll.max(lowest).min(top).clamp(0.0, self.max_scroll())
    }

    pub fn is_visible(&self, index: usize, scroll: f64) -> bool {
        self.visible(scroll).contains(&index)
    }

    /// Where a movement from a cell leads. The same cell at the end of the way.
    pub fn go(&self, from: usize, to: Move) -> usize {
        let Some(last) = self.len.checked_sub(1) else {
            return 0;
        };
        let from = from.min(last);
        let columns = self.columns();
        let page = ((f64::from(self.height) / self.row_height()) as usize).max(1);
        let up = |rows: usize| from - rows.min(from / columns) * columns;
        let down = |rows: usize| {
            let rows = rows.min(last / columns - from / columns);
            (from + rows * columns).min(last)
        };
        match to {
            Move::Left => from.saturating_sub(1),
            Move::Right => (from + 1).min(last),
            Move::Up => up(1),
            Move::Down => down(1),
            Move::PageUp => up(page),
            Move::PageDown => down(page),
            Move::First => 0,
            Move::Last => last,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Six columns.
    fn layout(len: usize) -> GridLayout {
        GridLayout {
            len,
            edge: 160.0,
            width: 1100.0,
            height: 700.0,
        }
    }

    #[test]
    fn only_the_rows_on_screen_count() {
        let grid = layout(100_000);
        assert_eq!(grid.columns(), 6);
        assert_eq!(grid.visible(0.0), 0..24);
        let deep = grid.visible(grid.max_scroll());
        assert_eq!(deep.end, 100_000);
        assert!(deep.len() <= 30, "{deep:?}");
        assert_eq!(layout(0).visible(0.0), 0..0);
        assert_eq!(layout(7).visible(0.0), 0..7);
        assert_eq!(GridLayout::default().visible(0.0), 0..0);
    }

    #[test]
    fn a_cell_is_found_at_its_place() {
        let grid = layout(100_000);
        for index in [0, 5, 6, 99_999] {
            let (x, y) = grid.corner(index);
            assert_eq!(grid.index_at(x + 80.0, y + 80.0), Some(index));
            assert_eq!(grid.index_at(x - 4.0, y + 80.0), None);
            assert!(grid.is_visible(index, grid.reveal(index, 0.0)));
        }
        let (x, y) = grid.corner(7);
        let touched: Vec<_> = grid.touched((x + 1.0, y + 1.0), (0.0, 0.0)).collect();
        assert_eq!(touched, [0, 1, 6, 7]);
    }

    #[test]
    fn the_keys_stop_at_the_ends() {
        let grid = layout(20);
        assert_eq!(grid.go(0, Move::Left), 0);
        assert_eq!(grid.go(5, Move::Right), 6);
        assert_eq!(grid.go(3, Move::Up), 3);
        assert_eq!(grid.go(10, Move::Down), 16);
        // The last row has two cells only.
        assert_eq!(grid.go(16, Move::Down), 19);
        assert_eq!(grid.go(0, Move::PageDown), 18);
        assert_eq!(grid.go(19, Move::Last), 19);
        assert_eq!(layout(0).go(4, Move::Down), 0);
    }

    #[test]
    fn a_visible_cell_does_not_scroll() {
        let grid = layout(1000);
        let scroll = grid.reveal(300, 0.0);
        assert!(scroll > 0.0);
        assert_eq!(grid.reveal(300, scroll), scroll);
        assert_eq!(grid.reveal(294, scroll), scroll);
        assert_eq!(grid.reveal(0, scroll), 0.0);
    }
}
