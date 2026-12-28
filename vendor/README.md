# Changed copies of other crates

`[patch.crates-io]` in the root `Cargo.toml` uses these in the place of the published crates. They
are not members of the workspace.

## wgpu-hal 30.0.2

The published source without its examples. Every change has a comment that begins with `FastMedia`,
and what was added is in `src/dx12/fastmedia.rs` and `src/metal/fastmedia.rs`. All of it is about the
start, for which wgpu has no options:

- `Instance::enumerate_adapters` creates a Direct3D 12 device for every adapter, also for the
  software adapter (WARP) of each computer with a real GPU. That loads each driver from the disk.
  `with_only_adapter` limits it to the one adapter that FastMedia has chosen through DXGI.
- Direct3D 12 has no pipeline cache in wgpu, so FXC compiled every shader again at every start.
  `set_shader_store` takes a store that keeps its output between two runs.
- `d3dcompiler_47.dll` is loaded for the first shader that has to be compiled, and not with the
  instance.
- `device_pci_bus_id` of the adapter stays empty. It takes a list of all devices from the device
  manager, and nothing here reads it.
- On macOS `with_hidden_window` gives the image of a window that is not on screen yet, so that it
  appears with its first frame.

For a new version of wgpu, copy its `wgpu-hal`, remove the examples from `Cargo.toml` and carry the
places over that `grep -rn FastMedia vendor/wgpu-hal/src` finds. When wgpu can do these things by
itself, remove the copy.
