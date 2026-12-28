use glam::{DMat3, DVec3};

use crate::Mat3;

/// CIE xy of red, green, blue and white.
type Primaries = [[f64; 2]; 4];

const D65: [f64; 2] = [0.3127, 0.3290];
const C: [f64; 2] = [0.310, 0.316];
const REC2020: Primaries = [[0.708, 0.292], [0.170, 0.797], [0.131, 0.046], D65];
/// D50 as the ICC standard rounds it.
const D50: DVec3 = DVec3::new(0.9642, 1.0, 0.8249);

/// The row of ITU-T H.273, table 2.
pub fn cicp(code: u8) -> Option<Mat3> {
    let primaries = match code {
        // Unspecified counts as sRGB, like a picture without any tag.
        1 | 2 => [[0.640, 0.330], [0.300, 0.600], [0.150, 0.060], D65],
        4 => [[0.67, 0.33], [0.21, 0.71], [0.14, 0.08], C],
        5 => [[0.64, 0.33], [0.29, 0.60], [0.15, 0.06], D65],
        6 | 7 => [[0.630, 0.340], [0.310, 0.595], [0.155, 0.070], D65],
        8 => [[0.681, 0.319], [0.243, 0.692], [0.145, 0.049], C],
        9 => REC2020,
        // The values are XYZ, whose white has three equal ones.
        10 => [[1.0, 0.0], [0.0, 1.0], [0.0, 0.0], [1.0 / 3.0, 1.0 / 3.0]],
        11 => [
            [0.680, 0.320],
            [0.265, 0.690],
            [0.150, 0.060],
            [0.314, 0.351],
        ],
        12 => [[0.680, 0.320], [0.265, 0.690], [0.150, 0.060], D65],
        22 => [[0.630, 0.340], [0.295, 0.605], [0.155, 0.077], D65],
        _ => return None,
    };
    let to_d65 = adapt(xyz(primaries[3]), xyz(D65));
    // The numbers of XYZ would divide by zero, and its matrix changes nothing.
    let to_xyz = if code == 10 {
        DMat3::IDENTITY
    } else {
        rgb_to_xyz(&primaries)
    };
    Some(columns(rgb_to_xyz(&REC2020).inverse() * to_d65 * to_xyz))
}

pub fn srgb() -> Mat3 {
    cicp(1).unwrap_or_default()
}

pub fn display_p3() -> Mat3 {
    cicp(12).unwrap_or_default()
}

/// From the colorants of an ICC profile, one column of XYZ relative to D50 per channel. `None` when
/// they cannot be right.
///
/// Profiles store rounded numbers. Those of sRGB and Display P3 give exactly the matrix that a tag
/// for them gives, so that greys stay grey.
pub fn icc(colorants: [[f64; 3]; 3]) -> Option<Mat3> {
    let colorants = DMat3::from_cols_array_2d(&colorants);
    let to_d50 = adapt(xyz(D65), D50) * rgb_to_xyz(&REC2020);
    let matrix = columns(to_d50.inverse() * colorants);
    let sane = |v: &f32| v.is_finite() && v.abs() < 16.0;
    if !matrix.as_flattened().iter().all(sane) || (colorants * DVec3::ONE).y < 0.1 {
        return None;
    }
    let named = [srgb(), display_p3()];
    let near = |other: &Mat3| {
        let pairs = matrix.as_flattened().iter().zip(other.as_flattened());
        pairs.into_iter().all(|(a, b)| (a - b).abs() < 0.002)
    };
    Some(named.into_iter().find(near).unwrap_or(matrix))
}

fn xyz([x, y]: [f64; 2]) -> DVec3 {
    DVec3::new(x / y, 1.0, (1.0 - x - y) / y)
}

fn rgb_to_xyz(&[red, green, blue, white]: &Primaries) -> DMat3 {
    let colors = DMat3::from_cols(xyz(red), xyz(green), xyz(blue));
    // The three colours have to add up to white.
    colors * DMat3::from_diagonal(colors.inverse() * xyz(white))
}

/// Bradford adaptation from one white to another.
fn adapt(from: DVec3, to: DVec3) -> DMat3 {
    let cones = DMat3::from_cols(
        DVec3::new(0.8951, -0.7502, 0.0389),
        DVec3::new(0.2664, 1.7135, -0.0685),
        DVec3::new(-0.1614, 0.0367, 1.0296),
    );
    cones.inverse() * DMat3::from_diagonal((cones * to) / (cones * from)) * cones
}

fn columns(matrix: DMat3) -> Mat3 {
    matrix
        .to_cols_array_2d()
        .map(|column| column.map(|v| v as f32))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_near(a: &Mat3, b: &Mat3, limit: f32) {
        for (x, y) in a.as_flattened().iter().zip(b.as_flattened()) {
            assert!((x - y).abs() < limit, "{a:?} is not {b:?}");
        }
    }

    /// The numbers of `fm_gpu`, whose shaders use them.
    #[test]
    fn matrices_match_the_ones_of_the_renderer() {
        let expected = [
            [0.6274039, 0.0690973, 0.0163914],
            [0.329283, 0.9195404, 0.0880133],
            [0.0433131, 0.0113623, 0.8955953],
        ];
        assert_near(&srgb(), &expected, 1e-6);
        let expected = [
            [0.753833, 0.0457438, -0.0012103],
            [0.1985974, 0.9417772, 0.0176017],
            [0.0475696, 0.0124789, 0.9836086],
        ];
        assert_near(&display_p3(), &expected, 1e-6);
        let expected = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        assert_near(&cicp(9).unwrap(), &expected, 1e-6);
    }

    #[test]
    fn white_stays_white() {
        for code in [1, 4, 5, 6, 7, 8, 9, 10, 11, 12, 22] {
            let matrix = cicp(code).unwrap();
            for row in 0..3 {
                let sum: f32 = matrix.iter().map(|column| column[row]).sum();
                assert!((sum - 1.0).abs() < 1e-5, "{code}: {sum}");
            }
        }
        assert_eq!((cicp(3), cicp(0)), (None, None));
    }

    #[test]
    fn rounded_colorants_of_srgb_are_srgb() {
        let stored = [
            [0.4361, 0.2225, 0.0139],
            [0.3851, 0.7169, 0.0971],
            [0.1431, 0.0606, 0.7141],
        ];
        assert_eq!(icc(stored), Some(srgb()));
        assert_eq!(icc([[0.0; 3]; 3]), None);
    }
}
