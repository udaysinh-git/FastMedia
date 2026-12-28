//! OBJ with its material lists. Curves and smoothing groups are left out.

use std::collections::HashMap;

use fm_core::{Cancel, DecodeError};

use crate::mesh::{FastMap, fan, linear, normals, unorm};
use crate::texture::{self, Job};
use crate::{
    AlphaMode, CHECK_EVERY, Files, Material, Mesh, Scene, Texture, TextureRef, Topology, UpAxis,
    Warning, Wrap, check, check_counts,
};

/// Stands for a corner without a texture coordinate or a normal.
const NONE: u32 = u32::MAX;

/// Position, texture coordinate and normal.
type Corner = [u32; 3];

#[derive(Default)]
struct Data {
    positions: Vec<[f32; 3]>,
    /// As long as `positions` as soon as one vertex has a colour.
    colors: Vec<[u16; 4]>,
    uvs: Vec<[f32; 2]>,
    normals: Vec<[f32; 3]>,
}

/// The faces and lines of one material.
#[derive(Default)]
struct Group {
    material: Option<String>,
    known: FastMap<Corner, u32>,
    corners: Vec<Corner>,
    triangles: Vec<u32>,
    lines: Vec<u32>,
}

impl Group {
    fn add(&mut self, corner: Corner) -> u32 {
        *self.known.entry(corner).or_insert_with(|| {
            self.corners.push(corner);
            self.corners.len() as u32 - 1
        })
    }
}

pub fn load(bytes: &[u8], files: &dyn Files, cancel: &Cancel) -> Result<Scene, DecodeError> {
    let mut data = Data::default();
    let mut groups = vec![Group::default()];
    let mut by_name: HashMap<String, usize> = HashMap::new();
    let mut current = 0;
    let mut lists: Vec<String> = Vec::new();
    let mut is_whole = true;
    let mut polygon = Vec::new();
    let mut number = 0;
    lines(bytes, |line| {
        number += 1;
        if number % CHECK_EVERY == 0 {
            check(cancel)?;
            let vertices = groups.iter().map(|group| group.corners.len()).sum();
            let indices = groups.iter().map(|group| group.triangles.len()).sum();
            check_counts(data.positions.len().max(vertices), indices)?;
        }
        let (verb, rest) = split(line);
        match verb {
            b"v" => is_whole &= vertex(rest, &mut data),
            b"vt" => {
                let [u, v, _] = floats(rest).unwrap_or_default();
                data.uvs.push([u, 1.0 - v]);
            }
            b"vn" => data.normals.push(floats(rest).unwrap_or_default()),
            b"f" | b"l" => {
                let group = &mut groups[current];
                polygon.clear();
                for word in words(rest) {
                    match corner(word, &data) {
                        Some(corner) => polygon.push(group.add(corner)),
                        None => is_whole = false,
                    }
                }
                if verb == b"f" {
                    fan(&polygon, &mut group.triangles);
                } else {
                    group.lines.extend(polygon.windows(2).flatten());
                }
            }
            b"usemtl" => {
                let name = text(rest);
                current = *by_name.entry(name).or_insert_with_key(|name| {
                    groups.push(Group {
                        material: Some(name.clone()),
                        ..Group::default()
                    });
                    groups.len() - 1
                });
            }
            b"mtllib" => lists.push(text(rest)),
            _ => {}
        }
        Ok(())
    })?;
    let mut library = Library::default();
    let mut missing = Vec::new();
    lists.dedup();
    for list in &lists {
        match files.read(list) {
            Ok(bytes) => library.read(&bytes)?,
            Err(DecodeError::Cancelled) => return Err(DecodeError::Cancelled),
            Err(_) => missing.push(Warning::MissingFile(list.clone())),
        }
    }
    let smooth = smooth(&data, &groups);
    let mut meshes = Vec::new();
    for group in groups {
        check(cancel)?;
        let material = group.material.as_ref();
        let material = material.and_then(|name| library.by_name.get(name).copied());
        meshes.extend(build(group, material, &data, &smooth));
    }
    let mut scene = Scene::plain(meshes, UpAxis::usual());
    scene.materials = library.materials;
    scene.warnings = missing;
    if !is_whole {
        scene.warn(Warning::Damaged);
    }
    textures(&mut scene, library.maps, files, cancel);
    check(cancel)?;
    Ok(scene)
}

/// Calls `each` with every line, joined where one ends in a backslash.
fn lines(
    bytes: &[u8],
    mut each: impl FnMut(&[u8]) -> Result<(), DecodeError>,
) -> Result<(), DecodeError> {
    let mut joined = Vec::new();
    for line in bytes.split(|byte| *byte == b'\n') {
        let line = line.trim_ascii();
        if let Some(start) = line.strip_suffix(b"\\") {
            joined.extend_from_slice(start);
            joined.push(b' ');
        } else if joined.is_empty() {
            each(line)?;
        } else {
            joined.extend_from_slice(line);
            each(&joined)?;
            joined.clear();
        }
    }
    Ok(())
}

