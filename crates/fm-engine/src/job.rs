//! One piece of work on a decode thread: open, decode one stage, hand the pixels to the GPU.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use fm_cache::decoded_bytes;
use fm_core::{
    ByteSource, Cancel, DecodeCtx, DecodeError, DecodeReq, Decoded, DecoderCaps, DecoderId,
    FormatId, ImageInfo, Limits, Location, Mark, MediaKind, MemorySource, PixelBuf, PixelFormat,
    PlaceId, Quality, Size, SourceKey, SurfaceKey, SurfaceStage, Target, TextureClass, TextureDesc,
    Timeline, UploadError, Uploader, Version, VfsError, VfsErrorKind,
};
use fm_decode::{Opened, Prepared, decoders};
use fm_vfs::{
    FolderView, ListRequest, ListSource, Lister, LocalLister, LocalStorage, Name, Peeked,
    list_storage,
};

use crate::memory::{DecodeBudget, Memory, MemoryProbe};
use crate::policy::{self, prefetch_input};
use crate::remotes::Remotes;

/// A preview is not worth its time when better pixels are this close.
const PREVIEW_WORTH: Duration = Duration::from_millis(30);
/// Stored previews below this long edge are taken only when there is no larger one.
const PREVIEW_EDGE: u32 = 640;

#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(crate) struct JobId(pub u64);

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) enum Stage {
    Preview,
    /// Enough for a canvas of this size.
    Fit(Size),
    Full,
}

impl Stage {
    pub fn same_kind(self, other: Self) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other)
    }
}

#[derive(Clone)]
pub(crate) struct Gpu {
    /// Rises with each device, so that textures of a lost one are not taken for new ones.
    pub generation: u32,
    pub uploader: Arc<dyn Uploader>,
}

pub(crate) struct Job {
    pub id: JobId,
    pub location: Location,
    pub page: u32,
    pub stage: Stage,
    pub work: Work,
    pub cancel: Cancel,
    pub gpu: Option<Gpu>,
    pub class: TextureClass,
    /// `None` for the picture on screen, else the largest result that is worth keeping.
    pub background: Option<u64>,
    /// Better pixels follow this preview, so it is left out when they are close.
    pub preview_optional: bool,
}

pub(crate) enum Work {
    Decode(Option<Box<Session>>),
    /// The pixels were decoded before there was a place for them on the GPU.
    Upload(SurfaceKey, Arc<Decoded>),
}

/// An open file, kept between the stages of the picture on screen.
pub(crate) struct Session {
    key: SourceKey,
    opened: Opened,
}

/// What is known once the header is read.
#[derive(Clone, Debug)]
pub(crate) struct Header {
    pub key: SourceKey,
    pub version: Version,
    pub full_size: Size,
    pub format: FormatId,
    pub is_animated: bool,
    pub pages: u32,
    pub memory: Option<Memory>,
}

pub(crate) enum Progress {
    /// The time limit of the decoder begins now.
    Opened(Header),
    /// Only the upload is left, which may wait for the interface.
    Decoded,
}

pub(crate) struct Done {
    pub job: JobId,
    pub session: Option<Box<Session>>,
    pub outcome: Outcome,
}

pub(crate) enum Outcome {
    Made(Made),
    NoPreview,
    /// There may be one, but better pixels take no longer.
    PreviewLeftOut,
    /// Too large to be read ahead of time.
    Skipped,
    Uploaded(SurfaceKey, Upload),
    Failed(DecodeError),
}

pub(crate) struct Made {
    pub key: SurfaceKey,
    pub picture: Arc<Decoded>,
    pub bytes: u64,
    pub upload: Upload,
    /// The file is cut off and `picture` holds what could be read.
    pub damage: Option<DecodeError>,
}

pub(crate) enum Upload {
    /// There was no device when the job started.
    NoGpu,
    /// To the device with this generation.
    Done(u32),
    Refused(UploadError),
}

/// The world outside the engine. Tests replace it.
pub(crate) trait Outside: Send + Sync {
    fn known_files(&self, set: fm_core::SetId, files: &[Location]) -> fm_core::SetSnapshot {
        fm_vfs::known_files(set, files)
    }

