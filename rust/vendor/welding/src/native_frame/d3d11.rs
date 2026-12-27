// Copyright 2026 Mark Alan Boykin
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
// SPDX-License-Identifier: MPL-2.0

//! Windows: callback-time D3D11 copy of CEF's pooled shared texture into a
//! weld-owned NT-handle texture, then its import into the host's Vulkan
//! device (`VK_KHR_external_memory_win32`, D3D11 texture handles), or into
//! its D3D12 device (`OpenSharedHandle`) where the host draws with DX12.
//!
//! Split out of `native_frame/mod.rs`.

use super::*;

/// Copies callback-scoped CEF D3D11 textures into weld-owned shared textures
/// on the GPU the host's device draws with.
///
/// It copies into textures it keeps, and keeps CEF's pooled textures open:
/// making, opening and freeing window-sized shared memory at each repaint
/// held up the whole GPU for most of a second on some systems.
pub struct D3d11CallbackFrameCopier {
    device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
    device1: windows::Win32::Graphics::Direct3D11::ID3D11Device1,
    context: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    host: HostWgpuContext,
    /// The page's textures, and the popup's.
    kept: [std::sync::Mutex<Kept>; 2],
}

/// The textures one of CEF's elements is copied from and into.
#[derive(Default)]
struct Kept {
    /// CEF's textures, open on the copier's device, with a handle to know
    /// each by.
    sources: Vec<(
        std::os::windows::io::OwnedHandle,
        windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
    )>,
    targets: Vec<Target>,
}

/// A texture of the copier's, free while only it holds the lease.
struct Target {
    texture: windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
    /// Its NT handle, made once; each frame owns a duplicate.
    handle: std::os::windows::io::OwnedHandle,
    imported: Option<ImportedTexture>,
    size: PhysicalSize<u32>,
    format: wgpu::TextureFormat,
    lease: std::sync::Arc<()>,
}

impl Target {
    fn free(&self) -> bool {
        std::sync::Arc::strong_count(&self.lease) == 1
    }
}

/// More of CEF's textures than its pool holds of one size: the oldest are
/// of a page since resized.
const MOST_SOURCES: usize = 8;

impl D3d11CallbackFrameCopier {
    pub fn new(ctx: &HostWgpuContext) -> Result<Self, ImportError> {
        use windows::{Win32::Graphics::Direct3D11::ID3D11Device1, core::Interface};

        let (device, context) = device_on(device_luid(ctx)?)?;
        let device1 = device
            .cast::<ID3D11Device1>()
            .map_err(|err| ImportError::Hal(format!("ID3D11Device1 cast failed: {err}")))?;

        Ok(Self {
            device,
            device1,
            context,
            host: ctx.clone(),
            kept: Default::default(),
        })
    }

    /// Copy `frame`, a paint of the popup or of the page, into a texture
    /// nothing reads any more.
    fn copy_to_owned_shared_frame(
        &self,
        frame: Dx12SharedTexture,
        popup: bool,
    ) -> Result<Dx12SharedTexture, ImportError> {
        let started = std::time::Instant::now();
        let size = frame.size;
        let format = frame.format;
        let generation = frame.generation;
        let mut kept = self.kept[usize::from(popup)].lock().unwrap();
        let Kept { sources, targets } = &mut *kept;
        let source = self.open_source(sources, frame.into_owned_handle()?)?;
        let target = match targets
            .iter()
            .position(|target| target.size == size && target.format == format && target.free())
        {
            Some(index) => &targets[index],
            None => {
                // Those of another size are of a page since resized.
                targets.retain(|target| {
                    (target.size == size && target.format == format) || !target.free()
                });
                targets.push(self.make_target(&source, size, format)?);
                &targets[targets.len() - 1]
            }
        };
        unsafe {
            self.context.CopyResource(&target.texture, &source);
        }
        self.flush_and_wait_for_gpu()?;
        let handle = target
            .handle
            .try_clone()
            .map_err(|err| ImportError::Hal(format!("DuplicateHandle failed: {err}")))?;
        let mut copy = Dx12SharedTexture::from_owned_handle(handle, size, format, generation)?;
        copy.shared = Some(SharedCopy {
            imported: target.imported.clone(),
            lease: target.lease.clone(),
            copied_in: started.elapsed(),
        });
        Ok(copy)
    }

