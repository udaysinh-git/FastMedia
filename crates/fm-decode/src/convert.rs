use fm_color::{ColorSource, Converter, Layout, Output};
use fm_core::tune;
use fm_core::{
    Alpha, Cancel, ColorInfo, DecodeError, FormatId, PixelBuf, PixelFormat, PixelStorage,
    TextureAlpha, UploadError, UploadFormat, UploadLease, VfsError, VfsErrorKind,
};

/// Converted rows are handed over in pieces of about this size.
const BAND: u64 = 1 << 20;

/// The conversion step between a decoder and the GPU: applies the colour profile through
/// `fm-color` and premultiplies.
///
/// The engine calls it on the decode thread: [`Prepared::new`], a `TextureDesc` with the values
/// here, `Uploader::begin`, then [`Prepared::write`]. The `PixelBuf` keeps the values of the file.
#[derive(Clone, Debug)]
pub struct Prepared {
    pub format: UploadFormat,
    pub alpha: TextureAlpha,
    /// For `TextureDesc::to_working`.
    pub to_working: [[f32; 3]; 3],
    /// The profile was damaged or unknown and sRGB took its place.
    pub profile_ignored: bool,
    converter: Converter,
}

impl Prepared {
    /// Reads the profile of `pixels`. Fails only for pixel formats that cannot be converted.
    pub fn new(pixels: &PixelBuf) -> Result<Self, DecodeError> {
        let unsupported = |detail: String| DecodeError::unsupported(FormatId::Unknown, detail);
        let layout = layout(pixels.format)
            .ok_or_else(|| unsupported(format!("{:?} pixels", pixels.format)))?;
        let has_alpha = pixels.alpha == Alpha::Straight;
        let (converter, profile_ignored) =
            match Converter::new(source(&pixels.color), layout, has_alpha) {
                Ok(converter) => (converter, false),
                Err(_) => {
                    let converter = Converter::new(ColorSource::Srgb, layout, has_alpha);
                    (converter.map_err(|e| unsupported(e.to_string()))?, true)
                }
            };
        Ok(Self {
            format: match converter.output() {
                Output::Srgb8 => UploadFormat::Rgba8Srgb,
                Output::LinearF16 if converter.is_hdr() => UploadFormat::Rgba16FloatHdr,
                Output::LinearF16 => UploadFormat::Rgba16Float,
            },
            alpha: if has_alpha {
                TextureAlpha::Premultiplied
            } else {
                TextureAlpha::Opaque
            },
            to_working: converter.to_working(),
            profile_ignored,
            converter,
        })
    }

    /// Converts all rows of the same `pixels` band by band into `lease`. The caller finishes the
    /// lease. Stops between two bands when `cancel` fires.
    ///
    /// An error of the lease arrives as `DecodeError::Source` with the [`UploadError`] as its
    /// `source`, except `Cancelled`, which keeps its meaning.
    pub fn write(
        &self,
        pixels: &PixelBuf,
        lease: &mut dyn UploadLease,
        cancel: &Cancel,
    ) -> Result<(), DecodeError> {
        let convert = |from: &[u8], to: &mut [u8]| self.converter.convert(from, to);
        write_bands(pixels, self.format, convert, lease, cancel)
    }
}

fn write_bands(
    pixels: &PixelBuf,
    format: UploadFormat,
    convert: impl Fn(&[u8], &mut [u8]),
    lease: &mut dyn UploadLease,
    cancel: &Cancel,
) -> Result<(), DecodeError> {
    if pixels.size().is_empty() {
        return Ok(());
    }
    let row_bytes = format.row_bytes(pixels.width);
    let rows = (BAND / row_bytes).clamp(1, pixels.height.into());
    let mut band = PixelStorage::zeroed(rows * row_bytes)?;
    let (row_bytes, rows) = (row_bytes as usize, rows as usize);
    for first in (0..pixels.height).step_by(rows) {
        if cancel.is_cancelled() {
            return Err(DecodeError::Cancelled);
        }
        let count = rows.min((pixels.height - first) as usize);
        let band = &mut band.as_mut_slice()[..count * row_bytes];
        for (y, out) in (first..).zip(band.chunks_exact_mut(row_bytes)) {
            convert(pixels.row(y), out);
        }
        lease.write(first, band, cancel).map_err(map_error)?;
    }
    Ok(())
}

fn map_error(error: UploadError) -> DecodeError {
    match error {
        UploadError::Cancelled => DecodeError::Cancelled,
        other => DecodeError::Source(VfsError {
            source: Some(Box::new(other)),
            ..VfsErrorKind::Other.into()
        }),
    }
}

fn source(color: &ColorInfo) -> ColorSource<'_> {
    match color {
        ColorInfo::Srgb => ColorSource::Srgb,
        ColorInfo::DisplayP3 => ColorSource::DisplayP3,
        ColorInfo::Icc { .. } if !tune::USE_PROFILES.is_on() => ColorSource::Srgb,
        ColorInfo::Icc { profile, .. } => ColorSource::Icc(profile),
        ColorInfo::Cicp {
            primaries,
            transfer,
            matrix,
            full_range,
        } => ColorSource::Cicp {
            primaries: *primaries,
            transfer: *transfer,
            matrix: *matrix,
            full_range: *full_range,
        },
    }
}