    fn arrange(&self, snapshot: &fm_core::SetSnapshot, view: &FolderView) -> fm_core::SetSnapshot {
        fm_vfs::arrange(snapshot, view)
    }

    fn list(
        &self,
        request: &ListRequest,
        cancel: &Cancel,
        publish: &mut dyn FnMut(fm_core::SetSnapshot),
    ) -> Result<(), VfsError> {
        LocalLister.list(request, cancel, publish)
    }

    fn open(
        &self,
        location: &Location,
        max_bytes: u64,
        cancel: &Cancel,
    ) -> Result<Arc<dyn ByteSource>, VfsError> {
        fm_vfs::open_local(location, max_bytes, cancel)
    }

    /// The first `most` bytes of a local file, with the version of all of it.
    fn head(
        &self,
        location: &Location,
        most: usize,
        cancel: &Cancel,
    ) -> Result<Arc<dyn ByteSource>, VfsError> {
        fm_vfs::open_head(location, most, cancel)
    }

    /// For a decoder that needs only parts of a large file. `known` is its version in the listing.
    fn open_ranged(
        &self,
        location: &Location,
        _known: Option<&Version>,
        cancel: &Cancel,
    ) -> Result<Arc<dyn ByteSource>, VfsError> {
        self.open(location, u64::MAX, cancel)
    }

    /// See [`fm_vfs::Storage::server_thumb`].
    fn server_thumb(
        &self,
        _: &Location,
        _: MediaKind,
        _edge: u32,
        _: &Cancel,
    ) -> Result<MemorySource, VfsError> {
        Err(VfsErrorKind::Unsupported.into())
    }

    /// See [`fm_vfs::Storage::server_thumbs`].
    fn server_thumbs(
        &self,
        _folder: &Location,
        _: &[Name],
        _edge: u32,
        _: &Cancel,
        _each: &mut dyn FnMut(usize, MemorySource),
    ) -> Result<(), VfsError> {
        Err(VfsErrorKind::Unsupported.into())
    }

    /// See [`fm_vfs::peek`].
    fn peek(
        &self,
        folder: &Location,
        most: usize,
        cancel: &Cancel,
    ) -> Result<Vec<Peeked>, VfsError> {
        fm_vfs::peek(&LocalStorage, folder, most, cancel)
    }

    /// The place is a server that makes thumbnails itself.
    fn has_server_thumbs(&self, _: PlaceId) -> bool {
        false
    }

    /// Where the address of a server leads. Must not wait for the network.
    fn resolve(&self, _url: &str) -> Result<Location, VfsError> {
        Err(VfsErrorKind::Unsupported.into())
    }

    /// Converts the pixels and writes them into a texture.
    fn upload(
        &self,
        to: &dyn Uploader,
        desc: Texture<'_>,
        cancel: &Cancel,
    ) -> Result<(), UploadError> {
        let prepared = Prepared::new(desc.pixels).map_err(upload_error)?;
        let mut lease = to.begin(&TextureDesc {
            key: desc.key,
            size: desc.pixels.size(),
            format: prepared.format,
            alpha: prepared.alpha,
            to_working: prepared.to_working,
            mips: desc.mips,
            class: desc.class,
        })?;
        prepared
            .write(desc.pixels, &mut *lease, cancel)
            .map_err(upload_error)?;
        lease.finish()
    }
}

/// `Prepared::write` hides an error of the lease inside its own.
fn upload_error(error: DecodeError) -> UploadError {
    let source = match error {
        DecodeError::Cancelled => return UploadError::Cancelled,
        DecodeError::Source(VfsError {
            source: Some(source),
            ..
        }) => source,
        error => error.into(),
    };
    match source.downcast::<UploadError>() {
        Ok(error) => *error,
        Err(error) => UploadError::Gpu(error.to_string()),
    }
}

pub(crate) struct Texture<'a> {
    pub key: SurfaceKey,
    pub pixels: &'a PixelBuf,
    pub mips: bool,
    pub class: TextureClass,
}

/// Only parts of an archive are read, so its size does not matter.
fn is_archive(location: &Location) -> bool {
    let path = location.path.to_string_lossy();
    let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
    MediaKind::from_name(name) == MediaKind::Archive
}

pub(crate) struct RealOutside(pub Arc<Remotes>);

