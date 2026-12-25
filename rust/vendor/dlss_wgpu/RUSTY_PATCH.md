# dlss_wgpu patch

Source: crates.io `dlss_wgpu` 6.0.0, https://github.com/bevyengine/dlss_wgpu
License: MIT OR Apache-2.0; see LICENSE-MIT and LICENSE-APACHE. NVIDIA's DLSS
SDK is not in it. The crate's own `Cargo.lock` is left out.

`create_instance` makes the Vulkan instance with the flags it is given, and
hands it to wgpu with `Instance::from_hal`, which takes no flags and sets
wgpu's default. That one checks the arguments of indirect draws on the GPU and
encodes a multi-draw as a draw for each entry. The Engine turns the check off
(`render-wgpu/src/gpu.rs`), and in the Windows packs, which have DLSS, it was
on again (#12694).

- `src/initialization.rs`: `create_instance` gives wgpu's instance the
  descriptor's flags.

Nothing else is changed. The change is marked "Rusty Engine". This copy goes
once a release of the crate or of wgpu keeps the flags.
