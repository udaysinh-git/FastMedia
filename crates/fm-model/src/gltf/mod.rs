//! glTF 2.0, as JSON with files beside it and as GLB. Compressed geometry is left out.

mod data;
mod json;
mod motion;

use fm_core::{Cancel, DecodeError, FormatId};
use glam::Mat4;

use self::data::{Buffers, resource};
use self::json::{Root, TextureInfo};
use crate::mesh::unorm;
use crate::texture::{self, Job};
use crate::{
    AlphaMode, Files, Material, Mesh, Node, Scene, Texture, TextureRef, Topology, Warning, Wrap,
    check, check_counts,
};

/// Without these the shapes are wrong or not there at all.
const NOT_READ: [&str; 3] = [
    "KHR_draco_mesh_compression",
    "EXT_meshopt_compression",
    "KHR_meshopt_compression",
];
/// Meshes at their places.
const MAX_PLACES: usize = 200_000;
const MAX_TEXTURES: usize = 1024;

pub fn load(bytes: &[u8], files: &dyn Files, cancel: &Cancel) -> Result<Scene, DecodeError> {
    let (json, binary) = if bytes.starts_with(b"glTF") {
        chunks(bytes)?
    } else {
        (bytes, None)
    };
    let json = json.strip_prefix(b"\xef\xbb\xbf").unwrap_or(json);
    let root: Root = serde_json::from_slice(json)
        .map_err(|error| DecodeError::damaged(format!("glTF: {error}")))?;
    let mut required = root.extensions_required.iter();
    if let Some(name) = required.find(|name| NOT_READ.contains(&name.as_str())) {
        let detail = format!("the model uses {name}, which FastMedia cannot read yet");
        return Err(DecodeError::unsupported(FormatId::Gltf, detail));
    }
    if !root.extensions_required.is_empty() {
        tracing::info!(names = ?root.extensions_required, "the model asks for extensions");
    }
    let buffers = Buffers::new(&root, binary, files)?;
    let mut scene = Scene::default();
    let ranges = meshes(&buffers, &mut scene, cancel)?;
    let shown;
    (scene.nodes, shown) = nodes(&buffers, &ranges);
    scene.rig = motion::rig(&buffers, &shown, cancel)?;
    let textures = textures(&buffers, &mut scene, files, cancel);
    check(cancel)?;
    let materials = root.materials.iter();
    scene.materials = materials.map(|from| material(from, &textures)).collect();
    // For meshes without one: that of the specification.
    scene.materials.push(Material {
        base: [1.0; 4],
        metallic: 0.0,
        roughness: 0.8,
        double_sided: false,
        ..Material::default()
    });
    Ok(scene)
}

/// The JSON and the first buffer of a GLB file.
fn chunks(bytes: &[u8]) -> Result<(&[u8], Option<&[u8]>), DecodeError> {
    let word = |at: usize| -> Option<u32> {
        let bytes = bytes.get(at..)?.first_chunk::<4>()?;
        Some(u32::from_le_bytes(*bytes))
    };
    if word(4) != Some(2) {
        let detail = "only version 2 of glTF is read";
        return Err(DecodeError::unsupported(FormatId::Glb, detail));
    }
    let mut at = 12;
    let (mut json, mut binary) = (None, None);
    while let (Some(length), Some(kind)) = (word(at), word(at + 4)) {
        let start = at + 8;
        let end = start.saturating_add(length as usize);
        // What is missing at the end shows in the accessors.
        let chunk = &bytes[start..end.min(bytes.len())];
        match kind {
            0x4E4F_534A => json = json.or(Some(chunk)),
            0x004E_4942 => binary = binary.or(Some(chunk)),
            _ => {}
        }
        let Some(next) = end.checked_next_multiple_of(4) else {
            break;
        };
        at = next;
        if at >= bytes.len() {
            break;
        }
    }
    let json = json.ok_or_else(|| DecodeError::damaged("glTF: the description is not there"))?;
    Ok((json, binary))
}

