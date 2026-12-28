//! PLY, text and binary: meshes and point clouds. Without the feature `splat` of the program a file
//! of Gaussian splats is shown as points.

use fm_core::{Cancel, DecodeError};

use crate::mesh::{fan, linear, normals, unorm};
use crate::{CHECK_EVERY, Material, Mesh, Scene, Topology, UpAxis, Warning, check, check_counts};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
}

impl Kind {
    fn new(name: &str) -> Option<Self> {
        Some(match name {
            "char" | "int8" => Self::I8,
            "uchar" | "uint8" => Self::U8,
            "short" | "int16" => Self::I16,
            "ushort" | "uint16" => Self::U16,
            "int" | "int32" => Self::I32,
            "uint" | "uint32" => Self::U32,
            "float" | "float32" => Self::F32,
            "double" | "float64" => Self::F64,
            _ => return None,
        })
    }

    pub(crate) fn size(self) -> usize {
        match self {
            Self::I8 | Self::U8 => 1,
            Self::I16 | Self::U16 => 2,
            Self::I32 | Self::U32 | Self::F32 => 4,
            Self::F64 => 8,
        }
    }

    /// The value of a full channel.
    fn full(self) -> f64 {
        match self {
            Self::I8 => 127.0,
            Self::U8 => 255.0,
            Self::I16 => 32767.0,
            Self::U16 => 65535.0,
            _ => 1.0,
        }
    }
}

pub(crate) struct Property {
    pub name: String,
    pub kind: Kind,
    /// The number of values comes first, in this kind.
    pub list: Option<Kind>,
}

pub(crate) struct Element {
    pub name: String,
    pub count: u64,
    pub properties: Vec<Property>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Coding {
    Text,
    Little,
    Big,
}

pub(crate) struct Values<'a> {
    pub coding: Coding,
    pub rest: &'a [u8],
}

impl Values<'_> {
    pub(crate) fn next(&mut self, kind: Kind) -> Option<f64> {
        if self.coding == Coding::Text {
            let word = self.word()?;
            return std::str::from_utf8(word).ok()?.parse().ok();
        }
        Some(match kind {
            Kind::I8 => i8::from_le_bytes(self.take()?).into(),
            Kind::U8 => u8::from_le_bytes(self.take()?).into(),
            Kind::I16 => i16::from_le_bytes(self.take()?).into(),
            Kind::U16 => u16::from_le_bytes(self.take()?).into(),
            Kind::I32 => i32::from_le_bytes(self.take()?).into(),
            Kind::U32 => u32::from_le_bytes(self.take()?).into(),
            Kind::F32 => f32::from_le_bytes(self.take()?).into(),
            Kind::F64 => f64::from_le_bytes(self.take()?),
        })
    }

    /// In the order of a little endian machine.
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (bytes, rest) = self.rest.split_first_chunk::<N>()?;
        self.rest = rest;
        let mut bytes = *bytes;
        if self.coding == Coding::Big {
            bytes.reverse();
        }
        Some(bytes)
    }

    fn word(&mut self) -> Option<&[u8]> {
        let text = self.rest.trim_ascii_start();
        let end = text.iter().position(u8::is_ascii_whitespace);
        let (word, rest) = text.split_at(end.unwrap_or(text.len()));
        self.rest = rest;
        (!word.is_empty()).then_some(word)
    }

    /// Passes the values of a list to `each`.
    fn list(&mut self, count: Kind, kind: Kind, mut each: impl FnMut(f64)) -> Option<()> {
        let count = self.next(count)?;
        if !(0.0..=1e9).contains(&count) {
            return None;
        }
        for _ in 0..count as u64 {
            each(self.next(kind)?);
        }
        Some(())
    }

    fn skip(&mut self, properties: &[Property]) -> Option<()> {
        for property in properties {
            match property.list {
                Some(count) => self.list(count, property.kind, |_| ())?,
                None => {
                    self.next(property.kind)?;
                }
            }
        }
        Some(())
    }
}

/// Where a property of a vertex goes.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Place {
    Position(usize),
    Normal(usize),
    Color(usize),
    /// First colour coefficient of a splat.
    Splat(usize),
    Uv(usize),
    Nowhere,
}

