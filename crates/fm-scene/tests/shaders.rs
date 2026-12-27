use fm_gpu::ShaderLibrary;
use fm_gpu_test::check_shader;

#[test]
fn every_shader_is_valid_on_every_backend() {
    let mut library = ShaderLibrary::new();
    fm_scene::add_shaders(&mut library);
    for name in library.names() {
        check_shader(&library, name).unwrap_or_else(|error| panic!("{name}: {error}"));
    }
}
