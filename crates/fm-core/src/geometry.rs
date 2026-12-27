/// Width and height in pixels.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

impl Size {
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    pub const fn swapped(self) -> Self {
        Self::new(self.height, self.width)
    }

    pub fn long_edge(self) -> u32 {
        self.width.max(self.height)
    }

    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub const fn pixels(self) -> u64 {
        self.width as u64 * self.height as u64
    }
}

/// A rectangle of whole pixels.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// The eight EXIF orientations. The name says what has to be done to the stored picture to
/// display it. Turns are clockwise, a flip comes before the turn.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
#[repr(u8)]
pub enum Orientation {
    #[default]
    Normal = 1,
    FlipH = 2,
    Rotate180 = 3,
    FlipV = 4,
    /// Mirrored along the diagonal from top left to bottom right.
    Transpose = 5,
    Rotate90 = 6,
    /// Mirrored along the diagonal from top right to bottom left.
    Transverse = 7,
    Rotate270 = 8,
}

impl Orientation {
    /// Values outside 1 to 8 are common in damaged files and mean `Normal`.
    pub fn from_exif(value: u32) -> Self {
        match value {
            2 => Self::FlipH,
            3 => Self::Rotate180,
            4 => Self::FlipV,
            5 => Self::Transpose,
            6 => Self::Rotate90,
            7 => Self::Transverse,
            8 => Self::Rotate270,
            _ => Self::Normal,
        }
    }

    pub const fn exif(self) -> u8 {
        self as u8
    }

    pub fn swaps_axes(self) -> bool {
        self.exif() >= 5
    }

    /// Converts a stored size to the displayed size, and back.
    pub fn apply(self, size: Size) -> Size {
        if self.swaps_axes() {
            size.swapped()
        } else {
            size
        }
    }

    /// Where a point of the displayed picture lies in the stored one. Both run from 0 to 1
    /// with the origin at the top left, so the result can be used as a texture coordinate.
    pub fn to_stored(self, [u, v]: [f32; 2]) -> [f32; 2] {
        match self {
            Self::Normal => [u, v],
            Self::FlipH => [1.0 - u, v],
            Self::Rotate180 => [1.0 - u, 1.0 - v],
            Self::FlipV => [u, 1.0 - v],
            Self::Transpose => [v, u],
            Self::Rotate90 => [v, 1.0 - u],
            Self::Transverse => [1.0 - v, 1.0 - u],
            Self::Rotate270 => [1.0 - v, u],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exif_values_round_trip() {
        for value in 1..=8 {
            assert_eq!(u32::from(Orientation::from_exif(value).exif()), value);
        }
        assert_eq!(Orientation::from_exif(0), Orientation::Normal);
        assert_eq!(Orientation::from_exif(9), Orientation::Normal);
    }

    /// EXIF defines each value by where the stored first row and first column are displayed.
    #[test]
    fn stored_origin_is_displayed_where_exif_says() {
        let displayed = [
            (1, [0.0, 0.0]),
            (2, [1.0, 0.0]),
            (3, [1.0, 1.0]),
            (4, [0.0, 1.0]),
            (5, [0.0, 0.0]),
            (6, [1.0, 0.0]),
            (7, [1.0, 1.0]),
            (8, [0.0, 1.0]),
        ];
        for (value, corner) in displayed {
            let stored = Orientation::from_exif(value).to_stored(corner);
            assert_eq!(stored, [0.0, 0.0], "orientation {value}");
        }
    }

    #[test]
    fn quarter_turns_move_along_the_other_axis() {
        for value in 1..=8 {
            let orientation = Orientation::from_exif(value);
            let a = orientation.to_stored([0.0, 0.0]);
            let b = orientation.to_stored([1.0, 0.0]);
            assert_eq!(a[0] == b[0], orientation.swaps_axes());
        }
        let size = Size::new(640, 480);
        assert_eq!(Orientation::Rotate90.apply(size), Size::new(480, 640));
        assert_eq!(Orientation::Rotate180.apply(size), size);
    }
}
