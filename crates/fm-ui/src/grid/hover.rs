//! The card that tells more about the cell under the pointer.

use egui::{Id, LayerId, Margin, Order, Rect, Ui, pos2, vec2};

use crate::theme::{TextStyle, Theme, radius, size, space};

/// What the card says about one item.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HoverCard {
    /// Whole, on as many lines as it needs.
    pub name: String,
    pub facts: Vec<String>,
}

impl HoverCard {
    /// Beside the picture of a cell, inside the window.
    pub fn show(&self, ui: &Ui, beside: Rect) {
        let ctx = ui.ctx();
        let theme = Theme::of(ctx);
        let color = &theme.color;
        let layer = LayerId::new(Order::Tooltip, Id::unique("hover card"));
        let painter = ctx.layer_painter(layer);
        // egui keeps a text that it has laid out as long as it is shown.
        let line = |text: &str, style: TextStyle, ink| {
            let text = text.replace(char::is_control, "?");
            (
                painter.layout_job(style.lines(text, ink, size::MENU_MAX)),
                ink,
            )
        };
        let name = line(&self.name, TextStyle::Small, color.text);
        let facts = self.facts.iter();
        let facts = facts.map(|fact| line(fact, TextStyle::Figure, color.text_secondary));
        let lines: Vec<_> = std::iter::once(name).chain(facts).collect();
        let width = lines.iter().map(|(line, _)| line.size().x);
        let width = width.fold(0.0, f32::max).ceil();
        let height: f32 = lines.iter().map(|(line, _)| line.size().y).sum();
        let margin = vec2(space::S8, space::S4);
        let outer = vec2(width, height) + 2.0 * margin;

        let window = ctx.content_rect().shrink(space::S4);
        let right = beside.right() + space::S8;
        let left = beside.left() - space::S8 - outer.x;
        let x = if right + outer.x <= window.right() || left < window.left() {
            right.min(window.right() - outer.x)
        } else {
            left
        };
        let y = beside.top().min(window.bottom() - outer.y);
        let at = pos2(x.max(window.left()), y.max(window.top()));
        let inner = Rect::from_min_size(at + margin, vec2(width, height));
        let frame = theme
            .raised(Margin::symmetric(space::S8 as i8, space::S4 as i8))
            .corner_radius(radius::CONTROL);
        painter.add(frame.paint(inner));
        let mut top = inner.min;
        for (line, ink) in lines {
            let below = line.size().y;
            painter.galley(top, line, ink);
            top.y += below;
        }
    }
}