    /// CEF's texture behind `handle`, opened once. CEF hands a new handle to
    /// one of its few pooled textures at each paint.
    fn open_source(
        &self,
        sources: &mut Vec<(
            std::os::windows::io::OwnedHandle,
            windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
        )>,
        handle: std::os::windows::io::OwnedHandle,
    ) -> Result<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D, ImportError> {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::{CompareObjectHandles, HANDLE};

        let raw = HANDLE(handle.as_raw_handle());
        if let Some((_, open)) = sources.iter().find(|(known, _)| unsafe {
            CompareObjectHandles(HANDLE(known.as_raw_handle()), raw).as_bool()
        }) {
            return Ok(open.clone());
        }
        let source = unsafe {
            self.device1
                .OpenSharedResource1::<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D>(raw)
        }
        .map_err(|err| ImportError::D3d11OpenShared(err.to_string()))?;
        if sources.len() == MOST_SOURCES {
            sources.remove(0);
        }
        sources.push((handle, source.clone()));
        Ok(source)
    }

    /// A shared texture like `source`.
    fn make_target(
        &self,
        source: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
        size: PhysicalSize<u32>,
        format: wgpu::TextureFormat,
    ) -> Result<Target, ImportError> {
        use std::os::windows::io::FromRawHandle;
        use windows::{
            Win32::{
                Foundation::GENERIC_ALL,
                Graphics::{
                    Direct3D11::{
                        D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
                        D3D11_RESOURCE_MISC_SHARED, D3D11_RESOURCE_MISC_SHARED_NTHANDLE,
                        D3D11_USAGE_DEFAULT,
                    },
                    Dxgi::IDXGIResource1,
                },
            },
            core::{Interface, PCWSTR},
        };

        let mut desc = Default::default();
        unsafe { source.GetDesc(&mut desc) };
        desc.Usage = D3D11_USAGE_DEFAULT;
        desc.BindFlags = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
        desc.CPUAccessFlags = 0;
        // No keyed mutex: the copy has finished on the GPU
        // (`flush_and_wait_for_gpu`) before the handle leaves the callback,
        // and nothing writes the texture while the frame's lease is held.
        desc.MiscFlags =
            (D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0) as u32;

        let mut texture = None;
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture)) }
            .map_err(|err| ImportError::Hal(format!("D3D11 CreateTexture2D failed: {err}")))?;
        let texture =
            texture.ok_or_else(|| ImportError::Hal("D3D11 CreateTexture2D returned null".into()))?;
        let handle = unsafe {
            texture
                .cast::<IDXGIResource1>()
                .map_err(|err| ImportError::Hal(format!("IDXGIResource1 cast failed: {err}")))?
                .CreateSharedHandle(None, GENERIC_ALL.0, PCWSTR::null())
                .map_err(|err| ImportError::Hal(format!("DXGI CreateSharedHandle failed: {err}")))?
        };
        // SAFETY: the handle is new and owned by nothing else.
        let handle = unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(handle.0) };
        let imported = import_undrawn(&handle, size, format, 0, &self.host)?;
        Ok(Target {
            texture,
            handle,
            imported,
            size,
            format,
            lease: Default::default(),
        })
    }

    fn flush_and_wait_for_gpu(&self) -> Result<(), ImportError> {
        use windows::Win32::Graphics::Direct3D11::{D3D11_QUERY_DESC, D3D11_QUERY_EVENT};

        let mut query = None;
        unsafe {
            self.device
                .CreateQuery(
                    &D3D11_QUERY_DESC {
                        Query: D3D11_QUERY_EVENT,
                        MiscFlags: 0,
                    },
                    Some(&mut query),
                )
                .map_err(|err| ImportError::Hal(format!("D3D11 CreateQuery failed: {err}")))?;
        }
        let query =
            query.ok_or_else(|| ImportError::Hal("D3D11 CreateQuery returned null".into()))?;
        unsafe {
            self.context.End(&query);
            self.context.Flush();
        }

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            let mut data: u32 = 0;
            let result = unsafe {
                self.context.GetData(
                    &query,
                    Some(&mut data as *mut _ as *mut std::ffi::c_void),
                    std::mem::size_of::<u32>() as u32,
                    0,
                )
            };
            if d3d11_event_reached(result, data)? {
                return Ok(());
            }
            if std::time::Instant::now() > deadline {
                return Err(ImportError::Hal(
                    "D3D11 GPU copy timed out after 2 seconds".into(),
                ));
            }
            std::thread::yield_now();
        }
    }
}

