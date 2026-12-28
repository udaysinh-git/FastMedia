//! Puts a changed picture into its file or into another one. A file is always complete: the new one
//! is written beside the old one and then takes its name.

use std::fs::{self, File, FileTimes};
use std::io::{self, ErrorKind, Write as _};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use std::{process, thread};

use fm_core::{
    ByteSource, Cancel, ColorInfo, DecodeCtx, Limits, MemorySource, Orientation, PixelBuf, Size,
};

use super::crop::{Crop, cut};
use super::encode::{encode_jpeg, encode_png};
use super::jpeg::{self, Coefficients};
use super::pixels::Original;
use super::png;
use super::tags::{Tags, set_xmp_orientation};

const EXIF: &[u8] = b"Exif\0\0";
const XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
/// How long the old file may be in use.
const PATIENCE: Duration = Duration::from_secs(2);
const READ_AT_ONCE: usize = 1 << 20;

/// What the user has done with a picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edit {
    /// In place of the orientation that the file has.
    pub orient: Orientation,
    /// After the turn.
    pub crop: Option<Crop>,
}

#[derive(Clone, Copy, Debug)]
pub struct SaveOptions {
    /// From 1 to 100, for pixels that have to be compressed again.
    pub jpeg_quality: u8,
    /// The first time a file is replaced, the old one stays as `name.jpg.bak`.
    pub backup: bool,
    pub keep_date: bool,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Kind {
    Jpeg,
    Png,
}

impl Kind {
    fn of_data(file: &[u8]) -> Option<Self> {
        if file.starts_with(b"\xFF\xD8\xFF") {
            Some(Self::Jpeg)
        } else if file.starts_with(b"\x89PNG") {
            Some(Self::Png)
        } else {
            None
        }
    }

    fn of_name(file: &Path) -> Option<Self> {
        let extension = file.extension()?.to_str()?.to_ascii_lowercase();
        match &*extension {
            "jpg" | "jpeg" | "jpe" | "jfif" => Some(Self::Jpeg),
            "png" => Some(Self::Png),
            _ => None,
        }
    }
}

impl Original {
    /// Writes the picture to `to`, which can be its own file. The error is `Unsupported` when this
    /// kind of file cannot be written, and then nothing has changed.
    pub fn save(&self, edit: &Edit, to: &Path, options: &SaveOptions) -> io::Result<()> {
        let cancel = Cancel::new();
        let old = self.bytes(&cancel)?;
        let is_own = self.is_file(to);
        let kind = if is_own {
            Kind::of_data(&old)
        } else {
            Kind::of_name(to)
        };
        let kind = kind.ok_or(ErrorKind::Unsupported)?;
        if is_own && self.page() > 0 {
            return Err(ErrorKind::Unsupported.into());
        }
        let new = self.edited(&old, kind, edit, options, &cancel)?;
        // The old file only goes when this one can be read.
        let limits = Limits::for_open();
        let source: std::sync::Arc<dyn ByteSource> = std::sync::Arc::new(MemorySource::new(new));
        fm_decode::open(&source, None, &DecodeCtx::new(&cancel, &limits))
            .map_err(io::Error::other)?;
        let new = source.whole().ok_or(ErrorKind::InvalidData)?;
        let options = SaveOptions {
            // The user has chosen this file in a dialog that asks.
            backup: options.backup && is_own,
            keep_date: options.keep_date && is_own,
            ..*options
        };
        replace(to, &new, &options)
    }

    fn bytes(&self, cancel: &Cancel) -> io::Result<Vec<u8>> {
        let limits = Limits::for_open();
        let source = self.source(limits.max_input_bytes, cancel);
        let source = source.map_err(io::Error::other)?;
        if let Some(bytes) = source.whole() {
            return Ok(bytes.to_vec());
        }
        let mut bytes = Vec::new();
        loop {
            let start = bytes.len();
            bytes.resize(start + READ_AT_ONCE, 0);
            let read = source.read_at(start as u64, &mut bytes[start..], cancel);
            let read = read.map_err(io::Error::other)?;
            bytes.truncate(start + read);
            if read == 0 {
                return Ok(bytes);
            }
        }
    }

