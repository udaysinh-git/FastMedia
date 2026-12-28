//! Sends risky files to `fm-worker`, a process that can be lost.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use std::{env, fs};

use fm_core::trace::{self, Stage};
use fm_core::{
    ByteSource, Cancel, DecodeCtx, DecodeError, FormatId, ImageReader, Limits, MediaKind, tune,
};
use fm_isolate::{FilmAsk, Host};

use crate::MediaPicture;

/// The library may work for 6 seconds, and mpv for 10 after that.
const FILM: Duration = Duration::from_secs(20);

static HOST: OnceLock<Arc<Host>> = OnceLock::new();

/// From now on decoders of risky formats work in another process. Call it before the first file is
/// opened. Without the program `fm-worker` everything but films stays in this process.
pub fn isolate() {
    let Some(program) = program() else {
        tracing::error!("fm-worker is missing, so decoders run inside the program");
        return;
    };
    isolate_with(program);
}

/// The same with a program from another folder, for tests.
pub fn isolate_with(program: PathBuf) {
    let host = HOST.get_or_init(|| Arc::new(Host::new(program)));
    fm_decode::isolate(Box::new(Isolated(Arc::clone(host))));
}

/// The path of libmpv in the settings.
pub fn use_libmpv(path: String) {
    if let Some(host) = HOST.get() {
        host.use_libmpv(path);
    }
}

/// A picture of a film or the cover of a song. The libraries for them are written in C, so they never
/// see the file in this process.
pub fn film(file: &Path, edge: u32, cancel: &Cancel) -> Result<MediaPicture, DecodeError> {
    let missing = || DecodeError::damaged("fm-worker is missing");
    let host = HOST.get().ok_or_else(missing)?;
    let source = fm_vfs::open_pieces(file)?;
    let extension = file.extension().unwrap_or_default().to_string_lossy();
    let ask = FilmAsk {
        extension: extension.into_owned(),
        is_song: MediaKind::from_name(&file.to_string_lossy()) == MediaKind::Audio,
        edge,
        place: tune::VIDEO_FRAME_AT.get(),
    };
    let limits = Limits {
        deadline: Instant::now() + FILM,
        ..Limits::for_thumbnail()
    };
    let film = host.film(&*source, ask, &limits, cancel);
    let film = film.ok_or_else(missing)??;
    let stages = [
        Stage::FilmOpen,
        Stage::FilmSeek,
        Stage::FilmDecode,
        Stage::FilmScale,
    ];
    for (stage, took) in stages.into_iter().zip(film.steps) {
        trace::add(stage, took);
    }
    Ok(MediaPicture {
        pixels: film.pixels,
        orientation: film.orientation,
        full_size: film.full_size,
        duration: film.duration,
    })
}

/// Beside this program. A test lies one folder deeper than what it was built with.
fn program() -> Option<PathBuf> {
    let own = env::current_exe().ok()?;
    // Through a link the folder of the link has no worker.
    let own = fs::canonicalize(&own).unwrap_or(own);
    let depth = if cfg!(debug_assertions) { 2 } else { 1 };
    let folders = own.ancestors().skip(1).take(depth);
    let name = format!("fm-worker{}", env::consts::EXE_SUFFIX);
    folders
        .map(|folder| folder.join(&name))
        .find(|file| file.is_file())
}

struct Isolated(Arc<Host>);

impl fm_decode::Isolation for Isolated {
    fn open(
        &self,
        src: &Arc<dyn ByteSource>,
        name_hint: Option<&str>,
        format: FormatId,
        ctx: &DecodeCtx,
    ) -> Option<Result<(String, Box<dyn ImageReader>), DecodeError>> {
        let opened = self.0.open(src, name_hint, format, ctx)?;
        Some(opened.map(|remote| (remote.decoder, remote.reader)))
    }
}
