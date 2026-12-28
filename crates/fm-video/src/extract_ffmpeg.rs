//! One picture of a film for its thumbnail, by FFmpeg without a player around it.
//!
//! The file is opened, one key frame is read and decoded on the thread that asks, and it is scaled
//! straight to the size of the thumbnail. Nothing is kept between two files, so any number of
//! threads can do this at the same time.

use std::cell::Cell;
use std::fs::File;
use std::io;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use fm_core::{
    Alpha, ByteSource, Cancel, MediaKind, Orientation, PixelBuf, PixelFormat, Size, Version,
    VfsError, tune,
};
use fm_ffmpeg_sys::{
    Decoder, Error, Frame, Input, Kind, Library, LoadError, Packet, Source, Stream,
};

use crate::extract::{Still, fitted};
use crate::tone;

/// For one file. The reads of a slow disk end here, and a picture that is being decoded is waited
/// for.
const MOST: Duration = Duration::from_secs(6);
/// For the way to a place in the film. A file without an index may have to be read up to there.
const SEEK: Duration = Duration::from_millis(1500);
/// Bytes to find out what the streams are.
const PROBE: u32 = 1 << 20;
/// For streams that say little about themselves, such as those of a television recording.
const LONG_PROBE: u32 = 8 << 20;
/// Between two key frames there are rarely more.
const MOST_PACKETS: usize = 3000;
/// Key frames without a picture before a file is given up.
const MOST_KEYS: usize = 4;

/// Parts of the length after the one of the settings. Films often begin with black, so the next one
/// follows when a place shows nothing but one colour.
const PLACES: [f64; 2] = [0.25, 0.50];
/// How far a channel may be from the average before a pixel counts as different, out of 255.
const NEAR: i32 = 16;

#[derive(Debug, thiserror::Error)]
pub enum FilmError {
    #[error("cancelled")]
    Cancelled,
    #[error("the file has no picture")]
    NoPicture,
    #[error("no picture came in time")]
    TimedOut,
    /// There is no FFmpeg on this system.
    #[error("{0}")]
    Missing(LoadError),
    #[error("{0}")]
    Failed(String),
}

/// What one opening of a film gives.
pub struct FilmStill {
    pub still: Still,
    /// Of the film, or of the song when the picture is its cover. In the short names of FFmpeg.
    pub codec: &'static str,
    pub times: StillTimes,
}

/// For the benchmark: how long the stages took.
#[derive(Clone, Copy, Debug, Default)]
pub struct StillTimes {
    pub open: Duration,
    pub seek: Duration,
    pub decode: Duration,
    pub scale: Duration,
}

/// Makes a still of a file on a disk. Blocks, and returns soon after `cancel`.
pub fn film_still(file: &Path, edge: u32, cancel: &Cancel) -> Result<FilmStill, FilmError> {
    let kind = MediaKind::from_name(&file.to_string_lossy());
    let extension = file.extension().unwrap_or_default().to_string_lossy();
    // Before the file is touched.
    library()?;
    let source = LocalSource::open(file).map_err(|error| FilmError::Failed(error.to_string()))?;
    film_still_from(&source, &extension, kind, edge, cancel)
}

/// The picture of a film on a disk near a time: the last key frame before it.
pub fn film_still_at(
    file: &Path,
    at: Duration,
    edge: u32,
    cancel: &Cancel,
) -> Result<FilmStill, FilmError> {
    let extension = file.extension().unwrap_or_default().to_string_lossy();
    let library = library()?;
    let source = LocalSource::open(file).map_err(|error| FilmError::Failed(error.to_string()))?;
    let mut job = Job {
        library,
        source: &source,
        name: format!("file.{extension}"),
        kind: MediaKind::Video,
        edge,
        at: Some(at),
        cancel,
        until: Instant::now() + MOST,
        times: StillTimes::default(),
    };
    job.make(true)
}

/// Makes a still of a file on a server or in an archive.
pub fn film_still_from(
    source: &dyn ByteSource,
    extension: &str,
    kind: MediaKind,
    edge: u32,
    cancel: &Cancel,
) -> Result<FilmStill, FilmError> {
    let library = library()?;
    let until = Instant::now() + MOST;
    let mut job = Job {
        library,
        source,
        name: format!("file.{extension}"),
        kind,
        edge,
        at: None,
        cancel,
        until,
        times: StillTimes::default(),
    };
    match job.make(true) {
        Err(FilmError::TimedOut) if Instant::now() < until => job.make(false),
        result => result,
    }
}

fn library() -> Result<&'static Library, FilmError> {
    Library::get().map_err(FilmError::Missing)
}