impl Outside for RealOutside {
    fn list(
        &self,
        request: &ListRequest,
        cancel: &Cancel,
        publish: &mut dyn FnMut(fm_core::SetSnapshot),
    ) -> Result<(), VfsError> {
        let first = match &request.source {
            ListSource::Folder(folder) => Some(folder),
            ListSource::Files(files) => files.first(),
        };
        match first.map(|first| first.place) {
            Some(place) if place != PlaceId::LOCAL => {
                list_storage(&*self.0.storage(place)?, request, cancel, publish)
            }
            _ => LocalLister.list(request, cancel, publish),
        }
    }

    fn open(
        &self,
        location: &Location,
        max_bytes: u64,
        cancel: &Cancel,
    ) -> Result<Arc<dyn ByteSource>, VfsError> {
        let is_archive = is_archive(location);
        if location.place == PlaceId::LOCAL {
            let max_bytes = if is_archive { u64::MAX } else { max_bytes };
            return fm_vfs::open_local(location, max_bytes, cancel);
        }
        let storage = self.0.storage(location.place)?;
        if is_archive {
            return storage.open_ranged(&location.path, None, cancel);
        }
        storage.open(&location.path, max_bytes, cancel)
    }

    fn open_ranged(
        &self,
        location: &Location,
        known: Option<&Version>,
        cancel: &Cancel,
    ) -> Result<Arc<dyn ByteSource>, VfsError> {
        if location.place == PlaceId::LOCAL {
            return self.open(location, u64::MAX, cancel);
        }
        let storage = self.0.storage(location.place)?;
        storage.open_ranged(&location.path, known, cancel)
    }

    fn server_thumb(
        &self,
        location: &Location,
        kind: MediaKind,
        edge: u32,
        cancel: &Cancel,
    ) -> Result<MemorySource, VfsError> {
        let storage = self.0.storage(location.place)?;
        let file = storage.server_thumb(&location.path, kind, edge, cancel)?;
        Ok(MemorySource::new(file))
    }

    fn server_thumbs(
        &self,
        folder: &Location,
        names: &[Name],
        edge: u32,
        cancel: &Cancel,
        each: &mut dyn FnMut(usize, MemorySource),
    ) -> Result<(), VfsError> {
        let storage = self.0.storage(folder.place)?;
        storage.server_thumbs(&folder.path, names, edge, cancel, &mut |at, file| {
            each(at, MemorySource::new(file));
        })
    }

    fn peek(
        &self,
        folder: &Location,
        most: usize,
        cancel: &Cancel,
    ) -> Result<Vec<Peeked>, VfsError> {
        if folder.place == PlaceId::LOCAL {
            return fm_vfs::peek(&LocalStorage, folder, most, cancel);
        }
        fm_vfs::peek(&*self.0.storage(folder.place)?, folder, most, cancel)
    }

    fn has_server_thumbs(&self, place: PlaceId) -> bool {
        let storage = self.0.storage(place);
        storage.is_ok_and(|storage| storage.caps().server_thumbs)
    }

    #[cfg(feature = "net")]
    fn resolve(&self, url: &str) -> Result<Location, VfsError> {
        self.0.resolve(url)
    }
}

/// What all decode threads share.
pub(crate) struct Bench {
    pub outside: Arc<dyn Outside>,
    pub budget: Arc<DecodeBudget>,
    pub probe: Mutex<MemoryProbe>,
    /// Runs once on each thread that makes thumbnails.
    pub step_back: OnceLock<fn()>,
    /// Whether a folder lies on a disk that must not be held.
    pub unplugs: OnceLock<fn(&std::path::Path) -> bool>,
    pub rates: Rates,
}

/// Pixels of the file per second for each decoder, as a moving average.
#[derive(Default)]
pub(crate) struct Rates(Mutex<HashMap<DecoderId, f64>>);

impl Rates {
    fn expect(&self, decoder: DecoderId, pixels: u64) -> Option<Duration> {
        let rates = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let seconds = pixels as f64 / rates.get(&decoder)?;
        Duration::try_from_secs_f64(seconds).ok()
    }

