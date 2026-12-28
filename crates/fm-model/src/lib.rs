//! 3D scene data, importers and camera maths. No GPU code.
//!
//! [`open`] reads a file from disk, [`load`] takes its bytes and asks [`Files`] for the textures
//! and buffers beside it. Both check the [`Cancel`] often and return an error for a damaged file.
//! Files of Gaussian splats come in parts, see [`splat`].
//! What a loader leaves out is in [`Scene::warnings`] or in the log.

mod anim;
mod camera;
mod check;
mod files;
mod gltf;
mod measure;
mod mesh;
mod obj;
mod ply;
mod scene;
pub mod splat;
mod stl;
mod texture;

use std::path::Path;

use fm_core::{Cancel, DecodeError, FormatId, sniff, tune};

pub use anim::{Bend, Bent, Clip, Pose, Rig};
pub use camera::{Orbit, Ray, Touch, notch};
pub use files::{Beside, Files, Folder, ReadBeside};
pub use glam;
pub use measure::{Unit, length_text, size_text};
pub use scene::{
    Aabb, AlphaMode, Material, Mesh, Node, Scene, Texture, TextureRef, Topology, UpAxis, Warning,
    Wrap,
};

/// Larger files are refused.
fn max_file() -> u64 {
    tune::MODEL_MB.bytes()
}
/// Of all meshes of a file together.
const MAX_VERTICES: usize = 60_000_000;
const MAX_INDICES: usize = 300_000_000;
/// Lines, triangles or vertices between two looks at the [`Cancel`].
const CHECK_EVERY: usize = 1 << 14;

/// Reads a model and the files that belong to it.
pub fn open(path: &Path, cancel: &Cancel) -> Result<Scene, DecodeError> {
    let bytes = files::read(path, max_file(), cancel)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let folder = Folder::new(path.parent().unwrap_or(Path::new("")), cancel);
    load(&name, &bytes, &folder, cancel)
}

/// Finds the format from the content and the name.
pub fn load(
    name: &str,
    bytes: &[u8],
    files: &dyn Files,
    cancel: &Cancel,
) -> Result<Scene, DecodeError> {
    let format = match sniff(bytes, Some(name)).format {
        found @ (FormatId::Glb
        | FormatId::Gltf
        | FormatId::Obj
        | FormatId::Stl
        | FormatId::Ply
        | FormatId::PlySplat) => found,
        // The free text at the start of a binary STL can look like anything.
        other => FormatId::from_name(name).unwrap_or(other),
    };
    let mut scene = match format {
        FormatId::Glb | FormatId::Gltf => gltf::load(bytes, files, cancel)?,
        FormatId::Obj => obj::load(bytes, files, cancel)?,
        FormatId::Stl => stl::load(bytes, cancel)?,
        FormatId::Ply | FormatId::PlySplat => ply::load(bytes, cancel)?,
        other => {
            let detail = "FastMedia has no loader for this kind of model";
            return Err(DecodeError::unsupported(other, detail));
        }
    };
    scene.finish(cancel)?;
    Ok(scene)
}

fn check(cancel: &Cancel) -> Result<(), DecodeError> {
    if cancel.is_cancelled() {
        return Err(DecodeError::Cancelled);
    }
    Ok(())
}

fn check_counts(vertices: usize, indices: usize) -> Result<(), DecodeError> {
    let limit = |needed: usize, allowed: usize| {
        if needed > allowed {
            return Err(DecodeError::TooLarge {
                needed: needed as u64,
                allowed: allowed as u64,
            });
        }
        Ok(())
    };
    limit(vertices, MAX_VERTICES)?;
    limit(indices, MAX_INDICES)
}

#[cfg(test)]
mod tests;