/// Fills in the meshes, one for each primitive. Returns the first and the last one of each mesh of
/// the file.
fn meshes(
    buffers: &Buffers<'_>,
    scene: &mut Scene,
    cancel: &Cancel,
) -> Result<Vec<std::ops::Range<usize>>, DecodeError> {
    let (mut vertices, mut indices) = (0_usize, 0_usize);
    let mut ranges = Vec::new();
    let plain = buffers.root.materials.len();
    for from in &buffers.root.meshes {
        let first = scene.meshes.len();
        for primitive in &from.primitives {
            check(cancel)?;
            let Some(position) = primitive.attributes.position else {
                continue;
            };
            // Many primitives can name the same numbers, so they count each time.
            vertices = vertices.saturating_add(buffers.accessor(position)?.count);
            if let Some(index) = primitive.indices {
                indices = indices.saturating_add(buffers.accessor(index)?.count);
            }
            check_counts(vertices, indices)?;
            let positions = buffers.floats::<3>(position, 0.0)?;
            let wanted = &primitive.attributes;
            let uvs = |index: Option<usize>| {
                index.map_or(Ok(Vec::new()), |index| buffers.floats::<2>(index, 0.0))
            };
            let normals = wanted.normal.map(|index| buffers.floats::<3>(index, 0.0));
            let colors = wanted.color_0.map(|index| buffers.floats::<4>(index, 1.0));
            let list = match primitive.indices {
                Some(index) => buffers.indices(index)?,
                None => (0..positions.len() as u32).collect(),
            };
            let (topology, list) = lists(primitive.mode.unwrap_or(4), list);
            // Without a clip nothing moves, and the numbers would only take room.
            let bend = if buffers.root.animations.is_empty() {
                None
            } else {
                for target in &primitive.targets {
                    let count = target.position.map(|index| buffers.accessor(index));
                    let count = count.transpose()?.map_or(0, |accessor| accessor.count);
                    vertices = vertices.saturating_add(count);
                }
                check_counts(vertices, indices)?;
                motion::bend(buffers, primitive, positions.len())?
            };
            scene.meshes.push(Mesh {
                topology,
                normals: normals.transpose()?.unwrap_or_default(),
                uvs: [uvs(wanted.texcoord_0)?, uvs(wanted.texcoord_1)?],
                colors: colors
                    .transpose()?
                    .unwrap_or_default()
                    .into_iter()
                    .map(|color| color.map(unorm))
                    .collect(),
                positions,
                indices: list,
                material: Some(primitive.material.unwrap_or(plain)),
                bend,
                ..Mesh::default()
            });
        }
        ranges.push(first..scene.meshes.len());
    }
    Ok(ranges)
}

/// Turns strips, fans and loops into plain lists.
fn lists(mode: u32, from: Vec<u32>) -> (Topology, Vec<u32>) {
    let mut out = Vec::new();
    match mode {
        0 => (Topology::Points, from),
        1 => (Topology::Lines, from),
        2 | 3 => {
            out.extend(from.windows(2).flatten());
            if let (2, [first, .., last]) = (mode, &from[..]) {
                out.extend([*last, *first]);
            }
            (Topology::Lines, out)
        }
        5 => {
            for (number, corners) in from.windows(3).enumerate() {
                let turn = number % 2;
                // Every second triangle runs the other way round.
                out.extend([corners[0], corners[1 + turn], corners[2 - turn]]);
            }
            (Topology::Triangles, out)
        }
        6 => {
            crate::mesh::fan(&from, &mut out);
            (Topology::Triangles, out)
        }
        _ => (Topology::Triangles, from),
    }
}

