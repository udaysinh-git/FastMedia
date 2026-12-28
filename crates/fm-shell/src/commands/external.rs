//! Files in other programs.
//!
//! The system can take seconds to answer, so each call has a thread of its own. What goes wrong is
//! told in the window that has asked, by [`tell`].

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use fm_config::OtherFiles;
use fm_core::{GridSource as _, ItemId, Location, MediaKind, SetSnapshot, ViewId};
use fm_engine::{Engine, is_in_local_archive};
use fm_platform::open_with;
use fm_ui::widgets::Notice;
use fm_ui::{TextId, t, text_id};

use super::{CommandCx, CommandDef, CommandState, Contexts, Outcome, Repeat, Request, StateCx};
use crate::args::remote_url;
use crate::browser;
use crate::files::handed;
use crate::places;
use crate::redraw::Dirty;
use crate::startup::spawn;
use crate::state::{Mode, WindowState};

/// Also for the file in the viewer.
const BOTH: Contexts = Contexts::BROWSER.union(Contexts::VIEWER);

/// Why another program cannot have a file.
pub(crate) const REMOTE: TextId = text_id!("external-remote");
pub(crate) const MANY: TextId = text_id!("external-many");

/// Explorer opens no more files at once either.
const MOST: usize = 15;

const fn command(
    name: &'static str,
    run: fn(&mut CommandCx<'_>) -> Outcome,
    state: fn(&StateCx<'_>) -> CommandState,
) -> CommandDef {
    CommandDef {
        name,
        contexts: BOTH,
        repeat: Repeat::Ignored,
        menu: None,
        palette: true,
        run,
        state,
    }
}

pub const COMMANDS: &[CommandDef] = &[
    command("files.reveal", reveal, |cx| {
        let remote = match focus(cx.window, cx.engine) {
            Some(item) if !is_folder_meant(cx.window) => item.path().is_none(),
            _ => {
                let folder = cx.window.browser.folder();
                folder.is_some_and(|folder| remote_url(folder).is_some())
            }
        };
        allowed(!remote)
    }),
    command("files.open_external", open_external, |cx| {
        let items = chosen(cx.window, cx.engine, MOST + 1);
        if items.len() > MOST {
            return CommandState::Disabled(MANY);
        }
        allowed(items.iter().all(Item::can_go))
    }),
    command("files.open_with", open_with, |cx| {
        let item = focus(cx.window, cx.engine);
        allowed(item.is_none_or(|item| item.can_go()))
    }),
    command("files.copy_path", copy_path, |_| CommandState::Enabled),
];

fn allowed(is_local: bool) -> CommandState {
    if is_local {
        CommandState::Enabled
    } else {
        CommandState::Disabled(REMOTE)
    }
}

/// What a command works on.
struct Item {
    at: Location,
    kind: MediaKind,
}

impl Item {
    fn of(set: &SetSnapshot, item: ItemId) -> Option<Self> {
        Some(Self {
            at: set.store.location(item.slot)?,
            kind: set.row(item)?.kind,
        })
    }

    /// A file from somewhere else is fetched first. A folder is not.
    fn can_go(&self) -> bool {
        self.kind != MediaKind::Folder || self.path().is_some()
    }

    /// `None` on a server and in an archive.
    fn path(&self) -> Option<PathBuf> {
        if is_in_local_archive(&self.at.path, false) {
            return None;
        }
        self.at.path.as_local().map(ToOwned::to_owned)
    }
}

/// The chosen files in the order of the grid, or else the one in focus. The viewer has only that.
fn chosen(window: &WindowState, engine: &Engine, most: usize) -> Vec<Item> {
    let in_browser = window.mode == Mode::Browser;
    let set = if in_browser {
        browser::current(window, engine)
    } else {
        window.set.and_then(|set| engine.snapshot(set))
    };
    let Some(set) = set else { return Vec::new() };
    let selection = &window.browser.grid.selection;
    if !in_browser || selection.is_empty() {
        let item = window.focus.and_then(|item| Item::of(&set, item));
        return item.into_iter().collect();
    }
    let found = selection
        .items()
        .filter_map(|item| Some((set.index_of(item)?, item)));
    let mut found: Vec<_> = found.collect();
    found.sort_unstable_by_key(|(index, _)| *index);
    let items = found.into_iter().take(most);
    items.filter_map(|(_, item)| Item::of(&set, item)).collect()
}

/// The one of the chosen files that was used last.
fn focus(window: &WindowState, engine: &Engine) -> Option<Item> {
    let set = window.set.and_then(|set| engine.snapshot(set))?;
    let selection = &window.browser.grid.selection;
    let is_chosen = |item: &ItemId| {
        window.mode != Mode::Browser || selection.is_empty() || selection.contains(*item)
    };
    match window.focus.filter(is_chosen) {
        Some(item) => Item::of(&set, item),
        None => chosen(window, engine, 1).pop(),
    }
}

/// Nothing is chosen in the browser, so the command is about the folder on screen.
fn is_folder_meant(window: &WindowState) -> bool {
    window.mode == Mode::Browser && window.browser.grid.selection.is_empty()
}

fn reveal(cx: &mut CommandCx<'_>) -> Outcome {
    // From a notice about a file that was written.
    if let Some(path) = cx.arg {
        start(cx.window.view, path.into(), Work::Reveal);
        return Outcome::Done;
    }
    if is_folder_meant(cx.window) {
        let Some(folder) = cx.window.browser.folder() else {
            return Outcome::Ignored;
        };
        let folder = folder.to_owned();
        start(cx.window.view, folder, Work::Inside);
        return Outcome::Done;
    }
    let Some(path) = focus(cx.window, cx.engine).and_then(|item| item.path()) else {
        return Outcome::Ignored;
    };
    start(cx.window.view, path, Work::Reveal);
    Outcome::Done
}

fn open_external(cx: &mut CommandCx<'_>) -> Outcome {
    let items = chosen(cx.window, cx.engine, MOST);
    if items.is_empty() {
        return Outcome::Ignored;
    }
    for item in items {
        let work = match item.kind {
            MediaKind::Folder => Work::Inside,
            _ => Work::Open,
        };
        go(cx, item, work);
    }
    Outcome::Done
}

fn open_with(cx: &mut CommandCx<'_>) -> Outcome {
    let item = focus(cx.window, cx.engine).filter(|item| item.kind != MediaKind::Folder);
    let Some(item) = item else {
        return Outcome::Ignored;
    };
    go(cx, item, Work::Choose);
    Outcome::Done
}

fn go(cx: &mut CommandCx<'_>, item: Item, work: Work) {
    match item.path() {
        Some(path) => start(cx.window.view, path, work),
        None if item.kind == MediaKind::Folder => {}
        None => handed::open(cx.window, cx.engine, item.at, work),
    }
}

/// One path on each line. For a server it is the address, which has no password.
fn copy_path(cx: &mut CommandCx<'_>) -> Outcome {
    let quote = cx.window.settings.files.quote_paths;
    let folder = cx.window.browser.folder();
    let paths: Vec<String> = if let Some(folder) = folder.filter(|_| is_folder_meant(cx.window)) {
        vec![folder.to_string_lossy().into_owned()]
    } else {
        let items = chosen(cx.window, cx.engine, usize::MAX);
        let paths = items.iter().filter_map(|item| {
            if let Some(path) = item.path() {
                return Some(path.to_string_lossy().into_owned());
            }
            let url = places::url_of(cx.engine, &item.at)?;
            let url = url.to_string_lossy();
            Some(match item.kind {
                MediaKind::Folder => url.into_owned(),
                _ => url.trim_end_matches('/').to_owned(),
            })
        });
        paths.collect()
    };
    if paths.is_empty() {
        return Outcome::Ignored;
    }
    cx.requests.push(Request::CopyText(lines(&paths, quote)));
    let text = t!("external-copied", count = paths.len());
    cx.window.viewer.say(Notice::new(text));
    cx.window.dirty |= Dirty::CHROME;
    Outcome::Done
}

fn lines(paths: &[String], quote: bool) -> String {
    let end = if cfg!(windows) { "\r\n" } else { "\n" };
    if quote {
        let paths: Vec<_> = paths.iter().map(|path| format!("\"{path}\"")).collect();
        paths.join(end)
    } else {
        paths.join(end)
    }
}

/// For a file that no viewer shows: opens it in the program of the system, or shows a program in the
/// file manager. False when the viewer opens it.
pub(super) fn open_other(cx: &mut CommandCx<'_>, item: ItemId, kind: MediaKind) -> bool {
    let Some(set) = browser::current(cx.window, cx.engine) else {
        return false;
    };
    let Some(row) = set.row(item) else {
        return false;
    };
    if !is_for_others(row.name, kind) {
        return false;
    }
    let is_known = kind != MediaKind::Other;
    if cx.window.settings.browser.other_files == OtherFiles::Ignore {
        return !is_known;
    }
    let Some(item) = Item::of(&set, item) else {
        return false;
    };
    // The viewer can read an archive on a server.
    if is_known && item.path().is_none() {
        return false;
    }
    go(cx, item, Work::Open);
    true
}

/// A name without an ending says nothing, so the viewer looks at the content. Archives are only
/// shown when their name says that they are comics.
fn is_for_others(name: &str, kind: MediaKind) -> bool {
    let ending = name.rsplit_once('.').filter(|(stem, _)| !stem.is_empty());
    let Some((_, ending)) = ending else {
        return false;
    };
    match kind {
        MediaKind::Other => true,
        MediaKind::Archive => !ending.to_ascii_lowercase().starts_with("cb"),
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Work {
    /// Selects it in the file manager.
    Reveal,
    /// Opens a folder in the file manager.
    Inside,
    Open,
    Choose,
}

static SAID: Mutex<Vec<(ViewId, String)>> = Mutex::new(Vec::new());

pub(crate) fn start(view: ViewId, path: PathBuf, work: Work) {
    let started = spawn("other program", move || {
        let result = match work {
            Work::Reveal => open_with::reveal(&path, false),
            Work::Inside => open_with::reveal(&path, true),
            Work::Open if open_with::is_program(&path) => {
                say(view, t!("external-program"));
                open_with::reveal(&path, false)
            }
            Work::Open => open_with::open(&path),
            Work::Choose => open_with::choose_program(&path),
        };
        if let Err(error) = result {
            tracing::warn!(%error, ?work, path = %path.display(), "no other program has the file");
            let name = path.file_name().unwrap_or(path.as_os_str());
            let name = name.to_string_lossy().into_owned();
            say(view, t!("external-failed", name = name));
        }
    });
    if let Err(error) = started {
        tracing::error!(%error, "cannot ask another program");
    }
}

/// From a thread.
fn say(view: ViewId, text: String) {
    let mut said = SAID.lock().unwrap_or_else(PoisonError::into_inner);
    said.push((view, text));
    drop(said);
    places::wake();
}

/// Shows what the threads have to say to this window. Once per frame.
pub(crate) fn tell(window: &mut WindowState) {
    let mut said = SAID.lock().unwrap_or_else(PoisonError::into_inner);
    let own = said.extract_if(.., |(view, _)| *view == window.view);
    for (_, text) in own {
        window.viewer.say(Notice::new(text));
        window.dirty |= Dirty::CHROME;
    }
}

/// Whether the menu has these for what is chosen.
pub(crate) fn is_openable(kind: Option<MediaKind>) -> bool {
    kind.is_some_and(|kind| kind != MediaKind::Folder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Command;
    use crate::commands::tests::Bench;

    #[test]
    fn the_viewer_keeps_what_it_can_show() {
        for (name, others) in [
            ("notes.txt", true),
            ("report.docx", true),
            ("backup.zip", true),
            ("comic.CBZ", false),
            ("photo.jpg", false),
            ("scan.pdf", false),
            ("photo", false),
        ] {
            let kind = MediaKind::from_name(name);
            assert_eq!(is_for_others(name, kind), others, "{name}");
        }
    }

    #[test]
    fn paths_stand_on_lines_and_in_quotation_marks_when_asked() {
        let paths = ["/a b".to_owned(), "/c".to_owned()];
        let end = if cfg!(windows) { "\r\n" } else { "\n" };
        assert_eq!(lines(&paths, false), format!("/a b{end}/c"));
        assert_eq!(lines(&paths, true), format!("\"/a b\"{end}\"/c\""));
    }

    #[test]
    fn without_a_file_nothing_happens() {
        let mut bench = Bench::new(Mode::Browser);
        for def in COMMANDS {
            let outcome = bench.run(&Command::new(def.name));
            assert_eq!(outcome, Outcome::Ignored, "{}", def.name);
        }
        assert!(bench.requests.is_empty());
    }
}
