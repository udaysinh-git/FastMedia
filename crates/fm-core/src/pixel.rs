use std::fmt;
use std::sync::Arc;

use crate::{Orientation, Size};

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum PixelFormat {
    Rgba8,
    Rgb10A2,
    /// Channels of 16 and 32 bits are in the byte order of the machine.
    Rgba16,
    Rgba16F,
    Gray8,
    Gray16,
    GrayF32,
    Bc1,
    Bc3,
    Bc4,
    Bc5,
    Bc6h,
    Bc7,
}

impl PixelFormat {
    /// Side of the smallest unit that is stored on its own: 4 for the compressed formats.
    pub const fn block_side(self) -> u32 {
        match self {
            Self::Bc1 | Self::Bc3 | Self::Bc4 | Self::Bc5 | Self::Bc6h | Self::Bc7 => 4,
            _ => 1,
        }
    }

    pub const fn block_bytes(self) -> u32 {
        match self {
            Self::Gray8 => 1,
            Self::Gray16 => 2,
            Self::Rgba8 | Self::Rgb10A2 | Self::GrayF32 => 4,
            Self::Rgba16 | Self::Rgba16F | Self::Bc1 | Self::Bc4 => 8,
            Self::Bc3 | Self::Bc5 | Self::Bc6h | Self::Bc7 => 16,
        }
    }

    /// Bytes in one row of blocks without padding.
    pub const fn row_bytes(self, width: u32) -> u64 {
        width.div_ceil(self.block_side()) as u64 * self.block_bytes() as u64
    }

    pub const fn rows(self, height: u32) -> u32 {
        height.div_ceil(self.block_side())
    }

    /// Bytes of a whole picture, `u64::MAX` on overflow.
    pub const fn bytes(self, size: Size) -> u64 {
        self.row_bytes(size.width)
            .saturating_mul(self.rows(size.height) as u64)
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum Alpha {
    Opaque,
    Straight,
}

#[derive(Clone, Eq, PartialEq)]
pub enum ColorInfo {
    /// Tagged or assumed, see `color_assumed` beside it.
    Srgb,
    DisplayP3,
    Icc {
        profile: Arc<[u8]>,
        /// Equal for equal profiles, also between runs.
        hash: u64,
    },
    Cicp {
        primaries: u8,
        transfer: u8,
        matrix: u8,
        full_range: bool,
    },
}

impl ColorInfo {
    pub fn icc(profile: impl Into<Arc<[u8]>>) -> Self {
        let profile = profile.into();
        let mut hash = [0; 8];
        hash.copy_from_slice(&blake3::hash(&profile).as_bytes()[..8]);
        Self::Icc {
            profile,
            hash: u64::from_le_bytes(hash),
        }
    }
}

impl fmt::Debug for ColorInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Srgb => f.write_str("Srgb"),
            Self::DisplayP3 => f.write_str("DisplayP3"),
            Self::Icc { profile, hash } => write!(f, "Icc({} bytes, {hash:016x})", profile.len()),
            Self::Cicp {
                primaries,
                transfer,
                matrix,
                full_range,
            } => write!(f, "Cicp({primaries}/{transfer}/{matrix}, {full_range})"),
        }
    }
}

#[derive(Copy, Clone, Debug, thiserror::Error)]
#[error("cannot allocate {bytes} bytes")]
pub struct AllocError {
    pub bytes: u64,
}

/// Pixel memory whose first byte is aligned to 64.
pub struct PixelStorage {
    // The aligned part starts at `start`. The vector must never grow, since that could move it.
    memory: Vec<u8>,
    start: usize,
    len: usize,
}

impl PixelStorage {
    pub const ALIGN: usize = 64;

    /// Zeroed memory. A failed allocation is an error and does not end the process.
    pub fn zeroed(bytes: u64) -> Result<Self, AllocError> {
        let error = AllocError { bytes };
        let len = usize::try_from(bytes).map_err(|_| error)?;
        let padded = len.checked_add(Self::ALIGN - 1).ok_or(error)?;
        let mut memory = Vec::new();
        memory.try_reserve_exact(padded).map_err(|_| error)?;
        memory.resize(padded, 0);
        let start = memory.as_ptr().align_offset(Self::ALIGN);
        if start >= Self::ALIGN {
            return Err(error);
        }
        Ok(Self { memory, start, len })
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.memory[self.start..self.start + self.len]
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        &mut self.memory[self.start..self.start + self.len]
    }
}

impl fmt::Debug for PixelStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PixelStorage({} bytes)", self.len)
    }
}

