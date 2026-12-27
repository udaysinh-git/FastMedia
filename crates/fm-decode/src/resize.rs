use fm_core::{DecodeCtx, DecodeError, FormatId, PixelBuf, Size};

/// Reduces a picture to `size` with a Lanczos3 filter in linear light. `size` is in stored
/// orientation, like `pixels`. Runs on the calling thread and checks `ctx` once per band.
///
/// The result has straight alpha and the same colour information as `pixels`.
pub fn resize(_pixels: &PixelBuf, _size: Size, _ctx: &DecodeCtx) -> Result<PixelBuf, DecodeError> {
    Err(DecodeError::unsupported(
        FormatId::Unknown,
        "M1.1 writes the resize",
    ))
}