impl WgpuTextureImporter {
    /// Copy a callback-scoped Windows CEF frame into an application-owned
    /// texture before returning the CEF surface to its pool.
    ///
    /// CEF permits opening the shared handle inside `OnAcceleratedPaint`, but
    /// the opened resource must not escape that callback. Copying through D3D11
    /// matches CEF's native Windows sharing path and keeps the pooled source
    /// inside the callback. [`WgpuTextureImporter::import`] takes the copy.
    pub fn copy_d3d11_callback_frame_to_owned(
        frame: Dx12SharedTexture,
        copier: &D3d11CallbackFrameCopier,
        popup: bool,
    ) -> Result<Dx12SharedTexture, ImportError> {
        copier.copy_to_owned_shared_frame(frame, popup)
    }

    pub(super) fn acquire_again_d3d11(
        texture: &ImportedTexture,
        ctx: &HostWgpuContext,
    ) -> Result<bool, ImportError> {
        if ctx.backend != InteropBackend::Vulkan {
            return Ok(false);
        }
        let mismatch = || ImportError::BackendMismatch {
            frame: NativeFrameKind::Dx12SharedTexture,
            wgpu: ctx.backend,
        };
        let (image, queue_family, vk_device) = unsafe {
            let image = texture
                .texture
                .as_hal::<wgpu::wgc::api::Vulkan>()
                .ok_or_else(mismatch)?
                .raw_handle();
            let hal_device = ctx
                .device
                .as_hal::<wgpu::wgc::api::Vulkan>()
                .ok_or_else(mismatch)?;
            (
                image,
                hal_device.queue_family_index(),
                hal_device.raw_device().clone(),
            )
        };
        acquire_from_external_queue(ctx, &vk_device, queue_family, image)?;
        let kept = texture.texture.clone();
        ctx.queue.on_submitted_work_done(move || drop(kept));
        Ok(true)
    }

    /// Take the copier's texture `frame` is in from the external queue, or
    /// import it where the copier has no import of it.
    pub(crate) fn import_copy(
        frame: Dx12SharedTexture,
        ctx: &HostWgpuContext,
    ) -> Result<ImportedTexture, ImportError> {
        let Some(shared) = frame.shared.clone() else {
            return Self::import(NativeFrame::Dx12SharedTexture(frame), ctx);
        };
        let generation = frame.generation();
        let mut texture = match shared.imported {
            Some(imported) => {
                Self::acquire_again(&imported, ctx)?;
                imported
            }
            None => Self::import(NativeFrame::Dx12SharedTexture(frame), ctx)?,
        };
        texture.generation = generation;
        texture.lease = Some(shared.lease);
        texture.copied_in = shared.copied_in;
        Ok(texture)
    }
}

/// A D3D11 device of its own on the adapter `luid` names.
pub(crate) fn device_on(
    luid: windows::Win32::Foundation::LUID,
) -> Result<
    (
        windows::Win32::Graphics::Direct3D11::ID3D11Device,
        windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    ),
    ImportError,
