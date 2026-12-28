//! Checks the crate rules of docs/architecture/03-app-shell-and-plan.md, section 12.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

use serde_json::Value;

const NO_DECODERS: &[&str] = &["fm-platform", "fm-shell", "fm-ui"];

/// Checked on direct dependencies only: `fm-shell` reaches the decoders through `fm-engine`.
const DECODERS: &[&str] = &[
    "exr",
    "fm-decode",
    "gif",
    "heifer",
    "image",
    "image-webp",
    "jxl",
    "png",
    "rawler",
    "resvg",
    "tiff",
    "zune-jpeg",
];

const NO_GPU_OR_UI: &[&str] = &["fm-engine"];

const GPU_OR_UI: &[&str] = &[
    "ash",
    "egui",
    "egui-wgpu",
    "egui-winit",
    "fm-3d",
    "fm-canvas",
    "fm-gpu",
    "fm-motion",
    "fm-platform",
    "fm-scene",
    "fm-shell",
    "fm-splat",
    "fm-ui",
    "fm-video",
    "wgpu",
    "winit",
];

const MAY_USE_UNSAFE: &[&str] = &[
    "fm-ffmpeg-sys",
    "fm-gpu",
    "fm-instance",
    "fm-isolate",
    "fm-mpv-sys",
    "fm-platform",
    "fm-video",
];

// Split so that the scan does not report this file.
const UNSAFE_LINT: &str = concat!("unsafe", "_code");

#[derive(Default)]
struct Graph {
    names: BTreeMap<String, String>,
    deps: BTreeMap<String, Vec<String>>,
    members: BTreeMap<String, PathBuf>,
}

