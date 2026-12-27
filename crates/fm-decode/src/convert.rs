use fm_core::{Cancel, DecodeError, FormatId, PixelBuf, TextureAlpha, UploadFormat, UploadLease};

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
}

impl Prepared {
    /// Reads the profile of `pixels`. Fails only for pixel formats that cannot be converted.
    pub fn new(_pixels: &PixelBuf) -> Result<Self, DecodeError> {
        Err(DecodeError::unsupported(
            FormatId::Unknown,
            "M1.1 writes the conversion",
        ))
    }

    /// Converts all rows of the same `pixels` band by band into `lease`. The caller finishes the
    /// lease. Stops between two bands when `cancel` fires.
    pub fn write(
        &self,
        _pixels: &PixelBuf,
        _lease: &mut dyn UploadLease,
        _cancel: &Cancel,
    ) -> Result<(), DecodeError> {
        Err(DecodeError::unsupported(
            FormatId::Unknown,
            "M1.1 writes the conversion",
        ))
    }
}
