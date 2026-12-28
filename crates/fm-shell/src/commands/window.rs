//! Commands of one window: full screen, always on top, close, focus of regions.

use super::{
    CommandCx, CommandDef, CommandState, Contexts, MenuPath, Outcome, Repeat, Request, browse,
    menus,
};
use crate::redraw::Dirty;
use crate::state::{Layer, Mode, Origin};

pub const COMMANDS: &[CommandDef] = &[
    CommandDef {
        name: "window.full_screen",
        contexts: Contexts::VIEWER,
        repeat: Repeat::Ignored,
        menu: Some(MenuPath {
            path: &[menus::VIEW],
            group: 9,
        }),
        palette: true,
        run: |cx| {
            set_full_screen(cx, !cx.window.full_screen);
            Outcome::Done
        },
        state: |cx| CommandState::Checked(cx.window.full_screen),
    },
    CommandDef {
        name: "window.on_top",
        contexts: Contexts::EVERYWHERE,
        repeat: Repeat::Ignored,
        menu: Some(MenuPath {
            path: &[menus::WINDOW],
            group: 0,
        }),
        palette: true,
        run: |cx| {
            cx.window.on_top = !cx.window.on_top;
            cx.requests.push(Request::SetOnTop(cx.window.on_top));
            Outcome::Done
        },
        state: |cx| CommandState::Checked(cx.window.on_top),
    },
    CommandDef {
        name: "window.back",
        contexts: Contexts::VIEWER,
        repeat: Repeat::Ignored,
        menu: None,
        palette: true,
        run: back,
        state: |_| CommandState::Enabled,
    },
    CommandDef {
        name: "window.close",
        contexts: Contexts::EVERYWHERE,
        repeat: Repeat::Ignored,
        menu: Some(MenuPath {
            path: &[menus::FILE],
            group: 8,
        }),
        palette: true,
        run: |cx| {
            cx.requests.push(Request::CloseWindow);
            Outcome::Done
        },
        state: |_| CommandState::Enabled,
    },
];

/// Esc: one layer less.
fn back(cx: &mut CommandCx<'_>) -> Outcome {
    if cx.window.palette.close() {
        cx.window.dirty |= Dirty::CHROME;
        return Outcome::Done;
    }
    if cx.window.page.is_open() {
        cx.window.page.close();
        cx.window.dirty |= Dirty::all();
        return Outcome::Done;
    }
    let Some(layer) = cx.window.top_layer() else {
        return Outcome::Ignored;
    };
    match layer {
        Layer::Popup | Layer::Tool | Layer::PinnedPanel => cx.window.remove_layer(layer),
        Layer::FullScreen => set_full_screen(cx, false),
        Layer::Viewer => match cx.window.mode {
            Mode::Viewer {
                from: Origin::System,
            } if cx.window.places.opened_here.get() => {
                browse::show_folder(cx);
            }
            Mode::Viewer {
                from: Origin::System,
            } => cx.requests.push(Request::CloseWindow),
            _ => {
                crate::browser::return_to_grid(cx.window, cx.engine, cx.scale);
            }
        },
    }
    Outcome::Done
}

/// The state changes at once, so that the next key finds it, and the window follows.
fn set_full_screen(cx: &mut CommandCx<'_>, on: bool) {
    cx.window.full_screen = on;
    cx.requests.push(Request::SetFullScreen(on));
}

#[cfg(test)]
mod tests {
    use crate::commands::tests::Bench;
    use crate::commands::{Command, Outcome, Request};
    use crate::state::{Layer, Mode, Origin};

    const BACK: Command = Command::new("window.back");

    #[test]
    fn esc_removes_one_layer_after_the_other() {
        let mut bench = Bench::new(Mode::Viewer {
            from: Origin::System,
        });
        // Opened in another order than they are removed.
        bench.window.layers = vec![Layer::PinnedPanel, Layer::Popup, Layer::Tool];
        assert_eq!(
            bench.run(&Command::new("window.full_screen")),
            Outcome::Done
        );
        let mut left = Vec::new();
        for _ in 0..3 {
            assert_eq!(bench.run(&BACK), Outcome::Done);
            left.push(bench.window.layers.len());
        }
        assert_eq!(left, [2, 1, 0]);
        assert_eq!(bench.requests, [Request::SetFullScreen(true)]);
        bench.requests.clear();
        // Twice before the window has followed the first.
        assert_eq!(bench.run(&BACK), Outcome::Done);
        assert_eq!(bench.run(&BACK), Outcome::Done);
        assert_eq!(
            bench.requests,
            [Request::SetFullScreen(false), Request::CloseWindow]
        );
    }

    #[test]
    fn esc_leads_back_to_the_browser_and_stops_there() {
        let mut bench = Bench::new(Mode::Viewer {
            from: Origin::Browser,
        });
        assert_eq!(bench.run(&BACK), Outcome::Done);
        assert_eq!(bench.window.mode, Mode::Browser);
        assert_eq!(bench.run(&BACK), Outcome::Ignored);
        assert_eq!(bench.requests, []);
    }

    #[test]
    fn a_window_stays_on_top_until_asked_again() {
        let mut bench = Bench::new(Mode::Browser);
        let command = Command::new("window.on_top");
        bench.run(&command);
        bench.run(&command);
        assert_eq!(
            bench.requests,
            [Request::SetOnTop(true), Request::SetOnTop(false)]
        );
    }
}
