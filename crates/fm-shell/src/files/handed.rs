//! Files of servers and archives for other programs. The engine fetches them first, and then they are
//! on the clipboard or open in another program.

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use fm_core::{Location, VfsErrorKind};
use fm_engine::{Engine, FileOp, FileReport, OpId};
use fm_platform::clipboard::{self, Files};
use fm_platform::picture_clip::{self, Mark};
use fm_ui::t;
use fm_ui::text::file_size;

use super::{done, from_server_now, send};
use crate::commands::external::{self, Work};
use crate::state::WindowState;

/// More is not fetched for a clipboard that perhaps nobody uses.
const MOST: u64 = 2 << 30;

enum Purpose {
    /// With the clipboard as it was. What has been put there since stays.
    Clipboard(Mark),
    Open(Work),
}

/// What waits for its files in a window.
#[derive(Default)]
pub(super) struct State(Vec<(OpId, Purpose)>);

/// The paths that were put on the clipboard for files of a server. A paste in this program takes
/// the files of the server.
static ON_CLIPBOARD: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

pub(crate) fn is_ours(paths: &[PathBuf]) -> bool {
    let ours = ON_CLIPBOARD.lock().unwrap_or_else(PoisonError::into_inner);
    !ours.is_empty() && *ours == paths
}

/// Call it after the clipboard was emptied.
pub(crate) fn for_clipboard(window: &mut WindowState, engine: &Engine, items: Vec<Location>) {
    let most = Some(MOST);
    ask(
        window,
        engine,
        FileOp::HandOver { items, most },
        Purpose::Clipboard(picture_clip::mark()),
    );
}

pub(crate) fn open(window: &mut WindowState, engine: &Engine, item: Location, work: Work) {
    let op = FileOp::HandOver {
        items: vec![item],
        most: None,
    };
    ask(window, engine, op, Purpose::Open(work));
}

fn ask(window: &mut WindowState, engine: &Engine, op: FileOp, purpose: Purpose) {
    let id = send(window, engine, op);
    window.files.parts.handed.0.push((id, purpose));
}

pub(super) fn ended(window: &mut WindowState, op: OpId, report: &FileReport) {
    let waiting = &mut window.files.parts.handed.0;
    let Some(at) = waiting.iter().position(|(id, _)| *id == op) else {
        return;
    };
    let (_, purpose) = waiting.remove(at);
    let FileOp::HandOver { items, .. } = &report.op else {
        return;
    };
    if report.cancelled {
        return;
    }
    if let Some((_, error)) = report.failed.first() {
        match purpose {
            Purpose::Clipboard(_) if error.kind == VfsErrorKind::TooLarge => {
                done::say(window, t!("handed-too-large", size = file_size(MOST)));
            }
            _ => {
                let text = t!("handed-failed", count = items.len());
                done::fail(window, text, report);
            }
        }
        return;
    }
    let paths = report
        .created
        .iter()
        .filter_map(|made| made.path.as_local());
    let mut paths = paths.map(ToOwned::to_owned);
    match purpose {
        Purpose::Open(work) => {
            if let Some(path) = paths.next() {
                external::start(window.view, path, work);
            }
        }
        Purpose::Clipboard(mark) => {
            // The user has copied something else in the meantime.
            if picture_clip::mark() != mark || from_server_now() != *items {
                return;
            }
            let paths: Vec<_> = paths.collect();
            let files = Files {
                paths: paths.clone(),
                cut: false,
            };
            if let Err(error) = clipboard::put(&files) {
                tracing::warn!(%error, "cannot put the files on the clipboard");
                return;
            }
            let mut ours = ON_CLIPBOARD.lock().unwrap_or_else(PoisonError::into_inner);
            *ours = paths;
            drop(ours);
            done::say(window, t!("handed-ready", count = items.len()));
        }
    }
}
