//! The values of the UI spec, section 11. Each exists once, in this folder.

mod accents;
mod colors;
mod fonts;
mod glyph;
pub mod icon;
mod style;

use std::sync::Arc;

use egui::{Color32, Id, Margin, Shadow, Stroke};

pub use accents::named_accent;
pub use colors::{Colors, contrast};
pub use fonts::{FontStage, TextStyle, install_bundled_fonts, install_fonts, install_system_fonts};
pub use glyph::Icon;

/// The colours and sizes in use. Made once per change of the setting or of the system theme.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub kind: ThemeKind,
    pub color: Colors,
    pub density: Density,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ThemeKind {
    #[default]
    Dark,
    Light,
    HighContrast,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Density {
    #[default]
    Regular,
    /// Rows and buttons are 44 high.
    Touch,
}

/// Where a component is drawn. Overlays use the dark column in both themes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Surface {
    #[default]
    Window,
    Overlay,
}

/// What a text is, which decides its colour.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TextRole {
    #[default]
    Primary,
    /// Labels, supporting text.
    Secondary,
    /// Hints. Never on a pressed or selected row.
    Muted,
    Accent,
    Danger,
    Ok,
}

/// What a control does, which decides its colours.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ControlKind {
    /// With a border.
    #[default]
    Plain,
    /// Without a border at rest: icon buttons, rows, buttons on a plate.
    Quiet,
    /// The one yellow button of a dialog or a page.
    Primary,
    /// Deletes something for good.
    Danger,
}

/// Follows the pointer and the keys at once: none of these changes is animated.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ControlState {
    #[default]
    Rest,
    Hover,
    Pressed,
}

/// The colours of a control in one state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControlLook {
    pub fill: Color32,
    pub border: Stroke,
    pub text: Color32,
    pub icon: Color32,
}

/// Where the theme of a context is kept.
const KEY: &str = "fm-ui theme";
/// The tag of a `Ui` on another surface than the window.
const SURFACE: &str = "fm-ui surface";

impl Theme {
    pub fn new(kind: ThemeKind) -> Self {
        Self {
            kind,
            color: Colors::new(kind),
            density: Density::Regular,
        }
    }

    pub fn with_density(mut self, density: Density) -> Self {
        self.density = density;
        self
    }

    /// The colour of the chosen item in place of the yellow one. High contrast keeps its own.
    pub fn with_accent(mut self, name: &str) -> Self {
        if self.kind != ThemeKind::HighContrast && name != "yellow" {
            self.color.take_accent(name, self.kind == ThemeKind::Light);
        }
        self
    }

