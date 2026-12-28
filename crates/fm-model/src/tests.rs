use std::collections::HashMap;

use fm_core::{VfsError, VfsErrorKind};

use super::*;

#[derive(Default)]
struct Memory(HashMap<&'static str, Vec<u8>>);

impl Files for Memory {
    fn read(&self, name: &str) -> Result<Vec<u8>, DecodeError> {
        let file = self.0.get(name).cloned();
        file.ok_or_else(|| VfsError::from(VfsErrorKind::NotFound).into())
    }
}

fn read(name: &str, bytes: &[u8]) -> Result<Scene, DecodeError> {
    load(name, bytes, &Memory::default(), &Cancel::new())
}

const OBJ: &str = "mtllib a.mtl\nv 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 1 1\n\
                   usemtl red\nf 1/1 2/2 3/3\nf -4 -2 \\\n -1\nf 1 2 9\n";
const PLY: &str = "ply\nformat ascii 1.0\nelement vertex 4\nproperty float x\nproperty float y\n\
                   property float z\nproperty uchar red\nproperty uchar green\nproperty uchar blue\n\
                   element face 1\nproperty list uchar int vertex_indices\nend_header\n\
                   0 0 0 255 0 0\n1 0 0 0 255 0\n1 1 0 0 0 255\n0 1 0 255 255 255\n4 0 1 2 3\n";
const STL: &str = "solid a\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\n\
                   vertex 0 1 5\nendloop\nendfacet\nendsolid a\n";

#[test]
fn obj_with_materials() {
    let mut files = Memory::default();
    let list = b"newmtl red\nKd 1 0 0\nPr 0.25\nmap_Kd -s 1 1 1 no such file.png\n";
    files.0.insert("a.mtl", list.to_vec());
    let scene = load("a.obj", OBJ.as_bytes(), &files, &Cancel::new()).unwrap();
    assert_eq!((scene.triangles(), scene.meshes.len()), (2, 1));
    let material = &scene.materials[scene.meshes[0].material.unwrap()];
    assert_eq!(material.base, [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(material.roughness, 0.25);
    assert_eq!(scene.meshes[0].uvs[0][0], [0.0, 1.0], "from the upper left");
    let missing = Warning::MissingTexture("no such file.png".into());
    assert_eq!(scene.warnings, [Warning::Damaged, missing]);
}

#[test]
fn ply_as_text_and_binary() {
    let scene = read("a.ply", PLY.as_bytes()).unwrap();
    assert_eq!((scene.triangles(), scene.vertices()), (2, 4));
    assert_eq!(scene.meshes[0].colors[0], [65535, 0, 0, 65535]);
    let mut cloud = b"ply\nformat binary_big_endian 1.0\nelement vertex 2\nproperty float x\n\
                      property float y\nproperty float z\nend_header\n"
        .to_vec();
    for value in [0.0_f32, 0.0, 0.0, 1.0, 2.0, 3.0] {
        cloud.extend(value.to_be_bytes());
    }
    let scene = read("a.ply", &cloud).unwrap();
    assert_eq!(scene.meshes[0].topology, Topology::Points);
    assert_eq!(scene.bounds.max.to_array(), [1.0, 2.0, 3.0]);
}

#[test]
fn stl_as_text_and_binary() {
    let scene = read("a.stl", STL.as_bytes()).unwrap();
    assert_eq!(scene.triangles(), 1);
    assert_eq!(scene.up, UpAxis::Z);
    let top = scene.up.to_y_up().transform_point3(scene.bounds.max);
    assert_eq!(top.y, 5.0);
    let mut binary = b"solid but not text".to_vec();
    binary.resize(80, b' ');
    binary.extend(1_u32.to_le_bytes());
    for value in [
        0.0_f32, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0,
    ] {
        binary.extend(value.to_le_bytes());
    }
    binary.extend([0; 2]);
    assert_eq!(read("a.stl", &binary).unwrap().triangles(), 1);
}

const GLTF: &str = r#"{
    "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
    "nodes": [{"children": [1, 0], "translation": [0, 0, 5]}, {"mesh": 0, "scale": [2, 2, 2]}],
    "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "mode": 5}]}],
    "accessors": [{"bufferView": 0, "componentType": 5121, "count": 4, "type": "VEC3"}],
    "bufferViews": [{"buffer": 0, "byteLength": 12}],
    "buffers": [{"byteLength": 12, "uri": "data:application/octet-stream;base64,AAAAAQAAAAEAAQEA"}]
}"#;

#[test]
fn gltf_with_a_hierarchy() {
    let scene = read("a.gltf", GLTF.as_bytes()).unwrap();
    assert_eq!((scene.triangles(), scene.vertices()), (2, 4));
    assert_eq!(scene.bounds.min.to_array(), [0.0, 0.0, 5.0]);
    assert_eq!(scene.bounds.max.to_array(), [2.0, 2.0, 5.0]);
    let far = GLTF.replace("\"count\": 4", "\"count\": 5");
    assert!(matches!(
        read("a.gltf", far.as_bytes()),
        Err(DecodeError::Damaged { .. })
    ));
}

/// A triangle of which the last corner follows the second joint, and the first one a shape.
const MOVES: &str = r#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0,1]}],"nodes":[{"mesh":0,"skin":0,"translation":[9,9,9]},{"children":[2]},{"translation":[0,0,0]}],"skins":[{"joints":[1,2]}],"meshes":[{"primitives":[{"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2},"targets":[{"POSITION":3}]}]}],"animations":[{"name":"Go","samplers":[{"input":4,"output":5},{"input":4,"output":6,"interpolation":"STEP"}],"channels":[{"sampler":0,"target":{"node":2,"path":"translation"}},{"sampler":1,"target":{"node":0,"path":"weights"}}]}],"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"},{"bufferView":1,"componentType":5121,"count":3,"type":"VEC4"},{"bufferView":2,"componentType":5126,"count":3,"type":"VEC4"},{"bufferView":3,"componentType":5126,"count":3,"type":"VEC3"},{"bufferView":4,"componentType":5126,"count":2,"type":"SCALAR"},{"bufferView":5,"componentType":5126,"count":2,"type":"VEC3"},{"bufferView":6,"componentType":5126,"count":2,"type":"SCALAR"}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":12},{"buffer":0,"byteOffset":48,"byteLength":48},{"buffer":0,"byteOffset":96,"byteLength":36},{"buffer":0,"byteOffset":132,"byteLength":8},{"buffer":0,"byteOffset":140,"byteLength":24},{"buffer":0,"byteOffset":164,"byteLength":8}],"buffers":[{"byteLength":172,"uri":"data:application/octet-stream;base64,AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAgD8AAAAAAAEAAAABAAAAAQAAAACAPwAAAAAAAAAAAAAAAAAAgD8AAAAAAAAAAAAAAAAAAAAAAAAAQAAAAAAAAAAAAAAAAAAAAAAAAIA/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAIBAAAAAAAAAAAAAAAAAAACAPw=="}]}"#;

#[test]
fn joints_and_shapes_bend_a_mesh() {
    let scene = read("a.gltf", MOVES.as_bytes()).unwrap();
    let clips = &scene.rig.as_ref().unwrap().clips;
    assert_eq!(
        (clips.len(), &*clips[0].name, clips[0].length),
        (1, "Go", 2.0)
    );
    let corners = |seconds| scene.pose(0, seconds).unwrap().bent[0].positions.clone();
    // The place of the node itself does not count for a mesh with joints.
    assert_eq!(corners(0.0), [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    assert_eq!(corners(1.0)[2], [2.0, 1.0, 0.0]);
    let end = [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [4.0, 1.0, 0.0]];
    assert_eq!(corners(5.0), end);
    assert!(scene.pose(1, 0.0).is_none());
}

/// The numbers come from a script that knows nothing of this crate.
#[test]
fn known_models_are_where_they_should_be() {
    let bounds = |name: &str, clip: usize, seconds: f32| {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../corpus/animated/");
        let scene = open(Path::new(&format!("{folder}{name}")), &Cancel::new()).unwrap();
        let pose = scene.pose(clip, seconds).unwrap();
        let mut bounds = Aabb::EMPTY;
        for (number, node) in scene.nodes.iter().enumerate() {
            for index in &node.meshes {
                let bent = pose.bent(number, *index);
                let points = bent.map_or(&scene.meshes[*index].positions, |bent| &bent.positions);
                for point in points {
                    bounds
                        .add(pose.places[number].transform_point3(glam::Vec3::from_array(*point)));
                }
            }
        }
        [bounds.min.to_array(), bounds.max.to_array()]
    };
    let near = |found: [[f32; 3]; 2], wanted: [[f32; 3]; 2]| {
        let pairs = found.as_flattened().iter().zip(wanted.as_flattened());
        let is_near = pairs.into_iter().all(|(a, b)| (a - b).abs() < 2e-3);
        assert!(is_near, "{found:?} in place of {wanted:?}");
    };
    let half = [-0.5; 3];
    near(bounds("BoxAnimated.glb", 0, 1.0), [half, [0.5, 2.516, 0.5]]);
    near(
        bounds("BoxAnimated.glb", 0, 3.0),
        [half, [0.5, 1.9772, 0.5]],
    );
    let walk = [[-12.6409, -1.1132, -91.4482], [12.5445, 75.4747, 69.9818]];
    near(bounds("Fox.glb", 1, 0.3), walk);
    let run = [[-17.1011, 4.5821, -96.7824], [14.731, 70.4507, 66.1876]];
    near(bounds("Fox.glb", 2, 1.0), run);
    let shape = [[-1.0; 3], [1.0, 1.0, -0.2942]];
    near(bounds("AnimatedMorphCube.glb", 0, 1.0), shape);
}

#[test]
fn a_clip_reaches_further_than_the_resting_model() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../corpus/animated/");
    let cancel = Cancel::new();
    let scene = open(Path::new(&format!("{folder}BoxAnimated.glb")), &cancel).unwrap();
    let reaches = scene.reaches(&cancel);
    let (bounds, radius) = reaches[0].unwrap();
    // At 1.0 s its upper end is at 2.516.
    assert!(bounds.max.y > 2.5 && bounds.max.y < 4.0, "{bounds:?}");
    assert!(radius > scene.radius, "{radius}");
    let corner = (bounds.max - bounds.middle()).length();
    assert!(radius <= corner * 1.001, "{radius} of {corner}");
}

/// Every prefix, and every byte replaced in turn. The answers do not matter.
#[test]
fn damaged_files_do_not_panic() {
    let glb = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../corpus/models/cube.glb"
    ));
    let files: [(&str, &[u8]); 6] = [
        ("a.obj", OBJ.as_bytes()),
        ("a.ply", PLY.as_bytes()),
        ("a.stl", STL.as_bytes()),
        ("a.gltf", GLTF.as_bytes()),
        ("b.gltf", MOVES.as_bytes()),
        ("a.glb", &glb.unwrap()[..1500]),
    ];
    for (name, bytes) in files {
        let mut bytes = bytes.to_vec();
        for at in 0..bytes.len() {
            let look = |bytes: &[u8]| {
                if let Ok(scene) = read(name, bytes) {
                    let _ = scene.pose(0, 1.0);
                }
            };
            look(&bytes[..at]);
            for new in [0, b'9', 0xFF] {
                let old = std::mem::replace(&mut bytes[at], new);
                look(&bytes);
                bytes[at] = old;
            }
        }
    }
}