struct Job<'a> {
    library: &'static Library,
    source: &'a dyn ByteSource,
    name: String,
    kind: MediaKind,
    edge: u32,
    /// Only the picture near this time will do, and no cover.
    at: Option<Duration>,
    cancel: &'a Cancel,
    until: Instant,
    times: StillTimes,
}

impl<'a> Job<'a> {
    fn check(&self) -> Result<(), FilmError> {
        if self.cancel.is_cancelled() {
            Err(FilmError::Cancelled)
        } else if Instant::now() > self.until {
            Err(FilmError::TimedOut)
        } else {
            Ok(())
        }
    }

    /// An error of FFmpeg, unless a read was ended by us.
    fn failed(&self, error: Error, until: Instant) -> FilmError {
        if self.cancel.is_cancelled() {
            FilmError::Cancelled
        } else if Instant::now() > until {
            FilmError::TimedOut
        } else {
            FilmError::Failed(format!("FFmpeg: {error}"))
        }
    }

    /// Without `seeks`, the first key frame has to do.
    fn make(&mut self, seeks: bool) -> Result<FilmStill, FilmError> {
        let start = Instant::now();
        let until = self.until;
        let reads_until = Rc::new(Cell::new(until));
        let mut limit = PROBE;
        let (mut input, streams) = loop {
            let (input, streams) = self.open(limit, &reads_until)?;
            let is_vague = film(&streams).is_some_and(|film| film.size.contains(&0));
            if !is_vague || limit == LONG_PROBE {
                break (input, streams);
            }
            limit = LONG_PROBE;
        };
        let duration = input.duration();
        self.times.open += start.elapsed();

        let film = film(&streams);
        let sound = streams.iter().find(|stream| stream.kind == Kind::Audio);
        let main = film.filter(|_| self.kind != MediaKind::Audio).or(sound);
        let codec = main.or(film).map_or("", |stream| stream.codec);
        let facts = Facts {
            duration: duration.and_then(|length| Duration::try_from_secs_f64(length).ok()),
            film,
            codec,
        };
        let cover = streams.iter().find(|stream| stream.is_picture);
        if let Some(cover) = cover.filter(|_| self.at.is_none()) {
            match self.cover(&input, cover, &facts) {
                Ok(still) => return Ok(still),
                Err(FilmError::Cancelled) => return Err(FilmError::Cancelled),
                Err(error) if film.is_none() => return Err(error),
                Err(error) => tracing::debug!(%error, "a film has a damaged cover"),
            }
        }
        // The video of a song is a picture that nobody has marked as its cover, or none at all.
        let film = film.ok_or(FilmError::NoPicture)?;
        input.keep_only(film.index);
        let mut decoder =
            Decoder::open(&input, film, self.edge).map_err(|error| self.failed(error, until))?;
        let mut packet = Packet::new(self.library).map_err(|error| self.failed(error, until))?;

        let mut best: Option<(usize, PixelBuf, Frame)> = None;
        let mut last_key = None;
        let near = self.at.zip(duration);
        let near = near.map(|(at, length)| [at.as_secs_f64() / length.max(0.001)]);
        let places: &[f64] = if let Some(near) = &near {
            near
        } else if seeks && duration.is_some() {
            &[tune::VIDEO_FRAME_AT.get() / 100.0, PLACES[0], PLACES[1]]
        } else {
            &[0.0]
        };
        for place in places {
            let start = Instant::now();
            let until = self.until.min(start + SEEK);
            reads_until.set(until);
            let sought = duration
                .filter(|_| seeks)
                .map_or(Ok(()), |length| input.seek(film.index, length * place));
            reads_until.set(self.until);
            if let Err(error) = sought {
                match self.failed(error, until) {
                    // It cannot be searched. Reading goes on where it is.
                    FilmError::Failed(_) => {}
                    error if best.is_none() => return Err(error),
                    _ => break,
                }
            }
            self.times.seek += start.elapsed();
            match self.key_frame(&mut input, &mut decoder, &mut packet, film, &mut last_key) {
                Ok(Some(frame)) => {
                    let pixels = self.scaled(&frame, film)?;
                    let busy = busy_pixels(&pixels);
                    let is_plain = busy * 20 < pixels.bytes().len() / 4;
                    if best.as_ref().is_none_or(|(most, ..)| busy > *most) {
                        best = Some((busy, pixels, frame));
                    }
                    if !is_plain {
                        break;
                    }
                }
                // The film has no other key frame.
                Ok(None) => break,
                Err(FilmError::Cancelled) => return Err(FilmError::Cancelled),
                Err(error) if best.is_none() => return Err(error),
                Err(_) => break,
            }
        }
        let (_, pixels, frame) = best.ok_or(FilmError::NoPicture)?;
        Ok(self.still(pixels, &frame, film.rotation, &facts))
    }

