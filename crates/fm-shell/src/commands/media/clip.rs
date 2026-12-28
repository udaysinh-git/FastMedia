//! Pictures to and from the clipboard. Batch 6.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::{env, fs, io, process};

use fm_core::{Alpha, Cancel, Location, Orientation, PixelBuf, PixelFormat, ReadyFrame, Size};
use fm_engine::{Original, encode_png, frame_pixels};
use fm_platform::clipboard;
use fm_platform::picture_clip::{self, Mark, Pasted, Picture};
use fm_ui::{TextId, t, text_id};

use crate::commands::{
    CommandCx, CommandDef, CommandState, Contexts, Outcome, Repeat, Request, StateCx,
};
use crate::startup::spawn;
use crate::system::Reply;

pub(super) const NO_PICTURE: TextId = text_id!("clip-no-picture");

pub(super) const COMMANDS: &[CommandDef] = &[
    CommandDef {
        name: "image.copy_frame",
        contexts: Contexts::IMAGE,
        repeat: Repeat::Ignored,
        menu: None,
        palette: true,
        run: |cx| match shown(cx) {
            Some(shown) => copy(&Reply::to(cx.window), move || shown.read(), None),
            None => Outcome::Refused(NO_PICTURE),
        },
        state: has_picture,
    },
    CommandDef {
        name: "image.paste",
        contexts: Contexts::VIEWER,
        repeat: Repeat::Ignored,
        menu: None,
        palette: true,
        run: paste,
        state: |_| CommandState::Enabled,
    },
];

pub(super) fn has_picture(cx: &StateCx<'_>) -> CommandState {
    let has = cx.window.viewer.has_picture();
    #[cfg(feature = "video")]
    let has = has && cx.window.viewer.film.kind().is_none();
    if has {
        CommandState::Enabled
    } else {
        CommandState::Disabled(NO_PICTURE)
    }
}

/// The picture on screen, to be read on another thread.
pub(super) enum Shown {
    File(Original, Orientation),
    Frame(Arc<ReadyFrame>, Orientation),
}

impl Shown {
    pub fn read(&self) -> io::Result<PixelBuf> {
        let pixels = match self {
            Self::File(original, turn) => original.read(Some(*turn), &Cancel::new()),
            Self::Frame(frame, turn) => frame_pixels(frame, *turn),
        };
        pixels.map_err(io::Error::other)
    }
}

pub(super) fn location(cx: &CommandCx<'_>) -> Option<Location> {
    let set = cx.engine.snapshot(cx.window.set?)?;
    set.store.location(cx.window.focus?.slot)
}

/// `None` when nothing or no picture is on screen.
pub(super) fn shown(cx: &CommandCx<'_>) -> Option<Shown> {
    let viewer = &cx.window.viewer;
    if !viewer.has_picture() {
        return None;
    }
    #[cfg(feature = "video")]
    if viewer.film.kind().is_some() {
        return None;
    }
    let turn = viewer.orientation();
    let stage = viewer.stage.borrow();
    let frames = stage.frames.as_ref();
    let moves = frames.filter(|frames| frames.position().1 != Some(1));
    if let Some(frame) = moves.and_then(|frames| frames.current()) {
        return Some(Shown::Frame(frame, turn));
    }
    let page = viewer.pages.page_of(cx.window.focus?);
    let original = cx.engine.original(location(cx)?, page);
    Some(Shown::File(original, turn))
}

/// Reads and encodes on another thread, and says when the picture is there. With `beside` it joins
/// the files that were put on the clipboard just before.
fn copy(
    reply: &Reply,
    read: impl FnOnce() -> io::Result<PixelBuf> + Send + 'static,
    beside: Option<Mark>,
) -> Outcome {
    let reply = reply.clone();
    let work = move || match read().and_then(|pixels| put(pixels, beside)) {
        // The user has copied something else since then.
        Ok(false) => {}
        // Said already.
        Ok(true) if beside.is_some() => {}
        Ok(true) => reply.tell(t!("clip-copied")),
        Err(error) => {
            tracing::warn!(%error, "cannot copy the picture");
            if beside.is_none() {
                reply.say(t!("clip-copy-failed"));
            }
        }
    };
    match spawn("copy picture", work) {
        Ok(_) => Outcome::Done,
        Err(error) => {
            tracing::warn!(%error, "cannot copy the picture");
            Outcome::Ignored
        }
    }
}

/// Puts the pixels of the picture in the viewer beside its file, which is on the clipboard already.
/// So it goes into a folder and into a chat. Elsewhere than on Windows and macOS there is only the
/// file.
pub(crate) fn join_files(cx: &mut CommandCx<'_>) {
    if !matches!(clipboard::take(), Ok(Some(_))) {
        return;
    }
    if picture_clip::CAN_ADD
        && let Some(shown) = shown(cx)
    {
        let mark = picture_clip::mark();
        copy(&Reply::to(cx.window), move || shown.read(), Some(mark));
    }
    cx.window.viewer.controls.tell(t!("clip-copied"), cx.now);
}

