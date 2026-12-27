//! Layout, sort order, filter and selection of the browser. M2.

use std::path::PathBuf;

use fm_config::Sidebar;
use fm_core::{GridSource as _, MediaKind, Sort};
use fm_engine::Command as EngineCommand;
use fm_ui::grid::Move;

use super::{
    CommandCx, CommandDef, CommandState, Contexts, MenuPath, Outcome, Repeat, Request, StateCx,
    menus,
};
use crate::browser::{self, KEYS, Way};
use crate::places;
use crate::redraw::Dirty;
use crate::state::Mode;

const fn command(
    name: &'static str,
    repeat: Repeat,
    menu: Option<MenuPath>,
    run: fn(&mut CommandCx<'_>) -> Outcome,
    state: fn(&StateCx<'_>) -> CommandState,
) -> CommandDef {
    CommandDef {
        name,
        contexts: Contexts::BROWSER,
        repeat,
        menu,
        palette: true,
        run,
        state,
    }
}

const fn view(group: u8) -> Option<MenuPath> {
    Some(MenuPath {
        path: &[menus::VIEW],
        group,
    })
}

const GO: Option<MenuPath> = Some(MenuPath {
    path: &[menus::GO],
    group: 6,
});

fn enabled(_: &StateCx<'_>) -> CommandState {
    CommandState::Enabled
}

pub const COMMANDS: &[CommandDef] = &[
    command("browse.move", Repeat::Allowed, None, go, enabled),
    command("browse.open", Repeat::Ignored, None, open, enabled),
    command("browse.parent", Repeat::Ignored, GO, parent, enabled),
    command(
        "browse.back",
        Repeat::Ignored,
        GO,
        |cx| travel(cx, Way::Back),
        enabled,
    ),
    command(
        "browse.forward",
        Repeat::Ignored,
        GO,
        |cx| travel(cx, Way::Forward),
        enabled,
    ),
    command(
        "browse.toggle_selection",
        Repeat::Ignored,
        None,
        |cx| {
            let Some(item) = cx.window.focus else {
                return Outcome::Ignored;
            };
            cx.window.browser.grid.selection.toggle(item);
            changed(cx)
        },
        enabled,
    ),
    command(
        "browse.select_all",
        Repeat::Ignored,
        None,
        |cx| {
            let Some(set) = browser::current(cx.window, cx.engine) else {
                return Outcome::Ignored;
            };
            cx.window.browser.grid.selection.all(&*set);
            changed(cx)
        },
        enabled,
    ),
    command(
        "browse.select_none",
        Repeat::Ignored,
        None,
        |cx| {
            cx.window.browser.grid.selection.clear();
            changed(cx)
        },
        enabled,
    ),
    command(
        "browse.larger",
        Repeat::Allowed,
        view(6),
        |cx| resize(cx, 1),
        enabled,
    ),
    command(
        "browse.smaller",
        Repeat::Allowed,
        view(6),
        |cx| resize(cx, -1),
        enabled,
    ),
    command("browse.sort", Repeat::Ignored, None, sort, enabled),
    command(
        "browse.descending",
        Repeat::Ignored,
        view(7),
        |cx| {
            let sort = cx.window.browser.view.sort;
            set_sort(
                cx,
                Sort {
                    descending: !sort.descending,
                    ..sort
                },
            )
        },
        |cx| CommandState::Checked(cx.window.browser.view.sort.descending),
    ),
    command(
        "browse.hidden_files",
        Repeat::Ignored,
        view(7),
        |cx| {
            let view = &mut cx.window.browser.view;
            view.hidden = !view.hidden;
            travel(cx, Way::Again)
        },
        |cx| CommandState::Checked(cx.window.browser.view.hidden),
    ),
    command(
        "browse.reload",
        Repeat::Ignored,
        view(8),
        |cx| {
            let Some(set) = browser::current(cx.window, cx.engine) else {
                return travel(cx, Way::Again);
            };
            cx.engine.send(EngineCommand::Refresh { set: set.id });
            Outcome::Done
        },
        enabled,
    ),
    command("browse.sidebar", Repeat::Ignored, view(6), sidebar, |cx| {
        let browser = &cx.window.browser;
        CommandState::Checked(if browser.is_narrow {
            browser.sidebar_over
        } else {
            places::sidebar().shown
        })
    }),
];

fn changed(cx: &mut CommandCx<'_>) -> Outcome {
    cx.window.dirty |= Dirty::BROWSER;
    Outcome::Done
}

/// `left`, `page_down` and so on, then `extend` to choose everything on the way.
fn go(cx: &mut CommandCx<'_>) -> Outcome {
    let mut words = cx.arg.unwrap_or_default().split_whitespace();
    let Some(to) = words.next().and_then(Move::parse) else {
        return Outcome::Ignored;
    };
    let extend = words.next() == Some("extend");
    let Some(set) = browser::current(cx.window, cx.engine) else {
        return Outcome::Ignored;
    };
    let window = &mut *cx.window;
    window.browser.moved();
    let grid = &mut window.browser.grid;
    grid.go(&*set, &mut window.focus, to, extend);
    changed(cx)
}

/// A folder opens in place, everything else in the viewer.
fn open(cx: &mut CommandCx<'_>) -> Outcome {
    let Some(set) = browser::current(cx.window, cx.engine) else {
        return Outcome::Ignored;
    };
    let Some((item, row)) = cx
        .window
        .focus
        .and_then(|item| Some((item, set.row(item)?)))
    else {
        return Outcome::Ignored;
    };
    if row.kind != MediaKind::Folder {
        let from = browser::cell_rect(cx.window, cx.engine, item, cx.scale);
        browser::open_item(cx.window, item, from);
        return Outcome::Done;
    }
    let at = set.store.location(item.slot);
    let folder = at.and_then(|at| match at.path.as_local() {
        Some(folder) => Some(folder.to_owned()),
        None => places::url_of(cx.engine, &at),
    });
    match folder {
        Some(folder) => visit(cx, folder, Way::New, None),
        None => Outcome::Ignored,
    }
}

/// `on`, `off`, or the other way round.
fn sidebar(cx: &mut CommandCx<'_>) -> Outcome {
    let browser = &mut cx.window.browser;
    let old = places::sidebar();
    let is_shown = if browser.is_narrow {
        browser.sidebar_over
    } else {
        old.shown
    };
    let shown = match cx.arg {
        Some("on") => true,
        Some("off") => false,
        _ => !is_shown,
    };
    if browser.is_narrow {
        browser.sidebar_over = shown;
    } else if shown != old.shown {
        places::set_sidebar(Sidebar { shown, ..old }, true);
    }
    cx.window.dirty |= Dirty::CHROME;
    changed(cx)
}

pub(super) fn visit(
    cx: &mut CommandCx<'_>,
    folder: PathBuf,
    way: Way,
    wanted: Option<String>,
) -> Outcome {
    browser::visit(cx.window, cx.engine, folder.clone(), way, wanted);
    cx.requests.push(Request::OpenFolder(folder));
    Outcome::Done
}

pub(super) fn travel(cx: &mut CommandCx<'_>, way: Way) -> Outcome {
    if way == Way::Back && cx.window.browser.leave_trouble() {
        return changed(cx);
    }
    match browser::next(cx.window, way) {
        Some(folder) => visit(cx, folder, way, None),
        None => Outcome::Ignored,
    }
}

/// One folder up, or as many as the argument says. The folder that was left is chosen.
fn parent(cx: &mut CommandCx<'_>) -> Outcome {
    let up = cx.arg.map_or(Some(1), |arg| arg.parse::<usize>().ok());
    let Some((up, folder)) = up.filter(|up| *up > 0).zip(cx.window.browser.folder()) else {
        return Outcome::Ignored;
    };
    let mut folders = places::trail(folder).into_iter().skip(up - 1);
    let (Some((left, _)), Some((_, to))) = (folders.next(), folders.next()) else {
        return Outcome::Ignored;
    };
    visit(cx, to, Way::New, Some(left))
}

fn resize(cx: &mut CommandCx<'_>, steps: isize) -> Outcome {
    let set = browser::current(cx.window, cx.engine);
    let keep = cx.window.focus.and_then(|item| set?.index_of(item));
    browser::resize(cx.window, steps, keep);
    Outcome::Done
}

fn sort(cx: &mut CommandCx<'_>) -> Outcome {
    let word = cx.arg.unwrap_or_default();
    let Some((key, ..)) = KEYS.iter().find(|(_, name, _)| *name == word) else {
        return Outcome::Ignored;
    };
    let sort = cx.window.browser.view.sort;
    set_sort(cx, Sort { key: *key, ..sort })
}

fn set_sort(cx: &mut CommandCx<'_>, sort: Sort) -> Outcome {
    if cx.window.browser.view.sort == sort {
        return Outcome::Done;
    }
    cx.window.browser.view.sort = sort;
    if let Some(set) = browser::current(cx.window, cx.engine) {
        cx.engine.send(EngineCommand::SetSort { set: set.id, sort });
        browser::follow_focus(cx.window);
    }
    changed(cx)
}

/// From the viewer to the folder of the item.
pub(super) fn show_folder(cx: &mut CommandCx<'_>) -> Outcome {
    if browser::current(cx.window, cx.engine).is_some() {
        browser::return_to_grid(cx.window, cx.engine, cx.scale);
        return Outcome::Done;
    }
    let set = cx.window.set.and_then(|set| cx.engine.snapshot(set));
    let Some(set) = set else {
        // Nothing is open, so the window shows the places.
        cx.window.mode = Mode::Browser;
        cx.window.dirty = Dirty::all();
        return Outcome::Done;
    };
    let Some(item) = cx.window.focus else {
        return Outcome::Ignored;
    };
    let name = set.row(item).map(|row| row.name.to_owned());
    let at = set.store.location(item.slot);
    let folder = at.and_then(|at| match at.path.as_local() {
        Some(file) => Some(file.parent()?.to_owned()),
        None => {
            let file = places::url_of(cx.engine, &at)?;
            Some(places::trail(&file).into_iter().nth(1)?.1)
        }
    });
    match folder {
        Some(folder) => visit(cx, folder, Way::New, name),
        None => Outcome::Ignored,
    }
}