    fn open(
        &self,
        limit: u32,
        until: &Rc<Cell<Instant>>,
    ) -> Result<(Input<'a>, Vec<Stream>), FilmError> {
        self.check()?;
        let reader = Reader {
            source: self.source,
            cancel: self.cancel,
            until: Rc::clone(until),
        };
        let opened = Input::open(self.library, Box::new(reader), &self.name, limit);
        let mut input = opened.map_err(|error| self.failed(error, self.until))?;
        self.check()?;
        let mut streams = input.streams();
        let picture = streams.iter().any(|stream| stream.is_picture);
        let film = film(&streams);
        let is_clear = match film {
            Some(film) => film.codec_id != 0 && !film.size.contains(&0),
            None => picture || self.kind == MediaKind::Audio,
        };
        // It reads and decodes some of every stream, so only where the head does not say enough.
        // A song without a cover gives nothing in any case.
        if !is_clear || (film.is_some() || picture) && input.duration().is_none() {
            if let Err(error) = input.probe() {
                tracing::debug!(%error, "FFmpeg knows little about a file");
            }
            self.check()?;
            streams = input.streams();
        }
        Ok((input, streams))
    }

    fn cover(
        &mut self,
        input: &Input<'_>,
        cover: &Stream,
        facts: &Facts<'_>,
    ) -> Result<FilmStill, FilmError> {
        let start = Instant::now();
        let failed = |error: Error| FilmError::Failed(format!("FFmpeg: {error}"));
        let mut decoder = Decoder::open(input, cover, self.edge).map_err(failed)?;
        let frame = decoder.stored_picture(input).map_err(failed)?;
        let frame = frame.ok_or(FilmError::NoPicture)?;
        self.times.decode += start.elapsed();
        self.check()?;
        let pixels = self.scaled(&frame, cover)?;
        Ok(self.still(pixels, &frame, 0, facts))
    }

    /// The next key frame that gives a picture. `None` when it is the one of the last call.
    fn key_frame(
        &mut self,
        input: &mut Input<'_>,
        decoder: &mut Decoder,
        packet: &mut Packet,
        film: &Stream,
        last: &mut Option<i64>,
    ) -> Result<Option<Frame>, FilmError> {
        let mut problem = FilmError::NoPicture;
        let mut keys = 0;
        for _ in 0..MOST_PACKETS {
            self.check()?;
            let start = Instant::now();
            let read = input.read(packet);
            self.times.seek += start.elapsed();
            match read {
                Ok(()) => {}
                Err(Error::END) => break,
                Err(error) => return Err(self.failed(error, self.until)),
            }
            if packet.stream() != film.index || !packet.is_key() {
                continue;
            }
            if packet.time().is_some() && packet.time() == *last {
                return Ok(None);
            }
            *last = packet.time();
            let start = Instant::now();
            let picture = decoder.picture(input, packet);
            self.times.decode += start.elapsed();
            match picture {
                Ok(Some(frame)) => return Ok(Some(frame)),
                Ok(None) => {}
                Err(error) => problem = self.failed(error, self.until),
            }
            keys += 1;
            if keys == MOST_KEYS {
                break;
            }
        }
        Err(problem)
    }

    fn scaled(&mut self, frame: &Frame, stream: &Stream) -> Result<PixelBuf, FilmError> {
        self.check()?;
        let start = Instant::now();
        let failed = |error: Error| FilmError::Failed(format!("FFmpeg: {error}"));
        // The decoder may have made the picture smaller already.
        let full = if stream.is_picture || stream.size.contains(&0) {
            frame.size()
        } else {
            stream.size
        };
        let size = fitted(displayed(full, frame.pixel_shape()), self.edge);
        let mut pixels = PixelBuf::new(PixelFormat::Rgba8, size, Alpha::Opaque)
            .map_err(|error| FilmError::Failed(error.to_string()))?;
        pixels.color_assumed = false;
        let curve = tone::Curve::from_number(frame.transfer());
        let to = [size.width, size.height];
        let scaled = frame.scaled(to, curve.is_some()).map_err(failed)?;
        let row = size.width as usize * 4;
        let rows = pixels.bytes_mut().chunks_exact_mut(row);
        match curve {
            Some(curve) => {
                let mapper = tone::Mapper::new(curve);
                for (to, from) in rows.zip(scaled.rows()) {
                    mapper.map(from, to);
                }
            }
            None => {
                for (to, from) in rows.zip(scaled.rows()) {
                    to.copy_from_slice(from);
                }
            }
        }
        let (all, _) = pixels.bytes().as_chunks::<4>();
        if all.iter().any(|pixel| pixel[3] < 255) {
            pixels.alpha = Alpha::Straight;
        }
        self.times.scale += start.elapsed();
        Ok(pixels)
    }

