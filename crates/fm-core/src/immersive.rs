//! How a picture or the frame of a film covers more than a flat rectangle: the whole sphere around
//! a camera, and one view for each eye. The two are independent of each other, see
//! `docs/research/04-3d-immersive-hdr.md`, section 6.

use crate::Size;

/// How a direction becomes a place in the picture of one eye.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub enum Projection {
    #[default]
    Flat,
    /// Longitude to the right and latitude upwards. [`Immersive::area`] says which part.
    Sphere,
    /// Six faces in two rows: right, left and top, then bottom, front and back.
    Cube3x2,
    /// The same six faces in one row.
    Cube6x1,
    /// Two round pictures side by side as the lenses have made them, the front one first.
    Fisheyes,
}

/// Where the views of the two eyes are.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub enum Packing {
    /// One view for both.
    #[default]
    One,
    SideBySide,
    TopBottom,
    /// The file has a second picture.
    TwoPictures,
}

/// Which part of the sphere a picture shows, from 0 to 1 with the origin at the upper left of the
/// whole one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Area {
    pub const WHOLE: Self = Self {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    };
    /// What lies in front of the camera, as cameras for 180 degrees store it.
    pub const FRONT: Self = Self {
        x: 0.25,
        y: 0.0,
        width: 0.5,
        height: 1.0,
    };

    /// The left and the right edge touch.
    pub fn is_round(&self) -> bool {
        self.width >= 0.9999
    }

    /// `None` for numbers that no part of a sphere has.
    pub fn checked(self) -> Option<Self> {
        let all = [self.x, self.y, self.width, self.height];
        let is_inside =
            |start: f32, length: f32| start >= -0.001 && length > 0.001 && start + length <= 1.001;
        let is_good = all.iter().all(|side| side.is_finite())
            && is_inside(self.x, self.width)
            && is_inside(self.y, self.height);
        is_good.then_some(self)
    }
}

impl Default for Area {
    fn default() -> Self {
        Self::WHOLE
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Immersive {
    pub projection: Projection,
    pub area: Area,
    pub packing: Packing,
    /// The view of the right eye comes first.
    pub right_first: bool,
    /// Each view has lost half of its pixels along the shorter way. `None` when nobody says so.
    pub squeezed: Option<bool>,
    /// Pitch and roll of the camera in degrees: up, and clockwise.
    pub tilt: [f32; 2],
    /// Where to look first, in degrees: to the right and up.
    pub start: [f32; 2],
}

impl Immersive {
    pub fn sphere(area: Area) -> Self {
        Self {
            projection: Projection::Sphere,
            area,
            ..Self::default()
        }
    }

    pub fn eyes(packing: Packing, right_first: bool) -> Self {
        Self {
            packing,
            right_first,
            ..Self::default()
        }
    }

    pub fn is_flat(&self) -> bool {
        self.projection == Projection::Flat
    }

    pub fn has_two_eyes(&self) -> bool {
        self.packing != Packing::One
    }

    /// Whether it is shown like any other picture.
    pub fn is_plain(&self) -> bool {
        self.is_flat() && !self.has_two_eyes()
    }

    /// The displayed size of one view. `whole` is the size of the picture, and `is_film` helps to
    /// tell squeezed views: no film is as narrow or as wide as they are.
    pub fn eye_size(&self, whole: Size, is_film: bool) -> Size {
        let Size { width, height } = whole;
        let (across, down) = match self.packing {
            Packing::One | Packing::TwoPictures => return whole,
            Packing::SideBySide => (width / 2, height),
            Packing::TopBottom => (width, height / 2),
        };
        let (across, down) = (across.max(1), down.max(1));
        let shape = across as f32 / down as f32;
        let looks_squeezed = match self.packing {
            Packing::SideBySide => shape < 1.2,
            _ => shape > 2.9,
        };
        // The view of a sphere has a shape of its own, which says nothing.
        if self
            .squeezed
            .unwrap_or(is_film && looks_squeezed && self.is_flat())
        {
            whole
        } else {
            Size::new(across, down)
        }
    }

    /// The part of the upright picture with the view of an eye, as left, top, width and height
    /// from 0 to 1. True when it is in the second picture.
    pub fn eye(&self, right: bool) -> ([f32; 4], bool) {
        let is_second = right != self.right_first;
        let start = if is_second { 0.5 } else { 0.0 };
        match self.packing {
            Packing::One => ([0.0, 0.0, 1.0, 1.0], false),
            Packing::SideBySide => ([start, 0.0, 0.5, 1.0], false),
            Packing::TopBottom => ([0.0, start, 1.0, 0.5], false),
            Packing::TwoPictures => ([0.0, 0.0, 1.0, 1.0], is_second),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_eye_has_its_part() {
        let sides = Immersive::eyes(Packing::SideBySide, false);
        assert_eq!(sides.eye(false), ([0.0, 0.0, 0.5, 1.0], false));
        assert_eq!(sides.eye(true), ([0.5, 0.0, 0.5, 1.0], false));
        let crossed = Immersive::eyes(Packing::SideBySide, true);
        assert_eq!(crossed.eye(false), sides.eye(true));
        let two = Immersive::eyes(Packing::TwoPictures, false);
        assert_eq!(two.eye(true), ([0.0, 0.0, 1.0, 1.0], true));
        assert_eq!(Immersive::default().eye(true), two.eye(false));
    }

    #[test]
    fn squeezed_films_get_their_shape_back() {
        let sides = Immersive::eyes(Packing::SideBySide, false);
        let film = Size::new(1920, 1080);
        assert_eq!(sides.eye_size(film, true), film);
        assert_eq!(sides.eye_size(film, false), Size::new(960, 1080));
        let wide = Size::new(3840, 1080);
        assert_eq!(sides.eye_size(wide, true), film);
        let stacked = Immersive::eyes(Packing::TopBottom, false);
        assert_eq!(stacked.eye_size(film, true), film);
        assert_eq!(stacked.eye_size(Size::new(1920, 2160), true), film);
        let said = Immersive {
            squeezed: Some(false),
            ..sides
        };
        assert_eq!(said.eye_size(film, true), Size::new(960, 1080));
    }

    #[test]
    fn damaged_areas_are_refused() {
        assert!(Area::FRONT.checked().is_some());
        for (x, width) in [(0.6, 0.5), (0.0, 0.0), (f32::NAN, 0.5), (-1.0, 1.0)] {
            let area = Area {
                x,
                width,
                ..Area::WHOLE
            };
            assert_eq!(area.checked(), None);
        }
    }
}
