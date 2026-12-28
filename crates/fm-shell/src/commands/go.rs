//! Ways to another folder besides the grid.
//!
//! Looking at the disk or a server belongs to a thread. When it is done, the next pass sends the same
//! command once more, and that goes on with what was found.

use std::path::{Component, MAIN_SEPARATOR, Path, PathBuf, is_separator};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use fm_core::{Cancel, GridSource as _, MediaKind};
use fm_ui::{TextId, text_id};

use super::{
    Command, CommandCx, CommandDef, CommandState, Contexts, Outcome, Repeat, Request, browse,
};
use crate::args::remote_url;
use crate::browser::{self, Way, path};
use crate::open::OpenRequest;
use crate::places::{self, Typed};
use crate::redraw::Dirty;
use crate::startup::spawn;

const fn command(name: &'static str, run: fn(&mut CommandCx<'_>) -> Outcome) -> CommandDef {
    CommandDef {
        name,
        contexts: Contexts::BROWSER,
        repeat: Repeat::Ignored,
        menu: None,
        palette: true,
        run,
        state: |_| CommandState::Enabled,
    }
}

pub const COMMANDS: &[CommandDef] = &[
    // With a path or an address, as a person types it, it goes there.
    command("browse.edit_path", edit_path),
    command("browse.next_folder", |cx| step(cx, 1)),
    command("browse.previous_folder", |cx| step(cx, -1)),
    // With a path or an address, or for the folder in focus.
    command("browse.open_in_window", |cx| {
        let folder = cx.arg.map(PathBuf::from).or_else(|| chosen(cx));
        match folder {
            Some(folder) if open_in_window(cx, &folder) => Outcome::Done,
            _ => Outcome::Ignored,
        }
    }),
];

const NOT_FOUND: TextId = text_id!("goto-not-found");

/// What a thread has found out.
#[derive(Debug, PartialEq)]
enum Found {
    /// With the name of the file to choose there.
    Folder(PathBuf, Option<String>),
    Nothing(TextId),
}

/// Of one window: the way to a folder that a thread looks for.
#[derive(Default)]
pub(crate) struct Search {
    asked: Option<(&'static str, Receiver<Found>)>,
    /// From where, and how many folders on. Further presses of the key add to it.
    walk: Option<(PathBuf, isize)>,
    found: Option<Found>,
}

impl Search {
    /// A new search takes the place of the one before.
    fn start(&mut self, name: &'static str, look: impl FnOnce() -> Found + Send + 'static) {
        let (answer, inbox) = channel();
        let started = spawn("way", move || {
            // The window may be gone, or look for something else.
            let _ = answer.send(look());
            places::wake();
        });
        self.asked = Some((name, inbox));
        if let Err(error) = started {
            tracing::warn!(%error, "cannot look for the folder");
            self.asked = None;
        }
    }