impl Place {
    fn new(name: &str) -> Self {
        match name {
            "x" => Self::Position(0),
            "y" => Self::Position(1),
            "z" => Self::Position(2),
            "nx" | "normal_x" => Self::Normal(0),
            "ny" | "normal_y" => Self::Normal(1),
            "nz" | "normal_z" => Self::Normal(2),
            "red" | "r" | "diffuse_red" => Self::Color(0),
            "green" | "g" | "diffuse_green" => Self::Color(1),
            "blue" | "b" | "diffuse_blue" => Self::Color(2),
            "f_dc_0" => Self::Splat(0),
            "f_dc_1" => Self::Splat(1),
            "f_dc_2" => Self::Splat(2),
            "s" | "u" | "texture_u" => Self::Uv(0),
            "t" | "v" | "texture_v" => Self::Uv(1),
            _ => Self::Nowhere,
        }
    }
}

pub fn load(bytes: &[u8], cancel: &Cancel) -> Result<Scene, DecodeError> {
    let (elements, mut values) = header(bytes)?;
    let mut mesh = Mesh::default();
    let mut is_whole = true;
    let mut has_vertices = false;
    for element in &elements {
        // Without properties nothing is stored, whatever the count says.
        if element.properties.is_empty() {
            continue;
        }
        let read = match element.name.as_str() {
            "vertex" if !has_vertices => {
                has_vertices = true;
                vertices(element, &mut values, &mut mesh, cancel)?
            }
            "face" => faces(element, &mut values, &mut mesh.indices, cancel)?,
            name => {
                if name == "tristrips" {
                    tracing::info!("the triangle strips of a PLY file are left out");
                }
                others(element, &mut values, cancel)?
            }
        };
        if !read {
            is_whole = false;
            break;
        }
    }
    if mesh.indices.is_empty() {
        mesh.topology = Topology::Points;
    } else if mesh.normals.is_empty() {
        mesh.normals = normals(&mesh.positions, &mesh.indices);
    }
    if !mesh.colors.is_empty() {
        mesh.material = Some(0);
    }
    let mut scene = Scene::plain(vec![mesh], UpAxis::usual());
    // The colours of the vertices are complete and need no tint.
    scene.materials.push(Material {
        base: [1.0; 4],
        ..Material::default()
    });
    if !is_whole {
        scene.warn(Warning::Damaged);
    }
    Ok(scene)
}

pub(crate) fn header(bytes: &[u8]) -> Result<(Vec<Element>, Values<'_>), DecodeError> {
    let damaged = |what: &str| DecodeError::damaged(format!("the PLY header {what}"));
    let mut rest = bytes;
    let mut coding = None;
    let mut elements: Vec<Element> = Vec::new();
    for number in 0..10_000 {
        let end = rest.iter().position(|byte| *byte == b'\n');
        let end = end.ok_or_else(|| damaged("has no end"))?;
        let line = String::from_utf8_lossy(&rest[..end]);
        rest = &rest[end + 1..];
        let words: Vec<&str> = line.split_whitespace().collect();
        match words[..] {
            ["ply"] if number == 0 => {}
            ["format", name, ..] => {
                coding = Some(match name {
                    "ascii" => Coding::Text,
                    "binary_little_endian" => Coding::Little,
                    "binary_big_endian" => Coding::Big,
                    _ => return Err(damaged("names an unknown format")),
                });
            }
            ["element", name, count] => elements.push(Element {
                name: name.to_owned(),
                count: count.parse().map_err(|_| damaged("has a wrong count"))?,
                properties: Vec::new(),
            }),
            ["property", ref words @ ..] => {
                let kind = |name: &str| Kind::new(name).ok_or_else(|| damaged("has a wrong type"));
                let property = match *words {
                    ["list", count, one, name] => Property {
                        name: name.to_owned(),
                        kind: kind(one)?,
                        list: Some(kind(count)?),
                    },
                    [one, name] => Property {
                        name: name.to_owned(),
                        kind: kind(one)?,
                        list: None,
                    },
                    _ => return Err(damaged("has a wrong property")),
                };
                let element = elements.last_mut();
                let element = element.ok_or_else(|| damaged("has a property of nothing"))?;
                element.properties.push(property);
            }
            ["end_header"] => {
                let coding = coding.ok_or_else(|| damaged("has no format"))?;
                return Ok((elements, Values { coding, rest }));
            }
            // Comments and names of textures.
            _ => {}
        }
    }
    Err(damaged("is too long"))
}