    /// Sets the style of a context and the theme its components read. Cheap enough to call after
    /// every change of the theme, and needed before the first pass.
    pub fn apply(&self, ctx: &egui::Context) {
        let style = Arc::new(style::style(self));
        // egui picks one of the two by the theme of the system, which is not our setting.
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            ctx.set_style_of(theme, Arc::clone(&style));
        }
        let theme = Arc::new(self.clone());
        ctx.data_mut(|data| data.insert_temp(Id::unique(KEY), theme));
    }

    /// The theme set by [`Theme::apply`], or the dark one.
    pub fn of(ctx: &egui::Context) -> Arc<Self> {
        ctx.data(|data| data.get_temp(Id::unique(KEY)))
            .unwrap_or_default()
    }

    /// The colours for a surface.
    pub fn on(&self, surface: Surface) -> Colors {
        match (surface, self.kind) {
            (Surface::Overlay, ThemeKind::Light) => Colors::dark(),
            _ => self.color.clone(),
        }
    }

    /// Width of borders and separators.
    pub fn line_width(&self) -> f32 {
        match self.kind {
            ThemeKind::HighContrast => 2.0,
            _ => 1.0,
        }
    }

    /// Height of a button or a field.
    pub fn control_height(&self) -> f32 {
        self.size(size::CONTROL)
    }

    /// Height of a row in a tree, a list or a menu.
    pub fn row_height(&self) -> f32 {
        self.size(size::ROW)
    }

    /// `regular`, or the size for fingers.
    pub fn size(&self, regular: f32) -> f32 {
        match self.density {
            Density::Regular => regular,
            Density::Touch => regular.max(size::TOUCH),
        }
    }

    pub fn control(&self, surface: Surface, kind: ControlKind, state: ControlState) -> ControlLook {
        let color = self.on(surface);
        let width = self.line_width();
        let none = Stroke::NONE;
        let line = |color| Stroke::new(width, color);
        let contrast = self.kind == ThemeKind::HighContrast;
        let (fill, border, text, icon) = match (kind, state) {
            (ControlKind::Primary, state) => {
                let fill = match state {
                    ControlState::Rest => color.accent_fill,
                    ControlState::Hover => color.accent_fill_hover,
                    ControlState::Pressed => color.accent_fill_pressed,
                };
                (fill, none, color.on_accent, color.on_accent)
            }
            (ControlKind::Danger, state) => {
                let (fill, border) = match state {
                    ControlState::Rest => (color.danger_fill, color.line_strong),
                    ControlState::Hover => (color.danger_fill_hover, color.accent),
                    ControlState::Pressed => (color.danger_fill_pressed, color.text_muted),
                };
                let border = if contrast { line(border) } else { none };
                (fill, border, color.on_danger, color.on_danger)
            }
            (_, ControlState::Hover) if contrast => {
                (color.hover, line(color.accent), color.text, color.text)
            }
            (_, ControlState::Pressed) if contrast => {
                (color.pressed, line(color.line), color.text, color.text)
            }
            (ControlKind::Plain, ControlState::Rest) => (
                Color32::TRANSPARENT,
                line(color.line_strong),
                color.text,
                color.text_secondary,
            ),
            (ControlKind::Plain, ControlState::Hover) => {
                (color.hover, line(color.line_strong), color.text, color.text)
            }
            // `line_strong` is too weak on `pressed`.
            (ControlKind::Plain, ControlState::Pressed) => (
                color.pressed,
                line(color.text_secondary),
                color.text,
                color.text,
            ),
            (ControlKind::Quiet, ControlState::Rest) => {
                (Color32::TRANSPARENT, none, color.text, color.text_secondary)
            }
            (ControlKind::Quiet, ControlState::Hover) => {
                (color.hover, none, color.text, color.text)
            }
            (ControlKind::Quiet, ControlState::Pressed) => {
                (color.pressed, none, color.text, color.text)
            }
        };
        ControlLook {
            fill,
            border,
            text,
            icon,
        }
    }

    /// Menus, dialogs and tooltips: level 1 of the spec with its border and shadow.
    pub fn raised(&self, margin: impl Into<Margin>) -> egui::Frame {
        egui::Frame::NONE
            .fill(self.color.raised)
            .stroke(Stroke::new(self.line_width(), self.color.line))
            .corner_radius(radius::FLOAT)
            .shadow(SHADOW)
            .inner_margin(margin)
    }

    /// The controller, notices and other plates that float over the media.
    pub fn plate(&self, margin: impl Into<Margin>) -> egui::Frame {
        let color = self.on(Surface::Overlay);
        self.raised(margin)
            .fill(color.overlay)
            .stroke(Stroke::new(self.line_width(), color.line))
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::new(ThemeKind::default())
    }
}

impl Colors {
    pub fn role(&self, role: TextRole) -> Color32 {
        match role {
            TextRole::Primary => self.text,
            TextRole::Secondary => self.text_secondary,
            TextRole::Muted => self.text_muted,
            TextRole::Accent => self.accent,
            TextRole::Danger => self.danger,
            TextRole::Ok => self.ok,
        }
    }
}

/// The surface that a `Ui` was put on with [`on_surface`].
pub fn surface(ui: &egui::Ui) -> Surface {
    let tag = |stack: &egui::UiStack| stack.tags().get_downcast(SURFACE).copied();
    ui.stack().iter().find_map(tag).unwrap_or_default()
}

/// Draws the contents with the colours of a surface. Every component in it follows. A menu or a
/// dialog opened from there is on the window surface again.
pub fn on_surface<R>(
    ui: &mut egui::Ui,
    surface: Surface,
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let info = egui::UiStackInfo::default().with_tag_value(SURFACE, surface);
    let builder = egui::UiBuilder::new().ui_stack_info(info);
    ui.scope_builder(builder, |ui| {
        let colors = Theme::of(ui.ctx()).on(surface);
        ui.visuals_mut().override_text_color = Some(colors.text);
        contents(ui)
    })
    .inner
}

/// Colour behind the media, set apart from the theme.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Canvas {
    /// That of the theme.
    #[default]
    Theme,
    Black,
    Dark,
    /// For judging exposure.
    MidGrey,
    Light,
    White,
}

impl Canvas {
    pub fn color(self, theme: &Theme) -> [u8; 3] {
        match self {
            Self::Theme => theme.color.canvas,
            Self::Black => [0x00; 3],
            Self::Dark => [0x18; 3],
            Self::MidGrey => [0x77; 3],
            Self::Light => [0xE6; 3],
            Self::White => [0xFF; 3],
        }
    }