/// Multiplies the hierarchy out. A node counts once, so a circle ends. The second list has every
/// node that is shown, a parent before its children.
fn nodes(
    buffers: &Buffers<'_>,
    ranges: &[std::ops::Range<usize>],
) -> (Vec<Node>, Vec<motion::Shown>) {
    let root = buffers.root;
    let roots = root.scenes.get(root.scene.unwrap_or(0));
    let roots = match roots {
        Some(scene) => scene.nodes.clone(),
        None => {
            let children: std::collections::HashSet<_> =
                root.nodes.iter().flat_map(|node| &node.children).collect();
            let all = 0..root.nodes.len();
            all.filter(|index| !children.contains(index)).collect()
        }
    };
    let mut worlds: Vec<Option<Mat4>> = vec![None; root.nodes.len()];
    let mut order = Vec::new();
    let mut open: Vec<_> = roots
        .into_iter()
        .map(|node| (node, Mat4::IDENTITY, None))
        .collect();
    open.reverse();
    while let Some((index, parent, above)) = open.pop() {
        let (Some(node), Some(world)) = (root.nodes.get(index), worlds.get_mut(index)) else {
            continue;
        };
        if world.is_some() {
            continue;
        }
        let moved = parent * motion::place(node).matrix();
        *world = Some(moved);
        let joint = order.len();
        order.push((index, above));
        let children = node.children.iter().rev();
        open.extend(children.map(|child| (*child, moved, Some(joint))));
    }
    let mut nodes = Vec::new();
    let mut places = 0;
    for (joint, (index, _)) in order.iter().copied().enumerate() {
        let node = &root.nodes[index];
        let Some(meshes) = node.mesh.and_then(|mesh| ranges.get(mesh)) else {
            continue;
        };
        places += meshes.len();
        if places > MAX_PLACES {
            tracing::warn!("the model has too many parts, the rest is left out");
            break;
        }
        let rest = node.skin.and_then(|skin| rest_pose(buffers, skin, &worlds));
        let world = rest.or(worlds[index]).unwrap_or(Mat4::IDENTITY);
        nodes.push(Node {
            world,
            meshes: meshes.clone().collect(),
            joint: Some(joint),
            skin: node.skin,
        });
    }
    (nodes, order)
}

/// A skinned mesh stands where its bones are and not where its node is. In the pose in which it was
/// made, all bones move it alike, so the first one stands for all.
fn rest_pose(buffers: &Buffers<'_>, skin: usize, worlds: &[Option<Mat4>]) -> Option<Mat4> {
    let skin = buffers.root.skins.get(skin)?;
    let bone = worlds.get(*skin.joints.first()?).copied().flatten()?;
    let back = match skin.inverse_bind_matrices {
        Some(index) => {
            let matrices = buffers.floats::<16>(index, 0.0).ok()?;
            Mat4::from_cols_array(matrices.first()?)
        }
        None => Mat4::IDENTITY,
    };
    Some(bone * back)
}

/// The place of each texture of the file in the scene, `None` for one that is missing.
fn textures(
    buffers: &Buffers<'_>,
    scene: &mut Scene,
    files: &dyn Files,
    cancel: &Cancel,
) -> Vec<Option<usize>> {
    let root = buffers.root;
    let listed = &root.textures[..root.textures.len().min(MAX_TEXTURES)];
    let source = |texture: &json::Texture| {
        let webp = texture.extensions.webp.as_ref();
        webp.and_then(|webp| webp.source).or(texture.source)
    };
    // Several textures can use one picture.
    let mut wanted: Vec<usize> = listed.iter().filter_map(source).collect();
    wanted.sort_unstable();
    wanted.dedup();
    let jobs = wanted.iter().map(|index| {
        let image = root.images.get(*index);
        let uri = image.and_then(|image| image.uri.as_deref());
        let bytes = match (uri, image.and_then(|image| image.buffer_view)) {
            (Some(uri), _) => resource(uri, files),
            (None, Some(view)) => buffers.view(view).map(|(bytes, _)| bytes.to_vec()),
            (None, None) => Err(DecodeError::damaged("glTF: a picture is not listed")),
        };
        let name = uri.filter(|uri| !uri.starts_with("data:"));
        Job {
            name: name.map_or_else(|| format!("picture {index}"), data::unescape),
            bytes,
        }
    });
    let jobs: Vec<Job> = jobs.collect();
    let names: Vec<String> = jobs.iter().map(|job| job.name.clone()).collect();
    let pictures = texture::decode_all(jobs, cancel);
    for (name, picture) in names.iter().zip(&pictures) {
        if let Err(error) = picture {
            tracing::info!(%error, name, "a texture is missing");
            scene.warn(Warning::MissingTexture(name.clone()));
        }
    }
    let mut places = Vec::new();
    for texture in listed {
        let at = source(texture).and_then(|index| wanted.binary_search(&index).ok());
        let Some(Ok(pixels)) = at.and_then(|at| pictures.get(at)) else {
            places.push(None);
            continue;
        };
        let sampler = texture.sampler.and_then(|index| root.samplers.get(index));
        let wrap = |wrap: Option<u32>| match wrap {
            Some(33071) => Wrap::Clamp,
            Some(33648) => Wrap::Mirror,
            _ => Wrap::Repeat,
        };
        scene.textures.push(Texture {
            pixels: pixels.clone(),
            wrap: sampler.map_or([Wrap::Repeat; 2], |sampler| {
                [wrap(sampler.wrap_s), wrap(sampler.wrap_t)]
            }),
            nearest: sampler.is_some_and(|sampler| sampler.mag_filter == Some(9728)),
        });
        places.push(Some(scene.textures.len() - 1));
    }
    places
}