    fn edited(
        &self,
        old: &[u8],
        kind: Kind,
        edit: &Edit,
        options: &SaveOptions,
        cancel: &Cancel,
    ) -> io::Result<Vec<u8>> {
        let crop = edit.crop.as_ref();
        match (Kind::of_data(old), kind) {
            (Some(Kind::Jpeg), Kind::Jpeg) if crop.is_none() => return turn_jpeg(old, edit.orient),
            (Some(Kind::Png), Kind::Png) if crop.is_none_or(|crop| crop.angle == 0.0) => {
                return png::edited(old, edit.orient, crop);
            }
            _ => {}
        }
        let pixels = match kind {
            Kind::Jpeg => self.read_with_profile(edit.orient, cancel),
            Kind::Png => self.read(Some(edit.orient), cancel),
        };
        let mut pixels = pixels.map_err(io::Error::other)?;
        if let Some(crop) = crop {
            pixels = cut(&pixels, crop).map_err(io::Error::other)?;
        }
        match kind {
            Kind::Jpeg => {
                let new = encode_jpeg(&pixels, options.jpeg_quality).map_err(io::Error::other)?;
                if Kind::of_data(old) == Some(Kind::Jpeg) {
                    with_notes(&new, old, &pixels)
                } else {
                    Ok(new)
                }
            }
            Kind::Png => {
                let new = encode_png(&pixels).map_err(io::Error::other)?;
                if Kind::of_data(old) == Some(Kind::Png) {
                    png::with_texts(&new, old, pixels.size())
                } else {
                    Ok(new)
                }
            }
        }
    }
}

/// The same picture shown with `orient`. The coefficients move when all blocks are full. Otherwise,
/// and in a file with a second picture that would have to turn too, only the value changes that says
/// how to show it.
fn turn_jpeg(file: &[u8], orient: Orientation) -> io::Result<Vec<u8>> {
    if orient != Orientation::Normal {
        match moved(file, orient) {
            Ok(Some(new)) => return Ok(new),
            Ok(None) => {}
            Err(error) => tracing::debug!(%error, "the pixels of a JPEG file stay as they are"),
        }
    }
    with_orientation(file, orient)
}

fn moved(file: &[u8], orient: Orientation) -> io::Result<Option<Vec<u8>>> {
    let mut picture = Coefficients::read(file)?;
    let has_second = |(code, contents): &(u8, Vec<u8>)| {
        *code == 0xE2 && contents.starts_with(b"MPF\0") || is_gain_map(contents)
    };
    if picture.has_more || picture.segments.iter().any(has_second) || !picture.turn(orient) {
        return Ok(None);
    }
    let size = Size::new(picture.width as u32, picture.height as u32);
    let segments = std::mem::take(&mut picture.segments);
    for (code, mut contents) in segments {
        if code == 0xE0 {
            // A small picture that nobody turns.
            if contents.starts_with(b"JFXX") {
                continue;
            }
            if contents.starts_with(b"JFIF") && contents.len() >= 12 && orient.swaps_axes() {
                contents[8..12].rotate_left(2);
            }
        }
        if let Some(contents) = note(code, contents, size, false) {
            picture.segments.push((code, contents));
        }
    }
    picture.write().map(Some)
}

fn is_gain_map(contents: &[u8]) -> bool {
    contents.starts_with(XMP) && contents.windows(6).any(|part| part == b"hdrgm:")
}

/// A segment for new, upright pixels. `None` when it would be wrong for them.
fn note(code: u8, mut contents: Vec<u8>, size: Size, srgb: bool) -> Option<Vec<u8>> {
    if code != 0xE1 {
        return Some(contents);
    }
    if let Some(block) = contents.strip_prefix(EXIF) {
        let mut tags = Tags::new(block.to_owned())?;
        tags.set_pixels(size, srgb);
        return Some([EXIF, &tags.into_bytes()].concat());
    }
    if contents.starts_with(XMP) {
        set_xmp_orientation(&mut contents, Orientation::Normal);
    }
    Some(contents)
}

/// Its marker, its contents and its place in the file.
type Segment<'a> = (u8, &'a [u8], Range<usize>);

