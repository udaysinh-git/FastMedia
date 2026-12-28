//! The thumbnail of a folder: its cover, or the first pictures and films in it, in a plain frame
//! with the tab of a folder.

use std::sync::{Arc, LazyLock};
use std::time::UNIX_EPOCH;
use std::{fs, path};

use fm_cache::Tier;
use fm_config::FolderThumbs;
use fm_core::{
    Alpha, Cancel, DecodeCtx, DecodeError, EntryFlags, Limits, Location, MediaKind, PixelBuf,
    PixelFormat, PlaceId, Size, Version,
};
use fm_decode::resize;
use fm_vfs::Peeked;

use super::job::{Maker, Picture, ThumbJob};
use super::net_lane::{Answers, ServerJob};
use crate::MediaThumbs;
use crate::job::Bench;

/// Names of a picture that stands for its folder, without the extension. The first one wins.
const COVERS: [&str; 4] = ["cover", "folder", "poster", "front"];
/// Entries that are looked at. A larger folder is not read to its end. Windows reads 20,000 in
/// about 20 ms, and the cover can be anywhere among them.
const LOOK_AT: usize = 20_000;
const LOOK_AT_REMOTE: usize = 256;
/// Pictures in one tile.
const MOST: usize = 4;
/// Files that are tried when some of them are damaged.
const TRIES: usize = 8;

/// Of the frame. In the middle between the canvas of the dark and of the light theme.
const FRAME: [u8; 4] = [0x6e, 0x6e, 0x6e, 0xff];

/// Is another one in each run.
static SESSION: LazyLock<u128> = LazyLock::new(|| {
    let since = UNIX_EPOCH.elapsed();
    since.map_or(0, |since| since.as_nanos())
});

/// What the user has chosen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Folders {
    pub mode: FolderThumbs,
    /// Also for servers.
    pub remote: bool,
}

impl Default for Folders {
    fn default() -> Self {
        Self {
            mode: FolderThumbs::Off,
            remote: false,
        }
    }
}

#[derive(Clone)]
pub(crate) struct FolderJob {
    mode: FolderThumbs,
    media: Option<Arc<dyn MediaThumbs>>,
    /// The place is a server that makes thumbnails of the files.
    pub server: Option<Arc<Answers>>,
    /// See `Thumbs::changed`.
    pub changed: Option<u64>,
}

impl Folders {
    pub fn are_on(self) -> bool {
        self.mode != FolderThumbs::Off
    }

    pub fn job(
        self,
        location: &Location,
        media: Option<&Arc<dyn MediaThumbs>>,
    ) -> Option<FolderJob> {
        let is_local = location.place == PlaceId::LOCAL;
        let is_on = self.mode != FolderThumbs::Off && (is_local || self.remote);
        (is_on && location.member.is_none()).then(|| FolderJob {
            mode: self.mode,
            media: media.cloned(),
            server: None,
            changed: None,
        })
    }
}

/// Films are read by a library that wants a path, so they have to be on a local disk.
pub(super) fn media_for(
    media: Option<&Arc<dyn MediaThumbs>>,
    location: &Location,
    kind: MediaKind,
) -> Option<Maker> {
    let media = media.filter(|media| media.takes(kind))?;
    let is_file = location.member.is_none() && location.path.as_local().is_some();
    is_file.then(|| Maker::Media(Arc::clone(media), kind))
}

impl FolderJob {
    /// Names the thumbnail in the store. A new, removed or renamed file changes the date of its
    /// folder. `None` for a server that does not say it.
    pub fn version(&self, job: &ThumbJob) -> Option<Version> {
        let listed = job.version.as_ref().and_then(|version| version.mtime_ns);
        let own = || modified(job.location.path.as_local()?);
        let mut mode = match self.mode {
            FolderThumbs::Cover => "folder cover 1",
            _ => "folder 1",
        }
        .to_owned();
        if let Some(changed) = self.changed {
            // The next run does not find it and makes the tile once more.
            mode = format!("{mode} {} {changed}", *SESSION);
        }
        Some(Version {
            size: Some(0),
            mtime_ns: Some(listed.or_else(own)?),
            etag: Some(mode.into()),
        })
    }

