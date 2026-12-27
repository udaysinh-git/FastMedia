/// Column by column, as WGSL, glam and `fm-gpu` store it.
pub type Mat3 = [[f32; 3]; 3];

/// What the values of a picture mean.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum ColorSource<'a> {
    Srgb,
    DisplayP3,
    /// An ICC profile as it is stored in the file.
    Icc(&'a [u8]),
    /// Code points of ITU-T H.273.
    Cicp {
        primaries: u8,
        transfer: u8,
        matrix: u8,
        full_range: bool,
    },
}

/// How a source pixel is stored. Channels of 16 and 32 bits are in the byte order of the machine.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum Layout {
    Rgba8,
    Rgb10A2,
    Rgba16,
    Rgba16F,
    Gray8,
    Gray16,
    GrayF32,
}

/// How a converted pixel is stored, always as RGBA.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum Output {
    /// 8 bits with the sRGB curve in the primaries of the source, 4 bytes.
    Srgb8,
    /// Linear half floats in Rec.2020, 8 bytes.
    LinearF16,
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ColorError {
    /// The caller goes on with [`ColorSource::Srgb`] and tells the user.
    #[error("the colour profile is damaged: {0}")]
    Damaged(String),
    #[error("the colour profile is not supported: {0}")]
    Unsupported(String),
}

/// Turns rows of a picture into rows of a texture. Build it once per picture. Threads can share it.
///
/// Matrix profiles at 8 bits keep their primaries: the CPU changes only the curve and the shader
/// applies [`Converter::to_working`]. All other sources become [`Output::LinearF16`].
#[derive(Clone, Debug)]
pub struct Converter {
    output: Output,
    to_working: Mat3,
}

impl Converter {
    /// `straight_alpha` says that the source has an alpha channel to multiply with. The conversion
    /// does that in linear light. Without it the alpha of the result is 1.
    pub fn new(_: ColorSource<'_>, _: Layout, _straight_alpha: bool) -> Result<Self, ColorError> {
        Err(ColorError::Unsupported("M1.4 writes this".into()))
    }

    pub fn output(&self) -> Output {
        self.output
    }

    /// Linear light in the primaries of the result to linear Rec.2020.
    pub fn to_working(&self) -> Mat3 {
        self.to_working
    }

    /// Converts one row or a part of it. Never fails and never allocates.
    ///
    /// Both slices hold the same number of whole pixels, else the function panics.
    pub fn convert(&self, _from: &[u8], _to: &mut [u8]) {}
}
