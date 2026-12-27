use fm_gpu::ShaderLibrary;
use fm_gpu_test::check_shader;

#[test]
fn the_shader_is_valid_on_every_backend() {
    let mut library = ShaderLibrary::new();
    fm_canvas::add_shaders(&mut library);
    check_shader(&library, "image").unwrap_or_else(|error| panic!("{error}"));
}
