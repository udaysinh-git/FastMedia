//! Clips, joints, skins and shape targets.

use fm_core::{Cancel, DecodeError};
use glam::{Mat4, Vec3};

use super::data::Buffers;
use super::json;
use crate::anim::{Bend, Between, Channel, Clip, Joint, Path, Place, Rig, Skin, Target, quat};
use crate::check;

/// Numbers of all clips together. Many channels can name the same ones, so a small file could ask
/// for more than there is memory.
const MOST_NUMBERS: usize = 50_000_000;
const MOST_TARGETS: usize = 512;

/// A node of the file that is shown, and the place of its parent in the same list.
pub type Shown = (usize, Option<usize>);

pub fn place(node: &json::Node) -> Place {
    if let Some(matrix) = &node.matrix {
        return Place::Matrix(Mat4::from_cols_array(matrix));
    }
    Place::Parts {
        translation: Vec3::from_array(node.translation.unwrap_or_default()),
        rotation: quat(node.rotation.unwrap_or([0.0, 0.0, 0.0, 1.0])),
        scale: Vec3::from_array(node.scale.unwrap_or([1.0; 3])),
    }
}

/// How a part of a mesh follows joints and shapes. `None` when nothing moves its vertices.
pub fn bend(
    buffers: &Buffers<'_>,
    from: &json::Primitive,
    count: usize,
) -> Result<Option<Bend>, DecodeError> {
    let mut bend = Bend::default();
    if let (Some(joints), Some(weights)) = (from.attributes.joints_0, from.attributes.weights_0) {
        let joints = buffers.floats::<4>(joints, 0.0)?.into_iter();
        bend.joints = joints.map(|all| all.map(|joint| joint as u16)).collect();
        bend.weights = buffers.floats::<4>(weights, 0.0)?;
    }
    for target in from.targets.iter().take(MOST_TARGETS) {
        let read = |index: Option<usize>| {
            index.map_or(Ok(Vec::new()), |index| buffers.floats::<3>(index, 0.0))
        };
        let mut positions = read(target.position)?;
        if target.position.is_none() {
            // It only changes the normals.
            positions = vec![[0.0; 3]; count];
        }
        bend.targets.push(Target {
            positions,
            normals: read(target.normal)?,
        });
    }
    let is_empty = bend.joints.is_empty() && bend.targets.is_empty();
    Ok((!is_empty && bend.fits(count)).then_some(bend))
}

pub fn rig(
    buffers: &Buffers<'_>,
    shown: &[Shown],
    cancel: &Cancel,
) -> Result<Option<Rig>, DecodeError> {
    let root = buffers.root;
    let mut joint_of = vec![None; root.nodes.len()];
    for (joint, (node, _)) in shown.iter().enumerate() {
        joint_of[*node] = Some(joint);
    }
    let joint = |node: usize| joint_of.get(node).copied().flatten();
    let mut clips = Vec::new();
    let mut numbers = 0;
    for from in &root.animations {
        let mut clip = Clip {
            name: from.name.clone(),
            ..Clip::default()
        };
        for one in &from.channels {
            check(cancel)?;
            let Some(joint) = one.target.node.and_then(joint) else {
                continue;
            };
            // One channel that makes no sense leaves the others alone.
            let read = channel(buffers, from, one, joint, &mut numbers);
            let Ok(Some(channel)) = read else {
                tracing::info!(path = one.target.path, "a movement is left out");
                continue;
            };
            let end = channel.times.last().copied().unwrap_or_default();
            clip.length = clip.length.max(end);
            clip.channels.push(channel);
        }
        if !clip.channels.is_empty() {
            clips.push(clip);
        }
    }
    if clips.is_empty() {
        return Ok(None);
    }
    let joints = shown.iter().filter_map(|(node, parent)| {
        let node = root.nodes.get(*node)?;
        let usual = node.mesh.and_then(|mesh| root.meshes.get(mesh));
        let usual = usual.map(|mesh| mesh.weights.clone());
        Some(Joint {
            parent: *parent,
            place: place(node),
            weights: node.weights.clone().or(usual).unwrap_or_default(),
        })
    });
    let skins = root.skins.iter().map(|skin| {
        let back = skin
            .inverse_bind_matrices
            .and_then(|index| buffers.floats::<16>(index, 0.0).ok())
            .unwrap_or_default();
        Skin {
            joints: skin.joints.iter().map(|node| joint(*node)).collect(),
            back: back.iter().map(Mat4::from_cols_array).collect(),
        }
    });
    Ok(Some(Rig {
        clips,
        joints: joints.collect(),
        skins: skins.collect(),
    }))
}

fn channel(
    buffers: &Buffers<'_>,
    from: &json::Animation,
    one: &json::Channel,
    joint: usize,
    numbers: &mut usize,
) -> Result<Option<Channel>, DecodeError> {
    let Some(keys) = from.samplers.get(one.sampler) else {
        return Ok(None);
    };
    let count = |index: usize| buffers.accessor(index).map(|accessor| accessor.count);
    let all = count(keys.input)?.saturating_add(count(keys.output)?.saturating_mul(4));
    *numbers = numbers.saturating_add(all);
    if *numbers > MOST_NUMBERS {
        return Ok(None);
    }
    let between = match keys.interpolation.as_str() {
        "STEP" => Between::Step,
        "CUBICSPLINE" => Between::Cubic,
        _ => Between::Linear,
    };
    let times: Vec<f32> = flat(buffers.floats::<1>(keys.input, 0.0)?);
    let (path, width, values) = match one.target.path.as_str() {
        "translation" => (Path::Translation, 3, vector(buffers, keys.output)?),
        "scale" => (Path::Scale, 3, vector(buffers, keys.output)?),
        "rotation" => {
            let values = buffers.floats::<4>(keys.output, 0.0)?;
            (Path::Rotation, 4, flat(values))
        }
        "weights" => {
            let values = flat(buffers.floats::<1>(keys.output, 0.0)?);
            let per_key = match between {
                Between::Cubic => 3,
                _ => 1,
            };
            let width = values.len() / (times.len() * per_key).max(1);
            (Path::Weights, width, values)
        }
        _ => return Ok(None),
    };
    let channel = Channel {
        joint,
        path,
        between,
        times,
        values,
        width,
    };
    Ok(channel.checked())
}

fn vector(buffers: &Buffers<'_>, index: usize) -> Result<Vec<f32>, DecodeError> {
    Ok(flat(buffers.floats::<3>(index, 0.0)?))
}

fn flat<const N: usize>(rows: Vec<[f32; N]>) -> Vec<f32> {
    rows.into_iter().flatten().collect()
}
