//! Marks, stars and progress on the picture of a cell.

use egui::{Painter, Rect};

use crate::theme::Theme;

/// What the user has said about a file, and how far he has come in it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marks {}

pub(super) fn paint(_painter: &Painter, _theme: &Theme, _frame: Rect, _marks: &Marks) {}