> {
    use windows::Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::{
                D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_11_0,
                D3D_FEATURE_LEVEL_11_1,
            },
            Direct3D11::{
                D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice,
                ID3D11Device, ID3D11DeviceContext,
            },
            Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4},
        },
    };

    let adapter = unsafe {
        let factory = CreateDXGIFactory1::<IDXGIFactory4>()
            .map_err(|err| ImportError::Hal(format!("CreateDXGIFactory1 failed: {err}")))?;
        factory
            .EnumAdapterByLuid::<IDXGIAdapter>(luid)
            .map_err(|err| ImportError::Hal(format!("EnumAdapterByLuid failed: {err}")))?
    };
    let mut device: Option<ID3D11Device> = None;
    let mut context: Option<ID3D11DeviceContext> = None;
    let mut feature_level = D3D_FEATURE_LEVEL::default();
    let feature_levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
    unsafe {
        D3D11CreateDevice(
            Some(&adapter),
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&feature_levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            Some(&mut feature_level),
            Some(&mut context),
        )
    }
    .map_err(|err| ImportError::Hal(format!("D3D11CreateDevice failed: {err}")))?;
    Ok((
        device.ok_or_else(|| ImportError::Hal("D3D11CreateDevice returned no device".into()))?,
        context.ok_or_else(|| ImportError::Hal("D3D11CreateDevice returned no context".into()))?,
    ))
}

/// The LUID of the GPU behind the host's Vulkan or D3D12 device, which
/// names the same adapter to DXGI (WARP's included).
pub fn device_luid(
    ctx: &HostWgpuContext,
) -> Result<windows::Win32::Foundation::LUID, ImportError> {
    use ash::vk;

    let mismatch = ImportError::BackendMismatch {
        frame: NativeFrameKind::Dx12SharedTexture,
        wgpu: ctx.backend,
    };
    if ctx.backend == InteropBackend::Dx12 {
        // SAFETY: a plain query on the live device the guard lends.
        return unsafe {
            let hal_device = ctx.device.as_hal::<wgpu::wgc::api::Dx12>().ok_or(mismatch)?;
            Ok(hal_device.raw_device().GetAdapterLuid())
        };
    }
    if ctx.backend != InteropBackend::Vulkan {
        return Err(mismatch);
    }
    let mut id = vk::PhysicalDeviceIDProperties::default();
    unsafe {
        let hal_device = ctx.device.as_hal::<wgpu::wgc::api::Vulkan>().ok_or(
            ImportError::BackendMismatch {
                frame: NativeFrameKind::Dx12SharedTexture,
                wgpu: ctx.backend,
            },
        )?;
        let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut id);
        hal_device
            .shared_instance()
            .raw_instance()
            .get_physical_device_properties2(hal_device.raw_physical_device(), &mut properties);
    }
    if id.device_luid_valid == vk::FALSE {
        return Err(ImportError::Hal(
            "the Vulkan device reports no LUID to find its DXGI adapter by".into(),
        ));
    }
    let [l0, l1, l2, l3, h0, h1, h2, h3] = id.device_luid;
    Ok(windows::Win32::Foundation::LUID {
        LowPart: u32::from_le_bytes([l0, l1, l2, l3]),
        HighPart: i32::from_le_bytes([h0, h1, h2, h3]),
    })
}

/// Import a new D3D11 texture nothing has been drawn into yet, for the host's
/// Vulkan device; `None` for a D3D12 device, which opens each frame's anew.
///
/// The order matters: NVIDIA's Vulkan driver (seen with 610.88) keeps about
/// twice the size of a D3D11 texture that was drawn into before it was
/// imported, until the process ends. That was 50 MB for each new size of a
/// window. It gives one imported before that back whole.
pub(crate) fn import_undrawn(
    handle: &std::os::windows::io::OwnedHandle,
    size: PhysicalSize<u32>,
    format: wgpu::TextureFormat,
    generation: u64,
    ctx: &HostWgpuContext,
) -> Result<Option<ImportedTexture>, ImportError> {
    if ctx.backend != InteropBackend::Vulkan {
        return Ok(None);
    }
    let handle = handle
        .try_clone()
        .map_err(|err| ImportError::Hal(format!("DuplicateHandle failed: {err}")))?;
    let frame = Dx12SharedTexture::from_owned_handle(handle, size, format, generation)?;
    import_d3d11(frame, ctx).map(Some)
}