/// Each segment before the pixels.
fn segments(file: &[u8]) -> io::Result<Vec<Segment<'_>>> {
    let mut all = Vec::new();
    let mut at = 2;
    loop {
        let (code, start) = jpeg::marker(file, at)?;
        if matches!(code, 0xDA | 0xD9) {
            return Ok(all);
        }
        let (contents, end) = jpeg::segment(file, start)?;
        all.push((code, contents, start - 2..end));
        at = end;
    }
}

/// Changes the orientation in EXIF, and in XMP when it is there. No other byte is different.
fn with_orientation(file: &[u8], orient: Orientation) -> io::Result<Vec<u8>> {
    let segments = segments(file)?;
    let mut out = file.to_vec();
    for (code, contents, place) in &segments {
        if *code == 0xE1 && contents.starts_with(XMP) {
            set_xmp_orientation(&mut out[place.clone()], orient);
        }
    }
    let own = segments
        .iter()
        .find(|(code, contents, _)| *code == 0xE1 && contents.starts_with(EXIF));
    let tags = own.and_then(|(_, contents, _)| Tags::new(contents[EXIF.len()..].to_owned()));
    let place = match own {
        // A damaged block shows nothing to anybody, so a new one takes its place.
        Some((.., place)) => place.clone(),
        None if orient == Orientation::Normal => return Ok(out),
        // First, or after the header of JFIF.
        None => {
            let first = segments.first().filter(|(code, ..)| *code == 0xE0);
            let at = first.map_or(2, |(.., place)| place.end);
            at..at
        }
    };
    let mut tags = tags.unwrap_or_else(Tags::empty);
    tags.set_orientation(orient);
    let mut segment = Vec::new();
    jpeg::put_segment(&mut segment, 0xE1, &[EXIF, &tags.into_bytes()].concat())?;
    out.splice(place, segment);
    Ok(out)
}

/// What the camera and other programs have written into `old`, for `new` with these pixels.
fn with_notes(new: &[u8], old: &[u8], pixels: &PixelBuf) -> io::Result<Vec<u8>> {
    let (size, is_srgb) = (pixels.size(), pixels.color == ColorInfo::Srgb);
    let mut kept = Vec::new();
    for (code, contents, _) in segments(old)? {
        let stays = match code {
            0xE1 => !is_gain_map(contents),
            // Texts of Photoshop and comments.
            0xED | 0xFE => true,
            _ => false,
        };
        if stays && let Some(contents) = note(code, contents.to_owned(), size, is_srgb) {
            jpeg::put_segment(&mut kept, code, &contents)?;
        }
    }
    let first = segments(new)?;
    let first = first.first().filter(|(code, ..)| *code == 0xE0);
    let at = first.map_or(2, |(.., place)| place.end);
    let mut out = new.to_vec();
    out.splice(at..at, kept);
    Ok(out)
}

/// Goes away when something fails before the end.
struct Temporary(Option<PathBuf>);

impl Drop for Temporary {
    fn drop(&mut self) {
        if let Some(file) = &self.0 {
            let _ = fs::remove_file(file);
        }
    }
}

/// Writes the new file beside `to`, which stays as it is. Also says whether `to` is there.
fn write_beside(to: &Path, new: &[u8], keep_date: bool) -> io::Result<(Temporary, bool)> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let old = match fs::metadata(to) {
        Ok(old) if old.permissions().readonly() => return Err(ErrorKind::PermissionDenied.into()),
        Ok(old) => Some(old),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let number = COUNT.fetch_add(1, Ordering::Relaxed);
    let name = format!(".fastmedia-{}-{number}.tmp", process::id());
    let beside = to.with_file_name(name);
    let temporary = Temporary(Some(beside.clone()));
    let mut file = if old.is_some() {
        // A copy takes the rights along, and what the system keeps with the file.
        fs::copy(to, &beside)?;
        #[cfg(target_os = "linux")]
        crate::beside::copy(to, &beside);
        File::options().write(true).truncate(true).open(&beside)?
    } else {
        File::create_new(&beside)?
    };
    file.write_all(new)?;
    if let Some(old) = &old
        && let Err(error) = file.set_times(times(old, keep_date))
    {
        tracing::warn!(%error, "a saved file has another date");
    }
    file.sync_all()?;
    Ok((temporary, old.is_some()))
}