fn split(line: &[u8]) -> (&[u8], &[u8]) {
    let end = line.iter().position(u8::is_ascii_whitespace);
    let (verb, rest) = line.split_at(end.unwrap_or(line.len()));
    (verb, rest.trim_ascii())
}

fn words(line: &[u8]) -> impl Iterator<Item = &[u8]> {
    let words = line.split(u8::is_ascii_whitespace);
    words.filter(|word| !word.is_empty())
}

fn text(line: &[u8]) -> String {
    String::from_utf8_lossy(line).into_owned()
}

fn number(word: &[u8]) -> Option<f32> {
    std::str::from_utf8(word).ok()?.parse().ok()
}

/// Missing ones are 0, as long as the first one is there.
fn floats(line: &[u8]) -> Option<[f32; 3]> {
    let mut values = words(line).map(number);
    let first = values.next()??;
    let mut next = || values.next().flatten().unwrap_or(0.0);
    Some([first, next(), next()])
}

fn vertex(line: &[u8], data: &mut Data) -> bool {
    let mut values = [0.0; 7];
    let mut count = 0;
    for (value, word) in values.iter_mut().zip(words(line)) {
        *value = number(word).unwrap_or(f32::NAN);
        count += 1;
    }
    let [x, y, z, ..] = values;
    data.positions.push([x, y, z]);
    // Three more are a colour. A single fourth one is a weight that only curves use.
    if count >= 6 {
        let [r, g, b] = if count == 7 {
            [values[4], values[5], values[6]]
        } else {
            [values[3], values[4], values[5]]
        };
        let white = [u16::MAX; 4];
        data.colors.resize(data.positions.len() - 1, white);
        data.colors
            .push([linear(r), linear(g), linear(b), 1.0].map(unorm));
    } else if !data.colors.is_empty() {
        data.colors.push([u16::MAX; 4]);
    }
    count >= 3
}

/// `7`, `7/2`, `7//3` or `7/2/3`, counted from 1 or backwards from the last one.
fn corner(word: &[u8], data: &Data) -> Option<Corner> {
    let mut parts = word.split(|byte| *byte == b'/');
    let mut index = |count: usize| -> Option<Option<u32>> {
        let part = parts.next().unwrap_or_default();
        if part.is_empty() {
            return Some(None);
        }
        let index: i64 = std::str::from_utf8(part).ok()?.parse().ok()?;
        let index = if index < 0 {
            index + count as i64
        } else {
            index - 1
        };
        let index = usize::try_from(index).ok().filter(|index| *index < count);
        Some(index.map(|index| index as u32))
    };
    let position = index(data.positions.len())??;
    let uv = index(data.uvs.len())?.unwrap_or(NONE);
    let normal = index(data.normals.len())?.unwrap_or(NONE);
    Some([position, uv, normal])
}

/// Normals for the faces that have none, one for each position.
fn smooth(data: &Data, groups: &[Group]) -> Vec<[f32; 3]> {
    let mut bare = Vec::new();
    for group in groups {
        for corners in group.triangles.as_chunks::<3>().0 {
            let corners = [0, 1, 2].map(|at| group.corners[corners[at] as usize]);
            if corners.iter().any(|corner| corner[2] == NONE) {
                bare.extend(corners.map(|corner| corner[0]));
            }
        }
    }
    if bare.is_empty() {
        return Vec::new();
    }
    normals(&data.positions, &bare)
}

fn build(
    group: Group,
    material: Option<usize>,
    data: &Data,
    smooth: &[[f32; 3]],
) -> impl Iterator<Item = Mesh> {
    let corners = &group.corners;
    let has_uvs = corners.iter().any(|corner| corner[1] != NONE);
    let mesh = Mesh {
        positions: corners
            .iter()
            .map(|corner| data.positions[corner[0] as usize])
            .collect(),
        normals: corners
            .iter()
            .map(|[position, _, normal]| {
                let own = data.normals.get(*normal as usize);
                let normal = own.or(smooth.get(*position as usize));
                normal.copied().unwrap_or_default()
            })
            .collect(),
        uvs: [
            if has_uvs {
                corners
                    .iter()
                    .map(|corner| data.uvs.get(corner[1] as usize).copied())
                    .map(Option::unwrap_or_default)
                    .collect()
            } else {
                Vec::new()
            },
            Vec::new(),
        ],
        colors: corners
            .iter()
            .filter_map(|corner| data.colors.get(corner[0] as usize).copied())
            .collect(),
        material,
        ..Mesh::default()
    };
    let lines = (!group.lines.is_empty()).then(|| Mesh {
        topology: Topology::Lines,
        indices: group.lines,
        ..mesh.clone()
    });
    let faces = (!group.triangles.is_empty()).then_some(Mesh {
        indices: group.triangles,
        ..mesh
    });
    faces.into_iter().chain(lines)
}

/// The files of the maps of one material.
#[derive(Default)]
struct Maps {
    base: Option<String>,
    normal: Option<String>,
    emissive: Option<String>,
    alpha: Option<String>,
}

#[derive(Default)]
struct Library {
    materials: Vec<Material>,
    maps: Vec<Maps>,
    by_name: HashMap<String, usize>,
}

