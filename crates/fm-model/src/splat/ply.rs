//! PLY files of splats: the layout of the first implementation, with a float for everything, and the
//! packed one of PlayCanvas, where 256 splats share the range of their values.

use std::io::{BufRead, Read as _};

use fm_core::{Cancel, DecodeError, FormatId};

use super::pack::{add_harmonics, color, degree, sigmoid};
use super::{Head, PART, Part, Sink, Splat, count_of, records};
use crate::ply::{Coding, Element, Values, header};

/// Longer headers are no headers.
const LONGEST: u64 = 1 << 20;
/// Splats with the same range.
const GROUP: usize = 256;

pub fn stream(
    source: &mut dyn BufRead,
    length: Option<u64>,
    sink: &mut dyn Sink,
    cancel: &Cancel,
) -> Result<bool, DecodeError> {
    let mut text = Vec::new();
    while !text.trim_ascii_end().ends_with(b"end_header") {
        let left = LONGEST.saturating_sub(text.len() as u64);
        if (&mut *source).take(left).read_until(b'\n', &mut text)? == 0 {
            return Err(DecodeError::damaged("the PLY header has no end"));
        }
    }
    if text.last() != Some(&b'\n') {
        text.push(b'\n');
    }
    let (elements, values) = header(&text)?;
    let left = length.map(|length| length.saturating_sub(text.len() as u64));
    let mut file = File {
        source,
        coding: values.coding,
        cancel,
    };
    let named = |name: &str| elements.iter().find(|element| element.name == name);
    let splats = named("vertex").ok_or_else(|| DecodeError::damaged("the file has no splats"))?;
    if column(splats, "packed_position").is_some() {
        return packed(&mut file, &elements, sink);
    }
    let mut before = 0;
    for element in elements.iter().take_while(|one| one.name != "vertex") {
        before += element.count * file.size(element)? as u64;
        if !file.skip(element)? {
            return Err(DecodeError::damaged("the file ends too early"));
        }
    }
    let size = file.size(splats)?;
    let mut count = splats.count;
    let mut is_whole = true;
    if let Some(left) = left.filter(|_| file.coding != Coding::Text) {
        // Memory is taken for the splats that are there.
        let there = left.saturating_sub(before) / size.max(1) as u64;
        is_whole = there >= count;
        count = count.min(there);
    }
    let count = count_of(count)?;
    let columns = Columns::new(splats)?;
    let read = sink.begin(&Head {
        format: FormatId::PlySplat,
        count,
        degree: columns.degree(),
        antialiased: false,
        is_y_down: true,
    })?;
    let wanted = read.min(columns.degree());
    let went = file.rows(splats, count, |first, rows| {
        let mut part = Part {
            first,
            base: Vec::with_capacity(PART),
            harmonics: Vec::with_capacity(PART * usize::from(wanted) * 4),
        };
        rows(&mut |row| {
            part.base.push(columns.splat(row).pack());
            if wanted > 0 {
                let each = columns.rest.len() / 3;
                add_harmonics(&mut part.harmonics, wanted, |number, color| {
                    row[columns.rest[color * each + number]] as f32
                });
            }
        });
        sink.add(part)
    })?;
    Ok(went && is_whole)
}

fn column(element: &Element, name: &str) -> Option<usize> {
    let mut columns = element.properties.iter();
    columns.position(|property| property.name == name && property.list.is_none())
}

fn columns<const N: usize>(element: &Element, names: [&str; N]) -> Result<[usize; N], DecodeError> {
    let mut found = [0; N];
    for (at, name) in found.iter_mut().zip(names) {
        *at = column(element, name)
            .ok_or_else(|| DecodeError::damaged(format!("the splats have no {name}")))?;
    }
    Ok(found)
}

/// `f_rest_0` and on: all of red, then all of green, then all of blue.
fn harmonics(element: &Element) -> Vec<usize> {
    let numbered = (0..).map_while(|number| column(element, &format!("f_rest_{number}")));
    let mut found: Vec<usize> = numbered.collect();
    found.truncate(found.len() / 3 * 3);
    found
}

struct Columns {
    position: [usize; 3],
    opacity: usize,
    scale: [usize; 3],
    rotation: [usize; 4],
    color: [usize; 3],
    rest: Vec<usize>,
}