    fn record(&self, decoder: DecoderId, pixels: u64, took: Duration) {
        let rate = pixels as f64 / took.as_secs_f64().max(1e-6);
        let mut rates = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        rates
            .entry(decoder)
            .and_modify(|old| *old += (rate - *old) * 0.25)
            .or_insert(rate);
    }
}

impl Bench {
    /// Work that nobody waits for would push other programs out of memory.
    pub fn is_short_of_memory(&self) -> bool {
        let memory = self.probe();
        memory.is_some_and(|memory| memory.available < memory.total / 16)
    }

    fn probe(&self) -> Option<Memory> {
        let probe = Arc::clone(&self.probe.lock().unwrap_or_else(PoisonError::into_inner));
        probe()
    }
}

pub(crate) fn run(mut job: Job, bench: &Bench, progress: &dyn Fn(Progress)) -> Done {
    let id = job.id;
    let mut session = None;
    let outcome = match std::mem::replace(&mut job.work, Work::Decode(None)) {
        Work::Upload(key, picture) => {
            progress(Progress::Decoded);
            Ok(Outcome::Uploaded(key, upload(&job, bench, key, &picture)))
        }
        Work::Decode(open) => decode(&job, open, bench, progress, &mut session),
    };
    let outcome = outcome.unwrap_or_else(|error| match error {
        DecodeError::TooLarge { .. }
        | DecodeError::Source(VfsError {
            kind: VfsErrorKind::TooLarge,
            ..
        }) if job.background.is_some() => Outcome::Skipped,
        error => Outcome::Failed(error),
    });
    Done {
        job: id,
        session,
        outcome,
    }
}

fn decode(
    job: &Job,
    open: Option<Box<Session>>,
    bench: &Bench,
    progress: &dyn Fn(Progress),
    keep: &mut Option<Box<Session>>,
) -> Result<Outcome, DecodeError> {
    let marks = Timeline::global();
    let session = match open {
        Some(session) => session,
        None => open_file(job, bench, progress)?,
    };
    let session = keep.insert(session);
    let info = session.opened.reader.info().clone();
    let decoder = session.opened.decoder;
    let pixels = info.size.pixels();
    let mut limits = Limits::for_open();
    if let Some(memory) = bench.probe() {
        limits.max_output_bytes = limits.max_output_bytes.min(memory.available / 4);
    }
    let target = match job.stage {
        Stage::Preview => {
            let close = bench.rates.expect(decoder, pixels);
            if job.preview_optional && close.is_some_and(|time| time < PREVIEW_WORTH) {
                return Ok(Outcome::PreviewLeftOut);
            }
            let ctx = DecodeCtx::new(&job.cancel, &limits);
            let stored = match session.opened.reader.preview(PREVIEW_EDGE, &ctx) {
                Err(DecodeError::Cancelled) => return Err(DecodeError::Cancelled),
                Err(error) => {
                    tracing::debug!(%error, "no preview");
                    None
                }
                Ok(stored) => stored,
            };
            return Ok(match stored {
                Some(picture) => {
                    marks.mark(Mark::PreviewReady);
                    Outcome::Made(finish(job, bench, session.key, picture, None, progress))
                }
                None => Outcome::NoPreview,
            });
        }
        Stage::Fit(canvas) => Target::Fit {
            width: canvas.width,
            height: canvas.height,
        },
        Stage::Full => Target::Full,
    };
    let needed = output_bytes(&info, scaled(decoder, info.format), job.stage);
    if job.background.is_some_and(|most| needed > most) {
        return Ok(Outcome::Skipped);
    }
    let urgent = job.background.is_none();
    let reserved = bench.budget.reserve(needed, urgent, &job.cancel)?;
    let start = Instant::now();
    // The wait for memory does not count against the decoder.
    limits.deadline = Limits::for_open().deadline;
    let ctx = DecodeCtx::new(&job.cancel, &limits);
    let request = DecodeReq {
        page: job.page,
        target,
    };
    let (picture, damage) = match session.opened.reader.decode(&request, &ctx) {
        Ok(picture) => (picture, None),
        Err(DecodeError::Damaged {
            detail,
            partial: Some(partial),
        }) => (*partial, Some(DecodeError::damaged(detail))),
        Err(error) => return Err(error),
    };
    bench.rates.record(decoder, pixels, start.elapsed());
    let picture = reduce(picture, job.gpu.as_ref(), &ctx)?;
    // From here on the cache counts the pixels, and the upload can take long.
    drop(reserved);
    marks.mark(Mark::PreviewReady);
    marks.mark(Mark::FitReady);
    Ok(Outcome::Made(finish(
        job,
        bench,
        session.key,
        picture,
        damage,
        progress,
    )))
}

