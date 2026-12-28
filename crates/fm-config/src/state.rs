use std::io;

use toml_edit::{Item, Table, Value};

use crate::last_commands::LastCommands;
use crate::pins::Pins;
use crate::progress::Progress;
use crate::recent::Recent;
use crate::targets::Targets;
use crate::{Paths, file};

const FILE: &str = "state.toml";

/// The contents of `state.toml`: what the program remembers without being asked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// The last viewer window that a file from the system has opened.
    pub viewer: Option<WindowGeometry>,
    pub browser: Option<WindowGeometry>,
    /// The last window filled the screen when it closed.
    pub full_screen: Option<bool>,
    /// Name of the GPU backend of the last run, so that only one is tried.
    pub gpu_backend: Option<String>,
    pub sidebar: Option<Sidebar>,
    /// How the last window showed its folders.
    pub view: Option<BrowserView>,
    pub pins: Pins,
    pub recent: Recent,
    pub commands: LastCommands,
    /// The folder or the address that the browser showed last. Only kept for a start with it.
    pub last_folder: Option<String>,
    pub targets: Targets,
    /// How loud the last film or song was.
    pub sound: Option<Sound>,
    pub look: Option<ViewerLook>,
    /// In a file of its own, `progress.toml`.
    pub progress: Progress,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sound {
    /// In percent.
    pub volume: f32,
    pub muted: bool,
    /// Used when the settings say that the speed is always kept.
    pub speed: f32,
}

/// What the user has chosen in the viewer by key. The shell knows the words.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewerLook {
    pub canvas: String,
    /// What the settings said about the canvas then. A later change of them wins.
    pub usual_canvas: String,
    /// Behind transparent pixels.
    pub behind: String,
    pub status: String,
    pub strip: bool,
    pub zoom_lock: bool,
    /// The pinned panels.
    pub pins: Vec<String>,
    /// Of the info panel, in points. `None` for the usual width.
    pub info_width: Option<f64>,
    /// What the settings said about the rest then, as words.
    pub usual: String,
}

/// Cell size, order and hidden files of the browser.
#[derive(Clone, Debug, PartialEq)]
pub struct BrowserView {
    /// Side of a cell in logical pixels.
    pub size: u32,
    /// The word that `browse.sort` has for the key.
    pub sort: String,
    pub descending: bool,
    pub folders_first: bool,
    pub hidden: bool,
}

/// The list of places in the browser.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sidebar {
    pub shown: bool,
    /// In logical pixels.
    pub width: f64,
}

impl State {
    /// Only the place of the last window and whether it filled the screen, which are needed before
    /// everything else.
    pub fn last_window(paths: &Paths) -> (Option<WindowGeometry>, bool) {
        let text = file::read(&paths.config.join(FILE)).ok().flatten();
        let text = text.unwrap_or_default();
        let Ok(document) = file::parse(FILE, &text) else {
            return (None, false);
        };
        (
            WindowGeometry::read(&document, "viewer"),
            full_screen(&document).unwrap_or_default(),
        )
    }

    /// A missing or damaged file gives the defaults without a message.
    pub fn load(paths: &Paths) -> Self {
        let text = file::read(&paths.config.join(FILE)).ok().flatten();
        let text = text.unwrap_or_default();
        let Ok(document) = file::parse(FILE, &text) else {
            return Self {
                progress: Progress::load(paths),
                ..Self::default()
            };
        };
        let backend = file::get(&document, "gpu", "backend").and_then(Item::as_str);
        Self {
            viewer: WindowGeometry::read(&document, "viewer"),
            browser: WindowGeometry::read(&document, "browser"),
            full_screen: full_screen(&document),
            gpu_backend: backend.map(ToOwned::to_owned),
            sidebar: Sidebar::read(&document),
            view: BrowserView::read(&document),
            pins: Pins::read(&document),
            recent: Recent::read(&document),
            commands: LastCommands::read(&document),
            last_folder: file::get(&document, "places", "last")
                .and_then(Item::as_str)
                .map(ToOwned::to_owned),
            targets: Targets::read(&document),
            sound: Sound::read(&document),
            look: ViewerLook::read(&document),
            progress: Progress::load(paths),
        }
    }

