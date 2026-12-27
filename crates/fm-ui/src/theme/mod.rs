//! The values of the UI spec, section 11. Each exists once, in this folder.

/// The colours in use. Made once per change of the setting or of the system theme.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub kind: ThemeKind,
    pub color: Colors,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ThemeKind {
    #[default]
    Dark,
    Light,
    HighContrast,
}

/// sRGB. M1.7 adds a field for each token of the spec.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Colors {
    /// Behind the media in a window.
    pub canvas: [u8; 3],
    /// Behind the media in full screen.
    pub canvas_full: [u8; 3],
}

impl Theme {
    pub fn new(kind: ThemeKind) -> Self {
        let canvas = match kind {
            ThemeKind::Dark => [0x18; 3],
            ThemeKind::Light => [0xE6; 3],
            ThemeKind::HighContrast => [0x00; 3],
        };
        Self {
            kind,
            color: Colors {
                canvas,
                canvas_full: [0x00; 3],
            },
        }
    }

    /// Sets the style of a context. Cheap enough to call after every change of the theme, and
    /// needed before the first pass.
    pub fn apply(&self, _ctx: &egui::Context) {}
}

/// Where a component is drawn. Overlays use the dark column in both themes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Surface {
    #[default]
    Window,
    Overlay,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TextStyle {
    Title,
    State,
    #[default]
    Body,
    BodyStrong,
    Small,
    Figure,
}

/// Which fonts a context gets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FontStage {
    /// The interface font at weight 400, which is all that the second frame needs.
    First,
    /// Also weight 600, the icons and the fallback fonts of the system. After the first picture.
    All,
}

/// Registers fonts. The first call may come from another thread, before the context has a window.
pub fn install_fonts(_ctx: &egui::Context, _stage: FontStage) {}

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