fn material(from: &json::Material, textures: &[Option<usize>]) -> Material {
    let find = |info: Option<&TextureInfo>| {
        let info = info?;
        let transform = info.extensions.transform.as_ref();
        Some(TextureRef {
            texture: (*textures.get(info.index)?)?,
            uv: transform
                .and_then(|transform| transform.tex_coord)
                .unwrap_or(info.tex_coord),
        })
    };
    let pbr = &from.pbr_metallic_roughness;
    let (normal, occlusion) = (&from.normal_texture, &from.occlusion_texture);
    let mut base = pbr.base_color_factor.unwrap_or([1.0; 4]);
    let mut base_info = pbr.base_color_texture.as_ref();
    let mut metallic = pbr.metallic_factor.unwrap_or(1.0);
    let mut roughness = pbr.roughness_factor.unwrap_or(1.0);
    // The older kind of material. Its highlights have no colour here.
    if let Some(old) = &from.extensions.specular_glossiness {
        base = old.diffuse_factor.unwrap_or([1.0; 4]);
        base_info = old.diffuse_texture.as_ref();
        metallic = 0.0;
        roughness = 1.0 - old.glossiness_factor.unwrap_or(1.0);
    }
    let mut alpha = match from.alpha_mode.as_deref() {
        Some("MASK") => AlphaMode::Mask(from.alpha_cutoff.unwrap_or(0.5)),
        Some("BLEND") => AlphaMode::Blend,
        _ => AlphaMode::Opaque,
    };
    if let Some(glass) = &from.extensions.transmission
        && glass.transmission_factor > 0.0
    {
        base[3] *= 1.0 - 0.75 * glass.transmission_factor.min(1.0);
        alpha = AlphaMode::Blend;
    }
    let strength = from.extensions.emissive_strength.as_ref();
    let strength = strength.and_then(|value| value.emissive_strength);
    let uv_transform = base_info
        .and_then(|info| info.extensions.transform.as_ref())
        .map_or(Material::default().uv_transform, |transform| {
            let [x, y] = transform.scale.unwrap_or([1.0; 2]);
            let (sin, cos) = transform.rotation.sin_cos();
            let [left, top] = transform.offset;
            [[cos * x, sin * y, left], [-sin * x, cos * y, top]]
        });
    Material {
        base,
        base_map: find(base_info),
        metallic,
        roughness,
        metal_rough_map: find(pbr.metallic_roughness_texture.as_ref()),
        normal_scale: normal.as_ref().and_then(|info| info.scale).unwrap_or(1.0),
        normal_map: find(normal.as_ref()),
        occlusion_strength: occlusion
            .as_ref()
            .and_then(|info| info.strength)
            .unwrap_or(1.0),
        occlusion_map: find(occlusion.as_ref()),
        emissive: from
            .emissive_factor
            .map(|value| value * strength.unwrap_or(1.0)),
        emissive_map: find(from.emissive_texture.as_ref()),
        alpha,
        double_sided: from.double_sided,
        unlit: from.extensions.unlit.is_some(),
        uv_transform,
    }
}
