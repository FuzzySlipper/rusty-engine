# welding patch

Source: crates.io `welding` 0.15.0, https://github.com/merely-made/wgpu-weld
License: MPL-2.0 (each source file carries the notice). The crate's own
`Cargo.lock` is left out.

Engine #10123 carries a page's image cursor to the host. 0.15.0 drops CEF's
custom cursor info and reports `CT_CUSTOM` as `CursorShape::Custom("cef-other")`,
so the desktop window showed the default arrow for a CSS `cursor: url(...)`.

- `src/surface.rs` adds `CursorShape::Image(CursorImage)`: straight RGBA
  pixels, size, hotspot and image scale, compared and hashed by content.
  `src/lib.rs` exports `CursorImage`.
- `src/cursor.rs` adds `from_cef_change`, which copies the custom cursor's
  premultiplied BGRA buffer into a `CursorImage` during the callback.
- The Linux, Windows and macOS `on_cursor_change` handlers call it.

`cursor: none` already arrives as `CursorShape::Custom("none")`. Remove this
vendored copy once a welding release carries custom cursor pixels.

Engine #10261 draws the Windows desktop window with Vulkan; #11958 falls back
to DX12 where Vulkan makes no device. 0.15.0 imports Chromium's Windows frames
into D3D12 only.

- `src/native_frame/d3d11.rs` (was `dx12.rs`): the D3D11 copier finds its
  adapter by the window device's LUID (`device_luid`, Vulkan's or D3D12's)
  and copies into a
  `MISC_SHARED | MISC_SHARED_NTHANDLE` texture with no keyed mutex; its
  flush-and-wait orders the copy. `import_d3d11` imports the NT handle with
  wgpu-hal's `texture_from_d3d11_shared_handle`, wraps it with
  `create_texture_from_hal`, and acquires it from `VK_QUEUE_FAMILY_EXTERNAL`
  in a barrier recorded through `CommandEncoder::as_hal_mut`. On a D3D12
  device `import_d3d12` opens the same handle (`OpenSharedHandle`) and wraps
  it with `texture_from_raw`, with no cache-flush wait: the copier's
  flush-and-wait orders it. `copy_dx12_callback_frame` is gone;
  `copy_dx12_callback_frame_to_owned` is `copy_d3d11_callback_frame_to_owned`.
- `src/windows_cef/mod.rs`: page and popup frames go through
  `WgpuTextureImporter::import`.
- `src/native_frame/mod.rs`: `InteropBackend::Dx12` is found through
  `as_hal::<Dx12>` on Windows only.
- `Cargo.toml`: wgpu 30 without default features, with `dx12` on Windows
  only, `cef` without `accelerated_osr` (its wgpu import is unused),
  `grafting` only off Windows, `ash` and the windows crate's `Win32_Security`,
  `Win32_Graphics_Direct3D12` and `Win32_System_LibraryLoader` on Windows.
  `src/runtime.rs` uses the last, which 0.15.0 has only when wgpu's OpenGL
  backend asks for it.

Engine #12767: on a laptop with two GPUs Chromium drew on the other one, each
copy failed and only a log line said so. `device_luid` is public, for the
host's `use-adapter-luid` switch, and `FrameSlot` hands a failed copy to
`acquire_frame`/`acquire_popup` as their error (`src/windows_cef/`).

The frame type keeps its upstream name, `Dx12SharedTexture`. Upstream, this
fits as an `InteropBackend::Vulkan` arm beside the DX12 one, with the generic
import in grafting.

With no keyed mutex, the copier's flush-and-wait is the only thing ordering
the copy before the import, so it waits for the event query's data to read
TRUE. The windows crate's `GetData` returns `Ok` for S_FALSE (not ready) as
well; 0.15.0 returned on the first poll (`d3d11_event_reached`).

Engine #12866: on an RTX 5090 each repaint held the GPU for up to 0.8 s,
with Chromium in the copy as well as in the import. 0.15.0 makes a shared
texture for every copy, opens CEF's again and imports each copy.