    /// In every pass. The command that goes on with what was found.
    pub(crate) fn poll(&mut self) -> Option<Command> {
        let (name, inbox) = self.asked.as_ref()?;
        let found = match inbox.try_recv() {
            Ok(found) => found,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Found::Nothing(NOT_FOUND),
        };
        let name = *name;
        self.asked = None;
        self.walk = None;
        self.found = Some(found);
        Some(Command::new(name))
    }
}

/// The end of a search.
fn arrive(cx: &mut CommandCx<'_>, found: Found) -> Outcome {
    match found {
        Found::Folder(folder, wanted) => {
            path::close(&mut cx.window.browser);
            cx.window.browser.sidebar_over = false;
            browse::visit(cx, folder, Way::New, wanted)
        }
        Found::Nothing(text) => Outcome::Refused(text),
    }
}

fn edit_path(cx: &mut CommandCx<'_>) -> Outcome {
    let browser = &mut cx.window.browser;
    if let Some(found) = browser.parts.path.search.found.take() {
        return arrive(cx, found);
    }
    cx.window.dirty |= Dirty::BROWSER;
    let Some(text) = cx.arg else {
        return if path::open(browser) {
            Outcome::Done
        } else {
            Outcome::Ignored
        };
    };
    match places::typed(unquoted(text.trim())) {
        Some(Typed::Open(folder)) => {
            path::close(browser);
            cx.commands.push(Command {
                arg: Some(folder.to_string_lossy().into()),
                ..Command::new("places.open")
            });
            return Outcome::Done;
        }
        // An address of ours opens without a question.
        Some(Typed::Unknown(address)) if !fm_engine::is_remote_url(&address) => {
            path::close(browser);
            cx.commands.push(Command {
                arg: Some(address.into()),
                ..Command::new("places.add")
            });
            return Outcome::Done;
        }
        _ => {}
    }
    let Some(folder) = read_path(text, browser.folder()) else {
        return Outcome::Refused(NOT_FOUND);
    };
    if remote_url(&folder).is_some() {
        path::close(browser);
        cx.commands.push(Command {
            arg: Some(folder.to_string_lossy().into()),
            ..Command::new("places.open")
        });
        return Outcome::Done;
    }
    let search = &mut browser.parts.path.search;
    search.walk = None;
    search.start("browse.edit_path", move || look(&folder));
    Outcome::Done
}

/// What a person types or pastes: a path, one that begins at the home folder or in the open folder,
/// an address, and each of them in quotes. Does not look at the disk.
pub(crate) fn read_path(text: &str, here: Option<&Path>) -> Option<PathBuf> {
    let text = unquoted(text.trim());
    if text.is_empty() {
        return None;
    }
    if fm_engine::is_remote_url(text) {
        return Some(text.into());
    }
    if let Some(rest) = text.strip_prefix('~')
        && (rest.is_empty() || rest.starts_with(is_separator))
    {
        let home = home()?;
        let rest = rest.trim_start_matches(is_separator);
        return Some(if rest.is_empty() {
            home
        } else {
            home.join(rest)
        });
    }
    if cfg!(windows) && text.len() == 2 && text.ends_with(':') {
        return Some(format!("{text}{MAIN_SEPARATOR}").into());
    }
    let path = Path::new(text);
    if path.is_absolute() {
        return Some(path.to_owned());
    }
    let here = here.filter(|here| remote_url(here).is_none())?;
    Some(here.join(path))
}

/// The quote at the end may still be missing.
pub(crate) fn unquoted(text: &str) -> &str {
    let quotes = ['"', '\''];
    let quoted = quotes.iter().find_map(|quote| {
        let rest = text.strip_prefix(*quote)?;
        Some(rest.strip_suffix(*quote).unwrap_or(rest))
    });
    quoted.unwrap_or(text)
}

fn home() -> Option<PathBuf> {
    let folders = fm_config::user_folders().into_iter();
    let mut homes = folders.filter(|(folder, _)| *folder == fm_config::UserFolder::Home);
    homes.next().map(|(_, path)| path)
}

/// A file is shown in its folder.
fn look(path: &Path) -> Found {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let goes_up = path.components().any(|part| part == Component::ParentDir);
    let path = if goes_up {
        path.canonicalize().unwrap_or(path)
    } else {
        // Without a separator at the end.
        path.components().collect()
    };
    if fm_engine::is_local_folder(&path) {
        return Found::Folder(path, None);
    }
    match (path.parent(), path.file_name()) {
        (Some(folder), Some(name)) if path.exists() => {
            let name = name.to_string_lossy().into_owned();
            Found::Folder(folder.to_owned(), Some(name))
        }
        _ => Found::Nothing(NOT_FOUND),
    }
}

/// To a folder beside this one.
fn step(cx: &mut CommandCx<'_>, by: isize) -> Outcome {
    if let Some(found) = cx.window.browser.parts.path.search.found.take() {
        return arrive(cx, found);
    }
    let browser = &mut cx.window.browser;
    let Some(folder) = browser.target().map(Path::to_owned) else {
        return Outcome::Ignored;
    };
    let end = end_of(by);
    let mut trail = places::trail(&folder).into_iter();
    let (Some((name, _)), Some((_, above))) = (trail.next(), trail.next()) else {
        return Outcome::Refused(end);
    };
    let search = &mut browser.parts.path.search;
    let before = search.walk.take().filter(|(from, _)| *from == folder);
    let by = by + before.map_or(0, |(_, by)| by);
    if by == 0 {
        search.asked = None;
        return Outcome::Done;
    }
    search.walk = Some((folder, by));
    let engine = cx.engine.clone();
    let command = if by > 0 {
        "browse.next_folder"
    } else {
        "browse.previous_folder"
    };
    search.start(command, move || {
        match engine.folders_in(&above, &Cancel::new()) {
            Ok(folders) => match beside(&folders, &name, by) {
                Some(folder) => Found::Folder(as_folder(folder), None),
                None => Found::Nothing(end_of(by)),
            },
            Err(error) => {
                tracing::warn!(%error, "cannot list the folder above");
                Found::Nothing(NOT_FOUND)
            }
        }
    });
    Outcome::Done
}

pub(super) fn end_of(by: isize) -> TextId {
    if by > 0 {
        text_id!("goto-last")
    } else {
        text_id!("goto-first")
    }
}

/// `None` at the end. Too many steps go to the last one.
pub(super) fn beside<'a>(folders: &'a [PathBuf], name: &str, by: isize) -> Option<&'a PathBuf> {
    let names: Vec<_> = folders.iter().map(|folder| name_of(folder)).collect();
    let small = name.to_lowercase();
    let exact = names.iter().position(|known| known == name);
    let at = exact.or_else(|| names.iter().position(|known| known.to_lowercase() == small));
    let to = match at {
        Some(at) => at.saturating_add_signed(by),
        // A hidden folder is not in the list.
        None => {
            let after = names.iter().position(|known| known.to_lowercase() > small);
            let after = after.unwrap_or(names.len());
            if by < 0 && after == 0 || by > 0 && after == names.len() {
                return None;
            }
            after.saturating_add_signed(by - by.signum().max(0))
        }
    };
    let to = to.min(folders.len().checked_sub(1)?);
    if at == Some(to) {
        return None;
    }
    folders.get(to)
}