/// The Windows half of [`WgpuTextureImporter::import`] for
/// [`NativeFrame::Dx12SharedTexture`] frames: the copier's NT-handle D3D11
/// texture, imported into the host's Vulkan device and acquired from
/// `VK_QUEUE_FAMILY_EXTERNAL`, shader-readable; or opened by its D3D12
/// device.
pub(super) fn import_d3d11(
    frame: Dx12SharedTexture,
    ctx: &HostWgpuContext,
) -> Result<ImportedTexture, ImportError> {
    use std::os::windows::io::AsRawHandle;

    let frame_size = frame.size();
    if frame_size.width == 0 || frame_size.height == 0 {
        return Err(ImportError::InvalidFrame(
            "D3D shared texture has zero size",
        ));
    }
    let mismatch = ImportError::BackendMismatch {
        frame: NativeFrameKind::Dx12SharedTexture,
        wgpu: ctx.backend,
    };
    if ctx.backend == InteropBackend::Dx12 {
        return import_d3d12(frame, ctx);
    }
    if ctx.backend != InteropBackend::Vulkan {
        return Err(mismatch);
    }
    let format = frame.format();
    let generation = frame.generation();
    let handle = frame.into_owned_handle()?;
    let size = wgpu::Extent3d {
        width: frame_size.width,
        height: frame_size.height,
        depth_or_array_layers: 1,
    };
    let (hal_texture, queue_family, vk_device) = unsafe {
        let hal_device = ctx
            .device
            .as_hal::<wgpu::wgc::api::Vulkan>()
            .ok_or(mismatch)?;
        let hal_texture = hal_device
            .texture_from_d3d11_shared_handle(
                windows::Win32::Foundation::HANDLE(handle.as_raw_handle()),
                &wgpu_hal::TextureDescriptor {
                    label: Some("weld-cef-d3d11-import"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUses::RESOURCE | wgpu::TextureUses::COPY_SRC,
                    memory_flags: wgpu_hal::MemoryFlags::empty(),
                    view_formats: Vec::new(),
                },
            )
            .map_err(|err| ImportError::VulkanImport(err.to_string()))?;
        (
            hal_texture,
            hal_device.queue_family_index(),
            hal_device.raw_device().clone(),
        )
    };
    // The imported memory holds its own reference to the D3D11 texture.
    drop(handle);
    let image = unsafe { hal_texture.raw_handle() };
    let texture = unsafe {
        ctx.device.create_texture_from_hal::<wgpu::wgc::api::Vulkan>(
            hal_texture,
            &wgpu::TextureDescriptor {
                label: Some("weld-cef-d3d11-import"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            },
            // The acquire below leaves it shader-readable.
            wgpu::TextureUses::RESOURCE,
        )
    };
    acquire_from_external_queue(ctx, &vk_device, queue_family, image)?;
    // wgpu does not see the acquire use the texture: keep it until that
    // submission completes.
    let kept = texture.clone();
    ctx.queue.on_submitted_work_done(move || drop(kept));

    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    Ok(ImportedTexture {
        texture,
        view,
        size,
        format,
        generation,
        lease: None,
        copied_in: std::time::Duration::ZERO,
    })
}

/// Take `image` from `VK_QUEUE_FAMILY_EXTERNAL` (D3D11 wrote it) to the
/// host's queue family in the shader-read layout, in a submission of its own
/// ahead of any that draws it. It waits for nothing: the copier's
/// flush-and-wait finished the D3D11 write.
fn acquire_from_external_queue(
    ctx: &HostWgpuContext,
    vk_device: &ash::Device,
    queue_family: u32,
    image: ash::vk::Image,
) -> Result<(), ImportError> {
    use ash::vk;

    let mut encoder = ctx
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("weld-cef-d3d11-acquire"),
        });
    let recorded = unsafe {
        encoder.as_hal_mut::<wgpu::wgc::api::Vulkan, _, _>(|hal_encoder| {
            let Some(hal_encoder) = hal_encoder else {
                return false;
            };
            let barrier = vk::ImageMemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::empty())
                .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::TRANSFER_READ)
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_EXTERNAL)
                .dst_queue_family_index(queue_family)
                .image(image)
                .subresource_range(vk::ImageSubresourceRange {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    base_mip_level: 0,
                    level_count: 1,
                    base_array_layer: 0,
                    layer_count: 1,
                });
            vk_device.cmd_pipeline_barrier(
                hal_encoder.raw_handle(),
                vk::PipelineStageFlags::TOP_OF_PIPE,
                vk::PipelineStageFlags::ALL_COMMANDS,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[barrier],
            );
            true
        })
    };
    if !recorded {
        return Err(ImportError::VulkanImport(
            "the host's command encoder has no Vulkan encoder to acquire the frame in".into(),
        ));
    }
    ctx.queue.submit([encoder.finish()]);
    Ok(())
}

