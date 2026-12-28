//! Pictures to and from the clipboard. Batch 6.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::{env, fs, io, process};

use fm_core::{Alpha, Cancel, Location, Orientation, PixelBuf, PixelFormat, ReadyFrame, Size};
#[cfg(feature = "video")]
use fm_core::{DecodeCtx, Limits};
use fm_engine::{Edit, Original, encode_png, frame_pixels};
use fm_platform::clipboard;
use fm_platform::picture_clip::{self, Mark, Pasted, Picture};
use fm_ui::widgets::Notice;
use fm_ui::{TextId, t, text_id};

use crate::commands::{
    Command, CommandCx, CommandDef, CommandState, Contexts, Outcome, Repeat, Request, StateCx,
};
use crate::startup::spawn;
use crate::system::Reply;
#[cfg(any(feature = "video", feature = "model3d"))]
use crate::viewer::tools::save::Busy;

pub(super) const NO_PICTURE: TextId = text_id!("clip-no-picture");
#[cfg(any(feature = "video", feature = "model3d"))]
pub(crate) const NO_FOLDER: TextId = text_id!("clip-no-folder");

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
    File(Original, Edit),
    Frame(Arc<ReadyFrame>, Orientation),
}

impl Shown {
    pub fn read(&self) -> io::Result<PixelBuf> {
        let pixels = match self {
            Self::File(original, edit) => original.read_edited(edit, &Cancel::new()),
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
    let item = cx.window.focus?;
    let original = cx
        .engine
        .original(location(cx)?, viewer.pages.page_of(item));
    let edit = Edit {
        orient: turn,
        crop: viewer.parts.tools.part(item),
    };
    Some(Shown::File(original, edit))
}

/// Reads and encodes on another thread, and says when the picture is there. With `beside` it joins
/// the files that were put on the clipboard just before.
pub(crate) fn copy(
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
        // The file still has all of it, and it would win in most programs.
        let is_part = matches!(&shown, Shown::File(_, edit) if edit.crop.is_some());
        let mark = (!is_part).then(picture_clip::mark);
        copy(&Reply::to(cx.window), move || shown.read(), mark);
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

/// Gives a frame whose pixels are not square the shape that the film has on screen. One side becomes
/// longer and none shorter.
#[cfg(feature = "video")]
fn square(pixels: PixelBuf, [width, height]: [f32; 2]) -> PixelBuf {
    let size = pixels.size();
    let wider = (width / height) / (size.width as f32 / size.height as f32);
    if !wider.is_finite() || (wider - 1.0).abs() < 0.01 {
        return pixels;
    }
    let longer = |side: u32, by: f32| (side as f32 * by).round() as u32;
    let size = if wider > 1.0 {
        Size::new(longer(size.width, wider), size.height)
    } else {
        Size::new(size.width, longer(size.height, 1.0 / wider))
    };
    let (cancel, limits) = (Cancel::new(), Limits::for_open());
    let resized = fm_engine::resize(&pixels, size, &DecodeCtx::new(&cancel, &limits));
    resized.unwrap_or_else(|error| {
        tracing::warn!(%error, "a frame keeps the pixels of the film");
        pixels
    })
}

/// What mpv shows, upright and at the size of the file. The rest is work for another thread.
#[cfg(feature = "video")]
fn film_frame(
    cx: &CommandCx<'_>,
    subtitles: bool,
) -> Result<impl FnOnce() -> io::Result<PixelBuf> + Send + 'static, Outcome> {
    use fm_core::{MediaKind, PlaceId, VPath};
    use fm_video::{Command as Order, file_name};

    let film = &cx.window.viewer.film;
    let Some(now) = film.playback().filter(|now| now.size.is_some()) else {
        return Err(Outcome::Refused(NO_PICTURE));
    };
    let [width, height] = now.size.unwrap_or([1; 2]);
    let size = now.orientation.apply(Size::new(width, height));
    let part = film.shape().source();
    // Black bars that are cut away are still in the picture of mpv.
    let whole = [
        size.width as f32 / part.width,
        size.height as f32 / part.height,
    ];
    let folder = match folder() {
        Ok(folder) => folder,
        Err(error) => {
            tracing::warn!(%error, "no folder for the frame of the film");
            return Err(Outcome::Ignored);
        }
    };
    let file = folder.join("frame.png");
    let order = [
        b"screenshot-to-file".to_vec(),
        file_name(&file),
        // A song has no subtitles in its cover.
        if film.kind() == Some(MediaKind::Audio) || !subtitles {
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
    Ok(move || {
        let pixels = wait_for_png(&file).and_then(|()| {
            let pixels = original.read(Some(now.orientation), &Cancel::new());
            pixels
                .map(|pixels| square(pixels, whole))
                .map_err(io::Error::other)
        });
        if let Err(error) = fs::remove_dir_all(&folder) {
            tracing::debug!(%error, "a frame of the film stays in the folder for temporary files");
        }
        pixels
    })
}

/// `Copied frame`: what mpv shows, with its subtitles.
#[cfg(feature = "video")]
pub(crate) fn copy_film_frame(cx: &mut CommandCx<'_>) -> Outcome {
    match film_frame(cx, true) {
        Ok(read) => copy(&Reply::to(cx.window), read, None),
        Err(outcome) => outcome,
    }
}

/// Into the folder of the settings. With `plain` without subtitles.
#[cfg(feature = "video")]
pub(crate) fn save_film_frame(cx: &mut CommandCx<'_>) -> Outcome {
    use fm_config::FrameFormat;
    use fm_engine::encode_jpeg;

    let settings = &cx.window.settings.playback;
    let Some(folder) = saved_folder(cx.window) else {
        return Outcome::Refused(NO_FOLDER);
    };
    let is_jpeg = settings.frame_format == FrameFormat::Jpg;
    let film = &cx.window.viewer.film;
    let name = film.file().and_then(|file| file.file_stem());
    let position = film.playback().unwrap_or_default().position;
    let name = format!(
        "{} {}",
        name.unwrap_or_default().to_string_lossy(),
        moment(position)
    );
    let read = match film_frame(cx, cx.arg != Some("plain")) {
        Ok(read) => read,
        Err(outcome) => return outcome,
    };
    let encode = move || {
        let pixels = read()?;
        let bytes = if is_jpeg {
            encode_jpeg(&pixels, 95)
        } else {
            encode_png(&pixels)
        };
        bytes.map_err(io::Error::other)
    };
    save(
        &Reply::to(cx.window),
        folder,
        name,
        if is_jpeg { "jpg" } else { "png" },
        encode,
    )
}

/// Where frames of films and pictures of models go.
#[cfg(any(feature = "video", feature = "model3d"))]
pub(crate) fn saved_folder(window: &crate::state::WindowState) -> Option<PathBuf> {
    use fm_config::{UserFolder, user_folders};

    window.settings.playback.frame_folder.clone().or_else(|| {
        let mut all = user_folders().into_iter();
        let pictures = all.find(|(folder, _)| *folder == UserFolder::Pictures)?;
        Some(pictures.1.join("FastMedia"))
    })
}

/// `1-02-03.450`
#[cfg(feature = "video")]
fn moment(position: std::time::Duration) -> String {
    let (seconds, thousandths) = (position.as_secs(), position.subsec_millis());
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    format!("{hours}-{minutes:02}-{:02}.{thousandths:03}", seconds % 60)
}

/// For scripts, which end the program after their last step.
#[cfg(all(feature = "automation", any(feature = "video", feature = "model3d")))]
pub(crate) fn is_saving() -> bool {
    crate::viewer::tools::save::is_writing()
}

/// Writes a new picture on another thread, and offers to show it in its folder.
#[cfg(any(feature = "video", feature = "model3d"))]
pub(crate) fn save(
    reply: &Reply,
    folder: PathBuf,
    name: String,
    extension: &'static str,
    encode: impl FnOnce() -> io::Result<Vec<u8>> + Send + 'static,
) -> Outcome {
    let reply = reply.clone();
    let busy = Busy::new();
    let work = move || {
        let written = encode().and_then(|bytes| {
            fs::create_dir_all(&folder)?;
            write_new(&folder, &name, extension, &bytes)
        });
        drop(busy);
        match written {
            Ok(file) => reply.send(move |window| {
                let name = file.file_name().unwrap_or_default().to_string_lossy();
                let notice = Notice::new(t!("clip-saved", name = name.into_owned()));
                let show = Command {
                    arg: Some(file.to_string_lossy().into()),
                    ..Command::new("files.reveal")
                };
                let notice = notice.action(t!("clip-show"));
                window.state.offers.say(notice, show);
            }),
            Err(error) => {
                tracing::warn!(%error, folder = %folder.display(), "cannot save the picture");
                reply.say(t!("clip-save-failed"));
            }
        }
    };
    match spawn("save picture", work) {
        Ok(_) => Outcome::Done,
        Err(error) => {
            tracing::warn!(%error, "cannot save the picture");
            Outcome::Ignored
        }
    }
}

/// Never over another file.
#[cfg(any(feature = "video", feature = "model3d"))]
fn write_new(folder: &Path, name: &str, extension: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    use std::io::Write as _;

    let is_bad = |c: char| c.is_control() || "\\/:*?\"<>|".contains(c);
    let name: String = name.chars().filter(|c| !is_bad(*c)).take(150).collect();
    for number in 1..1000 {
        let file = match number {
            1 => folder.join(format!("{name}.{extension}")),
            _ => folder.join(format!("{name} ({number}).{extension}")),
        };
        match fs::File::create_new(&file) {
            Ok(mut open) => {
                open.write_all(bytes)?;
                return Ok(file);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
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

#[cfg(all(test, any(feature = "video", feature = "model3d")))]
mod tests {
    use std::time::Duration;

    use super::*;

    #[cfg(feature = "video")]
    #[test]
    fn a_frame_gets_the_shape_of_the_film() {
        let frame = |width, height| {
            let size = Size::new(width, height);
            PixelBuf::new(PixelFormat::Rgba8, size, Alpha::Opaque).unwrap()
        };
        // A DVD: 720 x 576 stored, 16 to 9 on screen.
        let wide = square(frame(72, 58), [1024.0, 576.0]).size();
        assert_eq!((wide.width, wide.height), (103, 58));
        let high = square(frame(72, 58), [576.0, 1024.0]).size();
        assert_eq!((high.width, high.height), (72, 128));
        let same = square(frame(64, 36), [1920.0, 1080.0]).size();
        assert_eq!((same.width, same.height), (64, 36));
    }

    #[test]
    fn the_end_of_the_program_waits_for_a_picture() {
        let folder = tempfile::tempdir().unwrap();
        let encode = || {
            std::thread::sleep(Duration::from_millis(300));
            Ok(vec![1, 2, 3])
        };
        let (into, name) = (folder.path().to_owned(), "model".to_owned());
        let outcome = save(&Reply::to_nobody(), into, name, "png", encode);
        assert!(matches!(outcome, Outcome::Done));
        crate::viewer::tools::save::finish(Duration::from_secs(30));
        assert_eq!(
            fs::read(folder.path().join("model.png")).unwrap(),
            [1, 2, 3]
        );
    }
}