    fn still(
        &self,
        pixels: PixelBuf,
        frame: &Frame,
        rotation: u32,
        facts: &Facts<'_>,
    ) -> FilmStill {
        let orientation = match rotation {
            45..135 => Orientation::Rotate90,
            135..225 => Orientation::Rotate180,
            225..315 => Orientation::Rotate270,
            _ => Orientation::Normal,
        };
        let film = facts.film.filter(|film| !film.size.contains(&0));
        let full_size = match film {
            // The turn of the film also counts below a cover, which has none itself.
            Some(film) if rotation == 0 && matches!(film.rotation, 45..135 | 225..315) => {
                let size = displayed(film.size, 1.0);
                Size::new(size.height, size.width)
            }
            Some(film) if self.kind != MediaKind::Audio => {
                orientation.apply(displayed(film.size, frame.pixel_shape()))
            }
            _ => orientation.apply(displayed(frame.size(), frame.pixel_shape())),
        };
        FilmStill {
            still: Still {
                pixels,
                orientation,
                full_size,
                duration: facts.duration,
            },
            codec: facts.codec,
            times: self.times,
        }
    }
}

struct Facts<'a> {
    duration: Option<Duration>,
    film: Option<&'a Stream>,
    codec: &'static str,
}

/// The largest video that is no cover.
fn film(streams: &[Stream]) -> Option<&Stream> {
    let films = streams
        .iter()
        .filter(|stream| stream.kind == Kind::Video && !stream.is_picture);
    // The first among equals.
    films.rev().max_by_key(|stream| {
        let [width, height] = stream.size.map(u64::from);
        width * height
    })
}

/// Size on screen, where pixels are square. Like mpv, it makes a side longer and none shorter.
fn displayed([width, height]: [u32; 2], pixel_shape: f64) -> Size {
    // Damaged files have wild numbers.
    let shape = pixel_shape.clamp(0.1, 10.0);
    if shape >= 1.0 {
        Size::new((f64::from(width) * shape).round() as u32, height)
    } else {
        Size::new(width, (f64::from(height) / shape).round() as u32)
    }
}

/// How many pixels are not close to the average colour.
fn busy_pixels(pixels: &PixelBuf) -> usize {
    let (all, _) = pixels.bytes().as_chunks::<4>();
    let mut sums = [0u64; 3];
    for pixel in all {
        for (sum, value) in sums.iter_mut().zip(pixel) {
            *sum += u64::from(*value);
        }
    }
    let average = sums.map(|sum| (sum / all.len().max(1) as u64) as i32);
    let is_other = |pixel: &&[u8; 4]| {
        let mut channels = average.iter().zip(pixel.iter());
        channels.any(|(average, value)| (i32::from(*value) - average).abs() > NEAR)
    };
    all.iter().filter(is_other).count()
}

/// Ends reads when nobody waits any more, or when they take too long.
struct Reader<'a> {
    source: &'a dyn ByteSource,
    cancel: &'a Cancel,
    until: Rc<Cell<Instant>>,
}

impl Source for Reader<'_> {
    fn size(&mut self) -> Option<u64> {
        self.source.len()
    }

    fn read(&mut self, offset: u64, buf: &mut [u8]) -> Option<usize> {
        if self.cancel.is_cancelled() || Instant::now() > self.until.get() {
            return None;
        }
        match self.source.read_at(offset, buf, self.cancel) {
            Ok(count) => Some(count),
            Err(error) => {
                tracing::debug!(%error, "a film cannot be read");
                None
            }
        }
    }
}

/// A file that is read in pieces and never as a whole.
struct LocalSource {
    file: File,
    len: u64,
    version: Version,
}

impl LocalSource {
    fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        let version = Version::default();
        Ok(Self { file, len, version })
    }
}

impl ByteSource for LocalSource {
    fn len(&self) -> Option<u64> {
        Some(self.len)
    }

    fn version(&self) -> &Version {
        &self.version
    }

    fn read_at(&self, offset: u64, buf: &mut [u8], _: &Cancel) -> Result<usize, VfsError> {
        loop {
            #[cfg(unix)]
            let read = std::os::unix::fs::FileExt::read_at(&self.file, buf, offset);
            #[cfg(windows)]
            let read = std::os::windows::fs::FileExt::seek_read(&self.file, buf, offset);
            match read {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                result => return Ok(result?),
            }
        }
    }
}
