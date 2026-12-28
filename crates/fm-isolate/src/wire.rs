//! What goes through the pipe, and the way of pictures through the shared memory.

use std::io::{self, Read, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fm_core::{
    AllocError, Alpha, AnimInfo, Codec, ColorInfo, DecodeError, DecodeReq, Decoded, FormatId,
    Frame, GainMap, GainMapParams, ImageInfo, Limits, Orientation, PixelBuf, PixelFormat, Quality,
    Rect, Size, Target, Version, VfsErrorKind,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::section::{Area, OUTPUT, Section};

/// Rises with each change of the messages.
const PROTOCOL: u64 = 1;
/// Colour profiles are the only long part of a message.
const MOST: usize = 32 << 20;
/// Of a file, for the end of its name and for logs.
const LONGEST_NAME: usize = 1024;

#[derive(Debug, Deserialize, Serialize)]
pub struct Request {
    pub call: u32,
    pub limits: WireLimits,
    pub ask: Ask,
}

#[derive(Debug, Deserialize, Serialize)]
pub enum Ask {
    /// The first one.
    Hello {
        version: u64,
        /// Handle in the worker, on Windows.
        section: u64,
        libmpv: String,
        /// It makes thumbnails, so it comes after everything that the user waits for.
        is_thumb: bool,
    },
    Open(WireFile),
    TurnTo(u32),
    Preview(u32),
    Decode {
        page: u32,
        target: WireTarget,
    },
    Frames,
    NextFrame,
    Rewind,
    Film(WireFile, FilmAsk),
    /// Forgets the open file.
    Close,
}

/// Which picture of a film is wanted.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct FilmAsk {
    pub extension: String,
    /// A song, for its cover.
    pub is_song: bool,
    pub edge: u32,
    /// In percent of the length.
    pub place: f64,
}

#[derive(Debug, Deserialize, Serialize)]
pub enum Reply {
    /// With what the system keeps the worker from.
    Ready { version: u64, limits: String },
    /// Bytes of the file, which are followed by [`Given`].
    Need { offset: u64, len: u32 },
    Done {
        /// Microseconds, without the waits for the file.
        busy: u64,
        answer: Result<Box<Answer>, WireError>,
    },
}

/// Bytes at the start of the input.
#[derive(Debug, Deserialize, Serialize)]
pub enum Given {
    Bytes(u32),
    Cancelled,
    Failed,
}

#[derive(Debug, Deserialize, Serialize)]
pub enum Answer {
    Nothing,
    Opened { decoder: String, info: WireInfo },
    Info(WireInfo),
    Picture(Option<WirePicture>),
    Frames(Option<WireAnim>),
    Frame(Option<WireFrame>),
    Film(WireFilm),
}

#[derive(Debug, Deserialize, Serialize)]
pub struct WireFile {
    pub name: Option<String>,
    pub len: Option<u64>,
    pub size: Option<u64>,
    pub mtime_ns: Option<i64>,
    pub etag: Option<String>,
    pub is_local: bool,
    /// All of it is in the input.
    pub is_whole: bool,
}

impl WireFile {
    pub fn version(&self) -> Version {
        Version {
            size: self.size,
            mtime_ns: self.mtime_ns,
            etag: self.etag.as_deref().map(Into::into),
        }
    }
}

/// The end of a text, since that is where the extension is.
pub fn short(name: &str) -> String {
    let mut start = name.len().saturating_sub(LONGEST_NAME);
    while !name.is_char_boundary(start) {
        start += 1;
    }
    name[start..].to_owned()
}

#[derive(Debug, Deserialize, Serialize)]
pub struct WireLimits {
    max_side: u32,
    max_output_bytes: u64,
    max_input_bytes: u64,
    max_frames: u32,
    left: Duration,
    thumbnail: bool,
}

impl WireLimits {
    pub fn new(limits: &Limits) -> Self {
        Self {
            max_side: limits.max_side,
            max_output_bytes: limits.max_output_bytes.min(OUTPUT as u64),
            max_input_bytes: limits.max_input_bytes,
            max_frames: limits.max_frames,
            left: limits.deadline.saturating_duration_since(Instant::now()),
            thumbnail: limits.thumbnail,
        }
    }

    pub fn limits(&self) -> Limits {
        Limits {
            max_side: self.max_side,
            max_output_bytes: self.max_output_bytes,
            max_input_bytes: self.max_input_bytes,
            max_frames: self.max_frames,
            deadline: Instant::now() + self.left,
            thumbnail: self.thumbnail,
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub enum WireTarget {
    Fit(u32, u32),
    Full,
    Region([u32; 4], u8),
}

impl WireTarget {
    pub fn new(target: Target) -> Self {
        match target {
            Target::Fit { width, height } => Self::Fit(width, height),
            Target::Full => Self::Full,
            Target::Region { rect, level } => {
                Self::Region([rect.x, rect.y, rect.width, rect.height], level)
            }
        }
    }

    pub fn request(&self, page: u32) -> DecodeReq {
        let target = match *self {
            Self::Fit(width, height) => Target::Fit { width, height },
            Self::Full => Target::Full,
            Self::Region([x, y, width, height], level) => Target::Region {
                rect: Rect {
                    x,
                    y,
                    width,
                    height,
                },
                level,
            },
        };
        DecodeReq { page, target }
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub enum WireColor {
    Srgb,
    DisplayP3,
    Icc(Vec<u8>),
    Cicp(u8, u8, u8, bool),
}

impl WireColor {
    fn new(color: &ColorInfo) -> Self {
        match color {
            ColorInfo::Srgb => Self::Srgb,
            ColorInfo::DisplayP3 => Self::DisplayP3,
            ColorInfo::Icc { profile, .. } => Self::Icc(profile.to_vec()),
            ColorInfo::Cicp {
                primaries,
                transfer,
                matrix,
                full_range,
            } => Self::Cicp(*primaries, *transfer, *matrix, *full_range),
        }
    }

    fn color(self) -> ColorInfo {
        match self {
            Self::Srgb => ColorInfo::Srgb,
            Self::DisplayP3 => ColorInfo::DisplayP3,
            Self::Icc(profile) => ColorInfo::icc(profile),
            Self::Cicp(primaries, transfer, matrix, full_range) => ColorInfo::Cicp {
                primaries,
                transfer,
                matrix,
                full_range,
            },
        }
    }
}

const fn alpha(is_straight: bool) -> Alpha {
    if is_straight {
        Alpha::Straight
    } else {
        Alpha::Opaque
    }
}

fn format_number(format: FormatId) -> u16 {
    let place = FormatId::ALL.iter().position(|known| *known == format);
    place.map_or(u16::MAX, |place| place as u16)
}

fn format_of(number: u16) -> FormatId {
    let format = FormatId::ALL.get(usize::from(number));
    format.copied().unwrap_or(FormatId::Unknown)
}

#[derive(Debug, Deserialize, Serialize)]
pub struct WireInfo {
    format: u16,
    size: [u32; 2],
    orientation: u8,
    bits: u8,
    has_alpha: bool,
    color: WireColor,
    color_assumed: bool,
    pages: u32,
    frames: Option<u32>,
    has_gain_map: bool,
}

impl WireInfo {
    pub fn new(info: &ImageInfo) -> Self {
        Self {
            format: format_number(info.format),
            size: [info.size.width, info.size.height],
            orientation: info.orientation.exif(),
            bits: info.bits_per_channel,
            has_alpha: info.alpha == Alpha::Straight,
            color: WireColor::new(&info.color),
            color_assumed: info.color_assumed,
            pages: info.pages,
            frames: info.frames,
            has_gain_map: info.has_gain_map,
        }
    }

    pub fn info(self) -> Result<ImageInfo, Garbled> {
        let size = Size::new(self.size[0], self.size[1]);
        if size.is_empty() {
            return Err(Garbled);
        }
        Ok(ImageInfo {
            format: format_of(self.format),
            size,
            orientation: Orientation::from_exif(self.orientation.into()),
            bits_per_channel: self.bits,
            alpha: alpha(self.has_alpha),
            color: self.color.color(),
            color_assumed: self.color_assumed,
            pages: self.pages,
            frames: self.frames,
            has_gain_map: self.has_gain_map,
        })
    }
}

/// The other side does not keep to the rules.
#[derive(Debug)]
pub struct Garbled;

impl From<Garbled> for DecodeError {
    fn from(_: Garbled) -> Self {
        Self::Crashed
    }
}

const PIXEL_FORMATS: [PixelFormat; 13] = [
    PixelFormat::Rgba8,
    PixelFormat::Rgb10A2,
    PixelFormat::Rgba16,
    PixelFormat::Rgba16F,
    PixelFormat::Gray8,
    PixelFormat::Gray16,
    PixelFormat::GrayF32,
    PixelFormat::Bc1,
    PixelFormat::Bc3,
    PixelFormat::Bc4,
    PixelFormat::Bc5,
    PixelFormat::Bc6h,
    PixelFormat::Bc7,
];

/// Pixels in the output, without padding between their rows.
#[derive(Debug, Deserialize, Serialize)]
pub struct WirePixels {
    format: u8,
    size: [u32; 2],
    has_alpha: bool,
    color: WireColor,
    color_assumed: bool,
    at: u64,
}

/// Puts pixels into the shared memory, one behind the other.
pub struct Writer<'a> {
    section: &'a Section,
    at: u64,
}

impl<'a> Writer<'a> {
    pub fn new(section: &'a Section) -> Self {
        Self { section, at: 0 }
    }

    fn pixels(&mut self, pixels: &PixelBuf) -> Result<WirePixels, DecodeError> {
        let format = PIXEL_FORMATS.iter().position(|f| *f == pixels.format);
        let format = format.ok_or_else(|| DecodeError::damaged("unknown pixels"))?;
        let bytes = pixels.format.bytes(pixels.size());
        let at = self.at;
        let end = at.saturating_add(bytes);
        let too_large = DecodeError::TooLarge {
            needed: end,
            allowed: OUTPUT as u64,
        };
        if end > OUTPUT as u64 {
            return Err(too_large);
        }
        let row = pixels.format.row_bytes(pixels.width);
        let written = if u64::from(pixels.stride) == row {
            let all = pixels.bytes().get(..bytes as usize);
            all.and_then(|all| self.section.write(Area::Output, at, all))
        } else {
            (0..pixels.format.rows(pixels.height)).try_for_each(|y| {
                let place = at + u64::from(y) * row;
                self.section.write(Area::Output, place, pixels.row(y))
            })
        };
        written.ok_or(too_large)?;
        self.at = end.next_multiple_of(64);
        Ok(WirePixels {
            format: format as u8,
            size: [pixels.width, pixels.height],
            has_alpha: pixels.alpha == Alpha::Straight,
            color: WireColor::new(&pixels.color),
            color_assumed: pixels.color_assumed,
            at,
        })
    }

    pub fn picture(&mut self, picture: &Decoded) -> Result<WirePicture, DecodeError> {
        let mut gain_map = None;
        if let Some(map) = &picture.gain_map {
            let p = &map.params;
            let ranges = [
                p.gain_min,
                p.gain_max,
                p.gamma,
                p.offset_sdr,
                p.offset_hdr,
                [p.headroom_min, p.headroom_max, 0.0],
            ];
            gain_map = Some((self.pixels(&map.pixels)?, ranges));
        }
        Ok(WirePicture {
            base: self.pixels(&picture.base)?,
            gain_map,
            second_eye: { picture.second_eye.as_ref() }
                .map(|pixels| self.pixels(pixels))
                .transpose()?,
            orientation: picture.orientation.exif(),
            full_size: [picture.full_size.width, picture.full_size.height],
            quality: picture.quality as u8,
        })
    }

    pub fn frame(&mut self, frame: &Frame) -> Result<WireFrame, DecodeError> {
        Ok(WireFrame {
            index: frame.index,
            start: frame.start,
            delay: frame.delay,
            pixels: self.pixels(&frame.pixels)?,
        })
    }

    pub fn film(&mut self, film: &crate::Film) -> Result<WireFilm, DecodeError> {
        Ok(WireFilm {
            pixels: self.pixels(&film.pixels)?,
            orientation: film.orientation.exif(),
            full_size: [film.full_size.width, film.full_size.height],
            duration: film.duration,
            steps: film.steps,
        })
    }

    pub fn error(&mut self, error: DecodeError) -> WireError {
        match error {
            DecodeError::Unsupported { format, detail } => {
                WireError::Unsupported(format_number(format), detail.into())
            }
            DecodeError::NeedsCodec(_) => WireError::NeedsCodec,
            DecodeError::Damaged { detail, partial } => {
                let partial = partial.and_then(|picture| self.picture(&picture).ok());
                WireError::Damaged(detail.into(), partial.map(Box::new))
            }
            DecodeError::NoPicture => WireError::NoPicture,
            DecodeError::NeedsPassword => WireError::NeedsPassword,
            DecodeError::TooLarge { needed, allowed } => WireError::TooLarge(needed, allowed),
            DecodeError::TooWide { side, allowed } => WireError::TooWide(side, allowed),
            DecodeError::OutOfMemory(error) => WireError::OutOfMemory(error.bytes),
            DecodeError::Source(_) => WireError::Source,
            DecodeError::Crashed => WireError::Crashed,
            DecodeError::TimedOut => WireError::TimedOut,
            DecodeError::Cancelled => WireError::Cancelled,
            error => WireError::Damaged(error.to_string(), None),
        }
    }
}

impl WirePixels {
    fn end(&self) -> u64 {
        let format = PIXEL_FORMATS.get(usize::from(self.format));
        let bytes = format.map_or(0, |f| f.bytes(Size::new(self.size[0], self.size[1])));
        self.at.saturating_add(bytes)
    }

    fn pixels(self, from: &Section) -> Result<PixelBuf, DecodeError> {
        let format = PIXEL_FORMATS.get(usize::from(self.format)).copied();
        let format = format.ok_or(Garbled)?;
        let size = Size::new(self.size[0], self.size[1]);
        if size.is_empty() || self.end() > OUTPUT as u64 {
            return Err(Garbled.into());
        }
        let mut pixels = PixelBuf::new(format, size, alpha(self.has_alpha))?;
        pixels.color = self.color.color();
        pixels.color_assumed = self.color_assumed;
        let copied = from.read(Area::Output, self.at, pixels.bytes_mut());
        copied.ok_or(Garbled)?;
        Ok(pixels)
    }
}

type Ranges = [[f32; 3]; 6];

#[derive(Debug, Deserialize, Serialize)]
pub struct WirePicture {
    base: WirePixels,
    gain_map: Option<(WirePixels, Ranges)>,
    second_eye: Option<WirePixels>,
    orientation: u8,
    full_size: [u32; 2],
    quality: u8,
}

impl WirePicture {
    /// How far the output is used.
    #[cfg(target_os = "linux")]
    pub fn end(&self) -> u64 {
        self.base.end()
    }

    pub fn picture(self, from: &Section) -> Result<Decoded, DecodeError> {
        let mut gain_map = None;
        if let Some((pixels, ranges)) = self.gain_map {
            let [gain_min, gain_max, gamma, offset_sdr, offset_hdr, headroom] = ranges;
            gain_map = Some(GainMap {
                pixels: Arc::new(pixels.pixels(from)?),
                params: GainMapParams {
                    gain_min,
                    gain_max,
                    gamma,
                    offset_sdr,
                    offset_hdr,
                    headroom_min: headroom[0],
                    headroom_max: headroom[1],
                },
            });
        }
        let second_eye = self.second_eye.map(|pixels| pixels.pixels(from));
        Ok(Decoded {
            base: Arc::new(self.base.pixels(from)?),
            gain_map,
            second_eye: second_eye.transpose()?.map(Arc::new),
            orientation: Orientation::from_exif(self.orientation.into()),
            full_size: full_size(self.full_size)?,
            quality: match self.quality {
                0 => Quality::Thumb,
                1 => Quality::Preview,
                2 => Quality::Fit,
                _ => Quality::Full,
            },
        })
    }
}

fn full_size([width, height]: [u32; 2]) -> Result<Size, Garbled> {
    let size = Size::new(width, height);
    if size.is_empty() {
        Err(Garbled)
    } else {
        Ok(size)
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct WireAnim {
    size: [u32; 2],
    loops: Option<u32>,
    frames: Option<u32>,
}

impl WireAnim {
    pub fn new(info: &AnimInfo) -> Self {
        Self {
            size: [info.size.width, info.size.height],
            loops: info.loops,
            frames: info.frames,
        }
    }

    pub fn info(self) -> Result<AnimInfo, Garbled> {
        Ok(AnimInfo {
            size: full_size(self.size)?,
            loops: self.loops,
            frames: self.frames,
        })
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct WireFrame {
    index: u32,
    start: Duration,
    delay: Duration,
    pixels: WirePixels,
}

impl WireFrame {
    pub fn frame(self, from: &Section) -> Result<Frame, DecodeError> {
        Ok(Frame {
            index: self.index,
            start: self.start,
            delay: self.delay,
            pixels: Arc::new(self.pixels.pixels(from)?),
        })
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct WireFilm {
    pixels: WirePixels,
    orientation: u8,
    full_size: [u32; 2],
    duration: Option<Duration>,
    steps: [Duration; 4],
}

impl WireFilm {
    pub fn film(self, from: &Section) -> Result<crate::Film, DecodeError> {
        Ok(crate::Film {
            pixels: self.pixels.pixels(from)?,
            orientation: Orientation::from_exif(self.orientation.into()),
            full_size: full_size(self.full_size)?,
            duration: self.duration,
            steps: self.steps,
        })
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub enum WireError {
    Unsupported(u16, String),
    NeedsCodec,
    Damaged(String, Option<Box<WirePicture>>),
    NoPicture,
    NeedsPassword,
    TooLarge(u64, u64),
    TooWide(u32, u32),
    OutOfMemory(u64),
    /// The host knows what went wrong with the file.
    Source,
    Crashed,
    TimedOut,
    Cancelled,
}

impl WireError {
    pub fn error(self, from: &Section) -> DecodeError {
        match self {
            Self::Unsupported(format, detail) => {
                DecodeError::unsupported(format_of(format), detail)
            }
            Self::NeedsCodec => DecodeError::NeedsCodec(Codec::Hevc),
            Self::Damaged(detail, partial) => DecodeError::Damaged {
                detail: detail.into(),
                partial: partial.and_then(|p| p.picture(from).ok()).map(Box::new),
            },
            Self::NoPicture => DecodeError::NoPicture,
            Self::NeedsPassword => DecodeError::NeedsPassword,
            Self::TooLarge(needed, allowed) => DecodeError::TooLarge { needed, allowed },
            Self::TooWide(side, allowed) => DecodeError::TooWide { side, allowed },
            Self::OutOfMemory(bytes) => AllocError { bytes }.into(),
            Self::Source => DecodeError::Source(VfsErrorKind::Other.into()),
            Self::Crashed => DecodeError::Crashed,
            Self::TimedOut => DecodeError::TimedOut,
            Self::Cancelled => DecodeError::Cancelled,
        }
    }
}

/// Equal in a host and a worker that understand each other.
pub fn version() -> u64 {
    let text = env!("CARGO_PKG_VERSION").bytes();
    let seed = PROTOCOL << 32 | FormatId::ALL.len() as u64;
    text.fold(seed, |sum, byte| {
        (sum ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

pub fn send(to: &mut dyn Write, message: &impl Serialize) -> io::Result<()> {
    let mut bytes = vec![0; 4];
    bytes = postcard::to_extend(message, bytes).map_err(io::Error::other)?;
    let len = bytes.len() - 4;
    if len > MOST {
        return Err(io::ErrorKind::InvalidData.into());
    }
    bytes[..4].copy_from_slice(&(len as u32).to_le_bytes());
    to.write_all(&bytes)?;
    to.flush()
}

pub fn receive<T: DeserializeOwned>(from: &mut dyn Read) -> io::Result<T> {
    let mut len = [0; 4];
    from.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if len > MOST {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; len];
    from.read_exact(&mut bytes)?;
    postcard::from_bytes(&bytes).map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn there<T: Serialize + DeserializeOwned>(message: &T) -> T {
        let mut pipe = Vec::new();
        send(&mut pipe, message).unwrap();
        receive(&mut &*pipe).unwrap()
    }

    #[test]
    fn a_picture_survives_the_trip() {
        let section = Section::create().unwrap();
        let mut base =
            PixelBuf::new(PixelFormat::Rgba16, Size::new(3, 2), Alpha::Straight).unwrap();
        for (number, byte) in base.bytes_mut().iter_mut().enumerate() {
            *byte = number as u8;
        }
        base.color = ColorInfo::icc(vec![1, 2, 3]);
        let mut map = PixelBuf::new(PixelFormat::Gray8, Size::new(5, 1), Alpha::Opaque).unwrap();
        map.bytes_mut().copy_from_slice(b"abcde");
        let picture = Decoded {
            base: Arc::new(base),
            gain_map: Some(GainMap {
                pixels: Arc::new(map),
                params: GainMapParams {
                    gain_min: [0.5; 3],
                    gain_max: [1.0, 2.0, 3.0],
                    gamma: [1.0; 3],
                    offset_sdr: [0.0; 3],
                    offset_hdr: [0.1; 3],
                    headroom_min: 0.0,
                    headroom_max: 2.5,
                },
            }),
            second_eye: None,
            orientation: Orientation::Rotate90,
            full_size: Size::new(20, 30),
            quality: Quality::Preview,
        };
        let sent = there(&Writer::new(&section).picture(&picture).unwrap());
        let back = sent.picture(&section).unwrap();
        assert_eq!(back.base.bytes(), picture.base.bytes());
        assert_eq!(back.base.color, picture.base.color);
        assert_eq!(back.base.alpha, Alpha::Straight);
        let [old, new] = [&picture, &back].map(|p| p.gain_map.clone().unwrap());
        assert_eq!(old.pixels.bytes(), new.pixels.bytes());
        assert_eq!(old.params, new.params);
        assert_eq!(back.orientation, picture.orientation);
        assert_eq!(back.full_size, picture.full_size);
        assert_eq!(back.quality, picture.quality);
    }

    #[test]
    fn numbers_of_a_worker_are_checked() {
        let section = Section::create().unwrap();
        let pixels = |format, size, at| WirePixels {
            format,
            size,
            has_alpha: false,
            color: WireColor::Srgb,
            color_assumed: false,
            at,
        };
        assert!(pixels(0, [2, 2], 0).pixels(&section).is_ok());
        for wrong in [
            pixels(200, [2, 2], 0),
            pixels(0, [0, 2], 0),
            pixels(0, [2, 2], OUTPUT as u64 - 15),
            pixels(0, [2, 2], u64::MAX),
            pixels(2, [u32::MAX, u32::MAX], 0),
        ] {
            let result = wrong.pixels(&section);
            assert!(matches!(result, Err(DecodeError::Crashed)));
        }
        // A length that nobody would send.
        assert!(receive::<Reply>(&mut &[255; 8][..]).is_err());
        assert!(receive::<Reply>(&mut &[1, 0, 0, 0, 99][..]).is_err());
    }

    #[test]
    fn all_formats_have_a_number() {
        for format in FormatId::ALL {
            assert_eq!(format_of(format_number(*format)), *format);
        }
        assert_eq!(format_of(9999), FormatId::Unknown);
    }

    #[test]
    fn long_names_keep_their_end() {
        let name = "\u{e9}".repeat(2000) + ".heic";
        let short = short(&name);
        assert!(short.len() <= LONGEST_NAME && short.ends_with(".heic"));
    }
}
