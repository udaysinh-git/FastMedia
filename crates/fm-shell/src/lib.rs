//! Event loop, app state, commands, screens and the egui host.

mod ahead;
mod args;
pub mod bench;
pub mod browser;
pub mod commands;
mod dialog;
mod event_loop;
pub mod files;
mod frame;
pub mod host;
mod info;
pub mod input;
mod keep;
pub mod log;
pub mod media;
#[cfg(any(feature = "video", feature = "model3d"))]
mod media_thumbs;
mod menu;
pub mod offer;
pub mod open;
pub mod palette;
mod places;
mod present;
mod redraw;
mod reload;
pub mod screen;
#[cfg(feature = "automation")]
pub mod script;
pub mod settings;
#[cfg(feature = "automation")]
mod shot;
pub mod shutdown;
mod sidebar;
mod startup;
pub mod state;
mod system;
mod transition;
pub mod viewer;
mod window;

pub use args::{Args, ArgsError, remote_url};
pub use event_loop::{Counters, Options, Shell, ShellError, Waker};
pub use fm_platform::{process_age, show_error};
pub use redraw::Dirty;
pub use startup::{Startup, keep_shaders, read_first};

/// `#[expect]` fails when a path in `clippy.toml` no longer names the function it should ban.
#[cfg(test)]
mod lint_paths {
    #[expect(clippy::disallowed_methods)]
    #[test]
    fn color() {
        let _ = egui::Color32::from_rgb(0, 0, 0);
    }

    #[expect(clippy::disallowed_methods)]
    #[test]
    fn text_size() {
        let _ = egui::RichText::new("").size(1.0);
    }

    #[expect(clippy::disallowed_methods)]
    #[test]
    fn button() {
        let _ = egui::Button::new("");
    }

    #[expect(clippy::disallowed_methods)]
    #[test]
    fn spacing() {
        egui::__run_test_ui(|ui| {
            let _ = ui.spacing_mut();
        });
    }
}
