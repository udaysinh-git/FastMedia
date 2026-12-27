use std::io;

use toml_edit::{Item, Table, Value};

use crate::{Paths, file};

const FILE: &str = "state.toml";

/// The contents of `state.toml`: what the program remembers without being asked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// The last viewer window that a file from the system has opened.
    pub viewer: Option<WindowGeometry>,
    pub browser: Option<WindowGeometry>,
    /// Name of the GPU backend of the last run, so that only one is tried.
    pub gpu_backend: Option<String>,
    pub sidebar: Option<Sidebar>,
}

/// The list of places in the browser.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sidebar {
    pub shown: bool,
    /// In logical pixels.
    pub width: f64,
}

impl State {
    /// A missing or damaged file gives the defaults without a message.
    pub fn load(paths: &Paths) -> Self {
        let text = file::read(&paths.config.join(FILE)).ok().flatten();
        let text = text.unwrap_or_default();
        let Ok(document) = file::parse(FILE, &text) else {
            return Self::default();
        };
        let backend = file::get(&document, "gpu", "backend").and_then(Item::as_str);
        Self {
            viewer: WindowGeometry::read(&document, "viewer"),
            browser: WindowGeometry::read(&document, "browser"),
            gpu_backend: backend.map(ToOwned::to_owned),
            sidebar: Sidebar::read(&document),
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
            if let Some(backend) = &self.gpu_backend {
                file::set(root, "gpu", "backend", backend.into());
            }
            if let Some(sidebar) = self.sidebar {
                file::set(root, "sidebar", "shown", sidebar.shown.into());
                file::set(root, "sidebar", "width", sidebar.width.into());
            }
        };
        match file::edit(&path, change) {
            // Nobody writes this file by hand, so there is nothing to save in it.
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                let mut document = file::fresh();
                change(&mut document);
                file::write(&path, &document.to_string())
            }
            result => result,
        }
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
            gpu_backend: Some("vulkan".into()),
            sidebar: Some(Sidebar {
                shown: false,
                width: 312.5,
            }),
        };
        state.save(&paths).unwrap();
        assert_eq!(State::load(&paths), state);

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
