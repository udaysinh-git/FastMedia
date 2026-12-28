use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::PathBuf;

use wgpu::naga;

const INCLUDE: &str = "//!include ";

/// WGSL sources by name. A line `//!include name` pulls in another source, each one once.
#[derive(Debug, Clone, Default)]
pub struct ShaderLibrary {
    sources: BTreeMap<Cow<'static, str>, Cow<'static, str>>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ShaderError {
    #[error("no shader is named {0}")]
    Unknown(String),
    #[error("shader {from} includes {name}, which does not exist")]
    UnknownInclude { from: String, name: String },
    #[error("shader {name} is not valid:\n{message}")]
    Invalid { name: String, message: String },
}

impl ShaderLibrary {
    /// A library with the shared functions, `first` and `mips`.
    pub fn new() -> Self {
        let mut library = Self::default();
        library.add("color", include_str!("shaders/color.wgsl"));
        library.add("display", include_str!("shaders/display.wgsl"));
        library.add("quad", include_str!("shaders/quad.wgsl"));
        library.add("first", include_str!("shaders/first.wgsl"));
        library.add("mips", include_str!("shaders/mips.wgsl"));
        library.add("thumb_copy", include_str!("shaders/thumb_copy.wgsl"));
        library
    }

    /// Adds a source, or replaces the one with this name.
    pub fn add(
        &mut self,
        name: impl Into<Cow<'static, str>>,
        source: impl Into<Cow<'static, str>>,
    ) {
        self.sources.insert(name.into(), source.into());
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.sources.keys().map(AsRef::as_ref)
    }

    /// Joins a source with everything it includes.
    pub fn assemble(&self, name: &str) -> Result<String, ShaderError> {
        let source = self
            .sources
            .get(name)
            .ok_or_else(|| ShaderError::Unknown(name.to_owned()))?;
        let mut out = String::new();
        self.append(name, source, &mut vec![name], &mut out)?;
        Ok(out)
    }

    // WGSL allows any order of declarations, so a cycle needs no error: `seen` ends it.
    fn append<'a>(
        &'a self,
        name: &str,
        source: &'a str,
        seen: &mut Vec<&'a str>,
        out: &mut String,
    ) -> Result<(), ShaderError> {
        for line in source.lines() {
            let Some(include) = line.strip_prefix(INCLUDE).map(str::trim) else {
                out.push_str(line);
                out.push('\n');
                continue;
            };
            if seen.contains(&include) {
                continue;
            }
            let Some(included) = self.sources.get(include) else {
                return Err(ShaderError::UnknownInclude {
                    from: name.to_owned(),
                    name: include.to_owned(),
                });
            };
            seen.push(include);
            self.append(include, included, seen, out)?;
        }
        Ok(())
    }

    /// Parses and checks a shader without a GPU.
    pub fn validate(&self, name: &str) -> Result<(), ShaderError> {
        check(name, &self.assemble(name)?)
    }

    /// Builds a shader. Release builds leave the check to the device, which reports a broken
    /// shader to its error handler.
    pub fn module(
        &self,
        device: &wgpu::Device,
        name: &str,
    ) -> Result<wgpu::ShaderModule, ShaderError> {
        let source = self.assemble(name)?;
        if cfg!(debug_assertions) {
            check(name, &source)?;
        }
        Ok(device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(name),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        }))
    }
}

/// Compiled shaders go into a file in `folder` from now on, and come from there in the next start.
/// Only the first call counts, before the first device is opened. Does nothing on systems without
/// Direct3D, where the driver does it.
pub fn keep_shaders(folder: PathBuf) {
    #[cfg(windows)]
    crate::shader_store::keep(folder);
    #[cfg(not(windows))]
    drop(folder);
}

fn check(name: &str, source: &str) -> Result<(), ShaderError> {
    let invalid = |message| ShaderError::Invalid {
        name: name.to_owned(),
        message,
    };
    let module =
        naga::front::wgsl::parse_str(source).map_err(|e| invalid(e.emit_to_string(source)))?;
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    )
    .validate(&module)
    .map(|_| ())
    .map_err(|e| invalid(e.emit_to_string(source)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library(sources: &[(&'static str, &'static str)]) -> ShaderLibrary {
        let mut library = ShaderLibrary::default();
        for (name, source) in sources {
            library.add(*name, *source);
        }
        library
    }

    #[test]
    fn an_include_is_joined_once() {
        let library = library(&[
            ("a", "//!include b\n//!include c\nconst A = 1;"),
            ("b", "//!include c\nconst B = 1;"),
            ("c", "const C = 1;"),
        ]);
        assert_eq!(
            library.assemble("a").unwrap(),
            "const C = 1;\nconst B = 1;\nconst A = 1;\n"
        );
    }

    #[test]
    fn a_cycle_ends() {
        let library = library(&[
            ("a", "//!include b\nconst A = 1;"),
            ("b", "//!include a\nconst B = 1;"),
        ]);
        assert_eq!(
            library.assemble("a").unwrap(),
            "const B = 1;\nconst A = 1;\n"
        );
    }

    #[test]
    fn missing_names_are_reported() {
        let library = library(&[("a", "//!include b")]);
        assert_eq!(library.assemble("x"), Err(ShaderError::Unknown("x".into())));
        assert_eq!(
            library.assemble("a"),
            Err(ShaderError::UnknownInclude {
                from: "a".into(),
                name: "b".into()
            })
        );
    }
}