    pub fn make(&self, job: &ThumbJob, tier: Tier, bench: &Bench) -> Result<Picture, DecodeError> {
        let is_local = job.location.place == PlaceId::LOCAL;
        let look_at = if is_local { LOOK_AT } else { LOOK_AT_REMOTE };
        let outside = &bench.outside;
        let entries = outside.peek(&job.location, look_at, &job.cancel)?;
        let absent = EntryFlags::HIDDEN | EntryFlags::SYSTEM | EntryFlags::PLACEHOLDER;
        let seen = || entries.iter().filter(|e| !e.stat.flags.intersects(absent));
        let cover = COVERS
            .iter()
            .find_map(|name| seen().find(|entry| is_cover(entry, name)));
        let mut pictures = Vec::new();
        if let Some(cover) = cover {
            pictures.extend(self.inside(job, cover, tier, bench)?);
        }
        if pictures.is_empty() && self.mode == FolderThumbs::Composed {
            // Each one is a download, unless the server makes small ones itself.
            let most = if is_local || self.server.is_some() {
                MOST
            } else {
                1
            };
            let visual = seen().filter(|entry| match entry.stat.kind {
                MediaKind::Image => true,
                MediaKind::Video => is_local || self.server.is_some(),
                _ => false,
            });
            for entry in visual.take(TRIES) {
                pictures.extend(self.inside(job, entry, Tier::Px320, bench)?);
                if pictures.len() == most {
                    break;
                }
            }
        }
        if pictures.is_empty() && !entries.iter().any(|entry| self.may_show(entry)) {
            return Err(DecodeError::NoPicture);
        }
        let limits = Limits::for_thumbnail();
        let ctx = DecodeCtx::new(&job.cancel, &limits);
        let pixels = tile(&pictures, tier.edge(), &ctx)?
            .ok_or_else(|| DecodeError::damaged("a folder with damaged pictures"))?;
        Ok(Picture {
            full_size: pixels.size(),
            pixels: Arc::new(pixels),
            duration: None,
        })
    }

    /// Also those that cannot be read now. A file that comes from the cloud does not change the
    /// date of its folder.
    fn may_show(&self, entry: &Peeked) -> bool {
        match self.mode {
            FolderThumbs::Cover => COVERS.iter().any(|name| is_cover(entry, name)),
            _ => matches!(entry.stat.kind, MediaKind::Image | MediaKind::Video),
        }
    }

    /// The thumbnail of a file in the folder, which is stored for later too. `None` when it has
    /// none.
    fn inside(
        &self,
        job: &ThumbJob,
        entry: &Peeked,
        tier: Tier,
        bench: &Bench,
    ) -> Result<Option<Arc<PixelBuf>>, DecodeError> {
        let maker = match entry.stat.kind {
            kind if let Some(answers) = &self.server => {
                Some(Maker::Server(ServerJob::new(kind, Some(answers), None)))
            }
            MediaKind::Image => Some(Maker::Decoder),
            kind => media_for(self.media.as_ref(), &entry.location, kind),
        };
        let Some(maker) = maker else {
            return Ok(None);
        };
        let file = ThumbJob {
            location: entry.location.clone(),
            version: Some(Version {
                size: entry.stat.size,
                mtime_ns: entry.stat.mtime_ns,
                etag: None,
            }),
            maker,
            ..job.clone()
        };
        match file.picture(tier, bench) {
            Ok((_, picture)) => Ok(Some(picture.pixels)),
            Err(DecodeError::Cancelled) => Err(DecodeError::Cancelled),
            Err(error) => {
                tracing::debug!(%error, name = entry.name, "left out of the folder");
                Ok(None)
            }
        }
    }
}

fn is_cover(entry: &Peeked, name: &str) -> bool {
    let stem = entry.name.rsplit_once('.').map(|(stem, _)| stem);
    entry.stat.kind == MediaKind::Image && stem.is_some_and(|stem| stem.eq_ignore_ascii_case(name))
}

/// As a listing gives it.
fn modified(folder: &path::Path) -> Option<i64> {
    let time = fs::metadata(folder).ok()?.modified().ok()?;
    i64::try_from(time.duration_since(UNIX_EPOCH).ok()?.as_nanos()).ok()
}

