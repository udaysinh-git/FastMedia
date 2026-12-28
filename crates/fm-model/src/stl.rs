//! STL, binary and text. Facet normals are not used: many programs write them as 0, and the order
//! of the corners says the same.

use fm_core::tune;
use fm_core::{Cancel, DecodeError};

use crate::mesh::{Welder, normals};
use crate::{CHECK_EVERY, Mesh, Scene, UpAxis, Warning, check, check_counts};

const HEADER: usize = 84;
const FACET: usize = 50;

pub fn load(bytes: &[u8], cancel: &Cancel) -> Result<Scene, DecodeError> {
    let count = match bytes.get(80..HEADER) {
        Some(&[a, b, c, d]) => u32::from_le_bytes([a, b, c, d]) as usize,
        _ => 0,
    };
    // Binary files may start with `solid` too, so the size decides.
    let is_exact = count
        .checked_mul(FACET)
        .is_some_and(|size| size + HEADER == bytes.len());
    let is_text = !is_exact && bytes.trim_ascii_start().starts_with(b"solid");
    let (welder, indices, is_whole) = if is_text {
        text(bytes, cancel)?
    } else {
        binary(bytes, count, cancel)?
    };
    let mesh = Mesh {
        normals: normals(&welder.positions, &indices),
        positions: welder.positions,
        indices,
        ..Mesh::default()
    };
    // The format does not say it, but its programs put the print bed at the bottom.
    let up = match tune::UP_STL.choice() {
        0 => UpAxis::Z,
        _ => UpAxis::Y,
    };
    let mut scene = Scene::plain(vec![mesh], up);
    if !is_whole {
        scene.warn(Warning::Damaged);
    }
    Ok(scene)
}

type Facets = (Welder, Vec<u32>, bool);

fn binary(bytes: &[u8], count: usize, cancel: &Cancel) -> Result<Facets, DecodeError> {
    let facets = bytes.get(HEADER..).unwrap_or_default();
    let facets = facets.as_chunks::<FACET>().0;
    let is_whole = facets.len() >= count;
    let found = facets.len().min(count);
    check_counts(0, found * 3)?;
    let mut welder = Welder::default();
    let mut indices = Vec::with_capacity(found * 3);
    for (number, facet) in facets.iter().take(count).enumerate() {
        if number % CHECK_EVERY == 0 {
            check(cancel)?;
            check_counts(welder.positions.len(), 0)?;
        }
        // Twelve floats, the first three are the normal.
        for corner in facet[12..48].as_chunks::<12>().0 {
            let value = |at: usize| {
                f32::from_le_bytes([corner[at], corner[at + 1], corner[at + 2], corner[at + 3]])
            };
            indices.push(welder.add([value(0), value(4), value(8)]));
        }
    }
    Ok((welder, indices, is_whole))
}

fn text(bytes: &[u8], cancel: &Cancel) -> Result<Facets, DecodeError> {
    let mut welder = Welder::default();
    let mut indices = Vec::new();
    let mut is_whole = true;
    let mut corners = Vec::new();
    for (number, line) in bytes
        .split(|byte| matches!(byte, b'\n' | b'\r'))
        .enumerate()
    {
        if number % CHECK_EVERY == 0 {
            check(cancel)?;
            check_counts(welder.positions.len(), indices.len())?;
        }
        let mut words = line
            .split(u8::is_ascii_whitespace)
            .filter(|word| !word.is_empty());
        match words.next() {
            Some(word) if word.eq_ignore_ascii_case(b"vertex") => {
                let mut value = || std::str::from_utf8(words.next()?).ok()?.parse::<f32>().ok();
                match (value(), value(), value()) {
                    (Some(x), Some(y), Some(z)) => corners.push(welder.add([x, y, z])),
                    _ => is_whole = false,
                }
            }
            Some(word) if word.eq_ignore_ascii_case(b"endloop") => {
                crate::mesh::fan(&corners, &mut indices);
                corners.clear();
            }
            _ => {}
        }
    }
    Ok((welder, indices, is_whole && corners.is_empty()))
}