/// The NT-handle D3D11 texture opened by the host's D3D12 device, as
/// grafting's D3D12 import opens one. Its writer has finished (the copier's
/// flush-and-wait, or the GL target's `glFinish`), and a shared texture
/// crosses APIs in the COMMON state, from which wgpu moves it to
/// shader-readable at its first use. Each frame is opened again.
fn import_d3d12(
    frame: Dx12SharedTexture,
    ctx: &HostWgpuContext,
) -> Result<ImportedTexture, ImportError> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

    let frame_size = frame.size();
    let format = frame.format();
    let generation = frame.generation();
    let handle = frame.into_owned_handle()?;
    let size = wgpu::Extent3d {
        width: frame_size.width,
        height: frame_size.height,
        depth_or_array_layers: 1,
    };
    // SAFETY: `handle` is a live NT handle to a shared texture; the opened
    // resource holds its own reference, so the handle closes after.
    let resource = unsafe {
        let hal_device = ctx.device.as_hal::<wgpu::wgc::api::Dx12>().ok_or(
            ImportError::BackendMismatch {
                frame: NativeFrameKind::Dx12SharedTexture,
                wgpu: ctx.backend,
            },
        )?;
        let mut resource: Option<ID3D12Resource> = None;
        hal_device
            .raw_device()
            .OpenSharedHandle(
                windows::Win32::Foundation::HANDLE(handle.as_raw_handle()),
                &mut resource,
            )
            .map_err(|err| ImportError::D3d12OpenShared(err.to_string()))?;
        resource.ok_or_else(|| ImportError::D3d12OpenShared("no resource".into()))?
    };
    drop(handle);
    // SAFETY: the resource is a 2D, single-mip, single-sample texture of
    // `format` and `size`, as the producer made it.
    let hal_texture = unsafe {
        wgpu_hal::dx12::Device::texture_from_raw(
            resource,
            format,
            wgpu::TextureDimension::D2,
            size,
            1,
            1,
        )
    };
    // SAFETY: as above; COMMON is wgpu's `UNINITIALIZED` state on D3D12.
    let texture = unsafe {
        ctx.device.create_texture_from_hal::<wgpu::wgc::api::Dx12>(
            hal_texture,
            &wgpu::TextureDescriptor {
                label: Some("weld-cef-d3d12-import"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            },
            wgpu::TextureUses::UNINITIALIZED,
        )
    };
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    Ok(ImportedTexture {
        texture,
        view,
        size,
        format,
        generation,
        lease: None,
        copied_in: std::time::Duration::ZERO,
    })
}