#[derive(Clone, Copy)]
struct Place {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

/// The picture that a server has made of a folder, in the same frame.
pub(super) fn framed(
    picture: &Picture,
    tier: Tier,
    cancel: &Cancel,
) -> Result<Picture, DecodeError> {
    let limits = Limits::for_thumbnail();
    let ctx = DecodeCtx::new(cancel, &limits);
    let one = std::slice::from_ref(&picture.pixels);
    let pixels = tile(one, tier.edge(), &ctx)?
        .ok_or_else(|| DecodeError::damaged("a folder without pictures"))?;
    Ok(Picture {
        full_size: pixels.size(),
        pixels: Arc::new(pixels),
        duration: None,
    })
}

/// The pictures side by side in a frame with a tab. `None` without pictures.
fn tile(
    pictures: &[Arc<PixelBuf>],
    edge: u32,
    ctx: &DecodeCtx,
) -> Result<Option<PixelBuf>, DecodeError> {
    let (tab, line) = (edge / 16, (edge / 80).max(1));
    let first = match pictures {
        [] => return Ok(None),
        [one] => {
            // The shape of the picture, as far as it leaves room for the tab.
            let shape = f64::from(one.width) / f64::from(one.height.max(1));
            let most = edge - tab - 2 * line;
            let wide = f64::from(edge - 2 * line);
            let height = (wide / shape.clamp(0.5, 2.0)).min(f64::from(most));
            let width = (height * shape.clamp(0.5, 2.0)).min(wide);
            [width.round() as u32, height.round() as u32]
        }
        _ => [edge - 2 * line, edge * 3 / 4 - 2 * line],
    };
    let size = Size::new(first[0] + 2 * line, first[1] + 2 * line + tab);
    let mut out = PixelBuf::new(PixelFormat::Rgba8, size, Alpha::Straight)?;
    out.color_assumed = false;
    let tab_width = size.width * 2 / 5;
    for (y, row) in (0..).zip(out.bytes_mut().chunks_exact_mut(size.width as usize * 4)) {
        let filled = if y < tab { tab_width } else { size.width };
        let (pixels, _) = row.as_chunks_mut::<4>();
        pixels[..filled as usize].fill(FRAME);
    }
    let all = Place {
        x: line,
        y: tab + line,
        width: first[0],
        height: first[1],
    };
    for (picture, place) in pictures.iter().zip(places(pictures.len(), all, line)) {
        draw(&mut out, picture, place, ctx)?;
    }
    Ok(Some(out))
}

/// One, two side by side, a large one beside two, or two rows of two.
fn places(count: usize, all: Place, line: u32) -> Vec<Place> {
    let halves = |from: u32, length: u32| {
        let half = (length - line) / 2;
        [(from, half), (from + half + line, length - half - line)]
    };
    let [left, right] = halves(all.x, all.width);
    let rows = halves(all.y, all.height);
    let whole = (all.y, all.height);
    let place = |(x, width): (u32, u32), (y, height): (u32, u32)| Place {
        x,
        y,
        width,
        height,
    };
    match count {
        0 | 1 => vec![all],
        2 => vec![place(left, whole), place(right, whole)],
        3 => vec![
            place(left, whole),
            place(right, rows[0]),
            place(right, rows[1]),
        ],
        _ => vec![
            place(left, rows[0]),
            place(right, rows[0]),
            place(left, rows[1]),
            place(right, rows[1]),
        ],
    }
}

/// Fills `place` with the middle of the picture.
fn draw(
    out: &mut PixelBuf,
    picture: &PixelBuf,
    place: Place,
    ctx: &DecodeCtx,
) -> Result<(), DecodeError> {
    let (width, height) = (u64::from(picture.width), u64::from(picture.height));
    let (to_width, to_height) = (u64::from(place.width), u64::from(place.height));
    let cut = if width * to_height > height * to_width {
        Size::new(
            (height * to_width / to_height).max(1) as u32,
            picture.height,
        )
    } else {
        Size::new(picture.width, (width * to_height / to_width).max(1) as u32)
    };
    let (left, top) = (
        (picture.width - cut.width) / 2,
        (picture.height - cut.height) / 2,
    );
    let mut middle = PixelBuf::new(PixelFormat::Rgba8, cut, picture.alpha)?;
    middle.color_assumed = false;
    let row = cut.width as usize * 4;
    for (y, to) in (top..).zip(middle.bytes_mut().chunks_exact_mut(row)) {
        to.copy_from_slice(&picture.row(y)[left as usize * 4..][..row]);
    }
    let small = resize(&middle, Size::new(place.width, place.height), ctx)?;
    let has_alpha = picture.alpha != Alpha::Opaque;
    let stride = out.stride as usize;
    for y in 0..place.height {
        let start = (place.y + y) as usize * stride + place.x as usize * 4;
        let to = &mut out.bytes_mut()[start..][..place.width as usize * 4];
        let (to, _) = to.as_chunks_mut::<4>();
        for (to, from) in to.iter_mut().zip(small.row(y).as_chunks::<4>().0) {
            let alpha = if has_alpha { u32::from(from[3]) } else { 255 };
            for (to, from) in to.iter_mut().zip(&from[..3]) {
                let mixed = u32::from(*from) * alpha + u32::from(*to) * (255 - alpha);
                *to = ((mixed + 127) / 255) as u8;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use fm_core::Cancel;

    use super::*;

    #[test]
    fn a_tile_has_a_tab_and_a_place_for_each_picture() {
        let (cancel, limits) = (Cancel::new(), Limits::for_open());
        let ctx = DecodeCtx::new(&cancel, &limits);
        let size = Size::new(100, 80);
        let mut white = PixelBuf::new(PixelFormat::Rgba8, size, Alpha::Opaque).unwrap();
        white.bytes_mut().fill(255);
        let white = Arc::new(white);
        assert!(tile(&[], 320, &ctx).unwrap().is_none());
        for count in 1..=4 {
            let tile = tile(&vec![Arc::clone(&white); count], 320, &ctx).unwrap();
            let tile = tile.unwrap();
            assert!(tile.size().long_edge() <= 320, "{count}: {:?}", tile.size());
            let (pixels, _) = tile.bytes().as_chunks::<4>();
            assert_eq!(pixels[0], FRAME, "the tab");
            assert_eq!(pixels[tile.width as usize - 1], [0; 4], "beside the tab");
            let share = pixels.iter().filter(|p| **p == [255; 4]).count() * 100 / pixels.len();
            assert!((80..97).contains(&share), "{count}: {share}%");
        }
    }
}