fn layout(format: PixelFormat) -> Option<Layout> {
    Some(match format {
        PixelFormat::Rgba8 => Layout::Rgba8,
        PixelFormat::Rgb10A2 => Layout::Rgb10A2,
        PixelFormat::Rgba16 => Layout::Rgba16,
        PixelFormat::Rgba16F => Layout::Rgba16F,
        PixelFormat::Gray8 => Layout::Gray8,
        PixelFormat::Gray16 => Layout::Gray16,
        PixelFormat::GrayF32 => Layout::GrayF32,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use fm_core::Size;

    use super::*;

    /// Collects the rows and stops at row `stop`.
    #[derive(Default)]
    struct Lease {
        rows: Vec<u8>,
        calls: usize,
        next: u32,
        fail: Option<UploadError>,
        cancel_after: Option<usize>,
    }

    impl UploadLease for Lease {
        fn write(&mut self, first: u32, rows: &[u8], cancel: &Cancel) -> Result<(), UploadError> {
            assert_eq!(first, self.next, "bands follow each other");
            if let Some(error) = self.fail.clone() {
                return Err(error);
            }
            self.rows.extend(rows);
            self.calls += 1;
            self.next += (rows.len() / (1000 * 4)) as u32;
            if Some(self.calls) == self.cancel_after {
                cancel.cancel();
            }
            Ok(())
        }

        fn finish(self: Box<Self>) -> Result<(), UploadError> {
            Ok(())
        }
    }

    fn write(lease: &mut Lease) -> (PixelBuf, Result<(), DecodeError>) {
        let size = Size::new(1000, 700);
        let mut pixels = PixelBuf::new(PixelFormat::Gray8, size, Alpha::Opaque).unwrap();
        for (i, byte) in pixels.bytes_mut().iter_mut().enumerate() {
            *byte = (i % 251) as u8;
        }
        let convert = |from: &[u8], to: &mut [u8]| {
            for (to, gray) in to.as_chunks_mut().0.iter_mut().zip(from) {
                *to = [*gray, *gray, *gray, 255];
            }
        };
        let format = UploadFormat::Rgba8Srgb;
        let result = write_bands(&pixels, format, convert, lease, &Cancel::new());
        (pixels, result)
    }

    #[test]
    fn every_row_arrives_once() {
        let mut lease = Lease::default();
        let (pixels, result) = write(&mut lease);
        result.unwrap();
        assert_eq!(lease.next, 700);
        assert!(lease.calls > 1, "2.8 MB need several bands");
        let first: Vec<u8> = lease.rows.iter().step_by(4).copied().collect();
        assert_eq!(first, pixels.bytes());
    }

    #[test]
    fn a_failed_upload_keeps_its_reason() {
        let mut lease = Lease {
            fail: Some(UploadError::NotReady),
            ..Lease::default()
        };
        let Err(DecodeError::Source(error)) = write(&mut lease).1 else {
            panic!("the error got lost");
        };
        let reason = error.source.unwrap().downcast::<UploadError>().unwrap();
        assert_eq!(*reason, UploadError::NotReady);
    }

    #[test]
    fn cancel_stops_between_bands() {
        let mut lease = Lease {
            cancel_after: Some(1),
            ..Lease::default()
        };
        let result = write(&mut lease).1;
        assert!(matches!(result, Err(DecodeError::Cancelled)));
        assert_eq!(lease.calls, 1);
    }

    #[test]
    fn compressed_textures_are_refused() {
        let pixels = PixelBuf::new(PixelFormat::Bc7, Size::new(4, 4), Alpha::Opaque).unwrap();
        let result = Prepared::new(&pixels).map(|_| ());
        assert!(matches!(result, Err(DecodeError::Unsupported { .. })));
    }

    /// The profiles that this crate builds itself have to be ones that `fm-color` can read.
    #[test]
    fn built_profiles_are_understood() {
        let mut pixels = PixelBuf::new(PixelFormat::Rgba8, Size::new(1, 1), Alpha::Opaque).unwrap();
        pixels.color = crate::profile::adobe_rgb().unwrap();
        let prepared = Prepared::new(&pixels).unwrap();
        assert!(!prepared.profile_ignored);
        assert_eq!(prepared.format, UploadFormat::Rgba8Srgb);
        // Adobe RGB to Rec.2020, column by column.
        let expected = [
            [0.8773, 0.0966, 0.0229],
            [0.0775, 0.8915, 0.0430],
            [0.0452, 0.0119, 0.9341],
        ];
        for (found, expected) in prepared.to_working.iter().zip(expected) {
            for (found, expected) in found.iter().zip(expected) {
                assert!(
                    (found - expected).abs() < 0.002,
                    "{:?}",
                    prepared.to_working
                );
            }
        }

        pixels = PixelBuf::new(PixelFormat::Gray8, Size::new(1, 1), Alpha::Opaque).unwrap();
        pixels.color = crate::profile::from_png(Some(0.55), None).unwrap();
        assert!(!Prepared::new(&pixels).unwrap().profile_ignored);
    }

    #[test]
    fn a_broken_profile_counts_as_srgb() {
        let mut pixels =
            PixelBuf::new(PixelFormat::Rgba8, Size::new(1, 1), Alpha::Straight).unwrap();
        pixels.color = ColorInfo::icc(vec![1; 200]);
        let prepared = Prepared::new(&pixels).unwrap();
        assert!(prepared.profile_ignored);
        assert_eq!(prepared.alpha, TextureAlpha::Premultiplied);
    }
}