/// `to` is the old file until the new one is complete on the disk.
fn replace(to: &Path, new: &[u8], options: &SaveOptions) -> io::Result<()> {
    // Of a link the file that it leads to.
    let to = &fs::canonicalize(to).unwrap_or_else(|_| to.to_owned());
    let (mut temporary, has_old) = write_beside(to, new, options.keep_date)?;
    let Some(beside) = temporary.0.clone() else {
        return Ok(());
    };
    let backup = if has_old && options.backup {
        keep_old(to)?
    } else {
        None
    };
    let start = Instant::now();
    loop {
        let Err(error) = fs::rename(&beside, to) else {
            temporary.0 = None;
            return Ok(());
        };
        let may_end = cfg!(windows) && error.kind() != ErrorKind::NotFound;
        if !may_end || start.elapsed() > PATIENCE {
            if let Some(backup) = backup {
                let _ = fs::remove_file(backup);
            }
            return Err(error);
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn times(old: &fs::Metadata, keep_date: bool) -> FileTimes {
    let mut times = FileTimes::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTimesExt as _;
        if let Ok(created) = old.created() {
            times = times.set_created(created);
        }
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::FileTimesExt as _;
        if let Ok(created) = old.created() {
            times = times.set_created(created);
        }
    }
    if keep_date && let Ok(modified) = old.modified() {
        // Programs look at the size and the time to notice another version, this one too.
        times = times.set_modified(modified + Duration::from_millis(10));
    }
    times
}

/// Gives the old file a second name, unless an older version has it. Returns a new one.
fn keep_old(file: &Path) -> io::Result<Option<PathBuf>> {
    let mut name = file.file_name().unwrap_or_default().to_owned();
    name.push(".bak");
    let backup = file.with_file_name(name);
    if fs::symlink_metadata(&backup).is_ok() {
        return Ok(None);
    }
    if fs::hard_link(file, &backup).is_err() {
        // Not every disk can do that.
        fs::copy(file, &backup)?;
    }
    Ok(Some(backup))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use fm_core::{Location, PlaceId, VPath};
    use fm_testkit::corpus_bytes;

    use super::*;
    use crate::job::RealOutside;

    const OPTIONS: SaveOptions = SaveOptions {
        jpeg_quality: 95,
        backup: true,
        keep_date: true,
    };

    fn original(file: &Path) -> Original {
        let location = Location {
            place: PlaceId::LOCAL,
            path: VPath::local(file),
            member: None,
        };
        Original::new(Arc::new(RealOutside(Arc::default())), location, 0)
    }

    fn shown(file: &Path) -> PixelBuf {
        original(file).read(None, &Cancel::new()).unwrap()
    }

    fn names(folder: &Path) -> Vec<String> {
        let entries = fs::read_dir(folder).unwrap();
        let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        let mut names: Vec<_> = names.collect();
        names.sort();
        names
    }

    fn mean_difference(a: &PixelBuf, b: &PixelBuf) -> f64 {
        assert_eq!(a.size(), b.size());
        let sum: u64 = a
            .bytes()
            .iter()
            .zip(b.bytes())
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        sum as f64 / a.bytes().len() as f64
    }

    /// `odd.jpg` keeps its data and gets a value, the others get other coefficients.
    #[test]
    fn a_turned_and_saved_jpeg_has_the_same_pixels() {
        for name in ["a.jpg", "b.jpg", "odd.jpg", "mpf.jpg"] {
            let folder = tempfile::tempdir().unwrap();
            let file = folder.path().join(name);
            let old = corpus_bytes(name);
            fs::write(&file, &old).unwrap();
            let before = fs::metadata(&file).unwrap().modified().unwrap();
            let wanted = original(&file)
                .read(Some(Orientation::Rotate270), &Cancel::new())
                .unwrap();
            let edit = Edit {
                orient: Orientation::Rotate270,
                crop: None,
            };
            original(&file).save(&edit, &file, &OPTIONS).unwrap();
            let difference = mean_difference(&shown(&file), &wanted);
            assert!(difference < 1.0, "{name}: {difference}");
            let backup = format!("{name}.bak");
            assert_eq!(fs::read(folder.path().join(&backup)).unwrap(), old);
            assert_eq!(names(folder.path()), [name, &*backup]);
            let after = fs::metadata(&file).unwrap().modified().unwrap();
            assert!(after.duration_since(before).unwrap() < Duration::from_secs(1));

            if name == "odd.jpg" {
                // Back again, and only the value is different.
                let edit = Edit {
                    orient: Orientation::Normal,
                    crop: None,
                };
                original(&file).save(&edit, &file, &OPTIONS).unwrap();
                assert_eq!(
                    shown(&file).bytes(),
                    shown(&folder.path().join(&backup)).bytes()
                );
            }
        }
    }

    #[test]
    fn a_save_that_fails_leaves_the_old_file() {
        let folder = tempfile::tempdir().unwrap();
        // A picture that cannot be written in its own format, and one that is cut off.
        let mut cut = corpus_bytes("a.jpg");
        cut.truncate(300);
        for (name, old) in [("a.webp", b"RIFF1234WEBPVP8 ".to_vec()), ("cut.jpg", cut)] {
            let file = folder.path().join(name);
            fs::write(&file, &old).unwrap();
            let edit = Edit {
                orient: Orientation::Rotate90,
                crop: None,
            };
            assert!(original(&file).save(&edit, &file, &OPTIONS).is_err());
            assert_eq!(fs::read(&file).unwrap(), old);
        }
        assert_eq!(names(folder.path()), ["a.webp", "cut.jpg"]);
    }

    #[test]
    fn a_crash_during_a_save_leaves_the_old_file() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a.jpg");
        let old = corpus_bytes("a.jpg");
        fs::write(&file, &old).unwrap();
        // The program ends when the new file is written and has not taken the name yet.
        let (temporary, _) = write_beside(&file, b"new", false).unwrap();
        std::mem::forget(temporary);
        assert_eq!(fs::read(&file).unwrap(), old);
        let edit = Edit {
            orient: Orientation::Rotate90,
            crop: None,
        };
        original(&file).save(&edit, &file, &OPTIONS).unwrap();
        assert_eq!(shown(&file).size(), Size::new(480, 640));
    }

    #[test]
    fn a_crop_is_saved_as_jpeg_and_as_png() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("b.jpg");
        fs::write(&file, corpus_bytes("b.jpg")).unwrap();
        let upright = shown(&file);
        let crop = Crop {
            left: -100.0,
            top: -50.0,
            width: 160.0,
            height: 120.0,
            angle: 0.0,
        };
        let edit = Edit {
            // The one that the file has.
            orient: Orientation::Rotate90,
            crop: Some(crop),
        };
        let wanted = cut(&upright, &crop).unwrap();
        for name in ["part.png", "part.jpg"] {
            let part = folder.path().join(name);
            original(&file).save(&edit, &part, &OPTIONS).unwrap();
            let difference = mean_difference(&shown(&part), &wanted);
            assert!(difference < 3.0, "{name}: {difference}");
        }
        assert_eq!(names(folder.path()), ["b.jpg", "part.jpg", "part.png"]);
        original(&file).save(&edit, &file, &OPTIONS).unwrap();
        assert_eq!(shown(&file).size(), Size::new(160, 120));
    }

    #[test]
    fn a_crop_keeps_the_colour_profile() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("icc.jpg");
        fs::write(&file, corpus_bytes("icc.jpg")).unwrap();
        let read = || {
            let own = original(&file);
            own.read_with_profile(Orientation::Normal, &Cancel::new())
                .unwrap()
        };
        let old = read();
        assert!(matches!(old.color, ColorInfo::Icc { .. }));
        let mut crop = Crop::all(old.size());
        crop.width = (crop.width / 2.0).floor();
        let edit = Edit {
            orient: Orientation::Normal,
            crop: Some(crop),
        };
        original(&file).save(&edit, &file, &OPTIONS).unwrap();
        let new = read();
        assert!(new.color == old.color, "another profile");
        assert!(mean_difference(&new, &cut(&old, &crop).unwrap()) < 3.0);
    }
}