fn open_file(
    job: &Job,
    bench: &Bench,
    progress: &dyn Fn(Progress),
) -> Result<Box<Session>, DecodeError> {
    let mut limits = Limits::for_open();
    if job.background.is_some() {
        limits.max_input_bytes = prefetch_input();
    }
    let location = &job.location;
    let source = bench
        .outside
        .open(location, limits.max_input_bytes, &job.cancel)?;
    Timeline::global().mark(Mark::FileRead);
    let path = location.path.to_string_lossy();
    let name = path.rsplit(['/', '\\']).next();
    // The time for reading does not count against the decoder.
    limits.deadline = Limits::for_open().deadline;
    let ctx = DecodeCtx::new(&job.cancel, &limits);
    let mut opened = fm_decode::open(&source, name, &ctx)?;
    opened.reader.turn_to(job.page, &ctx)?;
    let version = source.version().clone();
    let key = SourceKey::new(&location.place.0.to_le_bytes(), location, &version);
    let info = opened.reader.info();
    progress(Progress::Opened(Header {
        key,
        version,
        full_size: info.full_size(),
        format: info.format,
        // GIF files do not say it before the end.
        is_animated: info.frames != Some(1),
        pages: info.pages,
        memory: bench.probe(),
    }));
    Ok(Box::new(Session { key, opened }))
}

pub(crate) fn scaled(decoder: DecoderId, format: FormatId) -> bool {
    decoders(format)
        .find(|known| known.id() == decoder)
        .is_some_and(|known| known.caps().contains(DecoderCaps::SCALED))
}

/// Bytes of the result. Decoders with scaled output give the next larger eighth of the size.
pub(crate) fn output_bytes(info: &ImageInfo, scaled: bool, stage: Stage) -> u64 {
    let format = if info.bits_per_channel > 8 {
        PixelFormat::Rgba16
    } else {
        PixelFormat::Rgba8
    };
    let full = info.full_size();
    let eighth = |step: u32| {
        let side = |value: u32| (u64::from(value) * u64::from(step)).div_ceil(8) as u32;
        Size::new(side(full.width), side(full.height))
    };
    let size = match stage {
        Stage::Fit(canvas) if scaled => {
            let wanted = policy::fitted(full, canvas);
            let enough = |size: &Size| size.width >= wanted.width && size.height >= wanted.height;
            (1..8).map(eighth).find(enough).unwrap_or(full)
        }
        _ => full,
    };
    format.bytes(size)
}

/// Brings a picture under the texture limit until there are tiles.
fn reduce(
    mut picture: Decoded,
    gpu: Option<&Gpu>,
    ctx: &DecodeCtx,
) -> Result<Decoded, DecodeError> {
    let Some(max) = gpu.map(|gpu| gpu.uploader.limits().max_side) else {
        return Ok(picture);
    };
    let size = picture.base.size();
    if size.long_edge() > max {
        let smaller = policy::fitted(size, Size::new(max, max));
        picture.base = Arc::new(fm_decode::resize(&picture.base, smaller, ctx)?);
        // They describe the pixels of the larger picture.
        picture.gain_map = None;
        picture.second_eye = None;
        picture.quality = Quality::Fit;
    }
    Ok(picture)
}

fn finish(
    job: &Job,
    bench: &Bench,
    source: SourceKey,
    picture: Decoded,
    damage: Option<DecodeError>,
    progress: &dyn Fn(Progress),
) -> Made {
    progress(Progress::Decoded);
    let stage = match picture.quality {
        Quality::Full => SurfaceStage::Full,
        Quality::Fit => SurfaceStage::Fit(picture.base.size()),
        Quality::Preview | Quality::Thumb => SurfaceStage::Preview,
    };
    let key = SurfaceKey {
        source,
        page: job.page,
        stage,
    };
    let picture = Arc::new(picture);
    Made {
        key,
        bytes: decoded_bytes(&picture),
        upload: upload(job, bench, key, &picture),
        picture,
        damage,
    }
}