pub fn run() -> Result<(), String> {
    let graph = Graph::from_metadata(&cargo_metadata()?)?;
    let mut problems = graph.problems();
    for (id, manifest) in &graph.members {
        problems.extend(source_problems(graph.name(id), manifest)?);
    }
    if problems.is_empty() {
        println!(
            "check-deps: {} crates follow the rules",
            graph.members.len()
        );
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

fn cargo_metadata() -> Result<Value, String> {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args([
            "metadata",
            "--format-version",
            "1",
            "--all-features",
            "--locked",
        ])
        .output()
        .map_err(|e| format!("cannot start cargo metadata: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    serde_json::from_slice(&output.stdout).map_err(|e| format!("cannot read cargo metadata: {e}"))
}

impl Graph {
    fn from_metadata(metadata: &Value) -> Result<Self, String> {
        let mut graph = Self::default();
        let members: BTreeSet<&str> = list(metadata, "workspace_members")?
            .iter()
            .filter_map(Value::as_str)
            .collect();
        for package in list(metadata, "packages")? {
            let id = text(package, "id")?;
            graph
                .names
                .insert(id.to_owned(), text(package, "name")?.to_owned());
            if members.contains(id) {
                graph
                    .members
                    .insert(id.to_owned(), text(package, "manifest_path")?.into());
            }
        }
        for node in list(&metadata["resolve"], "nodes")? {
            let mut deps = Vec::new();
            for dep in list(node, "deps")? {
                let dev_only = list(dep, "dep_kinds")?
                    .iter()
                    .all(|kind| kind["kind"] == "dev");
                if !dev_only {
                    deps.push(text(dep, "pkg")?.to_owned());
                }
            }
            graph.deps.insert(text(node, "id")?.to_owned(), deps);
        }
        Ok(graph)
    }

    fn name<'a>(&'a self, id: &'a str) -> &'a str {
        self.names.get(id).map_or(id, String::as_str)
    }

    fn direct(&self, id: &str) -> BTreeSet<&str> {
        self.deps
            .get(id)
            .into_iter()
            .flatten()
            .map(|dep| self.name(dep))
            .collect()
    }

    fn reachable(&self, id: &str) -> BTreeSet<&str> {
        let mut seen = BTreeSet::new();
        let mut open = vec![id];
        while let Some(next) = open.pop() {
            for dep in self.deps.get(next).into_iter().flatten() {
                if seen.insert(dep.as_str()) {
                    open.push(dep);
                }
            }
        }
        seen.into_iter().map(|dep| self.name(dep)).collect()
    }

    fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        for id in self.members.keys() {
            let name = self.name(id);
            if NO_DECODERS.contains(&name) {
                let direct = self.direct(id);
                for found in DECODERS.iter().filter(|d| direct.contains(**d)) {
                    problems.push(format!("{name} must not depend on the decoder {found}"));
                }
            }
            if NO_GPU_OR_UI.contains(&name) {
                let reachable = self.reachable(id);
                for found in GPU_OR_UI.iter().filter(|d| reachable.contains(**d)) {
                    problems.push(format!("{name} must not reach the GPU or UI crate {found}"));
                }
            }
        }
        problems
    }
}

fn source_problems(name: &str, manifest: &Path) -> Result<Vec<String>, String> {
    let mut problems = Vec::new();
    if !inherits_lints(&read(manifest)?) {
        problems.push(format!("{name} must have [lints] with workspace = true"));
    }
    if !MAY_USE_UNSAFE.contains(&name) {
        let mut files = Vec::new();
        rust_files(manifest.parent().unwrap_or(manifest), &mut files)?;
        for file in files {
            if read(&file)?.contains(UNSAFE_LINT) {
                problems.push(format!(
                    "{name} may not allow unsafe code: {}",
                    file.display()
                ));
            }
        }
    }
    Ok(problems)
}

fn inherits_lints(manifest: &str) -> bool {
    manifest
        .lines()
        .map(str::trim)
        .skip_while(|line| *line != "[lints]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .any(|line| line == "workspace = true")
}

fn rust_files(dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in entries {
        let path = entry.map_err(|e| format!("{}: {e}", dir.display()))?.path();
        if path.is_dir() {
            rust_files(&path, files)?;
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
    Ok(())
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn list<'a>(value: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    value[key]
        .as_array()
        .ok_or_else(|| format!("cargo metadata has no list {key}"))
}

fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    value[key]
        .as_str()
        .ok_or_else(|| format!("cargo metadata has no text {key}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn problems(edges: &[(&str, &str, Option<&str>)]) -> Vec<String> {
        let names: BTreeSet<&str> = edges
            .iter()
            .flat_map(|(from, to, _)| [*from, *to])
            .collect();
        let packages: Vec<Value> = names
            .iter()
            .map(|n| json!({ "id": n, "name": n, "manifest_path": format!("{n}/Cargo.toml") }))
            .collect();
        let nodes: Vec<Value> = names
            .iter()
            .map(|n| {
                let deps: Vec<Value> = edges
                    .iter()
                    .filter(|(from, _, _)| from == n)
                    .map(|(_, to, kind)| json!({ "pkg": to, "dep_kinds": [{ "kind": kind }] }))
                    .collect();
                json!({ "id": n, "deps": deps })
            })
            .collect();
        let metadata = json!({
            "workspace_members": names,
            "packages": packages,
            "resolve": { "nodes": nodes },
        });
        Graph::from_metadata(&metadata).unwrap().problems()
    }

    #[test]
    fn engine_must_not_reach_the_gpu() {
        let found = problems(&[("fm-engine", "fm-cache", None), ("fm-cache", "wgpu", None)]);
        assert_eq!(found, ["fm-engine must not reach the GPU or UI crate wgpu"]);
    }

    #[test]
    fn ui_must_not_name_a_decoder() {
        let found = problems(&[("fm-ui", "zune-jpeg", None)]);
        assert_eq!(found, ["fm-ui must not depend on the decoder zune-jpeg"]);
    }

    #[test]
    fn shell_may_reach_decoders_through_the_engine() {
        let edges = [
            ("fm-shell", "fm-engine", None),
            ("fm-engine", "fm-decode", None),
        ];
        assert!(problems(&edges).is_empty());
    }

    #[test]
    fn dev_dependencies_are_ignored() {
        assert!(problems(&[("fm-engine", "wgpu", Some("dev"))]).is_empty());
    }

    #[test]
    fn lints_must_be_inherited() {
        assert!(inherits_lints(
            "[package]\r\nname = \"a\"\r\n\r\n[lints]\r\nworkspace = true\r\n"
        ));
        assert!(!inherits_lints("[lints]\n\n[other]\nworkspace = true\n"));
    }
}