    /// Call it at the end and after changes have settled for 2 s. Fields without a value leave the
    /// last one in the file.
    pub fn save(&self, paths: &Paths) -> io::Result<()> {
        let path = paths.config.join(FILE);
        let change = |root: &mut Table| {
            for (section, geometry) in [("viewer", &self.viewer), ("browser", &self.browser)] {
                if let Some(geometry) = geometry {
                    geometry.write(root, section);
                }
            }
            if let Some(on) = self.full_screen {
                file::set(root, "viewer", "full_screen", on.into());
            }
            if let Some(backend) = &self.gpu_backend {
                file::set(root, "gpu", "backend", backend.into());
            }
            if let Some(sidebar) = self.sidebar {
                file::set(root, "sidebar", "shown", sidebar.shown.into());
                file::set(root, "sidebar", "width", sidebar.width.into());
            }
            if let Some(view) = &self.view {
                view.write(root);
            }
            self.pins.write(root);
            self.recent.write(root);
            self.commands.write(root);
            if let Some(folder) = &self.last_folder {
                file::set(root, "places", "last", folder.into());
            }
            self.targets.write(root);
            if let Some(sound) = self.sound {
                sound.write(root);
            }
            if let Some(look) = &self.look {
                look.write(root);
            }
        };
        let progress = self.progress.save(paths);
        let state = match file::edit(&path, change) {
            // Nobody writes this file by hand, so there is nothing to save in it.
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                let mut document = file::fresh();
                change(&mut document);
                file::write(&path, &document.to_string())
            }
            result => result,
        };
        state.and(progress)
    }
}

fn full_screen(root: &Table) -> Option<bool> {
    file::get(root, "viewer", "full_screen").and_then(Item::as_bool)
}

impl Sound {
    fn read(root: &Table) -> Option<Self> {
        let number = |key| {
            let value = file::get(root, "sound", key)?.as_float()? as f32;
            Some(value).filter(|value| value.is_finite() && *value >= 0.0)
        };
        Some(Self {
            volume: number("volume")?,
            muted: file::get(root, "sound", "muted")?.as_bool()?,
            speed: number("speed").filter(|speed| *speed > 0.0)?,
        })
    }

    fn write(self, root: &mut Table) {
        file::set(root, "sound", "volume", f64::from(self.volume).into());
        file::set(root, "sound", "muted", self.muted.into());
        file::set(root, "sound", "speed", f64::from(self.speed).into());
    }
}

impl ViewerLook {
    fn read(root: &Table) -> Option<Self> {
        let get = |key| file::get(root, "look", key);
        let word = |key| get(key).and_then(Item::as_str).map(str::to_owned);
        let is = |key| get(key).and_then(Item::as_bool);
        Some(Self {
            canvas: word("canvas")?,
            usual_canvas: word("usual_canvas")?,
            usual: word("usual").unwrap_or_default(),
            behind: word("behind")?,
            status: word("status")?,
            strip: is("strip")?,
            zoom_lock: is("zoom_lock")?,
            pins: file::texts(root, "look", "pins")?,
            info_width: get("info_width").and_then(Item::as_float),
        })
    }

    fn write(&self, root: &mut Table) {
        let mut set = |key, value: Value| file::set(root, "look", key, value);
        set("canvas", self.canvas.as_str().into());
        set("usual_canvas", self.usual_canvas.as_str().into());
        set("usual", self.usual.as_str().into());
        set("behind", self.behind.as_str().into());
        set("status", self.status.as_str().into());
        set("strip", self.strip.into());
        set("zoom_lock", self.zoom_lock.into());
        if let Some(width) = self.info_width {
            set("info_width", width.into());
        }
        file::set_texts(root, "look", "pins", &self.pins);
    }
}

impl BrowserView {
    fn read(root: &Table) -> Option<Self> {
        let get = |key| file::get(root, "browser", key);
        let is = |key| get(key).and_then(Item::as_bool);
        Some(Self {
            size: get("size")?.as_integer()?.try_into().ok()?,
            sort: get("sort")?.as_str()?.to_owned(),
            descending: is("descending").unwrap_or(false),
            folders_first: is("folders_first").unwrap_or(true),
            hidden: is("hidden").unwrap_or(false),
        })
    }

    fn write(&self, root: &mut Table) {
        let mut set = |key, value: Value| file::set(root, "browser", key, value);
        set("size", i64::from(self.size).into());
        set("sort", self.sort.as_str().into());
        set("descending", self.descending.into());
        set("folders_first", self.folders_first.into());
        set("hidden", self.hidden.into());
    }
}

