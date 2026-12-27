use std::fmt::Debug;

use fm_gpu::ShaderLibrary;
use naga::back::{glsl, hlsl, msl, spv};
use naga::proc::BoundsCheckPolicies;
use naga::valid::{Capabilities, ModuleInfo, ValidationFlags, Validator};

/// Checks a shader without a GPU: it must be valid WGSL and translate for Direct3D 12, Vulkan,
/// Metal and OpenGL. Shaders with `override` values are checked as WGSL only, since the
/// translation needs their final values.
pub fn check_shader(library: &ShaderLibrary, name: &str) -> Result<(), String> {
    let source = library.assemble(name).map_err(|e| e.to_string())?;
    let module = naga::front::wgsl::parse_str(&source).map_err(|e| e.emit_to_string(&source))?;
    let info = Validator::new(ValidationFlags::all(), Capabilities::empty())
        .validate(&module)
        .map_err(|e| e.emit_to_string(&source))?;
    if !module.overrides.is_empty() {
        return Ok(());
    }
    translate(&module, &info).map_err(|e| format!("shader {name}: {e}"))
}

fn translate(module: &naga::Module, info: &ModuleInfo) -> Result<(), String> {
    fn failed<E: Debug>(target: &'static str) -> impl Fn(E) -> String {
        move |error| format!("cannot be translated to {target}: {error:?}")
    }

    let options = hlsl::Options::default();
    hlsl::Writer::new(
        &mut String::new(),
        &options,
        &hlsl::PipelineOptions::default(),
    )
    .write(module, info, None)
    .map_err(failed("HLSL"))?;

    spv::write_vec(module, info, &spv::Options::default(), None).map_err(failed("SPIR-V"))?;

    // The oldest version that wgpu uses on macOS.
    let options = msl::Options {
        lang_version: (2, 0),
        ..Default::default()
    };
    msl::write_string(module, info, &options, &msl::PipelineOptions::default())
        .map_err(failed("MSL"))?;

    for entry in &module.entry_points {
        let pipeline = glsl::PipelineOptions {
            shader_stage: entry.stage,
            entry_point: entry.name.clone(),
            multiview: None,
        };
        glsl::Writer::new(
            &mut String::new(),
            module,
            info,
            &glsl::Options::default(),
            &pipeline,
            BoundsCheckPolicies::default(),
        )
        .and_then(|mut writer| writer.write())
        .map_err(failed("GLSL"))?;
    }
    Ok(())
}