impl Columns {
    fn new(splats: &Element) -> Result<Self, DecodeError> {
        let [opacity] = columns(splats, ["opacity"])?;
        Ok(Self {
            position: columns(splats, ["x", "y", "z"])?,
            opacity,
            scale: columns(splats, ["scale_0", "scale_1", "scale_2"])?,
            rotation: columns(splats, ["rot_0", "rot_1", "rot_2", "rot_3"])?,
            color: columns(splats, ["f_dc_0", "f_dc_1", "f_dc_2"])?,
            rest: harmonics(splats),
        })
    }

    fn degree(&self) -> u8 {
        degree(self.rest.len() / 3)
    }

    fn splat(&self, row: &[f64]) -> Splat {
        let at = |column: usize| row[column] as f32;
        Splat {
            position: self.position.map(at),
            opacity: sigmoid(at(self.opacity)),
            scale: self.scale.map(at),
            rotation: self.rotation.map(at),
            color: color(self.color.map(at)),
        }
    }
}

struct File<'a> {
    source: &'a mut dyn BufRead,
    coding: Coding,
    cancel: &'a Cancel,
}

/// Passes each row of a part on.
type Rows<'a> = dyn FnMut(&mut dyn FnMut(&[f64])) + 'a;

impl File<'_> {
    /// Bytes of a row. Rows of text have no size of their own.
    fn size(&self, element: &Element) -> Result<usize, DecodeError> {
        let properties = element.properties.iter();
        let sizes = properties.map(|property| match property.list {
            None => Ok(property.kind.size()),
            Some(_) => Err(DecodeError::damaged("the splats have lists")),
        });
        sizes.sum()
    }

    fn skip(&mut self, element: &Element) -> Result<bool, DecodeError> {
        let count = usize::try_from(element.count).unwrap_or(usize::MAX);
        self.rows(element, count, |_, _| Ok(()))
    }

    /// Calls `each` for each part with the number of its first row and with what reads its rows.
    /// Returns false when they end too early.
    fn rows(
        &mut self,
        element: &Element,
        count: usize,
        mut each: impl FnMut(usize, &mut Rows<'_>) -> Result<(), DecodeError>,
    ) -> Result<bool, DecodeError> {
        let size = self.size(element)?;
        if size == 0 || count == 0 {
            return Ok(true);
        }
        let coding = self.coding;
        let mut row = vec![0.0; element.properties.len()];
        if coding != Coding::Text {
            return records(self.source, count, size, self.cancel, |first, bytes| {
                each(first, &mut |take| {
                    for record in bytes.chunks_exact(size) {
                        numbers(coding, record, element, &mut row);
                        take(&row);
                    }
                })
            });
        }
        let mut lines: Vec<Vec<u8>> = Vec::new();
        for first in (0..count).step_by(PART) {
            crate::check(self.cancel)?;
            let wanted = (count - first).min(PART);
            lines.clear();
            while lines.len() < wanted {
                let mut line = Vec::new();
                let mut rest = (&mut *self.source).take(LONGEST);
                if rest.read_until(b'\n', &mut line)? == 0 {
                    break;
                }
                if !line.trim_ascii().is_empty() {
                    lines.push(line);
                }
            }
            if !lines.is_empty() {
                each(first, &mut |take| {
                    for line in &lines {
                        numbers(coding, line, element, &mut row);
                        take(&row);
                    }
                })?;
            }
            if lines.len() < wanted {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// What is missing or no number becomes NaN, and such a splat cannot be seen.
fn numbers(coding: Coding, bytes: &[u8], element: &Element, row: &mut [f64]) {
    let mut values = Values {
        coding,
        rest: bytes,
    };
    for (value, property) in row.iter_mut().zip(&element.properties) {
        *value = values.next(property.kind).unwrap_or(f64::NAN);
    }
}

const RANGES: [&str; 12] = [
    "min_x",
    "min_y",
    "min_z",
    "max_x",
    "max_y",
    "max_z",
    "min_scale_x",
    "min_scale_y",
    "min_scale_z",
    "max_scale_x",
    "max_scale_y",
    "max_scale_z",
];
const COLORS: [&str; 6] = ["min_r", "min_g", "min_b", "max_r", "max_g", "max_b"];

/// The ranges of position, scale and colour, each from the lowest to the highest value.
type Group = [[f32; 3]; 6];

fn packed(
    file: &mut File<'_>,
    elements: &[Element],
    sink: &mut dyn Sink,
) -> Result<bool, DecodeError> {
    let damaged = || DecodeError::damaged("the groups of the packed splats make no sense");
    let ([groups, splats, ..], mut degree) = (elements, 0) else {
        return Err(damaged());
    };
    if groups.name != "chunk" || splats.name != "vertex" {
        return Err(damaged());
    }
    let count = count_of(splats.count)?;
    if groups.count != count.div_ceil(GROUP) as u64 {
        return Err(damaged());
    }
    let ranges = columns(groups, RANGES)?;
    let colors = columns(groups, COLORS).ok();
    let packed = columns(
        splats,
        [
            "packed_position",
            "packed_rotation",
            "packed_scale",
            "packed_color",
        ],
    )?;
    let mut all: Vec<Group> = Vec::new();
    let is_whole = file.rows(groups, groups.count as usize, |_, rows| {
        rows(&mut |row| {
            let three = |from: &[usize]| [0, 1, 2].map(|side| row[from[side]] as f32);
            let (low, high) = match &colors {
                Some(colors) => (three(&colors[..3]), three(&colors[3..])),
                None => ([0.0; 3], [1.0; 3]),
            };
            all.push([
                three(&ranges[..3]),
                three(&ranges[3..6]),
                three(&ranges[6..9]),
                three(&ranges[9..]),
                low,
                high,
            ]);
        });
        Ok(())
    })?;
    if !is_whole {
        return Err(damaged());
    }
    let harmonic = elements.get(2).filter(|element| element.name == "sh");
    let rest = harmonic.map(harmonics).unwrap_or_default();
    if !rest.is_empty() {
        degree = self::degree(rest.len() / 3);
    }
    let read = sink.begin(&Head {
        format: FormatId::PlySplat,
        count,
        degree,
        antialiased: false,
        is_y_down: true,
    })?;
    let is_whole = file.rows(splats, count, |first, rows| {
        let mut base = Vec::with_capacity(PART);
        rows(&mut |row| {
            let words = packed.map(|column| row[column] as u32);
            base.push(unpack(words, &all[(first + base.len()) / GROUP]).pack());
        });
        sink.add(Part {
            first,
            base,
            harmonics: Vec::new(),
        })
    })?;
    let wanted = read.min(degree);
    let Some(harmonic) = harmonic.filter(|_| is_whole && wanted > 0) else {
        return Ok(is_whole);
    };
    let each = rest.len() / 3;
    file.rows(harmonic, count, |first, rows| {
        let mut harmonics = Vec::with_capacity(PART * usize::from(wanted) * 4);
        rows(&mut |row| {
            add_harmonics(&mut harmonics, wanted, |number, color| {
                match row[rest[color * each + number]] as f32 {
                    0.0 => -4.0,
                    255.0 => 4.0,
                    value => ((value + 0.5) / 256.0 - 0.5) * 8.0,
                }
            });
        });
        sink.add(Part {
            first,
            base: Vec::new(),
            harmonics,
        })
    })
}

fn unpack([position, rotation, scale, colors]: [u32; 4], group: &Group) -> Splat {
    let part = |word: u32, shift: u32, bits: u32| {
        let most = (1_u32 << bits) - 1;
        (word >> shift & most) as f32 / most as f32
    };
    let within = |parts: [f32; 3], range: usize| {
        let (low, high) = (group[range], group[range + 1]);
        [0, 1, 2].map(|side| low[side] + (high[side] - low[side]) * parts[side])
    };
    let three = |word: u32| [part(word, 21, 11), part(word, 11, 10), part(word, 0, 11)];
    let largest = (rotation >> 30) as usize;
    let mut turn = [0.0; 4];
    let mut rest = 1.0;
    for (place, side) in (0..4).filter(|side| *side != largest).enumerate() {
        let value = part(rotation, 20 - place as u32 * 10, 10);
        turn[side] = (value - 0.5) * std::f32::consts::SQRT_2;
        rest -= turn[side] * turn[side];
    }
    turn[largest] = rest.max(0.0).sqrt();
    let color = [part(colors, 24, 8), part(colors, 16, 8), part(colors, 8, 8)];
    Splat {
        position: within(three(position), 0),
        opacity: part(colors, 0, 8),
        scale: within(three(scale), 2),
        rotation: turn,
        color: within(color, 4),
    }
}