    /// The next one when the user cycles through them.
    pub fn next(self) -> Self {
        match self {
            Self::Theme => Self::Black,
            Self::Black => Self::Dark,
            Self::Dark => Self::MidGrey,
            Self::MidGrey => Self::Light,
            Self::Light => Self::White,
            Self::White => Self::Theme,
        }
    }
}

/// The only shadow: below everything that floats.
pub const SHADOW: Shadow = Shadow {
    offset: [0, 8],
    // egui counts the whole width of the soft edge, so the 24 of the spec are 48 here. But it draws
    // a shadow with folds when the blur is higher than the plate, and a notice is 42 high.
    blur: 40,
    spread: 0,
    // Black at 32%.
    color: Color32::from_black_alpha(82),
};

/// Width of the focus ring and its distance from the control.
pub const RING: f32 = 2.0;

/// Seconds until a tooltip shows.
pub const TOOLTIP_DELAY: f32 = 0.5;

/// Distances in logical pixels.
pub mod space {
    pub const S2: f32 = 2.0;
    pub const S4: f32 = 4.0;
    pub const S8: f32 = 8.0;
    pub const S12: f32 = 12.0;
    pub const S16: f32 = 16.0;
    pub const S24: f32 = 24.0;
    pub const S32: f32 = 32.0;
    pub const S48: f32 = 48.0;
}

/// Corner radii in logical pixels.
pub mod radius {
    pub const MEDIA: f32 = 0.0;
    pub const COVER: f32 = 2.0;
    pub const CONTROL: f32 = 4.0;
    pub const FLOAT: f32 = 8.0;
}

/// Sizes in logical pixels at the regular density. [`Theme::size`] turns them into those for
/// fingers.
pub mod size {
    pub const ROW: f32 = 28.0;
    pub const CONTROL: f32 = 32.0;
    /// Icon button in the title strip.
    pub const STRIP_BUTTON: f32 = 28.0;
    pub const PLAY_BUTTON: f32 = 40.0;
    pub const TOUCH: f32 = 44.0;
    pub const NOTICE: f32 = 40.0;
    /// A text plate over the media.
    pub const PLATE: f32 = 24.0;
    /// In rows and in the title strip.
    pub const ICON_ROW: f32 = 16.0;
    /// In buttons.
    pub const ICON_BUTTON: f32 = 20.0;
    /// On a page without media.
    pub const ICON_STATE: f32 = 32.0;
    /// Widest text of a page without media, and of a dialog.
    pub const MESSAGE: f32 = 420.0;
    /// A dialog with fields.
    pub const FORM: f32 = 480.0;
    pub const MENU_MIN: f32 = 160.0;
    pub const MENU_MAX: f32 = 320.0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlays_are_dark_in_every_theme() {
        let light = Theme::new(ThemeKind::Light);
        assert_eq!(light.on(Surface::Overlay), Colors::dark());
        assert_eq!(light.on(Surface::Window), light.color);
        let contrast = Theme::new(ThemeKind::HighContrast);
        assert!(contrast.on(Surface::Overlay).overlay.is_opaque());
    }

    #[test]
    fn every_state_of_a_control_looks_different() {
        for kind in [ThemeKind::Dark, ThemeKind::Light, ThemeKind::HighContrast] {
            let theme = Theme::new(kind);
            for control in [
                ControlKind::Plain,
                ControlKind::Quiet,
                ControlKind::Primary,
                ControlKind::Danger,
            ] {
                let look = |state| theme.control(Surface::Window, control, state);
                let rest = look(ControlState::Rest);
                let hover = look(ControlState::Hover);
                let pressed = look(ControlState::Pressed);
                assert!(
                    rest != hover && hover != pressed && pressed != rest,
                    "{kind:?} {control:?}"
                );
            }
        }
    }

    #[test]
    fn touch_density_makes_targets_44_high() {
        let theme = Theme::default().with_density(Density::Touch);
        assert_eq!(theme.control_height(), 44.0);
        assert_eq!(theme.row_height(), 44.0);
        assert_eq!(theme.size(48.0), 48.0);
    }

    #[test]
    fn the_canvas_cycle_comes_back() {
        let mut canvas = Canvas::Theme;
        for _ in 0..6 {
            canvas = canvas.next();
        }
        assert_eq!(canvas, Canvas::Theme);
    }
}
