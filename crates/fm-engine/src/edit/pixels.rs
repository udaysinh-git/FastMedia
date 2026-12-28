//! The pixels of a picture as other programs take them: upright, in sRGB, with 8 bits.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fm_core::{
    ByteSource, Cancel, ColorInfo, DecodeCtx, DecodeError, DecodeReq, Limits, Location,
    Orientation, PixelBuf, PixelFormat, PlaceId, ReadyFrame, Target,
};
use fm_decode::{frame_to_srgb, open, to_srgb, turned};

use super::crop::cut;
use super::save::Edit;
use crate::job::Outside;

/// Nobody waits in front of an empty window for this, so it can take longer than a picture on its
/// way to the screen.
const PATIENCE: Duration = Duration::from_secs(60);

/// A picture that [`crate::Engine`] can open. Made on the interface thread, read on another one.
pub struct Original {
    outside: Arc<dyn Outside>,
    location: Location,
    page: u32,
}

impl Original {
    pub(crate) fn new(outside: Arc<dyn Outside>, location: Location, page: u32) -> Self {
        Self {
            outside,
            location,
            page,
        }
    }

    pub(super) fn page(&self) -> u32 {
        self.page
    }

    /// Whether this is the picture in a file of this computer.
    pub(super) fn is_file(&self, file: &Path) -> bool {
        let own = self.location.path.as_local();
        self.location.place == PlaceId::LOCAL && self.location.member.is_none() && own == Some(file)
    }

    pub(super) fn source(
        &self,
        most_bytes: u64,
        cancel: &Cancel,
    ) -> Result<Arc<dyn ByteSource>, DecodeError> {
        Ok(self.outside.open(&self.location, most_bytes, cancel)?)
    }

    /// In full size, as `Rgba8` with rows that follow each other without padding. `turn` is in place
    /// of the orientation that the file has.
    pub fn read(
        &self,
        turn: Option<Orientation>,
        cancel: &Cancel,
    ) -> Result<PixelBuf, DecodeError> {
        self.pixels(turn, false, cancel)
    }

    /// The picture as it looks with a change that is not saved.
    pub fn read_edited(&self, edit: &Edit, cancel: &Cancel) -> Result<PixelBuf, DecodeError> {
        let pixels = self.read(Some(edit.orient), cancel)?;
        match &edit.crop {
            Some(crop) => cut(&pixels, crop),
            None => Ok(pixels),
        }
    }

    /// The same as `read`, but a picture with a colour profile keeps its colours and the profile. Sometimes
    /// that is not possible, and then the pixels are in sRGB too.
    pub(super) fn read_with_profile(
        &self,
        turn: Orientation,
        cancel: &Cancel,
    ) -> Result<PixelBuf, DecodeError> {
        self.pixels(Some(turn), true, cancel)
    }

    fn pixels(
        &self,
        turn: Option<Orientation>,
        with_profile: bool,
        cancel: &Cancel,
    ) -> Result<PixelBuf, DecodeError> {
        let limits = Limits {
            deadline: Instant::now() + PATIENCE,
            ..Limits::for_open()
        };
        let ctx = DecodeCtx::new(cancel, &limits);
        let source = self
            .outside
            .open(&self.location, limits.max_input_bytes, cancel)?;
        let name = self.location.path.to_string_lossy();
        let mut opened = open(&source, Some(&name), &ctx)?;
        let request = DecodeReq {
            page: self.page,
            target: Target::Full,
        };
        let picture = match opened.reader.decode(&request, &ctx) {
            Err(DecodeError::Damaged {
                partial: Some(partial),
                ..
            }) => *partial,
            result => result?,
        };
        let turn = turn.unwrap_or(picture.orientation);
        let base = if with_profile && has_profile(&picture.base) {
            match Arc::try_unwrap(picture.base) {
                Ok(own) => {
                    let color = own.color.clone();
                    let mut pixels = turned(own, turn)?;
                    pixels.color = color;
                    return Ok(pixels);
                }
                Err(shared) => shared,
            }
        } else {
            picture.base
        };
        turned(to_srgb(&base, &ctx)?, turn)
    }
}

/// Whether these are bytes that a JPEG file can take together with their profile.
fn has_profile(pixels: &PixelBuf) -> bool {
    let is_rgb = match &pixels.color {
        // The colour space of the data, in the header.
        ColorInfo::Icc { profile, .. } => profile.get(16..20) == Some(b"RGB "),
        _ => false,
    };
    let row = u64::from(pixels.stride);
    is_rgb && pixels.format == PixelFormat::Rgba8 && row == pixels.format.row_bytes(pixels.width)
}

/// The same for the picture of an animation that is on screen.
pub fn frame_pixels(frame: &ReadyFrame, turn: Orientation) -> Result<PixelBuf, DecodeError> {
    turned(frame_to_srgb(frame)?, turn)
}

#[cfg(test)]
mod tests {
    use fm_core::VPath;
    use fm_decode::open;

    use super::*;
    use crate::edit::encode::encode_png;
    use crate::job::RealOutside;

    #[test]
    fn a_picture_for_other_programs_is_upright_and_keeps_its_pixels_as_png() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("b.jpg");
        std::fs::write(&file, fm_testkit::corpus_bytes("b.jpg")).unwrap();
        let location = Location {
            place: PlaceId::LOCAL,
            path: VPath::local(file),
            member: None,
        };
        let original = Original::new(Arc::new(RealOutside(Arc::default())), location, 0);
        let cancel = Cancel::new();
        let pixels = original.read(None, &cancel).unwrap();
        assert_eq!((pixels.width, pixels.height), (480, 640));
        let mut crop = crate::Crop::all(pixels.size());
        crop.width = 100.0;
        let edit = Edit {
            orient: Orientation::Rotate90,
            crop: Some(crop),
        };
        let part = original.read_edited(&edit, &cancel).unwrap();
        assert_eq!((part.width, part.height), (100, 640));

        let png = encode_png(&pixels).unwrap();
        let limits = Limits::for_open();
        let ctx = DecodeCtx::new(&cancel, &limits);
        let source: Arc<dyn fm_core::ByteSource> = Arc::new(fm_core::MemorySource::new(png));
        let mut opened = open(&source, None, &ctx).unwrap();
        let back = opened.reader.decode(&DecodeReq::FULL, &ctx).unwrap();
        assert_eq!(back.base.size(), pixels.size());
        assert_eq!(to_srgb(&back.base, &ctx).unwrap().bytes(), pixels.bytes());
    }
}
