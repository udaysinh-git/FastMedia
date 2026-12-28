//! Lengths on a model.

use glam::Vec3;

/// What the numbers in a file count.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unit {
    Millimetre,
    Centimetre,
    Inch,
    Metre,
}

impl Unit {
    pub const ALL: [Self; 4] = [Self::Millimetre, Self::Centimetre, Self::Inch, Self::Metre];

    /// As in the settings.
    pub fn word(self) -> &'static str {
        match self {
            Self::Millimetre => "mm",
            Self::Centimetre => "cm",
            Self::Inch => "inch",
            Self::Metre => "m",
        }
    }

    pub fn named(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|unit| unit.word() == word)
    }
}

/// Three digits that say something, and one behind the point at least: `84.2`, `0.0126`.
pub fn length_text(length: f32) -> String {
    let digits = if length.is_finite() && length > 0.0 {
        2 - length.log10().floor() as i32
    } else {
        1
    };
    format!("{length:.0$}", digits.clamp(1, 7) as usize)
}

/// `84.2 x 40.0 x 12.6`, along the axes of the file.
pub fn size_text(size: Vec3) -> String {
    size.to_array().map(length_text).join(" x ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_have_the_digits_that_count() {
        assert_eq!(size_text(Vec3::splat(20.0)), "20.0 x 20.0 x 20.0");
        let size = Vec3::new(1234.56, 1.256, 0.0126);
        assert_eq!(size_text(size), "1234.6 x 1.26 x 0.0126");
        assert_eq!(length_text(0.0), "0.0");
        assert!(Unit::ALL.map(|unit| Unit::named(unit.word())) == Unit::ALL.map(Some));
    }
}