/// A preview up to this side is hardly ever drawn below its size.
const SMALL_PREVIEW: u32 = 1024;

fn upload(job: &Job, bench: &Bench, key: SurfaceKey, picture: &Decoded) -> Upload {
    let Some(gpu) = &job.gpu else {
        return Upload::NoGpu;
    };
    let to = &*gpu.uploader;
    if to.resident(&key) {
        to.reclassify(&key, job.class);
        return Upload::Done(gpu.generation);
    }
    let texture = Texture {
        key,
        pixels: &picture.base,
        // Most previews are drawn larger than they are, but some cameras store large ones.
        mips: key.stage != SurfaceStage::Preview || picture.base.size().long_edge() > SMALL_PREVIEW,
        class: job.class,
    };
    match bench.outside.upload(to, texture, &job.cancel) {
        Ok(()) => Upload::Done(gpu.generation),
        Err(error) => Upload::Refused(error),
    }
}

#[cfg(test)]
mod tests {
    use fm_core::{Alpha, ColorInfo, Orientation};
    use fm_testkit::uploader::HeadlessUploader;

    use super::*;

    #[test]
    fn estimates_follow_the_steps_of_the_decoder() {
        let info = ImageInfo {
            format: FormatId::Jpeg,
            size: Size::new(6000, 4000),
            orientation: Orientation::Rotate90,
            bits_per_channel: 8,
            alpha: Alpha::Opaque,
            color: ColorInfo::Srgb,
            color_assumed: true,
            pages: 1,
            frames: Some(1),
            has_gain_map: false,
        };
        let canvas = Stage::Fit(Size::new(1500, 960));
        // It is shown at 640 x 960, for which one eighth is too small.
        assert_eq!(output_bytes(&info, true, canvas), 1000 * 1500 * 4);
        assert_eq!(output_bytes(&info, false, canvas), 96_000_000);
        assert_eq!(output_bytes(&info, true, Stage::Full), 96_000_000);
        let deep = ImageInfo {
            bits_per_channel: 16,
            ..info
        };
        assert_eq!(output_bytes(&deep, true, Stage::Full), 192_000_000);
    }

    #[test]
    fn errors_of_a_lease_keep_their_meaning() {
        let hidden = |error: UploadError| {
            upload_error(DecodeError::Source(VfsError {
                source: Some(error.into()),
                ..VfsErrorKind::Other.into()
            }))
        };
        assert_eq!(hidden(UploadError::NotReady), UploadError::NotReady);
        assert_eq!(upload_error(DecodeError::Cancelled), UploadError::Cancelled);
        let other = upload_error(DecodeError::Crashed);
        assert_eq!(other, UploadError::Gpu(DecodeError::Crashed.to_string()));
    }

    #[test]
    fn a_picture_above_the_texture_limit_is_reduced() {
        let size = Size::new(400, 20);
        let picture = Decoded {
            base: Arc::new(PixelBuf::new(PixelFormat::Rgba8, size, Alpha::Opaque).unwrap()),
            gain_map: None,
            second_eye: None,
            orientation: Orientation::Normal,
            full_size: size,
            quality: Quality::Full,
        };
        let gpu = Gpu {
            generation: 1,
            uploader: Arc::new(HeadlessUploader::new(100, 1 << 20)),
        };
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let ctx = DecodeCtx::new(&cancel, &limits);
        let small = reduce(picture.clone(), Some(&gpu), &ctx).unwrap();
        assert_eq!(small.base.size(), Size::new(100, 5));
        assert_eq!((small.full_size, small.quality), (size, Quality::Fit));
        let same = reduce(picture, None, &ctx).unwrap();
        assert_eq!((same.base.size(), same.quality), (size, Quality::Full));
    }

    #[test]
    fn rates_are_an_average() {
        let rates = Rates::default();
        let decoder = DecoderId("test");
        assert_eq!(rates.expect(decoder, 1), None);
        rates.record(decoder, 100, Duration::from_secs(1));
        rates.record(decoder, 500, Duration::from_secs(1));
        assert_eq!(rates.expect(decoder, 100), Some(Duration::from_millis(500)));
    }
}
