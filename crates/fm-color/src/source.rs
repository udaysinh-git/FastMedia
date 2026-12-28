//! Reads what a file says about its colours.

use std::sync::Arc;

use moxcms::{
    CicpProfile, ColorProfile, DataColorSpace, RenderingIntent, ToneReprCurve,
    TransferCharacteristics, TransformF32Executor, TransformOptions,
};

use crate::curve::Curve;
use crate::primaries;
use crate::{ColorError, ColorSource, Mat3};

/// How encoded values become linear Rec.2020.
pub enum Conversion {
    /// One curve per channel, then a matrix.
    Matrix { curves: [Curve; 3], matrix: Mat3 },
    /// From encoded values straight to Rec.2020 with the sRGB curve. The curve is there because the
    /// grid behind it is interpolated, which would shift dark colours in linear light.
    Lut(Arc<TransformF32Executor>),
}

/// Also says whether the values use the full range of their bits.
pub fn read(source: ColorSource<'_>) -> Result<(Conversion, bool), ColorError> {
    let matrix = |curve: Curve, matrix| Conversion::Matrix {
        curves: [curve.clone(), curve.clone(), curve],
        matrix,
    };
    Ok(match source {
        ColorSource::Srgb => (matrix(Curve::SRGB, primaries::srgb()), true),
        ColorSource::DisplayP3 => (matrix(Curve::SRGB, primaries::display_p3()), true),
        ColorSource::Icc(profile) => (icc(profile)?, true),
        // Pixels are RGB by now, whatever the matrix code of the file was.
        ColorSource::Cicp {
            primaries,
            transfer,
            full_range,
            ..
        } => {
            let unknown = || {
                ColorError::Unsupported(format!("primaries {primaries} with transfer {transfer}"))
            };
            let curve = transfer_curve(transfer).ok_or_else(unknown)?;
            let to_working = primaries::cicp(primaries).ok_or_else(unknown)?;
            (matrix(curve, to_working), full_range)
        }
    })
}

/// The row of ITU-T H.273, table 3, as light on a display.
fn transfer_curve(code: u8) -> Option<Curve> {
    Some(match code {
        1 | 6 | 11 | 12 | 14 | 15 => Curve::BT709,
        // Unspecified counts as sRGB, like a picture without any tag.
        2 | 13 => Curve::SRGB,
        4 => Curve::gamma(2.2),
        5 => Curve::gamma(2.8),
        7 => Curve::SMPTE240,
        8 => Curve::LINEAR,
        9 => Curve::logarithm(2.0),
        10 => Curve::logarithm(2.5),
        16 => Curve::Pq,
        17 => Curve::parametric(&[2.6, (52.37f32 / 48.0).powf(1.0 / 2.6), 0.0])?,
        18 => Curve::Hlg,
        _ => return None,
    })
}

fn icc(bytes: &[u8]) -> Result<Conversion, ColorError> {
    let damaged = |what: &str| ColorError::Damaged(what.into());
    let profile =
        ColorProfile::new_from_slice(bytes).map_err(|e| ColorError::Damaged(e.to_string()))?;
    // An HDR profile carries a tone mapped version in its other tags.
    if let Some(CicpProfile {
        color_primaries,
        transfer_characteristics:
            transfer @ (TransferCharacteristics::Smpte2084 | TransferCharacteristics::Hlg),
        ..
    }) = profile.cicp
        && let Some(matrix) = primaries::cicp(color_primaries as u8)
        && let Some(curve) = transfer_curve(transfer as u8)
    {
        return Ok(Conversion::Matrix {
            curves: [curve.clone(), curve.clone(), curve],
            matrix,
        });
    }
    let xyz = profile.pcs == DataColorSpace::Xyz;
    match profile.color_space {
        DataColorSpace::Gray => {
            let curve = profile.gray_trc.as_ref().filter(|_| xyz);
            let curve = curve
                .ok_or_else(|| ColorError::Unsupported("grey profile without a curve".into()))?;
            let curve = tone_curve(curve).ok_or_else(|| damaged("tone curve"))?;
            Ok(Conversion::Matrix {
                curves: [curve.clone(), curve.clone(), curve],
                matrix: primaries::srgb(),
            })
        }
        DataColorSpace::Rgb => {
            // The standard puts these tables before the matrix of the same profile.
            let has_table = profile.lut_a_to_b_perceptual.is_some()
                || profile.lut_a_to_b_colorimetric.is_some()
                || profile.lut_a_to_b_saturation.is_some();
            if has_table {
                return lut(&profile);
            }
            let curves = [&profile.red_trc, &profile.green_trc, &profile.blue_trc];
            let [Some(red), Some(green), Some(blue)] = curves.map(|c| c.as_ref()) else {
                return Err(damaged("no tone curves"));
            };
            if !xyz {
                return Err(damaged("a matrix profile has to use XYZ"));
            }
            let curves = match [red, green, blue].map(tone_curve) {
                [Some(red), Some(green), Some(blue)] => [red, green, blue],
                _ => return Err(damaged("tone curve")),
            };
            let colorants = [
                profile.red_colorant,
                profile.green_colorant,
                profile.blue_colorant,
            ];
            let matrix = primaries::icc(colorants.map(|c| [c.x, c.y, c.z]))
                .ok_or_else(|| damaged("the matrix makes no sense"))?;
            Ok(Conversion::Matrix { curves, matrix })
        }
        other => Err(ColorError::Unsupported(format!("{other:?} profile"))),
    }
}

fn tone_curve(curve: &ToneReprCurve) -> Option<Curve> {
    match curve {
        ToneReprCurve::Parametric(parameters) => Curve::parametric(parameters),
        ToneReprCurve::Lut(points) => Some(match points[..] {
            [] => Curve::LINEAR,
            [gamma] => Curve::gamma(f32::from(gamma) / 256.0),
            _ => Curve::Table(points.iter().map(|p| f32::from(*p) / 65535.0).collect()),
        }),
    }
}

/// The way for which the profile has a table.
pub fn intent(profile: &ColorProfile) -> RenderingIntent {
    if profile.lut_a_to_b_perceptual.is_some() {
        RenderingIntent::Perceptual
    } else if profile.lut_a_to_b_colorimetric.is_some() {
        RenderingIntent::RelativeColorimetric
    } else {
        RenderingIntent::Saturation
    }
}

fn lut(profile: &ColorProfile) -> Result<Conversion, ColorError> {
    let mut working = ColorProfile::new_bt2020();
    let srgb =
        ToneReprCurve::Parametric(vec![2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.040_45]);
    working.cicp = None;
    working.red_trc = Some(srgb.clone());
    working.green_trc = Some(srgb.clone());
    working.blue_trc = Some(srgb);
    let rgba = moxcms::Layout::Rgba;
    let options = TransformOptions {
        rendering_intent: intent(profile),
        ..TransformOptions::default()
    };
    let transform = profile.create_transform_f32(rgba, &working, rgba, options);
    transform
        .map(Conversion::Lut)
        .map_err(|e| ColorError::Damaged(e.to_string()))
}
