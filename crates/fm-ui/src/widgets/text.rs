use egui::{Role, Sense, Ui, Widget, WidgetInfo, vec2};

use super::tooltip;
use crate::text::fit_name;
use crate::theme::{TextRole, TextStyle, Theme, surface};

/// A text in one of the styles of the theme.
#[must_use = "add it with ui.add"]
pub struct Text {
    text: String,
    style: TextStyle,
    role: TextRole,
    wrap: bool,
}

impl Text {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            style: TextStyle::default(),
            role: TextRole::default(),
            wrap: false,
        }
    }

    pub fn style(mut self, style: TextStyle) -> Self {
        self.style = style;
        self
    }

    pub fn role(mut self, role: TextRole) -> Self {
        self.role = role;
        self
    }

    /// Uses as many lines as it needs. Otherwise a long text is cut at the end of its line.
    pub fn wrap(mut self) -> Self {
        self.wrap = true;
        self
    }
}

impl Widget for Text {
    fn ui(self, ui: &mut Ui) -> egui::Response {
        let color = Theme::of(ui.ctx()).on(surface(ui)).role(self.role);
        let width = ui.available_width();
        let job = if self.wrap {
            self.style.lines(self.text.as_str(), color, width)
        } else {
            self.style.line(self.text.as_str(), color, width)
        };
        let galley = ui.painter().layout_job(job);
        let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &self.text));
        let cut = galley.elided;
        ui.painter().galley(rect.min, galley, color);
        if cut {
            tooltip(&response, &self.text, None);
        }
        response
    }
}

/// A file name, cut in the middle when it is too long. Then a tooltip has all of it.
#[must_use = "add it with ui.add"]
pub struct NameLabel<'a> {
    name: &'a str,
    style: TextStyle,
    role: TextRole,
    width: Option<f32>,
}

impl<'a> NameLabel<'a> {
    pub fn new(name: &'a str) -> Self {
        Self {
            name,
            style: TextStyle::Small,
            role: TextRole::default(),
            width: None,
        }
    }

    pub fn style(mut self, style: TextStyle) -> Self {
        self.style = style;
        self
    }

    pub fn role(mut self, role: TextRole) -> Self {
        self.role = role;
        self
    }

    /// The widest it may get. Without it, all of the space there is.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }
}

impl Widget for NameLabel<'_> {
    fn ui(self, ui: &mut Ui) -> egui::Response {
        let color = Theme::of(ui.ctx()).on(surface(ui)).role(self.role);
        let width = self.width.map_or(ui.available_width(), |width| {
            width.min(ui.available_width())
        });
        let fitted = fit_name(ui.ctx(), self.name, self.style, width);
        let job = self.style.line(&*fitted.text, color, f32::INFINITY);
        let galley = ui.painter().layout_job(job);
        let size = vec2(galley.size().x, self.style.line_height());
        let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(Role::Label, true, self.name));
        ui.painter().galley(rect.min, galley, color);
        if fitted.cut {
            tooltip(&response, self.name, None);
        }
        response
    }
}
