use fm_gpu::ShaderLibrary;
use fm_gpu_test::check_shader;

#[test]
fn every_shader_is_valid_on_every_backend() {
    let library = ShaderLibrary::new();
    for name in library.names() {
        check_shader(&library, name).unwrap_or_else(|error| panic!("{name}: {error}"));
    }
}

#[test]
fn a_broken_shader_is_reported() {
    let mut library = ShaderLibrary::new();
    let broken = [
        ("syntax", "fn f( {}", "expected"),
        ("types", "fn f() -> f32 { return vec2(1.0); }", "f32"),
        (
            "include",
            "//!include display\nfn f() -> vec3<f32> { return encode_screen(); }",
            "encode_screen",
        ),
        (
            "binding",
            "@group(0) @binding(0) var<uniform> flag: bool;",
            "flag",
        ),
    ];
    for (name, source, expected) in broken {
        library.add(name, source);
        for error in [
            check_shader(&library, name).expect_err(name),
            library.validate(name).expect_err(name).to_string(),
        ] {
            assert!(error.contains(expected), "{name}: {error}");
        }
    }
}