/// Like the next two, returns false when the file ends too early.
fn vertices(
    element: &Element,
    values: &mut Values<'_>,
    mesh: &mut Mesh,
    cancel: &Cancel,
) -> Result<bool, DecodeError> {
    let count = usize::try_from(element.count).unwrap_or(usize::MAX);
    check_counts(count, 0)?;
    let places: Vec<Place> = element
        .properties
        .iter()
        .map(|property| match property.list {
            None => Place::new(&property.name),
            Some(_) => Place::Nowhere,
        })
        .collect();
    let has = |place: Place| places.contains(&place);
    if !(0..3).all(|axis| has(Place::Position(axis))) {
        return Err(DecodeError::damaged("the vertices have no position"));
    }
    let has_normals = (0..3).all(|axis| has(Place::Normal(axis)));
    let has_colors = (0..3).all(|axis| has(Place::Color(axis)));
    let is_splat = !has_colors && (0..3).all(|axis| has(Place::Splat(axis)));
    let has_uvs = has(Place::Uv(0)) && has(Place::Uv(1));
    // No vertex takes less than three bytes.
    let room = count.min(values.rest.len() / 3);
    mesh.positions.reserve(room);
    for number in 0..count {
        if number % CHECK_EVERY == 0 {
            check(cancel)?;
        }
        let (mut position, mut normal, mut uv) = ([0.0; 3], [0.0; 3], [0.0; 2]);
        let mut color = [1.0_f32; 4];
        for (property, place) in element.properties.iter().zip(&places) {
            if let Some(count) = property.list {
                if values.list(count, property.kind, |_| ()).is_none() {
                    return Ok(false);
                }
                continue;
            }
            let Some(value) = values.next(property.kind) else {
                return Ok(false);
            };
            match *place {
                Place::Position(axis) => position[axis] = value as f32,
                Place::Normal(axis) => normal[axis] = value as f32,
                Place::Color(axis) => color[axis] = (value / property.kind.full()) as f32,
                Place::Splat(axis) if is_splat => color[axis] = (0.5 + 0.282_095 * value) as f32,
                Place::Uv(axis) => uv[axis] = value as f32,
                Place::Splat(_) | Place::Nowhere => {}
            }
        }
        mesh.positions.push(position);
        if has_normals {
            mesh.normals.push(normal);
        }
        if has_colors || is_splat {
            let [r, g, b, a] = color;
            mesh.colors
                .push([linear(r), linear(g), linear(b), a].map(unorm));
        }
        if has_uvs {
            mesh.uvs[0].push([uv[0], 1.0 - uv[1]]);
        }
    }
    Ok(true)
}

fn faces(
    element: &Element,
    values: &mut Values<'_>,
    indices: &mut Vec<u32>,
    cancel: &Cancel,
) -> Result<bool, DecodeError> {
    let is_corners = |property: &Property| {
        property.list.is_some() && matches!(&*property.name, "vertex_indices" | "vertex_index")
    };
    let Some(at) = element.properties.iter().position(is_corners) else {
        return others(element, values, cancel);
    };
    let (before, rest) = element.properties.split_at(at);
    let (corners, after) = (&rest[0], &rest[1..]);
    let count = corners.list.unwrap_or(corners.kind);
    let mut polygon = Vec::new();
    for number in 0..element.count {
        if number % CHECK_EVERY as u64 == 0 {
            check(cancel)?;
            check_counts(0, indices.len())?;
        }
        polygon.clear();
        let mut read = || {
            values.skip(before)?;
            // A number that is no index becomes one that does not exist.
            values.list(count, corners.kind, |index| {
                polygon.push(if index >= 0.0 { index as u32 } else { u32::MAX });
            })?;
            values.skip(after)
        };
        if read().is_none() {
            return Ok(false);
        }
        fan(&polygon, indices);
    }
    Ok(true)
}

fn others(
    element: &Element,
    values: &mut Values<'_>,
    cancel: &Cancel,
) -> Result<bool, DecodeError> {
    for number in 0..element.count {
        if number % CHECK_EVERY as u64 == 0 {
            check(cancel)?;
        }
        if values.skip(&element.properties).is_none() {
            return Ok(false);
        }
    }
    Ok(true)
}