- `src/native_frame/d3d11.rs`: the copier keeps CEF's pooled textures open
  (known by `CompareObjectHandles`, as each paint brings a new handle) and
  copies into textures of its own that it writes again once a frame's
  `lease` is dropped. Each is imported once.
- `src/native_frame/mod.rs`: `WgpuTextureImporter::acquire_again` takes a
  texture written again from the external queue, without a new import;
  `ImportedTexture` carries the `lease` and how long the copy took.

Engine #12924: each new size of a window cost 50 MB of graphics memory that
came back only when the game ended, with either UI. NVIDIA's Vulkan driver
(610.88) keeps about twice the size of every D3D11 texture that was drawn into
before Vulkan imported it, by whatever handle and in whatever order it is
freed; it gives one imported before that back whole. On DX12, where 0.15.0
opens every frame anew, each repaint of the page kept a picture as large as the
window.

- `src/native_frame/d3d11.rs`: `import_undrawn` imports a shared texture as
  soon as it is made, for a Vulkan and a D3D12 device alike. The copier keeps
  the import beside its texture, and `import_copy` takes it back for each
  frame. Making the import submits nothing, since CEF's paint thread does it:
  wgpu refuses to resize the window's surface while another thread submits.
- `src/gl_target/windows.rs` does so for each buffer; `GlSharedTarget::import`
  replaces `export`.

Engine #9947 builds the desktop window's device with DLSS's Vulkan device
extensions beside the DMA-BUF ones. 0.15.0's `build_dmabuf_capable_device`
fixes its device-creation callback.

- `src/native_frame/vulkan_dmabuf.rs` adds `build_dmabuf_capable_device_with`,
  which opens the device itself with Graft's DMA-BUF extension list
  (`DMABUF_DEVICE_EXTENSIONS`, a copy of Graft's private list) and then lets
  the host's `extend` add to the callback's arguments. `src/lib.rs` exports
  it on Linux with `wgpu-30`.

Engine #10364 draws the desktop window's UI with Servo as well as Chromium.
Servo renders with GL; its frames must reach the window's Vulkan device
without a copy, and the FFI that needs belongs here with welding's other
native interop rather than in the Engine's unsafe-free crates.

- `src/gl_target/` (feature `gl-target`, Linux) adds `GlSharedTarget`: an EGL
  context on a GBM device of the wgpu adapter's render node (matched by PCI
  bus, else vendor and device), drawing into a ring of linear ABGR8888 GBM
  buffers bound as GL textures through `EGL_EXT_image_dma_buf_import`. Each
  buffer exports as `NativeFrame::DmaBufImage` for `WgpuTextureImporter`.
  libgbm is loaded at run time (`libloading` 0.8, renamed `gbm-loader`).
  A drawn buffer is handed to the GPU with a fence (`flush`) and becomes the
  front one when the fence has signalled (`finished`), so the window's thread
  never sits in `glFinish` behind the scene's queued frames (#12329).
- `src/gl_target/windows.rs`: ANGLE's GLES drawing into shared D3D11 textures.
  Each target has a D3D11 device of its own (`EGL_PLATFORM_DEVICE_EXT` over
  `eglCreateDeviceANGLE`): by adapter ANGLE gives every caller one display, and
  ending a page ended the one opened in its place too (#12697).
- `Cargo.toml`: the `gl-target` feature and its optional `gleam`, `glow` and
  `khronos-egl` (dynamic) dependencies.

Upstream has no GL producer; this fits beside its CEF producers as a
generic "GL renderer into wgpu" source.


## Tab keeps focus in the page

`src/{linux,windows,macos}_cef/cef_backed.rs` give `WeldClient` a focus
handler. Off-screen there is no browser chrome to Tab into, so when focus
would leave the page past its last (or first) element (`OnTakeFocus`), the
browser takes it back (`SetFocus(false)`, then `SetFocus(true)`); otherwise
`document.hasFocus()` stays false until the next click.

Engine #11950 runs Chromium from a macOS runtime pack, which is no app
bundle: `src/runtime.rs` `build_settings` names the framework in `cef_path`
(`framework_dir_path`) and, unless a helper is configured, re-runs the host
executable for Chromium's subprocesses (`browser_subprocess_path`), as on
Linux.
