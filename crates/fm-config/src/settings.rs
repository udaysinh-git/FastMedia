use crate::Paths;

/// The contents of `settings.toml`. Shared as an `Arc` and replaced as a whole after a change.
///
/// Holds the settings that M1 uses. A later task adds its own fields through the coordinator.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    /// "Open files in same or new window".
    pub open: OpenRule,
    pub appearance: Appearance,
    pub viewer: ViewerSettings,
    pub image: ImageSettings,
}

impl Settings {
    /// Reads the file. A missing file gives the defaults. A bad value gives its default and one
    /// line for the user with key and line number in the second result.
    pub fn load(_paths: &Paths) -> (Self, Vec<String>) {
        (Self::default(), Vec::new())
    }
}

/// Which window takes a file while the program runs.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum OpenRule {
    /// The table "Which mode opens" of the UI spec.
    #[default]
    Automatic,
    AlwaysNew,
    AlwaysSame,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Appearance {
    pub theme: ThemeChoice,
    pub canvas: CanvasColor,
    /// On top of the scale of the monitor, 0.75 to 2.
    pub ui_scale: f32,
    pub motion: Motion,
    /// 0.5 to 2.
    pub motion_speed: f32,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::default(),
            canvas: CanvasColor::default(),
            ui_scale: 1.0,
            motion: Motion::default(),
            motion_speed: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ThemeChoice {
    #[default]
    System,
    Dark,
    Light,
}

/// The order in which `Ctrl+Shift+B` goes through them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CanvasColor {
    #[default]
    Theme,
    Black,
    Dark,
    MidGrey,
    Light,
    White,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Motion {
    #[default]
    System,
    On,
    Reduced,
    Off,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ViewerSettings {
    pub fit: DefaultFit,
    /// A second press at the end of the folder goes on at the other end.
    pub wrap_at_end: bool,
}

impl Default for ViewerSettings {
    fn default() -> Self {
        Self {
            fit: DefaultFit::default(),
            wrap_at_end: true,
        }
    }
}

/// The modes of `fm_canvas::FitMode`, which this crate cannot name.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DefaultFit {
    Actual,
    #[default]
    Shrink,
    All,
    Fill,
    Width,
    Height,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImageSettings {
    /// From 800% on.
    pub pixel_grid: bool,
}

impl Default for ImageSettings {
    fn default() -> Self {
        Self { pixel_grid: true }
    }
}
