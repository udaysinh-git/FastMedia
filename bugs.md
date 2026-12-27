# Bugs

Problems found during development. They get fixed after the first working build.

| # | Area | Description | Found in | Status |
| --- | --- | --- | --- | --- |
| 1 | Plan | Section 12 names a Cargo profile `package`, which Cargo reserves. The root manifest calls it `dist`. `package.yml` must use `--profile dist`, and the plan text still has the old name. | M0.1 | Open |
| 2 | Plan | Section 13 pins `Swatinem/rust-cache` to 2201cc58, the hash of the tag object. The commit of v2.9.3 is d1527c8f, which `ci.yml` uses. The plan text still has the old hash. | M0.1 | Open |
| 3 | CI | `ci.yml` has no `smoke` job (M0.6), and no `xtask check-text` or `xtask fetch-native mesa-ci` steps, because those tasks do not exist yet. Linux has no lavapipe until the Mesa step is added, which M0.3 needs. The file and its hash are in `native/lock.toml`. | M0.1 | Open |
| 4 | Workspace | Cargo warns that `[profile.dev.package]` matches nothing for `zune-jpeg`, `png`, `fast_image_resize` and `moxcms` until a crate depends on them. | M0.1 | Open |
| 5 | Workspace | The Cargo lints `unused_dependencies` and `unused_workspace_dependencies` are off, because the manifests are ahead of the code. Turn them on after M6. | M0.1 | Open |
| 6 | Licences | `deny.toml` does not cover three crates of the plan yet: `libbz2-rs-sys` is `bzip2-1.0.6`, `bincode-next` declares `MIT or Apache-2.0` with a lower case `or`, and `nom-exif` has only a licence file. The tasks that bring them in need an entry. | M0.1 | Open |
| 7 | Dependencies | With every crate of the plan in one graph, `windows-sys`, `windows`, `rustix` and `objc2` exist in more than one version. `deny.toml` only warns about these. | M0.1 | Open |
| 8 | CI | Section 13 puts the `quick` job on `ubuntu-slim`, which has no Rust toolchain. It runs on `ubuntu-24.04` instead. | M0.1 | Open |
| 9 | Packages | The packages hold only `fastmedia`. `fm-worker` (M4.1), the native libraries (M3.1) and third party licence notices (M6.4) must be added to `xtask/src/package.rs` when they exist. | M0.5 | Open |
| 10 | Packages | There is no final app icon. The AppImage uses a draft SVG, because its tool refuses a package without an icon. The Windows program, the installer and the macOS app show the system default. | M0.5 | Open |
| 11 | Packages | The application id is still open (plan section 17). Linux uses `io.github.udaysinh_git.FastMedia`. macOS uses `io.github.udaysinh-git.FastMedia`, because a bundle identifier may not hold an underscore. | M0.5 | Open |
| 12 | CI | `package.yml` checks the structure of the dmg and the AppImage but starts only the Windows packages. Starting the other two needs the display and driver setup of the smoke job (M0.6). | M0.5 | Open |
| 13 | CI | On `main`, `package.yml` runs only when its own files, `packaging/` or `xtask/` change. The plan runs it on every push. Remove the path filter after M0.6. | M0.5 | Open |
| 14 | CI | The Linux job uses the lavapipe of Ubuntu's `mesa-vulkan-drivers`, so its version is not pinned. The Mesa build in `native/lock.toml` needs `libLLVM.so.22.1`, which Ubuntu 24.04 does not have. The pictures of an update can differ by a few steps. | M0.3 | Open |
| 15 | GPU | On Linux the adapter is chosen before the window exists. If it cannot present to that window, `WindowSurface::new` returns `Unsupported` and nothing tries the next adapter. | M0.3 | Open |
| 16 | GPU | Nothing tests `WindowSurface` against a real window yet: resize, occlusion, lost surfaces, HDR and Display P3 are checked by unit tests of the format choice only. The smoke job (M0.6) covers the SDR path. | M0.3 | Open |
| 17 | GPU | The `shader-reload` and `gpu-trace` features of `fm-gpu` exist but do nothing. | M0.3 | Open |
| 18 | GPU | `first.wgsl` filters straight alpha without premultiplying it, so an enlarged or reduced picture with transparent edges can show fringes. The decoder or the canvas (M1) has to premultiply. | M0.3 | Open |
