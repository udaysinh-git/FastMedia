//! Event loop, app state, commands, screens and the egui host.

mod args;
mod event_loop;
mod present;
mod redraw;
mod stand_in;

pub use args::{Args, ArgsError};
pub use event_loop::{FrameCounter, Options, Shell, ShellError, Waker};
pub use present::{Frame, PresentError, Presented, Presenter};
pub use redraw::Dirty;
pub use stand_in::StandIn;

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