impl Sidebar {
    fn read(root: &Table) -> Option<Self> {
        let width = file::get(root, "sidebar", "width")?;
        let whole = width.as_integer().map(|width| width as f64);
        let shown = file::get(root, "sidebar", "shown").and_then(Item::as_bool);
        Some(Self {
            shown: shown.unwrap_or(true),
            width: width.as_float().or(whole).filter(|width| *width > 0.0)?,
        })
    }
}

/// Place and size of a window, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowGeometry {
    pub size: [f64; 2],
    /// `None` on Wayland, which tells no position.
    pub position: Option<[f64; 2]>,
    pub maximized: bool,
    /// Scale of the monitor, for the first decode.
    pub scale: f64,
}

impl WindowGeometry {
    /// `None` when the size or the scale makes no sense.
    fn read(root: &Table, section: &str) -> Option<Self> {
        let number = |key| {
            let item = file::get(root, section, key)?;
            let whole = item.as_integer().map(|value| value as f64);
            item.as_float().or(whole).filter(|value| value.is_finite())
        };
        let size = [number("width")?, number("height")?];
        let scale = number("scale")?;
        if size[0] <= 0.0 || size[1] <= 0.0 || scale <= 0.0 {
            return None;
        }
        Some(Self {
            size,
            position: number("x").zip(number("y")).map(|(x, y)| [x, y]),
            maximized: file::get(root, section, "maximized")
                .and_then(Item::as_bool)
                .unwrap_or_default(),
            scale,
        })
    }

    fn write(&self, root: &mut Table, section: &str) {
        let mut set = |key, value: Value| file::set(root, section, key, value);
        set("width", self.size[0].into());
        set("height", self.size[1].into());
        set("maximized", self.maximized.into());
        set("scale", self.scale.into());
        if let Some([x, y]) = self.position {
            set("x", x.into());
            set("y", y.into());
        } else {
            file::remove(root, section, "x");
            file::remove(root, section, "y");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn state_survives_and_a_damaged_file_is_replaced() {
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: folder.path().to_owned(),
            ..Paths::default()
        };
        assert_eq!(State::load(&paths), State::default());
        let mut state = State {
            viewer: Some(WindowGeometry {
                size: [1200.0, 800.5],
                position: Some([-20.0, 40.0]),
                maximized: true,
                scale: 1.25,
            }),
            browser: None,
            full_screen: Some(true),
            gpu_backend: Some("vulkan".into()),
            sidebar: Some(Sidebar {
                shown: false,
                width: 312.5,
            }),
            view: Some(BrowserView {
                size: 256,
                sort: "modified".into(),
                descending: true,
                folders_first: false,
                hidden: true,
            }),
            pins: Pins(Some(vec!["C:\\a".into(), "sftp://nas/b/".into()])),
            recent: Recent(Some(vec!["/c".into()])),
            commands: LastCommands(Some(vec!["browse.sort size".into()])),
            last_folder: Some("/d".into()),
            targets: Targets(Some(Vec::new())),
            sound: Some(Sound {
                volume: 42.5,
                muted: true,
                speed: 1.25,
            }),
            look: Some(ViewerLook {
                canvas: "dark".into(),
                usual_canvas: "theme".into(),
                usual: "black off true false".into(),
                behind: "black".into(),
                status: "name".into(),
                strip: false,
                zoom_lock: true,
                pins: vec!["info".into()],
                info_width: Some(400.5),
            }),
            progress: Progress::default(),
        };
        state.save(&paths).unwrap();
        assert_eq!(State::load(&paths), state);
        assert_eq!(State::last_window(&paths), (state.viewer, true));

        state.viewer.as_mut().unwrap().position = None;
        state.save(&paths).unwrap();
        assert_eq!(State::load(&paths), state);

        fs::write(folder.path().join(FILE), "viewer = [").unwrap();
        assert_eq!(State::load(&paths), State::default());
        state.save(&paths).unwrap();
        assert_eq!(State::load(&paths), state);
    }

    #[test]
    fn a_window_without_a_size_is_forgotten() {
        let document = file::parse(FILE, "[viewer]\nwidth = 0\nheight = 10\nscale = 1\n").unwrap();
        assert_eq!(WindowGeometry::read(&document, "viewer"), None);
    }
}