fn put(mut pixels: PixelBuf, beside: Option<Mark>) -> io::Result<bool> {
    let png = encode_png(&pixels).map_err(io::Error::other)?;
    if pixels.alpha == Alpha::Opaque {
        for pixel in pixels.bytes_mut().as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
    }
    let picture = Picture {
        width: pixels.width,
        height: pixels.height,
        rgba: pixels.bytes(),
        png: &png,
    };
    match beside {
        Some(mark) => picture_clip::add(&picture, mark),
        None => picture_clip::put(&picture).map(|()| true),
    }
}

/// `Copied frame`: what mpv shows, with its subtitles.
#[cfg(feature = "video")]
pub(crate) fn copy_film_frame(cx: &mut CommandCx<'_>) -> Outcome {
    use fm_core::{MediaKind, PlaceId, VPath};
    use fm_video::{Command as Order, file_name};

    let film = &cx.window.viewer.film;
    let Some(now) = film.playback().filter(|now| now.size.is_some()) else {
        return Outcome::Refused(NO_PICTURE);
    };
    let folder = match folder() {
        Ok(folder) => folder,
        Err(error) => {
            tracing::warn!(%error, "no folder for the frame of the film");
            return Outcome::Ignored;
        }
    };
    let file = folder.join("frame.png");
    let order = [
        b"screenshot-to-file".to_vec(),
        file_name(&file),
        // A song has no subtitles in its cover.
        if film.kind() == Some(MediaKind::Audio) {
            b"video".to_vec()
        } else {
            b"subtitles".to_vec()
        },
    ];
    film.order(Order::Run(order.into()));
    let original = cx.engine.original(
        Location {
            place: PlaceId::LOCAL,
            path: VPath::local(file.clone()),
            member: None,
        },
        0,
    );
    let read = move || {
        let pixels = wait_for_png(&file).and_then(|()| {
            let pixels = original.read(Some(now.orientation), &Cancel::new());
            pixels.map_err(io::Error::other)
        });
        if let Err(error) = fs::remove_dir_all(&folder) {
            tracing::debug!(%error, "a frame of the film stays in the folder for temporary files");
        }
        pixels
    };
    copy(&Reply::to(cx.window), read, None)
}

/// mpv does not say when the file is complete.
#[cfg(feature = "video")]
fn wait_for_png(file: &Path) -> io::Result<()> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    use std::thread;
    use std::time::{Duration, Instant};

    let is_complete = || -> io::Result<bool> {
        let mut end = [0; 8];
        let mut file = fs::File::open(file)?;
        file.seek(SeekFrom::End(-8))?;
        file.read_exact(&mut end)?;
        Ok(end.starts_with(b"IEND"))
    };
    let start = Instant::now();
    while !is_complete().unwrap_or(false) {
        if start.elapsed() > Duration::from_secs(5) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

fn root() -> PathBuf {
    env::temp_dir().join(format!("fastmedia-{}", process::id()))
}

/// A new folder that goes with the program.
fn folder() -> io::Result<PathBuf> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let folder = root().join(COUNT.fetch_add(1, Ordering::Relaxed).to_string());
    fs::create_dir_all(&folder)?;
    Ok(folder)
}

/// Whether the file is a picture from the clipboard, which goes with the program.
pub(crate) fn is_pasted(file: &Path) -> bool {
    file.starts_with(root())
}

/// At the end of the program.
pub(crate) fn clean() {
    if let Err(error) = fs::remove_dir_all(root())
        && error.kind() != io::ErrorKind::NotFound
    {
        tracing::debug!(%error, "pasted pictures stay in the folder for temporary files");
    }
}

fn paste(cx: &mut CommandCx<'_>) -> Outcome {
    if let Ok(Some(files)) = clipboard::take() {
        cx.requests.push(Request::OpenHere(files.paths));
        return Outcome::Done;
    }
    let reply = Reply::to(cx.window);
    let work = move || match pasted() {
        Ok(Some(file)) => reply.send(|window| window.requests.push(Request::OpenHere(vec![file]))),
        Ok(None) => reply.say(t!("clip-nothing")),
        Err(error) => {
            tracing::warn!(%error, "cannot read the picture on the clipboard");
            reply.say(t!("clip-paste-failed"));
        }
    };
    if let Err(error) = spawn("paste picture", work) {
        tracing::warn!(%error, "cannot paste");
        return Outcome::Ignored;
    }
    Outcome::Done
}

/// The picture on the clipboard as a file.
fn pasted() -> io::Result<Option<PathBuf>> {
    let (extension, bytes) = match picture_clip::take()? {
        None => return Ok(None),
        Some(Pasted::File { extension, bytes }) => (extension, bytes),
        Some(Pasted::Pixels {
            width,
            height,
            rgba,
        }) => {
            let size = Size::new(width, height);
            let mut pixels = PixelBuf::new(PixelFormat::Rgba8, size, Alpha::Straight)
                .map_err(io::Error::other)?;
            if pixels.bytes().len() != rgba.len() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            pixels.bytes_mut().copy_from_slice(&rgba);
            ("png", encode_png(&pixels).map_err(io::Error::other)?)
        }
    };
    let file = folder()?.join(format!("{}.{extension}", t!("clip-pasted")));
    fs::write(&file, bytes)?;
    Ok(Some(file))
}