/// Pixels in the file's own colour values and stored orientation, with straight alpha.
#[derive(Debug)]
pub struct PixelBuf {
    pub format: PixelFormat,
    pub width: u32,
    pub height: u32,
    /// Bytes from one row, or row of blocks, to the next.
    pub stride: u32,
    pub alpha: Alpha,
    pub color: ColorInfo,
    /// The file names no colour space and `color` is a guess.
    pub color_assumed: bool,
    pub storage: PixelStorage,
}

impl PixelBuf {
    /// A zeroed picture with rows that follow each other without padding, tagged as assumed
    /// sRGB.
    pub fn new(format: PixelFormat, size: Size, alpha: Alpha) -> Result<Self, AllocError> {
        let bytes = format.bytes(size);
        let stride =
            u32::try_from(format.row_bytes(size.width)).map_err(|_| AllocError { bytes })?;
        Ok(Self {
            format,
            width: size.width,
            height: size.height,
            stride,
            alpha,
            color: ColorInfo::Srgb,
            color_assumed: true,
            storage: PixelStorage::zeroed(bytes)?,
        })
    }

    pub fn size(&self) -> Size {
        Size::new(self.width, self.height)
    }

    pub fn bytes(&self) -> &[u8] {
        self.storage.as_slice()
    }

    pub fn bytes_mut(&mut self) -> &mut [u8] {
        self.storage.as_mut_slice()
    }

    /// Row `y` without padding. For compressed formats this is a row of blocks.
    pub fn row(&self, y: u32) -> &[u8] {
        let start = y as usize * self.stride as usize;
        &self.bytes()[start..start + self.format.row_bytes(self.width) as usize]
    }
}

/// How to join the picture with its gain map, as in ISO 21496-1. One value per colour channel.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct GainMapParams {
    /// Log2 of the smallest and largest gain.
    pub gain_min: [f32; 3],
    pub gain_max: [f32; 3],
    pub gamma: [f32; 3],
    pub offset_sdr: [f32; 3],
    pub offset_hdr: [f32; 3],
    /// Log2 of the display headroom where the map starts to act and where it acts fully.
    pub headroom_min: f32,
    pub headroom_max: f32,
}

#[derive(Clone, Debug)]
pub struct GainMap {
    pub pixels: Arc<PixelBuf>,
    pub params: GainMapParams,
}

/// How good the pixels are, in rising order.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Quality {
    Thumb,
    /// A smaller version stored in the file.
    Preview,
    /// Decoded for the canvas, below full resolution.
    Fit,
    Full,
}

#[derive(Clone, Debug)]
pub struct Decoded {
    pub base: Arc<PixelBuf>,
    pub gain_map: Option<GainMap>,
    pub second_eye: Option<Arc<PixelBuf>>,
    /// Still to be applied by the renderer.
    pub orientation: Orientation,
    /// Displayed size of the file at full resolution, also when `base` is smaller.
    pub full_size: Size,
    pub quality: Quality,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_is_aligned_and_zeroed() {
        for len in [0, 1, 63, 64, 65, 4096] {
            let storage = PixelStorage::zeroed(len).unwrap();
            assert_eq!(storage.as_slice().len() as u64, len);
            assert_eq!(storage.as_slice().as_ptr().align_offset(64), 0);
            assert!(storage.as_slice().iter().all(|b| *b == 0));
        }
    }

    #[test]
    fn huge_allocations_are_errors() {
        assert!(PixelStorage::zeroed(u64::MAX).is_err());
        assert!(PixelStorage::zeroed(1 << 62).is_err());
        let side = Size::new(u32::MAX, u32::MAX);
        assert!(PixelBuf::new(PixelFormat::Rgba16, side, Alpha::Opaque).is_err());
    }

    #[test]
    fn compressed_formats_count_blocks() {
        assert_eq!(PixelFormat::Rgba8.bytes(Size::new(5, 3)), 60);
        assert_eq!(PixelFormat::Bc1.bytes(Size::new(5, 3)), 16);
        assert_eq!(PixelFormat::Bc7.bytes(Size::new(4, 5)), 32);
    }

    #[test]
    fn rows_follow_each_other() {
        let mut buf = PixelBuf::new(PixelFormat::Gray8, Size::new(3, 2), Alpha::Opaque).unwrap();
        buf.bytes_mut().copy_from_slice(&[1, 2, 3, 4, 5, 6]);
        assert_eq!(buf.row(1), [4, 5, 6]);
    }

    #[test]
    fn equal_profiles_have_equal_hashes() {
        assert_eq!(ColorInfo::icc(vec![1, 2]), ColorInfo::icc(vec![1, 2]));
        assert_ne!(ColorInfo::icc(vec![1, 2]), ColorInfo::icc(vec![2, 1]));
    }
}