impl Library {
    fn read(&mut self, bytes: &[u8]) -> Result<(), DecodeError> {
        lines(bytes, |line| {
            let (verb, rest) = split(line);
            if verb == b"newmtl" {
                self.by_name.insert(text(rest), self.materials.len());
                self.materials.push(Material::default());
                self.maps.push(Maps::default());
                return Ok(());
            }
            let (Some(material), Some(maps)) = (self.materials.last_mut(), self.maps.last_mut())
            else {
                return Ok(());
            };
            let first = || words(rest).next().and_then(number);
            match verb.to_ascii_lowercase().as_slice() {
                b"kd" => {
                    if let Some([r, g, b]) = floats(rest) {
                        let alpha = material.base[3];
                        material.base = [r, g, b, alpha];
                    }
                }
                b"ke" => material.emissive = floats(rest).unwrap_or_default(),
                // The exponent of the old highlight as a roughness.
                b"ns" => {
                    if let Some(shine) = first() {
                        let roughness = (2.0 / (shine.max(0.0) + 2.0)).powf(0.25);
                        material.roughness = roughness.clamp(0.05, 1.0);
                    }
                }
                b"pr" => material.roughness = first().unwrap_or(0.6).clamp(0.0, 1.0),
                b"pm" => material.metallic = first().unwrap_or(0.0).clamp(0.0, 1.0),
                b"d" => opacity(material, first()),
                b"tr" => opacity(material, first().map(|clear| 1.0 - clear)),
                b"map_kd" => maps.base = file(rest),
                b"map_ke" => maps.emissive = file(rest),
                b"map_d" => maps.alpha = file(rest),
                b"norm" | b"map_kn" => maps.normal = file(rest),
                _ => {}
            }
            Ok(())
        })
    }
}

fn opacity(material: &mut Material, opacity: Option<f32>) {
    // 0 is a common mistake of programs that mean the opposite.
    if let Some(opacity) = opacity.filter(|opacity| *opacity > 0.0) {
        material.base[3] = opacity.min(1.0);
        if opacity < 1.0 {
            material.alpha = AlphaMode::Blend;
        }
    }
}

/// The name after the options of a map, which may contain spaces.
fn file(line: &[u8]) -> Option<String> {
    let line = text(line);
    let mut rest = line.trim();
    while rest.starts_with('-') {
        let (option, mut after) = rest.split_once(char::is_whitespace)?;
        after = after.trim_start();
        // Three numbers of which the last two may be missing, two numbers, or one word.
        let (least, most) = match option {
            "-o" | "-s" | "-t" => (0, 3),
            "-mm" => (2, 2),
            _ => (1, 1),
        };
        for at in 0..most {
            let Some((word, next)) = after.split_once(char::is_whitespace) else {
                break;
            };
            if at >= least && word.parse::<f32>().is_err() {
                break;
            }
            after = next.trim_start();
        }
        rest = after;
    }
    (!rest.is_empty()).then(|| rest.to_owned())
}

fn textures(scene: &mut Scene, maps: Vec<Maps>, files: &dyn Files, cancel: &Cancel) {
    let mut names: Vec<String> = Vec::new();
    let mut place = |name: Option<String>| {
        let name = name?;
        let known = names.iter().position(|other| *other == name);
        Some(known.unwrap_or_else(|| {
            names.push(name);
            names.len() - 1
        }))
    };
    let maps: Vec<_> = maps
        .into_iter()
        .map(|maps| {
            if maps.alpha.is_some() && maps.alpha != maps.base {
                tracing::info!("a separate picture for the transparency is left out");
            }
            [maps.base, maps.normal, maps.emissive].map(&mut place)
        })
        .collect();
    let jobs = names.iter().map(|name| Job {
        name: name.clone(),
        bytes: files.read(name),
    });
    let decoded = texture::decode_all(jobs.collect(), cancel);
    let mut places = Vec::new();
    for (name, pixels) in names.into_iter().zip(decoded) {
        places.push(match pixels {
            Ok(pixels) => {
                scene.textures.push(Texture {
                    pixels,
                    wrap: [Wrap::Repeat; 2],
                    nearest: false,
                });
                Some(scene.textures.len() - 1)
            }
            Err(error) => {
                tracing::info!(%error, name, "a texture is missing");
                scene.warn(Warning::MissingTexture(name));
                None
            }
        });
    }
    for (material, maps) in scene.materials.iter_mut().zip(maps) {
        let [base, normal, emissive] = maps.map(|at| {
            let texture = places.get(at?).copied().flatten()?;
            Some(TextureRef { texture, uv: 0 })
        });
        if let Some(base) = base {
            // Many files have a black colour beside a picture that replaces it.
            if material.base[..3] == [0.0; 3] {
                material.base = [1.0, 1.0, 1.0, material.base[3]];
            }
            if texture::has_alpha(&scene.textures[base.texture].pixels)
                && material.alpha == AlphaMode::Opaque
            {
                material.alpha = AlphaMode::Mask(0.5);
            }
        }
        if emissive.is_some() && material.emissive == [0.0; 3] {
            material.emissive = [1.0; 3];
        }
        material.base_map = base;
        material.normal_map = normal;
        material.emissive_map = emissive;
    }
}
