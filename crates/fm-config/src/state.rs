use crate::Paths;

/// The contents of `state.toml`: what the program remembers without being asked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// The last viewer window that a file from the system has opened.
    pub viewer: Option<WindowGeometry>,
    pub browser: Option<WindowGeometry>,
    /// Name of the GPU backend of the last run, so that only one is tried.
    pub gpu_backend: Option<String>,
}

impl State {
    /// A missing or damaged file gives the defaults without a message.
    pub fn load(_paths: &Paths) -> Self {
        Self::default()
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