/// As the user reads it.
pub(crate) fn name_of(folder: &Path) -> String {
    if remote_url(folder).is_none()
        && let Some(name) = folder.file_name()
    {
        return name.to_string_lossy().into_owned();
    }
    let trail = places::trail(folder).into_iter();
    trail.map(|(name, _)| name).next().unwrap_or_default()
}

/// The browser wants a slash at the end of the address of a folder.
pub(crate) fn as_folder(folder: &Path) -> PathBuf {
    match remote_url(folder) {
        Some(url) if !url.ends_with('/') => format!("{url}/").into(),
        _ => folder.to_owned(),
    }
}

/// The folder in focus.
fn chosen(cx: &CommandCx<'_>) -> Option<PathBuf> {
    let set = browser::current(cx.window, cx.engine)?;
    let item = cx.window.focus?;
    if set.row(item)?.kind != MediaKind::Folder {
        return None;
    }
    let at = set.store.location(item.slot)?;
    match at.path.as_local() {
        Some(folder) => Some(folder.to_owned()),
        None => places::url_of(cx.engine, &at),
    }
}

/// A middle click on a folder, in the grid, the path or the sidebar. False when it opens here.
pub(super) fn open_in_window(cx: &mut CommandCx<'_>, folder: &Path) -> bool {
    cx.requests.push(Request::Open(OpenRequest {
        paths: vec![folder.to_owned()],
        new_window: true,
        ..OpenRequest::default()
    }));
    true
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;

    use fm_core::Size;
    use fm_engine::{Engine, EngineConfig};

    use super::*;

    #[test]
    fn a_typed_path_is_read() {
        let folder = std::env::temp_dir();
        let text = folder.to_string_lossy();
        let read = |text: &str| read_path(text, Some(&folder));
        assert_eq!(read(&format!(" \"{text}\"\n")), Some(folder.clone()));
        assert_eq!(read(&format!("'{text}'")), Some(folder.clone()));
        assert_eq!(read(&format!("\"{text}")), Some(folder.clone()));
        assert_eq!(read("~"), home());
        assert_eq!(read("~/a b"), home().map(|home| home.join("a b")));
        assert_eq!(read("~a"), Some(folder.join("~a")));
        let url = "sftp://me@host/photos";
        assert_eq!(read(&format!("\"{url}\"")), Some(url.into()));
        assert_eq!(read(" \"\" "), None);
        assert_eq!(read_path("a", Some(Path::new(url))), None);
    }

    #[test]
    fn a_file_is_shown_in_its_folder() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a.jpg");
        fs::write(&file, b"").unwrap();
        let expected = Found::Folder(folder.path().to_owned(), Some("a.jpg".into()));
        assert_eq!(look(&file), expected);
        let expected = Found::Folder(folder.path().to_owned(), None);
        assert_eq!(look(&folder.path().join("")), expected);
        let missing = folder.path().join("b");
        assert_eq!(look(&missing), Found::Nothing(NOT_FOUND));
    }

    #[test]
    fn folders_beside_this_one_come_in_natural_order() {
        let folder = tempfile::tempdir().unwrap();
        for name in ["Vol 10", "vol 2", "Vol 1"] {
            fs::create_dir(folder.path().join(name)).unwrap();
        }
        fs::write(folder.path().join("Vol 3.txt"), b"").unwrap();
        let config = EngineConfig {
            canvas: Size::new(9, 9),
            cache_bytes: Some(1 << 20),
        };
        let engine = Engine::start(config, Arc::new(|| ()));
        let folders = engine.folders_in(folder.path(), &Cancel::new()).unwrap();
        let go = |name, by| beside(&folders, name, by).map(|to| name_of(to));
        assert_eq!(go("Vol 1", 1).as_deref(), Some("vol 2"));
        assert_eq!(go("Vol 2", 1).as_deref(), Some("Vol 10"));
        assert_eq!(go("Vol 10", 1), None);
        assert_eq!(go("Vol 1", 5).as_deref(), Some("Vol 10"));
        assert_eq!(go("Vol 10", -1).as_deref(), Some("vol 2"));
        assert_eq!(go("Vol 1", -1), None);
        // One that is not in the list.
        assert_eq!(go("a", 1).as_deref(), Some("Vol 1"));
        assert_eq!(go("a", -1), None);
        assert_eq!(go("z", -1).as_deref(), Some("Vol 10"));
        assert_eq!(go("z", 1), None);
    }
}
