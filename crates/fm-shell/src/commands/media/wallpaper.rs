//! The picture as the wallpaper of the monitor that the window is on. Batch 6.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{fs, io};

use fm_core::Orientation;
use fm_engine::encode_jpeg;
use fm_platform::wallpaper::{self, Fit, Previous};
use fm_ui::widgets::Notice;
use fm_ui::{TextId, t, text_id};

use super::clip::{self, NO_PICTURE, has_picture};
use crate::commands::{Command, CommandCx, CommandDef, Contexts, Outcome, Repeat};
use crate::keep;
use crate::startup::spawn;
use crate::system::Reply;

const NOTHING_TO_UNDO: TextId = text_id!("wallpaper-nothing-to-undo");
const QUALITY: u8 = 95;
/// The desktop still shows the last ones, on several monitors and after an undo.
const KEPT: usize = 8;

/// Before the last change.
static PREVIOUS: Mutex<Option<Previous>> = Mutex::new(None);

pub(super) const COMMANDS: &[CommandDef] = &[CommandDef {
    name: "image.wallpaper",
    contexts: Contexts::IMAGE,
    repeat: Repeat::Ignored,
    menu: None,
    palette: true,
    // The argument is `fill`, `fit`, `centre` or `undo`.
    run,
    state: has_picture,
}];

fn run(cx: &mut CommandCx<'_>) -> Outcome {
    let fit = match cx.arg.map(str::trim) {
        None | Some("fill") => Fit::Fill,
        Some("fit") => Fit::Fit,
        Some("centre" | "center") => Fit::Center,
        Some("undo") => return undo(cx),
        Some(_) => return Outcome::Ignored,
    };
    let (Some(shown), Some(location)) = (clip::shown(cx), clip::location(cx)) else {
        return Outcome::Refused(NO_PICTURE);
    };
    let file = location.path.as_local().filter(|_| {
        location.member.is_none() && cx.window.viewer.orientation() == Orientation::Normal
    });
    // One from the clipboard goes with the program.
    let file = file.filter(|file| is_known(file) && !clip::is_pasted(file));
    let file = file.map(Path::to_owned);
    let reply = Reply::to(cx.window);
    let work = move || {
        let file = match file {
            Some(file) => Ok(file),
            None => shown.read().and_then(|pixels| {
                let jpeg = encode_jpeg(&pixels, QUALITY).map_err(io::Error::other)?;
                store(&jpeg)
            }),
        };
        match file {
            Ok(file) => {
                let answer = reply.clone();
                reply.send(move |window| {
                    let done = Box::new(move |result| finish(&answer, result));
                    wallpaper::set(&window.window, &file, fit, done);
                });
            }
            Err(error) => finish(&reply, Err(error)),
        }
    };
    if let Err(error) = spawn("wallpaper file", work) {
        tracing::warn!(%error, "cannot set a wallpaper");
        return Outcome::Ignored;
    }
    Outcome::Done
}

fn finish(reply: &Reply, result: io::Result<Option<Previous>>) {
    match result {
        Ok(Some(previous)) => {
            *PREVIOUS.lock().unwrap_or_else(PoisonError::into_inner) = Some(previous);
            reply.send(|window| {
                let notice = Notice::new(t!("wallpaper-set")).action(t!("wallpaper-undo"));
                let undo = Command {
                    arg: Some("undo".into()),
                    ..Command::new("image.wallpaper")
                };
                window.state.offers.say(notice, undo);
            });
        }
        Ok(None) => reply.say(t!("wallpaper-set")),
        Err(error) => {
            tracing::warn!(%error, "cannot set the wallpaper");
            reply.say(t!("wallpaper-failed"));
        }
    }
}

fn undo(cx: &CommandCx<'_>) -> Outcome {
    let previous = PREVIOUS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    let Some(previous) = previous else {
        return Outcome::Refused(NOTHING_TO_UNDO);
    };
    let reply = Reply::to(cx.window);
    let done = move |result: io::Result<_>| match result {
        Ok(_) => reply.say(t!("wallpaper-back")),
        Err(error) => {
            tracing::warn!(%error, "cannot set the old wallpaper");
            reply.say(t!("wallpaper-failed"));
        }
    };
    wallpaper::undo(previous, Box::new(done));
    Outcome::Done
}

/// Whether every system reads the format.
fn is_known(file: &Path) -> bool {
    let extension = file.extension().unwrap_or_default().to_string_lossy();
    let known = ["jpg", "jpeg", "png", "bmp"];
    known
        .iter()
        .any(|known| extension.eq_ignore_ascii_case(known))
}

/// The desktop reads the file again after a restart, so it stays.
fn store(jpeg: &[u8]) -> io::Result<PathBuf> {
    let folder = keep::data_folder().ok_or(io::ErrorKind::NotFound)?;
    let folder = folder.join("wallpaper");
    fs::create_dir_all(&folder)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    // The desktop does not look again at a name that it knows.
    let name = format!("{:020}.jpg", now.unwrap_or_default().as_millis());
    let file = folder.join(name);
    fs::write(&file, jpeg)?;
    let files = fs::read_dir(&folder)?.filter_map(|entry| Some(entry.ok()?.path()));
    let is_own = |file: &PathBuf| file.extension().is_some_and(|extension| extension == "jpg");
    let mut files: Vec<_> = files.filter(is_own).collect();
    files.sort();
    files.truncate(files.len().saturating_sub(KEPT));
    for old in files {
        if let Err(error) = fs::remove_file(old) {
            tracing::debug!(%error, "an old wallpaper stays");
        }
    }
    Ok(file)
}
