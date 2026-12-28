//! Moving models at a fixed time on WARP, lavapipe and Metal. The numbers behind the poses are
//! checked in fm-model, these pictures are for the way to the screen.

// The setting in clippy.toml covers only the test functions themselves.
#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::sync::Arc;

use fm_3d::{GpuModel, Look, Posed, Renderer, shot};
use fm_core::Cancel;
use fm_gpu_test::{Image, Limit, assert_reference, headless};
use fm_model::Orbit;

const SIZE: [u32; 2] = [160, 120];
const BACKGROUND: [u8; 3] = [20, 20, 20];

/// `room` is how many times the size of the resting model the picture shows.
fn check(name: &str, clip: usize, seconds: f32, room: f32) {
    let Some(gpu) = headless() else { return };
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../corpus/animated");
    let path = folder.join(format!("{name}.glb"));
    let cancel = Cancel::new();
    let scene = Arc::new(fm_model::open(&path, &cancel).unwrap());
    let renderer = Arc::new(Renderer::new(&gpu).unwrap());
    let model = Arc::new(GpuModel::new(&gpu, &renderer, &scene, &cancel).unwrap());
    let mut camera = Orbit::default();
    camera.frame(scene.bounds.middle(), scene.radius * room, 4.0 / 3.0);
    let look = Look {
        camera,
        bounds: scene.bounds,
        ..Look::default()
    };
    let posed = Posed {
        pose: Arc::new(scene.pose(clip, seconds).unwrap()),
        scene,
    };
    let drawn = shot(&gpu, &model, (look, Some(posed)), SIZE, Some(BACKGROUND));
    let drawn = drawn.unwrap().unwrap();
    let pixels = drawn.bytes().as_chunks::<4>().0;
    let image = Image::from_fn(SIZE[0], SIZE[1], |x, y| pixels[(y * SIZE[0] + x) as usize]);
    let name = format!("{name}-{clip}");
    assert_reference(
        &gpu,
        env!("CARGO_MANIFEST_DIR"),
        &name,
        &image,
        Limit::Flip(0.02),
    );
}

#[test]
fn a_box_moves() {
    // The inner box is above the other one and turns.
    check("BoxAnimated", 0, 1.9, 3.0);
}

#[test]
fn a_fox_walks() {
    check("Fox", 1, 0.3, 1.0);
}

#[test]
fn a_cube_changes_its_shape() {
    check("AnimatedMorphCube", 0, 1.0, 1.0);
}
