use fm_model::glam::{Mat3, Vec3};

/// What lights the model. The canvas behind it stays as it is.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Lighting {
    #[default]
    Studio,
    Daylight,
    Overcast,
    Side,
}

pub(crate) struct Lamp {
    pub direction: Vec3,
    pub color: Vec3,
    /// Cosine of the half angle of its mirror image.
    pub size: f32,
}

pub(crate) struct Rig {
    pub key: Lamp,
    pub fill: Lamp,
    pub sky: Vec3,
    pub wall: Vec3,
    pub ground: Vec3,
}

impl Lighting {
    pub fn next(self) -> Self {
        match self {
            Self::Studio => Self::Daylight,
            Self::Daylight => Self::Overcast,
            Self::Overcast => Self::Side,
            Self::Side => Self::Studio,
        }
    }

    /// Turned about the vertical axis by `turn` radians.
    pub(crate) fn rig(self, turn: f32) -> Rig {
        let turn = Mat3::from_rotation_y(turn);
        let lamp = |direction: [f32; 3], color: Vec3, size: f32| Lamp {
            direction: turn * Vec3::from_array(direction).normalize(),
            color,
            size,
        };
        let gray = Vec3::splat;
        match self {
            Self::Studio => Rig {
                key: lamp([-0.25, 0.8, 0.75], gray(0.75), 0.94),
                fill: lamp([0.95, 0.25, -0.2], gray(0.25), 0.9),
                sky: gray(0.5),
                wall: gray(0.36),
                ground: gray(0.2),
            },
            Self::Daylight => Rig {
                key: lamp([0.5, 0.75, 0.45], Vec3::new(1.05, 0.98, 0.86), 0.995),
                fill: lamp([-0.6, 0.4, -0.5], Vec3::new(0.08, 0.1, 0.14), 0.8),
                sky: Vec3::new(0.3, 0.42, 0.62),
                wall: Vec3::new(0.34, 0.38, 0.44),
                ground: Vec3::new(0.17, 0.16, 0.14),
            },
            Self::Overcast => Rig {
                key: lamp([0.0, 1.0, 0.1], gray(0.25), 0.6),
                fill: lamp([0.0, 0.3, 1.0], gray(0.1), 0.6),
                sky: gray(0.75),
                wall: gray(0.5),
                ground: gray(0.25),
            },
            Self::Side => Rig {
                key: lamp([-1.0, 0.25, 0.15], gray(1.1), 0.95),
                fill: lamp([1.0, 0.1, 0.1], gray(0.06), 0.9),
                sky: gray(0.14),
                wall: gray(0.1),
                ground: gray(0.06),
            },
        }
    }
}
