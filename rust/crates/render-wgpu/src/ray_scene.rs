//! The ray scene: acceleration structures of the shown world, for the
//! ray-traced settings to trace against.
//!
//! It is a reading of the retained tables, the rows the world pass draws:
//! no product API and no second scene. It exists only while something
//! asks for it ([`Renderer::set_ray_scene`]); otherwise nothing is built.
//!
//! - **BLAS:** one per drawn index range of a mesh (a part's mesh group),
//!   built from the mesh's own buffers (position at offset 0 of the 48-byte
//!   vertex) on wgpu's safe path. A range drawn with an opaque material is
//!   `OPAQUE`; a masked one is not, so a ray's candidate loop can alpha-test
//!   it. A replaced payload (a voxel chunk) or a new skinned pose is new
//!   geometry and builds a new BLAS (wgpu 30 has no refit). Other BLAS are
//!   compacted once built. Builds and compactions are budgeted per frame; a
//!   range waiting for its first build is not in the TLAS yet. Two
//!   definitions of one mesh drawn together have a BLAS each.
//! - **Meshes of cubes** (`cube_pages.rs`) have no vertex buffer: a compute
//!   pass makes their faces' corners for the build, and they are gone after it
//!   (`cube_corners.rs`).
//! - **Heightfield pages** (`terrain_pages.rs`) have no triangles: their BLAS
//!   holds a box for each block of 4×4 cells, from the least to the greatest
//!   height its vertices morph through, which a compute pass reads from the
//!   page (`terrain_boxes.wgsl`), and a ray that reaches a box meets the
//!   block's triangles in its shader, morph and cut-outs included
//!   (`rusty::terrain_ray`). Under [`Renderer::set_ray_terrain_triangles`]
//!   they are expanded to triangles instead.
//! - **Voxel volumes** (`volumes.rs`) have no triangles: each is an
//!   instance of one BLAS they all share, a box, stretched over its solid
//!   cells. A ray that comes to the box walks the cells (`rusty::ray`), so
//!   an edit builds nothing.
//! - **TLAS:** rebuilt each frame at the first world view, through
//!   wgpu-hal from an instance buffer: wgpu's safe path re-serialises and
//!   re-validates every instance on the CPU, which scatter copies make
//!   unaffordable. The CPU writes one row per shown, triangle, scene-layer
//!   part that casts or is opaque; a compute pass (`ray_instances.wgsl`)
//!   appends a row per part of the level each scatter copy draws at, for
//!   the copies within the ray reach of the eye (the sun's shadow reach,
//!   [`DEFAULT_REACH`] without one). A build takes rows for the copies the
//!   one before counted; the first waits for its count and builds again.
//!   The 24-bit custom data is the part id;
//!   the mask says what the instance is to a ray ([`MASK_SHADOW`],
//!   [`MASK_GI`]). Rows past the last written are zero: inactive.
//! - **What is listed again:** a frame lists only the parts that were
//!   written, added or removed since the last (`Parts::moved`,
//!   `Parts::relisted`), here and in the rows and geometry rays read
//!   (`ray_shadows.rs`). The scatter runs' tables are made again when a run,
//!   what they hold of a level part, or a BLAS they name changes.
//! - **Wind:** a part or copy whose material sways leans as the vertex
//!   stage leans it, as a shear of its instance by height above its
//!   origin. One that bows leans straight to the same top, and rays that
//!   start on it start from there (`ray.wgsl` `ray_drawn_at`). The per-vertex
//!   flutter, morph targets and product `displace` stages are vertex-stage
//!   deformations: rays see rest geometry.
//!
//! wgpu does not track what a hal-built TLAS references, so the ray scene
//! keeps every BLAS, instance buffer and scratch buffer a submitted build
//! used until the GPU has finished that work (`Retired`), and waits for the
//! GPU before it is dropped.
//!
//! Ray queries cost some devices startup time and memory to ask for, so a
//! device has them only when made for a ray-traced setting
//! ([`Gpu::headless_with_ray_queries`]); otherwise the ray scene is refused
//! as `NoRayQueries`. It builds on Vulkan only.
//!
//! This is the only module of the crate allowed unsafe code (approved by
//! Patch on #10308): the experimental ray-query opt-in and wgpu-hal calls.
//! Every `unsafe` block states the invariant it relies on, and
//! `tests/unsafe_code.rs` fails on unsafe code anywhere else in the crate.

#![allow(unsafe_code)]

use crate::Instant;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use svc_cube_faces::{FACE_INDICES, FACE_VERTICES};

use crate::cube_corners::{CornerKernel, Faces, CORNER_BYTES};
use crate::ids::{IdMap, PartSet};
use crate::ray_shadows::{Masked, Pooled, PAGES_BINDINGS};
use crate::readback::CounterReadback;
use crate::tables::{CpuGeometry, DrawnMesh, GpuMesh, MaterialRef, MeshRef, PartId, Topology};
use crate::texel_runs::group_entries;
use crate::{Gpu, Renderer, SettingRefusal};

/// The builds and sizes wgpu-hal answers, on Vulkan. A build for the browser
/// has no wgpu-hal and its device no ray queries, and a macOS build has no
/// Vulkan backend: [`refusal`] refuses every ray-traced setting off Vulkan,
/// so nothing reaches a build there.
#[cfg(not(any(target_arch = "wasm32", target_os = "macos")))]
mod vulkan {
    use super::{Built, VERTEX_BYTES};

    type Vulkan = wgpu::hal::api::Vulkan;

    /// [`crate::Gpu::lose_device`]: here because it takes wgpu-hal.
    pub(crate) fn lose(device: &wgpu::Device) -> bool {
        // SAFETY: nothing of the driver's is made or freed; the hal waits for
        // the GPU's work and then answers wgpu as a lost driver does.
        let hal = unsafe { device.as_hal::<Vulkan>() };
        hal.map(|device| device.lose()).is_some()
    }

    /// The scratch bytes a TLAS of `capacity` instances needs to build.
    pub(super) fn tlas_scratch_bytes(
        device: &wgpu::Device,
        capacity: u32,
        flags: wgpu::AccelerationStructureFlags,
    ) -> Option<u64> {
        use wgpu::hal::Device as _;
        let entries = wgpu::hal::AccelerationStructureEntries::Instances(
            wgpu::hal::AccelerationStructureInstances::<wgpu::hal::vulkan::Buffer> {
                buffer: None,
                offset: 0,
                count: capacity,
            },
        );
        // SAFETY: `as_hal` hands out the device while the guard lives; the
        // size query only reads the descriptor (no buffer is named, as the
        // query allows) and creates, uses or destroys nothing.
        unsafe {
            let hal = device.as_hal::<Vulkan>()?;
            let sizes = hal.get_acceleration_structure_build_sizes(
                &wgpu::hal::GetAccelerationStructureBuildSizesDescriptor {
                    entries: &entries,
                    flags,
                },
            );
            Some(sizes.build_scratch_size.max(4))
        }
    }

    /// A build's scratch buffer of `size` bytes: made by wgpu-hal, which aligns
    /// it as acceleration structure builds require (wgpu has no scratch
    /// usage), and handed to wgpu, which frees it once dropped.
    pub(super) fn scratch_buffer(device: &wgpu::Device, size: u64) -> Option<wgpu::Buffer> {
        use wgpu::hal::Device as _;
        // SAFETY: the hal device makes a buffer the size and usage asked for;
        // the guard is dropped before wgpu takes the buffer. wgpu takes it as a
        // storage buffer of the same size, which it never binds: only the
        // hal-recorded builds use it (`record_tlas_build`), and the ray scene
        // keeps it until the GPU has finished them (`Retired`).
        unsafe {
            let raw = {
                let hal = device.as_hal::<Vulkan>()?;
                hal.create_buffer(&wgpu::hal::BufferDescriptor {
                    label: Some("render-wgpu ray tlas scratch"),
                    size,
                    usage: wgpu::BufferUses::ACCELERATION_STRUCTURE_SCRATCH,
                    memory_flags: wgpu::hal::MemoryFlags::empty(),
                })
                .ok()?
            };
            Some(device.create_buffer_from_hal::<Vulkan>(
                raw,
                &wgpu::BufferDescriptor {
                    label: Some("render-wgpu ray tlas scratch"),
                    size,
                    usage: wgpu::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                },
            ))
        }
    }

    /// Record the TLAS build from the first `rows` of `built.instances` (the
    /// rows past those written are zero, inactive) in `encoder`, through
    /// wgpu-hal. Returns whether it was recorded (a Vulkan device).
    pub(super) fn record_tlas_build(
        encoder: &mut wgpu::CommandEncoder,
        built: &mut Built,
        rows: u32,
    ) -> bool {
        use wgpu::hal::CommandEncoder as _;
        let Built {
            instances,
            tlas,
            scratch,
            capacity,
        } = built;
        let rows = rows.min(*capacity);
        // The hal handles, one `as_hal` guard at a time: a guard holds the
        // device's snatch lock, which must not be taken twice on a thread.
        // SAFETY: each handle stays valid after its guard drops: `built` owns
        // the resources for the whole call, and wgpu takes a resource's raw
        // handle only when it is destroyed or dropped, which the ray scene
        // never does to a resource a build may still use (`Retired`).
        let handles = unsafe {
            (
                instances
                    .as_hal::<Vulkan>()
                    .map(|guard| &*guard as *const _),
                tlas.as_hal::<Vulkan>().map(|guard| &*guard as *const _),
                scratch.as_hal::<Vulkan>().map(|guard| &*guard as *const _),
            )
        };
        let (Some(instances), Some(tlas), Some(scratch)) = handles else {
            return false;
        };
        // SAFETY:
        // - Handles: valid while `built` lives (above).
        // - Instance buffer: written in an earlier command buffer of the same
        //   submission (the CPU's rows by `write_buffer`, the copies' by the
        //   instance pass, the rest cleared), which wgpu leaves in the copy or
        //   storage state it tracks; the barrier below makes those writes
        //   visible to the build and the one after it returns the buffer to
        //   those states, so wgpu's later barriers order the next frame's
        //   writes after this build's reads.
        // - BLAS: every row names the device address of a BLAS the ray scene
        //   holds (`RayScene::blases`), built in an earlier submission; a BLAS
        //   it lets go is retired until the GPU has finished all work submitted
        //   so far (`Retired`), so no TLAS a submitted command reads names a
        //   destroyed BLAS. A row whose address is 0 is inactive.
        // - TLAS and scratch: made for `capacity` instances, at least `rows`,
        //   with the flags the build uses (`made_for`); the barrier first orders the build after
        //   any earlier reads of the TLAS and the previous build's scratch use,
        //   and the barrier after it makes the TLAS readable by shaders. Both
        //   are retired, not dropped, while a submitted build may use them.
        // - `encoder` takes no wgpu command while the raw one records.
        unsafe {
            let (instances, tlas, scratch): (
                &wgpu::hal::vulkan::Buffer,
                &wgpu::hal::vulkan::AccelerationStructure,
                &wgpu::hal::vulkan::Buffer,
            ) = (&*instances, &*tlas, &*scratch);
            encoder.as_hal_mut::<Vulkan, _, _>(|raw| {
                let Some(raw) = raw else {
                    return false;
                };
                let written = wgpu::BufferUses::COPY_DST | wgpu::BufferUses::STORAGE_READ_WRITE;
                raw.transition_buffers(
                    [
                        wgpu::hal::BufferBarrier {
                            buffer: instances,
                            usage: wgpu::hal::StateTransition {
                                from: written,
                                to: wgpu::BufferUses::TOP_LEVEL_ACCELERATION_STRUCTURE_INPUT,
                            },
                        },
                        wgpu::hal::BufferBarrier {
                            buffer: scratch,
                            usage: wgpu::hal::StateTransition {
                                from: wgpu::BufferUses::ACCELERATION_STRUCTURE_SCRATCH,
                                to: wgpu::BufferUses::ACCELERATION_STRUCTURE_SCRATCH,
                            },
                        },
                    ]
                    .into_iter(),
                );
                raw.place_acceleration_structure_barrier(wgpu::hal::AccelerationStructureBarrier {
                    usage: wgpu::hal::StateTransition {
                        from: wgpu::hal::AccelerationStructureUses::SHADER_INPUT,
                        to: wgpu::hal::AccelerationStructureUses::BUILD_OUTPUT,
                    },
                });
                let entries = wgpu::hal::AccelerationStructureEntries::Instances(
                    wgpu::hal::AccelerationStructureInstances {
                        buffer: Some(instances),
                        offset: 0,
                        count: rows,
                    },
                );
                raw.build_acceleration_structures(
                    1,
                    [wgpu::hal::BuildAccelerationStructureDescriptor {
                        entries: &entries,
                        mode: wgpu::hal::AccelerationStructureBuildMode::Build,
                        flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
                        source_acceleration_structure: None,
                        destination_acceleration_structure: tlas,
                        scratch_buffer: scratch,
                        scratch_buffer_offset: 0,
                    }],
                );
                raw.place_acceleration_structure_barrier(wgpu::hal::AccelerationStructureBarrier {
                    usage: wgpu::hal::StateTransition {
                        from: wgpu::hal::AccelerationStructureUses::BUILD_OUTPUT,
                        to: wgpu::hal::AccelerationStructureUses::SHADER_INPUT,
                    },
                });
                raw.transition_buffers(
                    [wgpu::hal::BufferBarrier {
                        buffer: instances,
                        usage: wgpu::hal::StateTransition {
                            from: wgpu::BufferUses::TOP_LEVEL_ACCELERATION_STRUCTURE_INPUT,
                            to: written,
                        },
                    }]
                    .into_iter(),
                );
                true
            })
        }
    }

    /// The bytes the driver says a BLAS of `size` takes when built with
    /// `flags`, on Vulkan; wgpu does not report it.
    pub(super) fn built_bytes(
        device: &wgpu::Device,
        size: &wgpu::BlasTriangleGeometrySizeDescriptor,
        flags: wgpu::AccelerationStructureFlags,
    ) -> Option<u64> {
        let entries = wgpu::hal::AccelerationStructureEntries::Triangles(vec![
            wgpu::hal::AccelerationStructureTriangles::<wgpu::hal::vulkan::Buffer> {
                vertex_buffer: None,
                vertex_format: size.vertex_format,
                first_vertex: 0,
                vertex_count: size.vertex_count,
                vertex_stride: VERTEX_BYTES,
                indices: size.index_count.map(|count| {
                    wgpu::hal::AccelerationStructureTriangleIndices {
                        format: wgpu::IndexFormat::Uint32,
                        buffer: None,
                        offset: 0,
                        count,
                    }
                }),
                transform: None,
                flags: size.flags,
            },
        ]);
        entry_bytes(device, &entries, flags)
    }

    /// The same of a BLAS of `size` boxes (`terrain_boxes.rs`).
    pub(super) fn boxed_bytes(
        device: &wgpu::Device,
        size: &wgpu::BlasAABBGeometrySizeDescriptor,
    ) -> Option<u64> {
        let entries = wgpu::hal::AccelerationStructureEntries::AABBs(vec![
            wgpu::hal::AccelerationStructureAABBs::<wgpu::hal::vulkan::Buffer> {
                buffer: None,
                offset: 0,
                count: size.primitive_count,
                stride: wgpu::AABB_GEOMETRY_MIN_STRIDE,
                flags: size.flags,
            },
        ]);
        entry_bytes(device, &entries, crate::terrain_boxes::FLAGS)
    }

    fn entry_bytes(
        device: &wgpu::Device,
        entries: &wgpu::hal::AccelerationStructureEntries<'_, wgpu::hal::vulkan::Buffer>,
        flags: wgpu::AccelerationStructureFlags,
    ) -> Option<u64> {
        use wgpu::hal::Device as _;
        // SAFETY: `as_hal` hands out the device while the guard lives; the
        // size query only reads the descriptor (no buffer is named, as the
        // query allows) and creates, uses or destroys nothing.
        unsafe {
            let hal = device.as_hal::<Vulkan>()?;
            let sizes = hal.get_acceleration_structure_build_sizes(
                &wgpu::hal::GetAccelerationStructureBuildSizesDescriptor { entries, flags },
            );
            Some(sizes.acceleration_structure_size)
        }
    }
}
#[cfg(any(target_arch = "wasm32", target_os = "macos"))]
mod vulkan {
    use super::Built;

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn lose(_: &wgpu::Device) -> bool {
        false
    }

    pub(super) fn tlas_scratch_bytes(
        _: &wgpu::Device,
        _: u32,
        _: wgpu::AccelerationStructureFlags,
    ) -> Option<u64> {
        None
    }

    pub(super) fn scratch_buffer(_: &wgpu::Device, _: u64) -> Option<wgpu::Buffer> {
        None
    }

    pub(super) fn record_tlas_build(_: &mut wgpu::CommandEncoder, _: &mut Built, _: u32) -> bool {
        false
    }

    pub(super) fn built_bytes(
        _: &wgpu::Device,
        _: &wgpu::BlasTriangleGeometrySizeDescriptor,
        _: wgpu::AccelerationStructureFlags,
    ) -> Option<u64> {
        None
    }

    pub(super) fn boxed_bytes(
        _: &wgpu::Device,
        _: &wgpu::BlasAABBGeometrySizeDescriptor,
    ) -> Option<u64> {
        None
    }
}
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use vulkan::lose;
use vulkan::{boxed_bytes, built_bytes, record_tlas_build, scratch_buffer, tlas_scratch_bytes};

/// What a device needs for the ray-traced settings: ray queries, and the
/// binding arrays a ray's hit reads its material through.
const FEATURES: wgpu::Features = wgpu::Features::EXPERIMENTAL_RAY_QUERY
    .union(wgpu::Features::TEXTURE_BINDING_ARRAY)
    .union(wgpu::Features::BUFFER_BINDING_ARRAY)
    .union(wgpu::Features::SAMPLED_TEXTURE_AND_STORAGE_BUFFER_ARRAY_NON_UNIFORM_INDEXING)
    .union(wgpu::Features::PARTIALLY_BOUND_BINDING_ARRAY);

/// Instance mask bit: the part casts shadows.
pub(crate) const MASK_SHADOW: u8 = 1;
/// Instance mask bit: the part is opaque, so a short ray's occlusion stops
/// at it.
pub(crate) const MASK_GI: u8 = 2;
/// Instance mask bit: the part is opaque and casts shadows, so a path's ray
/// stops at it. What casts no shadow from the sun (grass, say) would darken
/// the ground beneath it past anything the forward pass shows.
pub(crate) const MASK_PATH: u8 = 4;
/// Instance mask bit: a path's stop that no cut-out opens, so it hides the
/// sky from a ray a leaf would only hide it from for a moment (`ray_gi.rs`).
pub(crate) const MASK_SOLID: u8 = 8;
/// Instance mask bit: the part bows in the wind, which no instance can, so
/// rays that start on it ask how far off it is (`ray.wgsl` `ray_drawn_at`).
const MASK_BOWED: u8 = 16;
/// Instance mask bit: the part casts a coloured sun shadow through tinted
/// blended glass (`ray.wgsl` `RAY_MASK_TINTED_SHADOW`).
pub(crate) const MASK_TINTED_SHADOW: u8 = 32;

/// How far from the eye scatter copies are in the TLAS without a shadowing
/// sun to take the reach from (`shadows.rs`).
pub(crate) const DEFAULT_REACH: f32 = crate::shadows::DIRECTIONAL_SHADOW_DISTANCE;

/// Triangles built into new BLAS per frame; the rest wait, the longest
/// waiting first, and the first always builds however large. A skinned mesh
/// whose new pose waits keeps its last BLAS meanwhile.
const BUILD_TRIANGLES_PER_FRAME: u64 = 1 << 20;
/// BLAS of ranges that had none made per frame, the nearest first: making one
/// costs the CPU a tenth of a millisecond however little is in it, so a place
/// come to at once spreads its own over a few frames. A range built again, as
/// one posed each frame, is not held back by it, and the first a ray scene
/// ever makes are all made in one frame.
const BUILDS_PER_FRAME: u64 = 64;
/// BLAS compacted per frame: each makes another one.
const COMPACTIONS_PER_FRAME: usize = 64;
/// The bytes of the interleaved vertex the meshes share (`pipelines.rs`).
const VERTEX_BYTES: u64 = (crate::pipelines::VERTEX_FLOATS * 4) as u64;
/// `VkAccelerationStructureInstanceKHR`: a 3×4 transform, custom data and
/// mask, offset and flags, and the BLAS's device address.
const INSTANCE_WORDS: usize = 16;
/// The offset a voxel volume's instance carries, which a ray tells its box
/// from a heightfield page's by (`ray.wgsl` `RAY_VOLUME`).
const VOLUME_OFFSET: u32 = 1;
const INSTANCE_BYTES: u64 = (INSTANCE_WORDS * 4) as u64;
/// The fewest rows the instance buffer and TLAS are made for; they grow to
/// the rows a frame needed, and half again.
const MIN_INSTANCES: u32 = 4096;
const WORKGROUP: u32 = 64;
/// Chunks a dispatch row holds (the limit on a dimension).
const ROW_CHUNKS: u32 = 65_535;
/// `Params` in `ray_instances.wgsl`: four vectors.
const PARAMS_BYTES: u64 = 64;
/// `Run` in `ray_instances.wgsl`: eight vectors.
const RUN_WORDS: usize = 32;
/// Those of them that say where each level's parts start.
const RUN_LEVEL_FIRST: std::ops::Range<usize> = 20..24;
/// Rows written, copies in reach, rows past the buffer.
const COUNTERS: usize = 3;

/// Add ray queries, the binding arrays and their limits to `descriptor`
/// when a GPU (not a software adapter) has them all, for a device made
/// while a ray-traced setting is selected ([`Gpu::headless_with_ray_queries`]).
/// llvmpipe advertises ray queries too; the ray-traced settings refuse it,
/// so its device is made as before.
pub(crate) fn request(adapter: &wgpu::Adapter, descriptor: &mut wgpu::DeviceDescriptor<'_>) {
    // The scene builds on Vulkan alone ([`refusal`]): elsewhere the device
    // would pay for ray queries it never uses.
    let info = adapter.get_info();
    if info.device_type == wgpu::DeviceType::Cpu
        || info.backend != wgpu::Backend::Vulkan
        || !adapter.features().contains(FEATURES)
    {
        return;
    }
    let granted = adapter.limits();
    descriptor.required_features |= FEATURES;
    descriptor.required_limits = std::mem::take(&mut descriptor.required_limits)
        .using_acceleration_structure_values(granted.clone());
    descriptor
        .required_limits
        .max_binding_array_elements_per_shader_stage =
        granted.max_binding_array_elements_per_shader_stage;
    // The traced shadows bind a fifth group, of eleven more storage buffers
    // (including the dedicated cube-face buffer), the mask's texture, the
    // terrain pages' single texture, the voxel volumes' seven and a sampler,
    // the direct light's two and the sea's two (`ray_shadows.rs`); global
    // illumination's passes five more buffers and four textures (`ray_gi.rs`).
    let limits = &mut descriptor.required_limits;
    limits.max_bind_groups = limits.max_bind_groups.max(5).min(granted.max_bind_groups);
    limits.max_storage_buffers_per_shader_stage = (limits.max_storage_buffers_per_shader_stage
        + 16)
        .min(granted.max_storage_buffers_per_shader_stage);
    limits.max_sampled_textures_per_shader_stage = (limits.max_sampled_textures_per_shader_stage
        + 17)
        .min(granted.max_sampled_textures_per_shader_stage);
    limits.max_samplers_per_shader_stage =
        (limits.max_samplers_per_shader_stage + 1).min(granted.max_samplers_per_shader_stage);
    // The paths write eight targets' worth of light and guides.
    limits.max_storage_textures_per_shader_stage = limits
        .max_storage_textures_per_shader_stage
        .max(8)
        .min(granted.max_storage_textures_per_shader_stage);
    // The world cache's scans and the light tiles run 1024 threads a group.
    limits.max_compute_invocations_per_workgroup = limits
        .max_compute_invocations_per_workgroup
        .max(1024)
        .min(granted.max_compute_invocations_per_workgroup);
    limits.max_compute_workgroup_size_x = limits
        .max_compute_workgroup_size_x
        .max(1024)
        .min(granted.max_compute_workgroup_size_x);
    descriptor
        .required_limits
        .max_binding_array_sampler_elements_per_shader_stage =
        granted.max_binding_array_sampler_elements_per_shader_stage;
    // SAFETY: `ExperimentalFeatures::enabled` asks the caller to accept that
    // experimental APIs may hold bugs and to report them. The renderer uses
    // the experimental ray queries only through this module, only on a
    // device that advertises them, and keeps what a built TLAS references
    // alive (see `RayScene`).
    descriptor.experimental_features = unsafe { wgpu::ExperimentalFeatures::enabled() };
}

/// `BLAS_INPUT` on a device with ray queries, for the buffers meshes draw
/// from, and `COPY_SRC`: the traced shadows copy masked meshes' uvs
/// (`ray_shadows.rs`). Nothing otherwise.
pub(crate) fn mesh_input(device: &wgpu::Device) -> wgpu::BufferUsages {
    if device
        .features()
        .contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY)
    {
        wgpu::BufferUsages::BLAS_INPUT | wgpu::BufferUsages::COPY_SRC
    } else {
        wgpu::BufferUsages::empty()
    }
}

/// Why the ray-traced settings cannot draw on this device, if they cannot,
/// and the detail.
pub(crate) fn refusal(gpu: &Gpu) -> Option<(SettingRefusal, String)> {
    let info = gpu.adapter.get_info();
    if gpu.is_software() {
        return Some((
            SettingRefusal::SoftwareAdapter,
            format!("{} is a software adapter", info.name),
        ));
    }
    if gpu.device.features().contains(FEATURES) && info.backend == wgpu::Backend::Vulkan {
        return None;
    }
    let missing = FEATURES - gpu.adapter.features();
    Some((
        SettingRefusal::NoRayQueries,
        if !missing.is_empty() {
            format!("{} has no {missing:?}", info.name)
        } else if info.backend != wgpu::Backend::Vulkan {
            format!(
                "the ray scene builds on Vulkan only, not {:?}",
                info.backend
            )
        } else {
            format!("the device on {} was made without ray queries: no ray-traced setting was selected when it was made", info.name)
        },
    ))
}

/// Whether the ray-traced settings are refused only because this device was
/// made without ray queries, on a GPU and backend that trace rays: a device
/// made for a ray-traced setting asks for them ([`request`]), so they draw
/// after a restart.
pub(crate) fn after_restart(gpu: &Gpu) -> bool {
    !gpu.is_software()
        && gpu.adapter.features().contains(FEATURES)
        && gpu.adapter.get_info().backend == wgpu::Backend::Vulkan
        && !gpu.device.features().contains(FEATURES)
}

/// The ray scene's state, for diagnostics and evidence
/// ([`crate::GpuReadout::ray_scene`]).
#[derive(Debug, Clone, PartialEq)]
pub struct RaySceneReadout {
    /// Why it is not built on this device, and the detail.
    pub refused: Option<(SettingRefusal, String)>,
    /// BLAS held, and the triangles in them.
    pub blases: u32,
    pub triangles: u64,
    /// BLAS that hold a heightfield page's boxes, and the boxes in them.
    pub terrain_blases: u32,
    pub terrain_boxes: u64,
    /// The bytes the BLAS were built at, by the driver's size query; a
    /// compacted BLAS takes less, which wgpu does not report.
    pub blas_bytes: u64,
    /// BLAS compacted so far, of those held.
    pub compacted: u32,
    /// Index ranges waiting for their first build (over the frame budget).
    pub waiting: u32,
    /// How far from the eye scatter copies are in the TLAS, in metres.
    pub reach: f32,
    /// The parts' instances the CPU wrote, and from the last read-back
    /// build: the scatter copies within the reach and the instances written
    /// for them (a copy's level may have several parts), and those past
    /// the instance buffer, which grows for the next frame.
    pub part_instances: u32,
    pub copies_in_reach: u32,
    pub copy_instances: u32,
    pub dropped_instances: u32,
    /// The rows the instance buffer and TLAS hold, and the rows the last
    /// build took: the parts', and the copies' the frame before needed
    /// with a margin. Rows past those written are inactive.
    pub capacity: u32,
    pub built_rows: u32,
    /// BLAS built and TLAS builds since the ray scene was made.
    pub blas_builds: u64,
    pub tlas_builds: u64,
    /// The parts the last frame listed again, and how often the scatter
    /// runs' tables were made since the ray scene was.
    pub parts_listed: u32,
    pub run_tables: u64,
    /// How often the rows, geometry and textures rays read were laid out
    /// for all parts at once, not only for those listed again.
    pub full_layouts: u64,
    /// The bytes of the buffers that hold that geometry, and the parts it
    /// had no room for on this device, which rays meet without it.
    pub pooled_bytes: u64,
    pub bare_parts: u32,
    /// CPU milliseconds the last BLAS builds and the last TLAS build took
    /// to encode and submit, and all builds together since it was made.
    pub blas_cpu_ms: f64,
    pub tlas_cpu_ms: f64,
    pub build_cpu_ms_total: f64,
}

/// What a BLAS holds: one index range of one mesh, and whether it is
/// opaque to rays.
#[derive(Clone, PartialEq, Eq, Hash)]
struct BlasKey {
    mesh: DrawnMesh,
    first_index: u32,
    index_count: u32,
    /// `Part::owner`: the page's part whose triangles it holds.
    owner: u32,
    opaque: bool,
}

struct BlasEntry {
    blas: wgpu::Blas,
    /// It holds a heightfield page's boxes, not triangles.
    boxes: bool,
    /// The geometry it was built from, and the pose the GPU skinned it in
    /// (`GpuMesh::revision`): a mesh whose geometry is another (a replaced
    /// payload, a new pose) builds again.
    source: Weak<CpuGeometry>,
    revision: u64,
    triangles: u64,
    bytes: u64,
    compaction: Compaction,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Compaction {
    /// Rebuilt per pose: never compacted.
    Never,
    /// Built; compaction asked for once the build completes.
    Preparing,
    Compacted,
}

/// A range to build: its mesh, and whether as a heightfield page's boxes.
type Build<'a> = (BlasKey, &'a GpuMesh, bool);

/// Where the triangles of a BLAS come from.
enum Triangles {
    /// The mesh's own streams, from this index on.
    Streams(u32),
    /// The corners made of a range of its faces, by its place among those.
    Corners(usize),
}

/// Where a range's BLAS is among the addresses instances are written with.
type Place = u32;

/// The place of the box all voxel volumes share.
const VOLUMES: Place = 0;

/// The address of the BLAS at each place, or 0 while there is none: a frame's
/// instances look up nothing else.
struct Addresses {
    at: Vec<u64>,
    free: Vec<Place>,
}

impl Addresses {
    fn take(&mut self) -> Place {
        self.free.pop().unwrap_or_else(|| {
            self.at.push(0);
            self.at.len() as Place - 1
        })
    }

    fn free(&mut self, place: Place) {
        self.set(place, None);
        self.free.push(place);
    }

    fn set(&mut self, place: Place, blas: Option<&wgpu::Blas>) {
        self.at[place as usize] = blas.and_then(wgpu::Blas::handle).unwrap_or(0);
    }

    fn of(&self, place: Place) -> u64 {
        self.at[place as usize]
    }
}

/// A part as the last listing found it.
struct Listed {
    /// Its BLAS; none for a voxel volume, in the box all volumes share.
    key: Option<BlasKey>,
    /// What the tables of the scatter run it is a level part of hold of it
    /// besides its BLAS: its mask and its wind bend. None for a part with
    /// an instance of its own.
    level: Option<(u8, f32)>,
    /// How rays read its geometry and row, where they do.
    pooled: Option<Masked>,
}

/// The parts that take a BLAS.
struct Users {
    parts: u32,
    /// Those of them that are a scatter run's level parts.
    levels: u32,
    /// The last to come, unless it has gone or takes another since.
    part: PartId,
    place: Place,
}

/// A shown part's instance: where its BLAS is, transform (3×4, row-major),
/// mask and its material's wind bend (0: no wind).
#[derive(PartialEq)]
struct Instance {
    place: Place,
    part: PartId,
    transform: [f32; 12],
    mask: u8,
    bend: f32,
}

impl Instance {
    /// Whether it colours the sunlight through it.
    fn tints(&self) -> bool {
        self.mask & MASK_TINTED_SHADOW != 0
    }
}

/// What a submitted TLAS build may still be reading, kept until the GPU
/// has finished the work submitted before it was retired.
enum Retired {
    Blas(#[allow(dead_code, reason = "held until the GPU is done")] wgpu::Blas),
    Buffer(#[allow(dead_code, reason = "held until the GPU is done")] wgpu::Buffer),
    Tlas(#[allow(dead_code, reason = "held until the GPU is done")] wgpu::Tlas),
}

/// What the tables hold of a scatter run, as its parts were last listed.
#[derive(Debug, PartialEq)]
struct RunRow {
    /// Its first and count of level parts are from its own first one.
    words: [u32; RUN_WORDS],
    copies: u32,
    /// Its level parts: the place of the BLAS it takes, none for one that rays
    /// do not meet, and the words after its address.
    parts: Vec<(Option<Place>, [u32; 2])>,
}

/// The scatter runs as the instance pass reads them.
struct Runs {
    runs: wgpu::Buffer,
    chunks: wgpu::Buffer,
    level_parts: wgpu::Buffer,
    chunk_count: u32,
}

/// The instance buffer, the TLAS built from it and the scratch the build
/// uses, all for `capacity` rows.
struct Built {
    instances: wgpu::Buffer,
    tlas: wgpu::Tlas,
    scratch: wgpu::Buffer,
    capacity: u32,
}

pub(crate) struct RayScene {
    device: wgpu::Device,
    blases: HashMap<BlasKey, BlasEntry>,
    addresses: Addresses,
    built: Option<Built>,
    /// The parts rays meet, by id, and where in `instances` each is.
    parts: Vec<Option<(Listed, Option<u32>)>>,
    instances: Vec<Instance>,
    users: HashMap<BlasKey, Users>,
    /// The parts this frame listed again; none when it listed all of them.
    listed: Option<Vec<PartId>>,
    /// The unit box their instances stretch, once one is shown.
    volume_box: Option<wgpu::Blas>,
    /// Counts the TLAS made, so what binds it knows when it is another.
    generation: u64,
    /// The TLAS has been built, so a ray may trace it.
    traceable: bool,
    /// The scatter runs' tables, and whether something they hold changed.
    runs: Option<Runs>,
    runs_stale: bool,
    /// Every run that rays meet, or none for one they do not, and the parts
    /// of runs listed again since.
    run_rows: IdMap<render_model::RenderHandle, Option<RunRow>>,
    runs_listed: PartSet,
    run_tables: u64,
    pipeline: Option<wgpu::ComputePipeline>,
    params: wgpu::Buffer,
    counters: wgpu::Buffer,
    counters_readback: CounterReadback,
    /// The last read-back counters, and whether any have been: the first
    /// build waits for its own.
    counted: [u32; COUNTERS],
    counted_once: bool,
    /// Every part is to be listed again.
    stale: bool,
    /// The TLAS was built this frame.
    built_this_frame: bool,
    /// The reach asked for in place of the sun's (tools and tests).
    reach_override: Option<f32>,
    reach: f32,
    part_rows: u32,
    built_rows: u32,
    retired: Vec<(Arc<AtomicBool>, Retired)>,
    /// The TLAS build (instance pass and build) and the BLAS builds.
    timer: Option<crate::timing::PassTimer>,
    blas_timer: Option<crate::timing::PassTimer>,
    probe: Option<wgpu::ComputePipeline>,
    /// Heightfield pages are expanded to triangles, not met as boxes.
    terrain_triangles: bool,
    boxes: Option<crate::terrain_boxes::BoxKernel>,
    corners: Option<crate::cube_corners::CornerKernel>,
    /// Since which frame each range waiting for a build has waited.
    waiting_since: HashMap<BlasKey, u64>,
    /// BLAS keys whose compaction is still pending (`Compaction::Preparing`),
    /// so `compact()` inspects only pending entries rather than scanning all
    /// BLASes every frame.
    pending_compaction: Vec<BlasKey>,
    /// Whether instances, BLAS handles, or scatter tables changed since the
    /// last TLAS build; static frames skip the CPU upload and GPU TLAS build.
    tlas_dirty: bool,
    /// A scatter-bearing TLAS build completed while `counters_readback` was
    /// busy, so its demand/drop counters were not copied. Keep a fresh build
    /// pending once the in-flight readback finishes so any dropped copies are
    /// recovered even if the camera stops moving.
    scatter_unmeasured: bool,
    /// Number of live part instances with `bend > 0.0` (sway in wind).
    swaying_instances: u32,
    /// Those that colour the sunlight through them (`MASK_TINTED_SHADOW`).
    tinted_instances: u32,
    /// Environment/camera inputs of the last TLAS build for static-frame skip.
    last_wind: [f32; 4],
    last_time: f32,
    last_eye: glam::Vec3,
    last_reach: f32,
    last_view_measure: [f32; 2],
    frames: u64,
    /// Every shown part's geometry and row is for rays to read, not only
    /// the masked ones' (`ray_gi.rs`).
    pools: Pools,
    blas_builds: u64,
    tlas_builds: u64,
    blas_cpu_ms: f64,
    tlas_cpu_ms: f64,
    build_cpu_ms_total: f64,
}

impl RayScene {
    fn new(gpu: &Gpu) -> Self {
        let device = &gpu.device;
        let buffer = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let counter_bytes = (COUNTERS * 4) as u64;
        Self {
            device: device.clone(),
            blases: HashMap::new(),
            addresses: Addresses {
                at: vec![0],
                free: Vec::new(),
            },
            built: None,
            parts: Vec::new(),
            instances: Vec::new(),
            users: HashMap::new(),
            listed: None,
            volume_box: None,
            generation: 0,
            traceable: false,
            runs: None,
            runs_stale: true,
            run_rows: IdMap::default(),
            runs_listed: PartSet::default(),
            run_tables: 0,
            pipeline: None,
            params: buffer(
                "render-wgpu ray instances params",
                PARAMS_BYTES,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
            counters: buffer(
                "render-wgpu ray instances counters",
                counter_bytes,
                wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST
                    | wgpu::BufferUsages::COPY_SRC,
            ),
            counters_readback: CounterReadback::new(
                device,
                "render-wgpu ray instances counters readback",
                COUNTERS,
            ),
            counted: [0; COUNTERS],
            counted_once: false,
            stale: true,
            pools: Pools::Masked,
            built_this_frame: false,
            reach_override: None,
            reach: DEFAULT_REACH,
            part_rows: 0,
            built_rows: 0,
            retired: Vec::new(),
            timer: crate::timing::PassTimer::new(gpu, "ray-scene"),
            blas_timer: crate::timing::PassTimer::new(gpu, "ray-blas"),
            probe: None,
            terrain_triangles: false,
            boxes: None,
            corners: None,
            waiting_since: HashMap::new(),
            pending_compaction: Vec::new(),
            tlas_dirty: true,
            scatter_unmeasured: false,
            swaying_instances: 0,
            tinted_instances: 0,
            last_wind: [0.0; 4],
            last_time: 0.0,
            last_eye: glam::Vec3::ZERO,
            last_reach: 0.0,
            last_view_measure: [0.0; 2],
            frames: 0,
            blas_builds: 0,
            tlas_builds: 0,
            blas_cpu_ms: 0.0,
            tlas_cpu_ms: 0.0,
            build_cpu_ms_total: 0.0,
        }
    }

    /// The parts this frame listed again; none when it listed all of them.
    pub fn listed(&self) -> Option<&[PartId]> {
        self.listed.as_deref()
    }

    /// How rays read a part's geometry and row, where they do.
    pub fn pooled(&self, part: PartId) -> Option<&Masked> {
        self.parts.get(part as usize)?.as_ref()?.0.pooled.as_ref()
    }

    /// Every such part.
    pub fn all_pooled(&self) -> impl Iterator<Item = &Masked> {
        (self.parts.iter().flatten()).filter_map(|(listed, _)| listed.pooled.as_ref())
    }

    /// Whether a part is a voxel volume rays meet.
    pub fn is_volume(&self, part: PartId) -> bool {
        let listed = self.parts.get(part as usize).and_then(Option::as_ref);
        listed.is_some_and(|(listed, _)| listed.key.is_none())
    }

    /// Take in how a part is listed now, and its instance if it has one of
    /// its own. A BLAS it leaves with no other part to take it joins `left`.
    fn list(
        &mut self,
        id: PartId,
        now: Option<(Listed, Option<Instance>)>,
        left: &mut Vec<BlasKey>,
    ) {
        if self.parts.len() <= id as usize {
            self.parts.resize_with(id as usize + 1, || None);
        }
        let was = self.parts[id as usize].take();
        let (now, instance) = now.unzip();
        let mut instance = instance.flatten();
        let level = |listed: &Listed| Some((listed.level?, listed.key.clone()));
        self.runs_stale |=
            was.as_ref().and_then(|(was, _)| level(was)) != now.as_ref().and_then(level);
        // Scatter parts have no standalone `Instance`: `cs_instances` reads
        // their `parts` row (`model`, `fade`) directly, so any transform or
        // row update on a live scatter part must rebuild the TLAS.
        if now.as_ref().is_some_and(|now| now.level.is_some()) {
            self.tlas_dirty = true;
        }
        if let Some((key, level)) = now
            .as_ref()
            .and_then(|now| Some((now.key.as_ref()?, now.level)))
        {
            let users = self.users.entry(key.clone()).or_insert_with(|| Users {
                parts: 0,
                levels: 0,
                part: id,
                place: self.addresses.take(),
            });
            if let Some(instance) = &mut instance {
                instance.place = users.place;
            }
            users.parts += 1;
            users.levels += u32::from(level.is_some());
            // The parts made anew in the place of others come after those
            // went: looking for one of them goes over all parts.
            users.part = id;
        }
        let mut at = None;
        if let Some((was, instance)) = was {
            at = instance;
            if let Some((key, users)) = was
                .key
                .and_then(|key| self.users.get_mut(&key).map(|users| (key, users)))
            {
                users.parts -= 1;
                users.levels -= u32::from(was.level.is_some());
                if users.parts == 0 {
                    left.push(key);
                }
            }
        }
        let at = match (at, instance) {
            (Some(at), Some(instance)) => {
                let prev = &mut self.instances[at as usize];
                if *prev != instance {
                    if prev.bend > 0.0 {
                        self.swaying_instances -= 1;
                    }
                    if instance.bend > 0.0 {
                        self.swaying_instances += 1;
                    }
                    self.tinted_instances -= u32::from(prev.tints());
                    self.tinted_instances += u32::from(instance.tints());
                    *prev = instance;
                    self.tlas_dirty = true;
                }
                Some(at)
            }
            (None, Some(instance)) => {
                if instance.bend > 0.0 {
                    self.swaying_instances += 1;
                }
                self.tinted_instances += u32::from(instance.tints());
                self.instances.push(instance);
                self.tlas_dirty = true;
                Some(self.instances.len() as u32 - 1)
            }
            (Some(at), None) => {
                let removed = self.instances.swap_remove(at as usize);
                if removed.bend > 0.0 {
                    self.swaying_instances -= 1;
                }
                self.tinted_instances -= u32::from(removed.tints());
                // The last one is in its place now.
                if let Some(moved) = self.instances.get(at as usize) {
                    if let Some((_, place)) = &mut self.parts[moved.part as usize] {
                        *place = Some(at);
                    }
                }
                self.tlas_dirty = true;
                None
            }
            (None, None) => None,
        };
        self.parts[id as usize] = now.map(|now| (now, at));
    }

    /// A part that takes the BLAS of `key`.
    fn user(&mut self, key: &BlasKey) -> Option<PartId> {
        let takes = |listed: &Option<(Listed, Option<u32>)>| {
            (listed.as_ref()).is_some_and(|(listed, _)| listed.key.as_ref() == Some(key))
        };
        let users = self.users.get_mut(key)?;
        if !self.parts.get(users.part as usize).is_some_and(takes) {
            users.part = self.parts.iter().position(takes)? as PartId;
        }
        Some(users.part)
    }

    /// The BLAS of `key` is another: instances are written with its address,
    /// and the runs' tables that name it are out of date.
    fn replaced(&mut self, key: &BlasKey) {
        let Some(users) = self.users.get(key) else {
            return;
        };
        let entry = self.blases.get(key);
        (self.addresses).set(users.place, entry.map(|entry| &entry.blas));
        self.runs_stale |= users.levels > 0;
        self.tlas_dirty = true;
    }

    /// The TLAS to trace and its generation, once one has been built.
    pub fn traced(&self) -> Option<(&wgpu::Tlas, u64)> {
        let built = self.built.as_ref().filter(|_| self.traceable)?;
        Some((&built.tlas, self.generation))
    }

    /// Whether the TLAS needs a CPU row upload and GPU rebuild for this frame's
    /// camera and environment inputs.
    fn needs_tlas_build(
        &self,
        eye: glam::Vec3,
        reach: f32,
        view_measure: [f32; 2],
        wind: [f32; 4],
        time: f32,
    ) -> bool {
        self.needs_tlas_build_with(
            self.built.is_some(),
            self.runs.is_some(),
            self.counters_readback.in_flight(),
            eye,
            reach,
            view_measure,
            wind,
            time,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn needs_tlas_build_with(
        &self,
        has_built: bool,
        has_runs: bool,
        readback_in_flight: bool,
        eye: glam::Vec3,
        reach: f32,
        view_measure: [f32; 2],
        wind: [f32; 4],
        time: f32,
    ) -> bool {
        let wind_moved = wind != self.last_wind || (wind[2] > 0.0 && time != self.last_time);
        !self.traceable
            || !has_built
            || self.tlas_dirty
            || (self.swaying_instances > 0 && wind_moved)
            || (has_runs
                && ((self.scatter_unmeasured && !readback_in_flight)
                    || eye != self.last_eye
                    || reach != self.last_reach
                    || view_measure != self.last_view_measure
                    || wind_moved))
    }

    /// Whether something in it colours the sunlight through it.
    pub fn has_tinted_shadows(&self) -> bool {
        self.tinted_instances > 0
    }

    pub fn readout(&self) -> RaySceneReadout {
        RaySceneReadout {
            refused: None,
            blases: self.blases.len() as u32,
            triangles: self
                .blases
                .values()
                .filter(|entry| !entry.boxes)
                .map(|entry| entry.triangles)
                .sum(),
            terrain_blases: self.blases.values().filter(|entry| entry.boxes).count() as u32,
            terrain_boxes: self
                .blases
                .values()
                .filter(|entry| entry.boxes)
                .map(|entry| entry.triangles)
                .sum(),
            blas_bytes: self.blases.values().map(|entry| entry.bytes).sum(),
            compacted: self
                .blases
                .values()
                .filter(|entry| entry.compaction == Compaction::Compacted)
                .count() as u32,
            waiting: self.waiting_since.len() as u32,
            reach: self.reach,
            part_instances: self.part_rows,
            copies_in_reach: self.counted[1],
            copy_instances: self.counted[0] - self.counted[2],
            dropped_instances: self.counted[2],
            capacity: self.built.as_ref().map_or(0, |built| built.capacity),
            built_rows: self.built_rows,
            blas_builds: self.blas_builds,
            tlas_builds: self.tlas_builds,
            parts_listed: self
                .listed
                .as_ref()
                .map_or(self.parts.len(), |listed| listed.len()) as u32,
            run_tables: self.run_tables,
            full_layouts: 0,
            pooled_bytes: 0,
            bare_parts: 0,
            blas_cpu_ms: self.blas_cpu_ms,
            tlas_cpu_ms: self.tlas_cpu_ms,
            build_cpu_ms_total: self.build_cpu_ms_total,
        }
    }

    /// The TLAS build's timing, then the BLAS builds'.
    pub fn timings(&self) -> [crate::GpuPassTiming; 2] {
        [
            self.timer.as_ref().map_or_else(
                || crate::timing::untimed("ray-scene"),
                crate::timing::PassTimer::readout,
            ),
            self.blas_timer.as_ref().map_or_else(
                || crate::timing::untimed("ray-blas"),
                crate::timing::PassTimer::readout,
            ),
        ]
    }

    /// Keep `retired` until the GPU has finished every submission so far.
    fn retire(&mut self, queue: &wgpu::Queue, retired: Retired) {
        let done = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&done);
        queue.on_submitted_work_done(move || flag.store(true, Ordering::Release));
        self.retired.push((done, retired));
    }

    /// Take the counters of the last read-back build, without waiting.
    fn collect_counters(&mut self) {
        if let Some(counted) = self.counters_readback.take(&self.device) {
            self.counted.copy_from_slice(counted);
            if self.counted[2] > 0 {
                self.tlas_dirty = true;
            }
        }
    }
}

impl Drop for RayScene {
    /// The GPU may still be building or tracing with what the ray scene
    /// holds, which wgpu does not know of: wait for it first.
    fn drop(&mut self) {
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
    }
}

/// A ray for [`Renderer::trace_rays`]: from `origin` along `direction`, up
/// to `reach`, seeing the instances whose mask shares a bit with `mask`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProbeRay {
    pub origin: [f32; 3],
    pub direction: [f32; 3],
    pub reach: f32,
    pub mask: u8,
}

/// The closest hit of a [`ProbeRay`]: how far along it, and the node whose
/// part it hit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProbeHit {
    pub distance: f32,
    pub node: Option<render_model::RenderHandle>,
    pub front_face: bool,
}

impl Renderer {
    /// Build the ray scene and keep it current, or with `false` drop it
    /// unless a ray-traced setting draws: for tools and tests.
    #[doc(hidden)]
    pub fn set_ray_scene(&mut self, wanted: bool) {
        self.ray_scene_wanted = wanted;
        self.keep_ray_scene();
    }

    /// Make or drop the ray scene, and what the ray-traced settings bind
    /// beside it, as they and the tools ask.
    fn keep_ray_scene(&mut self) {
        let lit = self.ray_gi_wanted();
        // A reflection shades what it meets, and the offline reference's
        // paths read what global illumination's do.
        let pooled = lit || self.ray_reference_wanted || self.ray_reflections_drawn();
        let direct = self.ray_direct_drawn();
        let traced = self.ray_shadows_drawn() || direct || self.ray_occlusion_drawn() || pooled;
        if !(self.ray_scene_wanted || traced) {
            self.ray_scene = None;
        } else if self.ray_scene.is_none() && refusal(&self.gpu).is_none() {
            let mut scene = RayScene::new(&self.gpu);
            scene.terrain_triangles = self.ray_terrain_triangles;
            self.ray_scene = Some(scene);
        }
        if !traced || self.ray_scene.is_none() {
            self.ray_shadows = None;
        } else if self.ray_shadows.is_none() {
            self.ray_shadows = Some(crate::ray_shadows::RayShadows::new(
                &self.gpu,
                self.ray_pool_page,
            ));
        }
        if !direct || self.ray_shadows.is_none() {
            self.ray_direct = None;
        } else if self.ray_direct.is_none() {
            self.ray_direct = Some(crate::ray_direct::RayDirect::new(&self.gpu));
        }
        if !lit || self.ray_shadows.is_none() {
            self.ray_gi = None;
        } else if self.ray_gi.is_none() {
            self.ray_gi = Some(crate::ray_gi::RayGi::new(&self.gpu));
        }
        if let Some(scene) = &mut self.ray_scene {
            let pools = if pooled {
                Pools::All
            } else if direct {
                Pools::Glowing
            } else {
                Pools::Masked
            };
            scene.stale |= scene.pools != pools;
            scene.pools = pools;
        }
    }

    /// Take scatter copies into the TLAS within `reach` metres of the eye,
    /// or with `None` within the sun's shadow reach: for tools and tests.
    #[doc(hidden)]
    pub fn set_ray_reach(&mut self, reach: Option<f32>) {
        if let Some(scene) = &mut self.ray_scene {
            scene.reach_override = reach;
        }
    }

    /// Have rays meet heightfield tiles as triangles expanded on the CPU
    /// instead of in their pages: for tools and tests that compare the two.
    #[doc(hidden)]
    pub fn set_ray_terrain_triangles(&mut self, triangles: bool) {
        self.ray_terrain_triangles = triangles;
        if let Some(scene) = &mut self.ray_scene {
            scene.terrain_triangles = triangles;
            scene.stale = true;
        }
    }

    /// The ray scene's readout while it is asked for.
    pub(crate) fn ray_scene_readout(&self) -> Option<RaySceneReadout> {
        if !(self.ray_scene_wanted
            || self.ray_reference_wanted
            || self.ray_shadows_drawn()
            || self.ray_direct_drawn()
            || self.ray_reflections_drawn()
            || self.ray_occlusion_drawn())
        {
            return None;
        }
        Some(match (&self.ray_scene, refusal(&self.gpu)) {
            (Some(scene), _) => RaySceneReadout {
                full_layouts: self.ray_shadows.as_ref().map_or(0, |held| held.layouts),
                bare_parts: (self.ray_shadows.as_ref()).map_or(0, |held| held.pooled().0),
                pooled_bytes: (self.ray_shadows.as_ref()).map_or(0, |held| held.pooled().1),
                ..scene.readout()
            },
            (None, refused) => RaySceneReadout {
                refused,
                blases: 0,
                triangles: 0,
                terrain_blases: 0,
                terrain_boxes: 0,
                blas_bytes: 0,
                compacted: 0,
                waiting: 0,
                reach: 0.0,
                part_instances: 0,
                copies_in_reach: 0,
                copy_instances: 0,
                dropped_instances: 0,
                capacity: 0,
                built_rows: 0,
                blas_builds: 0,
                tlas_builds: 0,
                parts_listed: 0,
                run_tables: 0,
                full_layouts: 0,
                pooled_bytes: 0,
                bare_parts: 0,
                blas_cpu_ms: 0.0,
                tlas_cpu_ms: 0.0,
                build_cpu_ms_total: 0.0,
            },
        })
    }

    /// Bring the ray scene up to date with the parts, after `prepare` has
    /// uploaded them: `changed` names the parts written, added or removed
    /// since the last frame, and `runs_changed` says scatter runs were. The
    /// TLAS is built at the frame's first world view, from its eye.
    pub(crate) fn prepare_ray_scene(&mut self, changed: Vec<PartId>, runs_changed: bool) {
        self.keep_ray_scene();
        let Some(mut scene) = self.ray_scene.take() else {
            return;
        };
        for timer in [&mut scene.timer, &mut scene.blas_timer]
            .into_iter()
            .flatten()
        {
            timer.collect(&self.gpu);
        }
        scene.collect_counters();
        let done = |(done, _): &mut (Arc<AtomicBool>, _)| done.load(Ordering::Acquire);
        let gone: Vec<_> = scene.retired.extract_if(.., done).collect();
        if !gone.is_empty() {
            self.preparation.let_go(gone);
        }
        scene.built_this_frame = false;
        scene.runs_stale |= runs_changed;
        if scene.boxes.is_none() && !self.tables.parts.terrain.is_empty() {
            let module = self
                .layouts
                .shaders
                .module(
                    &self.gpu.device,
                    crate::shaders::Entry::TerrainBoxes,
                    crate::shaders::Features::default(),
                )
                .expect("the terrain boxes compose");
            scene.boxes = Some(crate::terrain_boxes::BoxKernel::new(&self.gpu, &module));
        }
        if scene.corners.is_none() && self.cube_pages.any() {
            let shaders = &mut self.layouts.shaders;
            let entry = crate::shaders::Entry::CubeCorners;
            let module = shaders
                .module(&self.gpu.device, entry, crate::shaders::Features::default())
                .expect("the cube corners compose");
            scene.corners = Some(CornerKernel::new(&self.gpu, &module));
        }
        scene.listed = (!std::mem::take(&mut scene.stale)).then_some(changed);
        let builds = self.list_parts(&mut scene);
        compact(&self.gpu, &mut scene);
        if !builds.is_empty() {
            self.build_blases(&mut scene, &builds);
        }
        self.ray_scene = Some(scene);
        self.prepare_ray_shadows();
    }

    /// List the frame's parts, and return the BLAS to build this frame
    /// within the budget: new ranges, and ranges whose geometry changed.
    fn list_parts<'a>(&'a self, scene: &mut RayScene) -> Vec<Build<'a>> {
        scene.frames += 1;
        let mut left = Vec::new();
        let listed = scene.listed.take();
        let mut list = |id| {
            if (self.tables.parts.state[id as usize].scatter_level).is_some() {
                scene.runs_listed.insert(id);
            }
            let now = self.ray_part(scene, id);
            scene.list(id, now, &mut left);
        };
        match &listed {
            Some(ids) => ids.iter().copied().for_each(&mut list),
            None => (0..self.tables.parts.meta.len() as PartId).for_each(&mut list),
        }
        scene.listed = listed;
        // Ranges no shown part draws any more: their BLAS go once the GPU is
        // done with the builds that used them.
        left.retain(|key| {
            let gone = scene.users.get(key).is_some_and(|users| users.parts == 0);
            if gone {
                if let Some(users) = scene.users.remove(key) {
                    scene.addresses.free(users.place);
                }
            }
            gone
        });
        take_over(scene, &left);
        for key in left {
            scene.waiting_since.remove(&key);
            if let Some(entry) = scene.blases.remove(&key) {
                scene.tlas_dirty = true;
                scene.retire(&self.gpu.queue, Retired::Blas(entry.blas));
            }
        }
        if scene.waiting_since.is_empty() {
            return Vec::new();
        }
        // One that has built before pays for new ones, also where all it held
        // went as they came.
        let least = match scene.blas_builds {
            0 => 0,
            _ => BUILD_TRIANGLES_PER_FRAME / BUILDS_PER_FRAME,
        };
        // The waiting ranges, with their triangles and since when.
        let waiting: Vec<(BlasKey, u64)> = (scene.waiting_since.iter())
            .map(|(key, since)| (key.clone(), *since))
            .collect();
        let mut wanted: Vec<(PartId, (Build<'a>, u64, u64))> = waiting
            .into_iter()
            .filter_map(|(key, since)| {
                let id = scene.user(&key)?;
                let mesh = self.part_mesh(self.tables.parts.meta[id as usize].as_ref()?)?;
                let boxes = mesh.terrain.is_some() && !scene.terrain_triangles;
                let triangles = u64::from(key.index_count / 3);
                let least = match scene.blases.contains_key(&key) {
                    true => 0,
                    false => least,
                };
                let cost = if boxes { least } else { triangles.max(least) };
                Some((id, ((key, mesh, boxes), cost, since)))
            })
            .collect();
        // Of those that wait as long, the nearest to where the next frame is
        // drawn from.
        let eye = self.primary_eye().unwrap_or_default();
        let away = |id: PartId| {
            let bounds = &self.tables.parts.state[id as usize].world_bounds;
            eye.clamp(bounds.min, bounds.max.max(bounds.min))
                .distance_squared(eye)
        };
        wanted.sort_by_cached_key(|(id, _)| (ordered(away(*id)), *id));
        let mut wanted = wanted.into_iter().map(|(_, wanted)| wanted).collect();
        let builds: Vec<Build<'a>> = scheduled(&mut wanted, BUILD_TRIANGLES_PER_FRAME)
            .into_iter()
            .map(|(build, ..)| build)
            .collect();
        // One the device has no room for waits anew.
        for (key, ..) in &builds {
            scene.waiting_since.insert(key.clone(), scene.frames);
        }
        builds
    }

    /// How rays meet a part, if they do, and its instance; a scatter run's
    /// level part needs its BLAS, but its instances are the copies'. Its
    /// range waits for a build unless its BLAS holds its geometry.
    fn ray_part(&self, scene: &mut RayScene, id: PartId) -> Option<(Listed, Option<Instance>)> {
        let parts = &self.tables.parts;
        let part = parts.meta[id as usize].as_ref()?;
        let state = &parts.state[id as usize];
        let scattered = state.scatter_level.is_some();
        let features = state.class.features;
        if !state.shown
            || state.went
            || state.layer != render_model::RenderLayer::Scene
            || state.class.lines
            || features.contains(crate::shaders::Features::IMPOSTOR)
            || features.contains(crate::shaders::Features::BILLBOARD)
            || (scattered && state.class.blend)
            // A volume is one instance, by the part that draws the rest.
            || features.contains(crate::shaders::Features::BLENDED_CELLS)
            || features.is_material_cells()
            // Rays meet the level a copy draws at.
            || state.scatter_level.is_some_and(|level| level >= crate::tables::CASTER_LEVELS)
            || part.wireframe
            || id >= 1 << 24
        {
            return None;
        }
        let mask = part_mask(state);
        if mask == 0 {
            return None;
        }
        let row = id as usize * crate::tables::PART_ROW_FLOATS;
        let model = &parts.gpu[row..row + 16];
        if features.contains(crate::shaders::Features::VOLUME) {
            if scene.volume_box.is_none() {
                scene.volume_box = volume_box(&self.gpu);
                scene.addresses.set(VOLUMES, scene.volume_box.as_ref());
            }
            let solid = &state.local_bounds;
            let stretched = glam::Mat4::from_cols_slice(model)
                * glam::Mat4::from_translation(solid.min)
                * glam::Mat4::from_scale(solid.max - solid.min);
            let listed = Listed {
                key: None,
                level: None,
                pooled: None,
            };
            let instance = Instance {
                place: VOLUMES,
                part: id,
                transform: rows_of(&stretched.to_cols_array()),
                mask,
                bend: 0.0,
            };
            return Some((listed, Some(instance)));
        }
        if part.index_count < 3 {
            return None;
        }
        let mesh = self.part_mesh(part)?;
        if mesh.topology != Topology::Triangles {
            return None;
        }
        let key = blas_key(part, state);
        let boxes = mesh.terrain.is_some() && !scene.terrain_triangles;
        let current = scene.blases.get(&key).is_some_and(|entry| {
            ptr_eq(&entry.source, &mesh.cpu)
                && entry.revision == mesh.revision
                && entry.boxes == boxes
        });
        if current {
            scene.waiting_since.remove(&key);
        } else {
            let frame = scene.frames;
            scene.waiting_since.entry(key.clone()).or_insert(frame);
        }
        let pooled = features.contains(crate::shaders::Features::MASK)
            || state.class.tinted_shadow
            || mask & MASK_PATH != 0
                && match scene.pools {
                    Pools::Masked => false,
                    Pools::Glowing => glows(parts, id),
                    Pools::All => true,
                };
        let range = match pooled {
            false => None,
            true if boxes => Some((0, 0)),
            true if mesh.cubes.is_some() => Some((part.first_index, part.index_count)),
            true => {
                (mesh.as_triangles(&self.gpu)).map(|triangles| mesh.triangle_range(part, triangles))
            }
        };
        let bowed = self.sway(id).is_some();
        let geometry = match (range, boxes) {
            (Some(_), true) => Some(Pooled::Page),
            (Some((first_index, index_count)), false) if mesh.cubes.is_some() => {
                Some(Pooled::Cubes {
                    first_index,
                    index_count,
                })
            }
            (Some((first_index, index_count)), false) => Some(Pooled::Range {
                first_index,
                index_count,
            }),
            (None, _) => bowed.then_some(Pooled::Sway),
        };
        let pooled = geometry.map(|geometry| Masked {
            part: id,
            mesh: part.drawn_mesh(),
            geometry,
            glows: scene.pools != Pools::Masked && glows(parts, id),
        });
        let mask = mask | if bowed { MASK_BOWED } else { 0 };
        let bend = self.wind_bend(&part.material, state);
        let instance = (!scattered).then(|| Instance {
            // `RayScene::list` knows where.
            place: Place::MAX,
            part: id,
            transform: rows_of(model),
            mask,
            bend,
        });
        let listed = Listed {
            key: Some(key),
            level: scattered.then_some((mask, bend)),
            pooled,
        };
        Some((listed, instance))
    }

    /// A part's material's wind bend, when it sways (`rusty::wind`): an
    /// instance can only be sheared, so one with a bow leans straight to the
    /// same top.
    fn wind_bend(&self, material: &MaterialRef, state: &crate::tables::PartState) -> f32 {
        if !state
            .class
            .features
            .contains(crate::shaders::Features::WIND)
        {
            return 0.0;
        }
        match material {
            MaterialRef::Retained(_, row) => row
                .descriptor
                .wind
                .map_or(0.0, |wind| wind.straight(state.local_bounds.max.y)),
            _ => 0.0,
        }
    }

    /// The bend, bow and top of a part that bows in the wind
    /// (`rusty::wind`), of its mesh's metres.
    pub(crate) fn sway(&self, part: PartId) -> Option<[f32; 3]> {
        let parts = &self.tables.parts;
        let state = &parts.state[part as usize];
        let MaterialRef::Retained(_, row) = &parts.meta[part as usize].as_ref()?.material else {
            return None;
        };
        let wind = (row.descriptor.wind).filter(|_| {
            state
                .class
                .features
                .contains(crate::shaders::Features::WIND)
        })?;
        let top = state.local_bounds.max.y;
        (wind.bend > 0.0 && wind.bow > 0.0 && top > 0.0).then_some([wind.bend, wind.bow, top])
    }

    /// Encode and submit this frame's BLAS builds (wgpu's safe path).
    fn build_blases(&self, scene: &mut RayScene, builds: &[Build<'_>]) {
        let started = Instant::now();
        let gpu = &self.gpu;
        let device = &gpu.device;
        // Make each BLAS to build, with its geometry's size.
        let mut made = Vec::new();
        let pages: Vec<(&BlasKey, &GpuMesh)> = builds
            .iter()
            .filter(|(.., boxes)| *boxes)
            .map(|(key, mesh, _)| (key, *mesh))
            .collect();
        // The faces to make corners of.
        let mut faces: Vec<Faces> = Vec::new();
        for (key, drawn, _) in builds.iter().filter(|(.., boxes)| !boxes) {
            // A heightfield page's triangles, expanded for this.
            let Some(mesh) = drawn.as_triangles(gpu) else {
                continue;
            };
            let (first_index, index_count) = match &drawn.terrain {
                Some(_) => drawn.owned_range(key.owner, mesh),
                None => (key.first_index, key.index_count),
            };
            let (from, vertex_count) = match &mesh.cubes {
                Some(cubes) => {
                    let range = Faces {
                        mesh: cubes.first(),
                        first: first_index / FACE_INDICES as u32,
                        count: index_count / FACE_INDICES as u32,
                    };
                    faces.push(range);
                    let from = Triangles::Corners(faces.len() - 1);
                    (from, range.count * FACE_VERTICES as u32)
                }
                None => {
                    let vertices = (mesh.vertices.size / VERTEX_BYTES) as u32;
                    (Triangles::Streams(first_index), vertices)
                }
            };
            let size = wgpu::BlasTriangleGeometrySizeDescriptor {
                vertex_format: wgpu::VertexFormat::Float32x3,
                vertex_count,
                index_format: Some(wgpu::IndexFormat::Uint32),
                index_count: Some(index_count),
                flags: if key.opaque {
                    wgpu::AccelerationStructureGeometryFlags::OPAQUE
                } else {
                    wgpu::AccelerationStructureGeometryFlags::NO_DUPLICATE_ANY_HIT_INVOCATION
                },
            };
            let compactable = !matches!(key.mesh.0, MeshRef::AnimatedSkinned(..));
            let flags = if compactable {
                wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE
                    | wgpu::AccelerationStructureFlags::ALLOW_COMPACTION
            } else {
                wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE
            };
            let Ok(blas) = crate::gpu::allocating(device, || {
                device.create_blas(
                    &wgpu::CreateBlasDescriptor {
                        label: Some("render-wgpu ray scene"),
                        flags,
                        update_mode: wgpu::AccelerationStructureUpdateMode::Build,
                    },
                    wgpu::BlasGeometrySizeDescriptors::Triangles {
                        descriptors: vec![size.clone()],
                    },
                )
            }) else {
                continue;
            };
            let bytes = built_bytes(device, &size, flags).unwrap_or(0);
            made.push((key, *drawn, (mesh, from), size, blas, bytes, compactable));
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("render-wgpu ray scene blas"),
        });
        // Empty passes carry the timer's stamps around the builds.
        if let Some(timer) = &scene.blas_timer {
            drop(encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu ray blas begin"),
                timestamp_writes: timer.compute_writes_between(true, false),
            }));
        }
        let corners = scene
            .corners
            .as_ref()
            .filter(|_| !faces.is_empty())
            .and_then(|kernel| kernel.corners(gpu, &mut encoder, self.cube_pages.buffer(), &faces));
        if corners.is_none() {
            made.retain(|(_, _, (_, from), ..)| matches!(from, Triangles::Streams(_)));
        }
        let entries: Vec<wgpu::BlasBuildEntry<'_>> = made
            .iter()
            .map(|(_, _, (mesh, from), size, blas, ..)| {
                let geometry = match (from, &corners) {
                    (Triangles::Corners(range), Some(corners)) => wgpu::BlasTriangleGeometry {
                        size,
                        vertex_buffer: &corners.buffer,
                        first_vertex: corners.first[*range],
                        vertex_stride: CORNER_BYTES,
                        index_buffer: Some(
                            self.cube_pages.indices().unwrap_or(&mesh.indices.buffer),
                        ),
                        first_index: Some(0),
                        transform_buffer: None,
                        transform_buffer_offset: None,
                    },
                    (Triangles::Corners(_), None) => unreachable!("left out above"),
                    (Triangles::Streams(first_index), _) => wgpu::BlasTriangleGeometry {
                        size,
                        vertex_buffer: &mesh.vertices.buffer,
                        first_vertex: (mesh.vertices.offset / VERTEX_BYTES) as u32,
                        vertex_stride: VERTEX_BYTES,
                        index_buffer: Some(&mesh.indices.buffer),
                        first_index: Some((mesh.indices.offset / 4) as u32 + first_index),
                        transform_buffer: None,
                        transform_buffer_offset: None,
                    },
                };
                wgpu::BlasBuildEntry {
                    blas,
                    geometry: wgpu::BlasGeometries::TriangleGeometries(vec![geometry]),
                }
            })
            .collect();
        let boxes = self.page_boxes(scene, &mut encoder, &pages);
        let boxed: Vec<wgpu::BlasBuildEntry<'_>> = boxes
            .iter()
            .flat_map(|boxes| boxes.pages.iter().flatten().map(|page| boxes.entry(page)))
            .collect();
        encoder.build_acceleration_structures(entries.iter().chain(&boxed), std::iter::empty());
        if let Some(timer) = &mut scene.blas_timer {
            drop(encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu ray blas end"),
                timestamp_writes: timer.compute_writes_between(false, true),
            }));
            timer.resolve(&mut encoder);
        }
        gpu.queue.submit([encoder.finish()]);
        if let Some(timer) = &mut scene.blas_timer {
            timer.submitted();
        }
        drop(entries);
        drop(boxed);
        let mut built: Vec<(&BlasKey, &GpuMesh, wgpu::Blas, bool, u64, u64, bool)> = made
            .into_iter()
            .map(|(key, mesh, _, size, blas, bytes, compactable)| {
                let triangles = u64::from(size.index_count.unwrap_or(0) / 3);
                (key, mesh, blas, false, triangles, bytes, compactable)
            })
            .collect();
        if let Some(boxes) = boxes {
            built.extend(
                boxes
                    .pages
                    .into_iter()
                    .zip(&pages)
                    .filter_map(|(page, (key, mesh))| {
                        let page = page?;
                        let bytes = boxed_bytes(device, &page.size).unwrap_or(0);
                        let count = u64::from(page.size.primitive_count);
                        Some((*key, *mesh, page.blas, true, count, bytes, true))
                    }),
            );
        }
        for (key, mesh, blas, boxes, triangles, bytes, compactable) in built {
            if compactable {
                blas.prepare_compaction_async(|_| {});
                scene.pending_compaction.push(key.clone());
            }
            scene.waiting_since.remove(key);
            let replaced = scene.blases.insert(
                key.clone(),
                BlasEntry {
                    blas,
                    boxes,
                    source: Arc::downgrade(&mesh.cpu),
                    revision: mesh.revision,
                    triangles,
                    bytes,
                    compaction: if compactable {
                        Compaction::Preparing
                    } else {
                        Compaction::Never
                    },
                },
            );
            scene.replaced(key);
            if let Some(old) = replaced {
                scene.retire(&gpu.queue, Retired::Blas(old.blas));
            }
            scene.blas_builds += 1;
        }
        scene.blas_cpu_ms = started.elapsed().as_secs_f64() * 1e3;
        scene.build_cpu_ms_total += scene.blas_cpu_ms;
    }

    /// The boxes of heightfield pages to build, read from the pages in
    /// `encoder`.
    fn page_boxes(
        &self,
        scene: &RayScene,
        encoder: &mut wgpu::CommandEncoder,
        pages: &[(&BlasKey, &GpuMesh)],
    ) -> Option<crate::terrain_boxes::Boxes> {
        if pages.is_empty() {
            return None;
        }
        let kernel = scene.boxes.as_ref()?;
        let pages: Vec<crate::terrain_boxes::Page> = pages
            .iter()
            .filter_map(|(key, mesh)| {
                mesh.terrain
                    .as_ref()
                    .map(|page| crate::terrain_boxes::Page {
                        base: page.base(),
                        owner: key.owner,
                        cells: page.shape & 0xffff,
                    })
            })
            .collect();
        Some(kernel.boxes(&self.gpu, encoder, self.terrain_pages.runs.views(), &pages))
    }

    /// Build the TLAS from `eye` once a frame, at its first world view: the
    /// parts' rows from the CPU, the copies' from the instance pass, then
    /// the build through wgpu-hal. Skipped on static frames when nothing
    /// affecting the TLAS changed.
    pub(crate) fn build_ray_tlas(&mut self, camera: &crate::camera::CameraMatrices) {
        let Some(mut scene) = self.ray_scene.take() else {
            return;
        };
        if !scene.built_this_frame {
            scene.built_this_frame = true;
            let rebuilt = self.encode_tlas(&mut scene, camera);
            if rebuilt && !scene.counted_once {
                // The first build has no count of the copies in reach to
                // take rows for, so it dropped them: wait for the count it
                // made and build again with room for them, so the first
                // frame traced has its copies too.
                let _ = self.gpu.device.poll(wgpu::PollType::wait_indefinitely());
                scene.collect_counters();
                scene.counted_once = true;
                if scene.counted[0] > 0 {
                    scene.tlas_dirty = true;
                    self.encode_tlas(&mut scene, camera);
                }
            }
        }
        self.ray_scene = Some(scene);
    }

    fn encode_tlas(
        &mut self,
        scene: &mut RayScene,
        camera: &crate::camera::CameraMatrices,
    ) -> bool {
        let eye = camera.eye;
        let reach = scene
            .reach_override
            .unwrap_or_else(|| self.sun_shadow_reach());
        scene.reach = reach;
        if scene.runs_stale {
            scene.runs = self.scatter_tables(scene);
            scene.run_tables += 1;
            scene.runs_stale = false;
            scene.tlas_dirty = true;
        }
        let wind = crate::frame::wind_uniform(self.tables.environment.wind);
        let time = self.presentation_time as f32;
        let view_measure = crate::scatter_select::view_measure(&camera.projection);
        if !scene.needs_tlas_build(eye, reach, view_measure, wind, time) {
            scene.tlas_cpu_ms = 0.0;
            if let Some(timer) = &mut scene.timer {
                timer.restart();
            }
            return false;
        }
        let started = Instant::now();
        // The parts' rows, leaning in the wind where they sway.
        let mut rows: Vec<u32> = Vec::with_capacity(scene.instances.len() * INSTANCE_WORDS);
        for instance in &scene.instances {
            let address = scene.addresses.of(instance.place);
            if address == 0 {
                continue;
            }
            let offset = match instance.place {
                VOLUMES => VOLUME_OFFSET,
                _ => 0,
            };
            let transform = leaning(instance.transform, instance.bend, wind, time);
            rows.extend(transform.map(f32::to_bits));
            rows.extend_from_slice(&[
                instance.part | (u32::from(instance.mask) << 24),
                offset,
                address as u32,
                (address >> 32) as u32,
            ]);
        }
        let part_rows = (rows.len() / INSTANCE_WORDS) as u32;
        scene.part_rows = part_rows;
        // Room for the parts and the copies the last read-back build wrote
        // (and those it dropped), and half again.
        let needed = u64::from(part_rows) + u64::from(scene.counted[0]);
        let limit = self.gpu.device.limits().max_tlas_instance_count;
        let fits = scene
            .built
            .as_ref()
            .is_some_and(|built| u64::from(built.capacity) >= needed);
        if !fits {
            let capacity = ((needed * 3 / 2).max(u64::from(MIN_INSTANCES)))
                .next_power_of_two()
                .min(u64::from(limit)) as u32;
            if let Some(old) = scene.built.take() {
                scene.retire(&self.gpu.queue, Retired::Buffer(old.instances));
                scene.retire(&self.gpu.queue, Retired::Tlas(old.tlas));
                scene.retire(&self.gpu.queue, Retired::Buffer(old.scratch));
            }
            scene.built = made_for(&self.gpu, capacity);
            scene.generation += 1;
            scene.traceable = false;
        }
        if scene.pipeline.is_none() {
            let module = self
                .layouts
                .shaders
                .module(
                    &self.gpu.device,
                    crate::shaders::Entry::RayInstances,
                    crate::shaders::Features::default(),
                )
                .expect("the ray instances compose");
            scene.pipeline = Some(self.gpu.device.create_compute_pipeline(
                &wgpu::ComputePipelineDescriptor {
                    label: Some("render-wgpu ray instances"),
                    layout: None,
                    module: &module,
                    entry_point: Some("cs_instances"),
                    compilation_options: Default::default(),
                    cache: None,
                },
            ));
        }
        let Some(built) = scene.built.as_mut() else {
            return false;
        };
        // The build takes the rows the copies needed the frame before, and an
        // eighth more: a build's cost follows its rows, written or inactive.
        // A frame needing more drops the rest (counted), and the next takes
        // them.
        let copy_rows = scene.counted[0];
        let rows_built = (u64::from(part_rows)
            + u64::from(copy_rows)
            + u64::from(copy_rows / 8)
            + u64::from(WORKGROUP * 16))
        .min(u64::from(built.capacity)) as u32;
        scene.built_rows = rows_built;
        let part_rows = part_rows.min(rows_built);
        let queue = &self.gpu.queue;
        let device = &self.gpu.device;
        if part_rows > 0 {
            queue.write_buffer(
                &built.instances,
                0,
                bytemuck::cast_slice(&rows[..part_rows as usize * INSTANCE_WORDS]),
            );
        }
        let mut params = [0u32; 16];
        params[..4].copy_from_slice(&[eye.x, eye.y, eye.z, scene.reach].map(f32::to_bits));
        params[4..8].copy_from_slice(&wind.map(f32::to_bits));
        let chunks = scene.runs.as_ref().map_or(0, |runs| runs.chunk_count);
        params[8..12].copy_from_slice(&[chunks, ROW_CHUNKS, part_rows, rows_built]);
        params[12] = time.to_bits();
        params[13..15].copy_from_slice(&view_measure.map(f32::to_bits));
        queue.write_buffer(&scene.params, 0, bytemuck::cast_slice(&params));

        // The copies' rows, after the cleared rest of the buffer.
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("render-wgpu ray instances"),
        });
        encoder.clear_buffer(&scene.counters, 0, None);
        if rows_built > part_rows {
            encoder.clear_buffer(
                &built.instances,
                u64::from(part_rows) * INSTANCE_BYTES,
                Some(u64::from(rows_built - part_rows) * INSTANCE_BYTES),
            );
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu ray instances"),
                timestamp_writes: scene
                    .timer
                    .as_ref()
                    .and_then(|timer| timer.compute_writes_between(true, false)),
            });
            if let (Some(runs), Some(pipeline)) = (&scene.runs, &scene.pipeline) {
                if runs.chunk_count > 0 {
                    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("render-wgpu ray instances"),
                        layout: &pipeline.get_bind_group_layout(0),
                        entries: &[
                            entry(0, &scene.params),
                            entry(1, &self.parts_buffer),
                            entry(2, self.scatter_copies.buffer()),
                            entry(3, &runs.runs),
                            entry(4, &runs.chunks),
                            entry(5, &runs.level_parts),
                            entry(6, &built.instances),
                            entry(7, &scene.counters),
                        ],
                    });
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, &bind_group, &[]);
                    pass.dispatch_workgroups(
                        runs.chunk_count.min(ROW_CHUNKS),
                        runs.chunk_count.div_ceil(ROW_CHUNKS),
                        1,
                    );
                }
            }
        }
        let written = encoder.finish();

        // The build, recorded through wgpu-hal in an encoder of its own: an
        // encoder takes wgpu's commands or the raw ones, not both.
        let mut raw = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("render-wgpu ray tlas"),
        });
        let recorded = record_tlas_build(&mut raw, built, rows_built);
        if recorded {
            // SAFETY: `record_tlas_build` built this TLAS, and only it, in
            // `raw`, from BLAS built in earlier submissions
            // (`build_blases`).
            unsafe {
                raw.mark_acceleration_structures_built(
                    std::iter::empty::<&wgpu::Blas>(),
                    [&built.tlas],
                )
            };
        }
        let raw = raw.finish();

        // The timer's end and the counters' read-back.
        let mut after = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("render-wgpu ray tlas end"),
        });
        if let Some(timer) = &mut scene.timer {
            drop(after.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu ray tlas end"),
                timestamp_writes: timer.compute_writes_between(false, true),
            }));
            timer.resolve(&mut after);
        }
        let copied = scene.counters_readback.copy(&mut after, &scene.counters, 0);
        queue.submit([written, raw, after.finish()]);
        if let Some(timer) = &mut scene.timer {
            timer.submitted();
        }
        if copied {
            scene.counters_readback.submitted();
        }
        if recorded {
            scene.tlas_builds += 1;
            scene.traceable = true;
            scene.tlas_dirty = false;
            scene.scatter_unmeasured = scene.runs.is_some() && !copied;
            scene.last_wind = wind;
            scene.last_time = time;
            scene.last_eye = eye;
            scene.last_reach = reach;
            scene.last_view_measure = view_measure;
        }
        scene.tlas_cpu_ms = started.elapsed().as_secs_f64() * 1e3;
        scene.build_cpu_ms_total += scene.tlas_cpu_ms;
        recorded
    }

    /// How far the sun's cascades reach from the camera: the farthest of
    /// the shadowing directional lights' (`shadows.rs`), those rays trace
    /// in place of their cascades included, or the default.
    fn sun_shadow_reach(&self) -> f32 {
        let traced = self
            .shadow_candidates
            .iter()
            .filter_map(|candidate| candidate.ray_reach);
        self.shadow_candidates
            .iter()
            .flat_map(|candidate| &candidate.layers)
            .filter_map(|layer| Some(layer.world_sun()?.1))
            .chain(traced)
            .reduce(f32::max)
            .unwrap_or(DEFAULT_REACH)
    }

    /// What the tables hold of `run`; none if rays do not meet it.
    fn run_row(&self, scene: &RayScene, run: &crate::tables::ScatterRun) -> Option<RunRow> {
        let parts = &self.tables.parts;
        let live = |id: PartId| {
            let state = &parts.state[id as usize];
            state.shown && state.layer == render_model::RenderLayer::Scene && !state.class.blend
        };
        if !live(run.part) || run.copies.count == 0 {
            return None;
        }
        let mut level_parts = Vec::new();
        let mut level_first = [0u32; 4];
        let mut level_count = [0u32; 4];
        for (level, ids) in run.levels.iter().take(4).enumerate() {
            level_first[level] = level_parts.len() as u32;
            for &id in ids.iter().filter(|id| live(**id) && **id < 1 << 24) {
                let state = &parts.state[id as usize];
                let Some(part) = parts.meta[id as usize].as_ref() else {
                    continue;
                };
                // Its own as it is listed, which it holds: another part may take
                // the BLAS of the mesh of one that rays do not meet, and go.
                let listed = scene.parts.get(id as usize).and_then(Option::as_ref);
                let users = (listed.and_then(|(listed, _)| listed.key.as_ref()))
                    .and_then(|key| scene.users.get(key));
                let mut mask = part_mask(state);
                if !run.casts {
                    mask &= !(MASK_SHADOW | MASK_TINTED_SHADOW);
                }
                if self.sway(id).is_some() {
                    mask |= MASK_BOWED;
                }
                let bend = self.wind_bend(&part.material, state);
                level_parts.push((
                    users.map(|users| users.place),
                    [id | (u32::from(mask) << 24), bend.to_bits()],
                ));
                level_count[level] += 1;
            }
        }
        let mut starts = [0.0f32; 4];
        for (level, start) in run.starts.iter().take(4).enumerate() {
            starts[level] = *start;
        }
        let mut thin_distance = [0.0f32; 4];
        let mut thin_share = [1.0f32; 4];
        for (index, [distance, share]) in run.thinning.iter().take(4).enumerate() {
            thin_distance[index] = *distance;
            thin_share[index] = *share;
        }
        let words = [
            [
                run.copies.first,
                run.copies.count,
                run.part,
                run.levels.len().min(4) as u32,
            ],
            starts.map(f32::to_bits),
            [
                run.band,
                run.max_scale.max(1.0),
                run.radius,
                run.thinning.len().min(4) as f32,
            ]
            .map(f32::to_bits),
            thin_distance.map(f32::to_bits),
            thin_share.map(f32::to_bits),
            level_first,
            level_count,
            [u32::from(run.last_mesh_level).min(3), 0, 0, 0],
        ];
        let mut row = RunRow {
            words: [0; RUN_WORDS],
            copies: run.copies.count,
            parts: level_parts,
        };
        row.words.copy_from_slice(words.as_flattened());
        Some(row)
    }

    /// The scatter runs of the scene layer as the instance pass reads them:
    /// each run's copies, levels and thinning, its level parts' BLAS
    /// addresses, masks and wind bends, and a chunk per 64 copies.
    fn scatter_tables(&self, scene: &mut RayScene) -> Option<Runs> {
        let held = &self.tables.scatter_runs;
        let listed = std::mem::take(&mut scene.runs_listed);
        for (&handle, run) in held {
            // A node's parts are listed together.
            if !scene.run_rows.contains_key(&handle) || listed.contains(&run.part) {
                let row = self.run_row(scene, run);
                scene.run_rows.insert(handle, row);
            }
        }
        if scene.run_rows.len() > held.len() {
            (scene.run_rows).retain(|handle, _| held.contains_key(handle));
        }
        let mut rows: Vec<_> = (scene.run_rows.iter())
            .filter_map(|(handle, row)| Some((*handle, row.as_ref()?)))
            .collect();
        rows.sort_unstable_by_key(|(handle, _)| *handle);
        let mut runs: Vec<u32> = Vec::with_capacity(rows.len() * RUN_WORDS);
        let mut chunks: Vec<u32> = Vec::new();
        let mut level_parts: Vec<u32> = Vec::new();
        let run_count = rows.len() as u32;
        for (index, (_, row)) in rows.into_iter().enumerate() {
            let (first_part, start) = ((level_parts.len() / 4) as u32, runs.len());
            runs.extend_from_slice(&row.words);
            for first in &mut runs[start..][RUN_LEVEL_FIRST] {
                *first += first_part;
            }
            for (place, words) in &row.parts {
                let address = place.map_or(0, |place| scene.addresses.of(place));
                level_parts.extend_from_slice(&[
                    address as u32,
                    (address >> 32) as u32,
                    words[0],
                    words[1],
                ]);
            }
            for first in (0..row.copies).step_by(WORKGROUP as usize) {
                chunks.extend_from_slice(&[index as u32, first]);
            }
        }
        debug_assert_eq!(runs.len(), run_count as usize * RUN_WORDS);
        if run_count == 0 {
            return None;
        }
        let device = &self.gpu.device;
        let upload = |label, words: &[u32]| {
            crate::gpu::buffer_init(
                device,
                &wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents: bytemuck::cast_slice(words),
                    usage: wgpu::BufferUsages::STORAGE,
                },
            )
        };
        Some(Runs {
            runs: upload("render-wgpu ray instances runs", &runs),
            level_parts: upload("render-wgpu ray instances parts", &level_parts),
            chunk_count: (chunks.len() / 2) as u32,
            chunks: upload("render-wgpu ray instances chunks", &chunks),
        })
    }

    /// Trace `rays` against the ray scene and return each one's closest
    /// hit, waiting for the GPU: for tools and tests. Empty while there is
    /// no ray scene or it has not been built.
    #[doc(hidden)]
    pub fn trace_rays(&mut self, rays: &[ProbeRay]) -> Vec<Option<ProbeHit>> {
        let Some(scene) = self.ray_scene.as_mut() else {
            return Vec::new();
        };
        let (Some(built), false) = (scene.built.as_ref(), rays.is_empty()) else {
            return Vec::new();
        };
        let device = &self.gpu.device;
        let pipeline = scene.probe.get_or_insert_with(|| {
            let module = self
                .layouts
                .shaders
                .module(
                    device,
                    crate::shaders::Entry::RayProbe,
                    crate::shaders::Features::default(),
                )
                .expect("the ray probe composes");
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("render-wgpu ray probe"),
                layout: None,
                module: &module,
                entry_point: Some("cs_trace"),
                compilation_options: Default::default(),
                cache: None,
            })
        });
        let floats: Vec<f32> = rays
            .iter()
            .flat_map(|ray| {
                [
                    ray.origin[0],
                    ray.origin[1],
                    ray.origin[2],
                    ray.reach,
                    ray.direction[0],
                    ray.direction[1],
                    ray.direction[2],
                    f32::from(ray.mask),
                ]
            })
            .collect();
        let input = crate::gpu::buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("render-wgpu ray probe rays"),
                contents: bytemuck::cast_slice(&floats),
                usage: wgpu::BufferUsages::STORAGE,
            },
        );
        let bytes = rays.len() as u64 * 16;
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render-wgpu ray probe hits"),
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render-wgpu ray probe readback"),
            size: bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu ray probe"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: built.tlas.as_binding(),
                },
                entry(1, &input),
                entry(2, &output),
            ],
        });
        let mut pages = vec![entry(9, &self.parts_buffer)];
        pages.extend(group_entries(
            &PAGES_BINDINGS,
            self.terrain_pages.runs.views(),
        ));
        let pages = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu ray probe pages"),
            layout: &pipeline.get_bind_group_layout(4),
            entries: &pages,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.set_bind_group(4, &pages, &[]);
            pass.dispatch_workgroups((rays.len() as u32).div_ceil(64), 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
        self.gpu.queue.submit([encoder.finish()]);
        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let Ok(mapped) = slice.get_mapped_range() else {
            return Vec::new();
        };
        let words: Vec<u32> = bytemuck::cast_slice(&mapped).to_vec();
        drop(mapped);
        readback.unmap();
        words
            .as_chunks::<4>()
            .0
            .iter()
            .map(|hit| {
                let distance = f32::from_bits(hit[0]);
                (distance >= 0.0).then(|| ProbeHit {
                    distance,
                    node: self.part_node(hit[1]),
                    front_face: hit[3] != 0,
                })
            })
            .collect()
    }

    /// The node a part belongs to.
    fn part_node(&self, part: PartId) -> Option<render_model::RenderHandle> {
        self.tables
            .nodes
            .iter()
            .find(|(_, node)| node.parts.contains(&part))
            .map(|(handle, _)| *handle)
    }
}

fn entry(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
}

/// The BLAS a part's index range and material take.
fn blas_key(part: &crate::tables::Part, state: &crate::tables::PartState) -> BlasKey {
    BlasKey {
        mesh: part.drawn_mesh(),
        first_index: part.first_index,
        index_count: part.index_count,
        owner: part.owner,
        opaque: !state.class.blend && !state.class.features.caster_fragment(),
    }
}

/// A 4×4 column-major transform as an instance's 3×4 row-major one.
fn rows_of(model: &[f32]) -> [f32; 12] {
    std::array::from_fn(|index| model[(index % 4) * 4 + index / 4])
}

/// The unit box voxel volumes' instances stretch over their cells, built;
/// none when the device has no room for it.
fn volume_box(gpu: &Gpu) -> Option<wgpu::Blas> {
    let device = &gpu.device;
    let size = wgpu::BlasAABBGeometrySizeDescriptor {
        primitive_count: 1,
        flags: wgpu::AccelerationStructureGeometryFlags::empty(),
    };
    let blas = crate::gpu::allocating(device, || {
        device.create_blas(
            &wgpu::CreateBlasDescriptor {
                label: Some("render-wgpu ray volume"),
                flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
                update_mode: wgpu::AccelerationStructureUpdateMode::Build,
            },
            wgpu::BlasGeometrySizeDescriptors::AABBs {
                descriptors: vec![size.clone()],
            },
        )
    })
    .ok()?;
    let corners: [f32; 6] = [0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
    let corners = crate::gpu::buffer_init(
        device,
        &wgpu::util::BufferInitDescriptor {
            label: Some("render-wgpu ray volume"),
            contents: bytemuck::cast_slice(&corners),
            usage: wgpu::BufferUsages::BLAS_INPUT,
        },
    );
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("render-wgpu ray volume"),
    });
    encoder.build_acceleration_structures(
        [&wgpu::BlasBuildEntry {
            blas: &blas,
            geometry: wgpu::BlasGeometries::AabbGeometries(vec![wgpu::BlasAabbGeometry {
                size: &size,
                stride: wgpu::AABB_GEOMETRY_MIN_STRIDE,
                aabb_buffer: &corners,
                primitive_offset: 0,
            }]),
        }],
        std::iter::empty(),
    );
    gpu.queue.submit([encoder.finish()]);
    Some(blas)
}

/// Whether a part gives off light, by its row.
pub(crate) fn glows(parts: &crate::tables::Parts, id: PartId) -> bool {
    let at = id as usize * crate::tables::PART_ROW_FLOATS;
    parts.gpu[at + 32..at + 35]
        .iter()
        .any(|channel| *channel > 0.0)
}

/// Whose geometry and materials the ray scene pools for shaders to read:
/// always the masked parts', which a ray looks through.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pools {
    Masked,
    /// And the parts' that give off light, which light is sampled from.
    Glowing,
    /// And every other's a path meets.
    All,
}

/// What a part is to a ray: it casts (honouring `shadowCasting`), and it
/// is opaque. `ShadowCasting::ViewOnly` parts (such as half-cube relief views
/// paired with a whole-cube `ShadowCasting::Only` sibling) are left out
/// regardless of GPU storage so rays trace the whole-cube sibling without
/// double hits or BLAS churn while walking.
pub(crate) fn part_mask(state: &crate::tables::PartState) -> u8 {
    if state.view_only {
        return 0;
    }
    let mut mask = 0;
    if state.casts_shadows && state.class.shadow {
        mask |= MASK_SHADOW;
    }
    if state.casts_shadows && state.class.tinted_shadow {
        mask |= MASK_TINTED_SHADOW;
    }
    if !state.class.blend {
        mask |= MASK_GI;
    }
    if mask & (MASK_SHADOW | MASK_GI) == MASK_SHADOW | MASK_GI {
        mask |= MASK_PATH;
        // A volume's cells say which of them have holes (`ray_volume`).
        let features = state.class.features;
        if !features.contains(crate::shaders::Features::MASK)
            || features.contains(crate::shaders::Features::VOLUME)
        {
            mask |= MASK_SOLID;
        }
    }
    mask
}

/// `transform` (3×4, row-major, its origin in the last column) leaning in
/// the wind as `rusty::wind` leans a vertex: each point moves along the
/// wind by its height above the origin times the lean, a shear of the
/// linear columns. `wind` is the frame's (x, z, strength, gustiness).
fn leaning(mut transform: [f32; 12], bend: f32, wind: [f32; 4], time: f32) -> [f32; 12] {
    if bend <= 0.0 || wind[2] <= 0.0 {
        return transform;
    }
    let place = transform[3] * 0.37 + transform[11] * 0.61;
    let gust = 0.5 + 0.5 * (time * 0.9 + place).sin() * (time * 2.3 + place * 1.7).sin();
    let lean = wind[2] * (1.0 + (gust - 1.0) * wind[3]) * bend;
    let upright = transform;
    for column in 0..3 {
        let height = transform[4 + column];
        transform[column] += wind[0] * lean * height;
        transform[8 + column] += wind[1] * lean * height;
    }
    // A huge finite wind strength overflows the shear to Inf (or 0 × Inf
    // NaN), an unbuildable TLAS instance: the part stands upright instead.
    if transform.iter().all(|value| value.is_finite()) {
        transform
    } else {
        upright
    }
}

/// An instance buffer, a TLAS and a scratch buffer for `capacity` rows;
/// none when the device has no room for them.
fn made_for(gpu: &Gpu, capacity: u32) -> Option<Built> {
    let device = &gpu.device;
    let flags = wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE;
    let scratch_size = tlas_scratch_bytes(device, capacity, flags)?;
    let instances = crate::gpu::allocating(device, || {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render-wgpu ray instances"),
            size: u64::from(capacity) * INSTANCE_BYTES,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::TLAS_INPUT
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    })
    .ok()?;
    let tlas = crate::gpu::allocating(device, || {
        device.create_tlas(&wgpu::CreateTlasDescriptor {
            label: Some("render-wgpu ray scene"),
            max_instances: capacity,
            flags,
            update_mode: wgpu::AccelerationStructureUpdateMode::Build,
        })
    })
    .ok()?;
    let scratch = scratch_buffer(device, scratch_size)?;
    Some(Built {
        instances,
        tlas,
        scratch,
        capacity,
    })
}

/// Compact the BLAS whose builds have completed, within the budget,
/// inspecting only the pending-compaction queue rather than every BLAS.
fn compact(gpu: &Gpu, scene: &mut RayScene) {
    if scene.pending_compaction.is_empty() {
        return;
    }
    let mut swapped = Vec::new();
    let mut still_pending = Vec::new();
    let pending = std::mem::take(&mut scene.pending_compaction);
    let mut iter = pending.into_iter();
    for key in iter.by_ref() {
        let Some(entry) = scene.blases.get_mut(&key) else {
            continue;
        };
        if entry.compaction != Compaction::Preparing {
            continue;
        }
        if entry.blas.ready_for_compaction() {
            let compacted = gpu.queue.compact_blas(&entry.blas);
            swapped.push((key, std::mem::replace(&mut entry.blas, compacted)));
            entry.compaction = Compaction::Compacted;
            if swapped.len() == COMPACTIONS_PER_FRAME {
                break;
            }
        } else {
            still_pending.push(key);
        }
    }
    still_pending.extend(iter);
    scene.pending_compaction = still_pending;
    for (key, old) in swapped {
        scene.replaced(&key);
        scene.retire(&gpu.queue, Retired::Blas(old));
    }
}

/// A waiting range of a mesh defined again or a payload replaced takes over
/// the BLAS and the wait of the definition before it, when no part draws that
/// one any more (`gone`): over the budget, a mesh deformed every frame is
/// still met by rays and still gets its turn.
fn take_over(scene: &mut RayScene, gone: &[BlasKey]) {
    let named = |key: &BlasKey| BlasKey {
        mesh: (key.mesh.0.clone(), 0),
        ..key.clone()
    };
    if gone.is_empty() || scene.waiting_since.is_empty() {
        return;
    }
    let went: HashSet<BlasKey> = gone.iter().map(named).collect();
    let next: HashMap<BlasKey, BlasKey> = (scene.waiting_since.keys())
        .map(|key| (named(key), key))
        .filter(|(name, _)| went.contains(name))
        .filter(|(_, key)| scene.users.contains_key(key) && !scene.blases.contains_key(key))
        .map(|(name, key)| (name, key.clone()))
        .collect();
    for key in gone {
        let Some(next) = next.get(&named(key)) else {
            continue;
        };
        // One BLAS stands in; what stays under `key` is retired.
        if !scene.blases.contains_key(next) {
            if let Some(entry) = scene.blases.remove(key) {
                if entry.compaction == Compaction::Preparing {
                    scene.pending_compaction.push(next.clone());
                }
                scene.blases.insert(next.clone(), entry);
                scene.replaced(next);
            }
        }
        if let Some(since) = scene.waiting_since.remove(key) {
            let wait = scene.waiting_since.entry(next.clone()).or_insert(since);
            *wait = since.min(*wait);
        }
    }
}

/// A distance, none below 0, as what sorts like it.
fn ordered(distance: f32) -> u32 {
    distance.max(0.0).to_bits()
}

/// The ranges from `wanted` (each with its triangles and the frame it has
/// waited since) to build this frame: the longest waiting first, while they
/// fit `budget`, and the first whatever its size, so a range larger than the
/// budget builds alone and one rebuilt every frame (a posing character)
/// cannot hold back a range waiting longer. The rest stay in `wanted`.
fn scheduled<K>(wanted: &mut Vec<(K, u64, u64)>, budget: u64) -> Vec<(K, u64, u64)> {
    wanted.sort_by_key(|(_, _, since)| *since);
    let mut left = budget;
    let mut taken = 0;
    for (index, (_, triangles, _)) in wanted.iter().enumerate() {
        if index > 0 && *triangles > left {
            break;
        }
        left = left.saturating_sub(*triangles);
        taken += 1;
    }
    wanted.drain(..taken).collect()
}

/// Whether `source` still names `current`: the weak reference keeps the
/// allocation, so another geometry never takes its address.
fn ptr_eq(source: &Weak<CpuGeometry>, current: &Arc<CpuGeometry>) -> bool {
    std::ptr::eq(source.as_ptr(), Arc::as_ptr(current))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_larger_than_the_budget_builds_alone() {
        let mut wanted = vec![("huge", 1_048_577, 1), ("small", 10, 1)];
        let first = scheduled(&mut wanted, 1_048_576);
        assert_eq!(first, [("huge", 1_048_577, 1)]);
        assert_eq!(scheduled(&mut wanted, 1_048_576), [("small", 10, 1)]);
    }

    #[test]
    fn a_range_rebuilt_every_frame_does_not_hold_back_one_waiting_longer() {
        // A 600k-triangle skinned range, first in part order, has a new pose
        // every frame; a 500k range waits from the first frame. Together they
        // pass the budget, so one builds a frame.
        let budget = 1_048_576;
        let mut waiting = vec![("pose", 600_000, 1), ("chunk", 500_000, 1)];
        let first: Vec<_> = scheduled(&mut waiting, budget)
            .into_iter()
            .map(|(key, ..)| key)
            .collect();
        assert_eq!(first, ["pose"]);
        // Built, the pose changes again and waits from frame 2; the chunk,
        // waiting since frame 1, builds first.
        waiting.insert(0, ("pose", 600_000, 2));
        let second: Vec<_> = scheduled(&mut waiting, budget)
            .into_iter()
            .map(|(key, ..)| key)
            .collect();
        assert_eq!(second, ["chunk"]);
        assert_eq!(waiting, [("pose", 600_000, 2)]);
    }

    #[test]
    fn a_swaying_transform_leans_by_height_along_the_wind() {
        // A unit transform at (2, 1, 3); the wind blows along +x at
        // strength 0.5 without gusts, and the material bends 0.2.
        let transform = [1.0, 0.0, 0.0, 2.0, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 3.0];
        let leant = leaning(transform, 0.2, [1.0, 0.0, 0.5, 0.0], 7.0);
        // A point 2 up from the origin moves 0.5 × 0.2 × 2 along x.
        let point = [0.0f32, 2.0, 0.0];
        let x = leant[0] * point[0] + leant[1] * point[1] + leant[2] * point[2] + leant[3];
        assert!((x - (2.0 + 0.2)).abs() < 1e-6, "{x}");
        assert_eq!(leant[3], 2.0, "the origin stays");
        assert_eq!(
            leaning(transform, 0.0, [1.0, 0.0, 0.5, 0.0], 7.0),
            transform
        );
    }

    #[test]
    fn a_lean_past_f32_leaves_the_transform_upright() {
        // A tall part (10 up per unit) in a finite wind of 1e38 along x and
        // z: the shear overflows to Inf.
        let transform = [1.0, 0.0, 0.0, 2.0, 0.0, 10.0, 0.0, 1.0, 0.0, 0.0, 1.0, 3.0];
        let wind = [0.6, 0.8, 1.0e38, 0.0];
        assert_eq!(leaning(transform, 1.0, wind, 7.0), transform);
        // A wind that stays finite still leans it.
        assert_ne!(
            leaning(transform, 1.0, [0.6, 0.8, 1.0e30, 0.0], 7.0),
            transform
        );
    }

    #[test]
    fn part_mask_uses_view_only_independently_of_cube_faces_storage() {
        let state = |casts_shadows, view_only, features| crate::tables::PartState {
            class: crate::tables::PartClass {
                blend: false,
                double_sided: false,
                lines: false,
                shadow: true,
                tinted_shadow: false,
                closed_caster: false,
                features,
            },
            key: 0,
            material: 0,
            place: None,
            local_bounds: crate::tables::Aabb::EMPTY,
            world_bounds: crate::tables::Aabb::EMPTY,
            listed_bounds: crate::tables::Aabb::EMPTY,
            displacement: 0.0,
            mirrored: false,
            local: None,
            shown: true,
            layer: render_model::RenderLayer::Scene,
            casts_shadows,
            shadow_only: false,
            view_only,
            carried: false,
            copies: None,
            scatter_level: None,
            cut: false,
            went: false,
        };
        // Paired relief view nodes stay out of ray tracing in both packed and stream modes.
        assert_eq!(
            part_mask(&state(false, true, crate::shaders::Features::CUBE_FACES)),
            0
        );
        assert_eq!(
            part_mask(&state(false, true, crate::shaders::Features::default())),
            0
        );
        // Unrelated ShadowCasting::None packed cubes still bounce GI without casting shadows.
        let non_casting = part_mask(&state(false, false, crate::shaders::Features::CUBE_FACES));
        assert_eq!(non_casting, MASK_GI);
        // Paired ShadowCasting::Only siblings cast shadows and bounce GI in either mode.
        for features in [
            crate::shaders::Features::CUBE_FACES,
            crate::shaders::Features::default(),
        ] {
            let mask = part_mask(&state(true, false, features));
            assert_ne!(mask & MASK_SHADOW, 0);
            assert_ne!(mask & MASK_GI, 0);
        }
    }

    #[test]
    fn static_frame_tlas_skip_and_pending_compaction_tracking() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut scene = RayScene::new(&gpu);
        let eye = glam::Vec3::new(1.0, 2.0, 3.0);
        let wind_off = [1.0, 0.0, 0.0, 0.0];
        let wind_on = [1.0, 0.0, 0.5, 0.2];
        let measure = [1.0, 1.0];

        // Initially untraceable -> must build.
        assert!(scene.needs_tlas_build(eye, 100.0, measure, wind_off, 0.0));

        // Simulate a built, clean TLAS with no scatter runs and no swaying parts.
        scene.traceable = true;
        scene.tlas_dirty = false;
        scene.last_eye = eye;
        scene.last_reach = 100.0;
        scene.last_view_measure = measure;
        scene.last_wind = wind_off;
        scene.last_time = 0.0;

        // Static frame skips rebuild even when time advances or camera moves
        // (no scatter runs, no swaying parts).
        assert!(
            !scene.needs_tlas_build_with(true, false, false, eye, 100.0, measure, wind_off, 5.0),
            "static frame must skip TLAS rebuild"
        );
        assert!(
            !scene.needs_tlas_build_with(
                true,
                false,
                false,
                glam::Vec3::new(9.0, 2.0, 3.0),
                100.0,
                measure,
                wind_off,
                5.0,
            ),
            "camera movement without scatter runs skips TLAS rebuild"
        );
        // With scatter runs: static camera skips, moved eye/reach rebuilds.
        assert!(
            !scene.needs_tlas_build_with(true, true, false, eye, 100.0, measure, wind_off, 5.0),
            "static frame with scatter runs and zero wind skips TLAS rebuild"
        );
        assert!(
            scene.needs_tlas_build_with(
                true,
                true,
                false,
                glam::Vec3::new(9.0, 2.0, 3.0),
                100.0,
                measure,
                wind_off,
                5.0,
            ),
            "moved eye with scatter runs rebuilds TLAS"
        );
        assert!(
            scene.needs_tlas_build_with(true, true, false, eye, 200.0, measure, wind_off, 5.0),
            "changed reach with scatter runs rebuilds TLAS"
        );

        // An unmeasured scatter build waits while the earlier readback is still
        // in flight, then rebuilds on a stationary camera once it finishes.
        scene.scatter_unmeasured = true;
        assert!(
            !scene.needs_tlas_build_with(true, true, true, eye, 100.0, measure, wind_off, 5.0),
            "unmeasured scatter build waits while previous readback is in flight"
        );
        assert!(
            scene.needs_tlas_build_with(true, true, false, eye, 100.0, measure, wind_off, 5.0),
            "unmeasured scatter build fires once readback completes, even on a stationary camera"
        );
        scene.scatter_unmeasured = false;

        // Verify list() dirty tracking & swaying count maintenance.
        let listed = |bend: f32, tx: f32| {
            Some((
                Listed {
                    key: None,
                    level: None,
                    pooled: None,
                },
                Some(Instance {
                    place: VOLUMES,
                    part: 0,
                    transform: [1.0, 0.0, 0.0, tx, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                    mask: MASK_SHADOW | MASK_GI,
                    bend,
                }),
            ))
        };
        let mut left = Vec::new();
        scene.list(0, listed(0.0, 0.0), &mut left);
        assert!(scene.tlas_dirty, "adding an instance marks TLAS dirty");
        assert_eq!(scene.swaying_instances, 0);

        // Re-listing an identical instance leaves `tlas_dirty` false.
        scene.tlas_dirty = false;
        scene.list(0, listed(0.0, 0.0), &mut left);
        assert!(!scene.tlas_dirty, "unchanged instance keeps TLAS clean");

        // Moving an instance marks `tlas_dirty`.
        scene.list(0, listed(0.0, 5.0), &mut left);
        assert!(scene.tlas_dirty, "moved instance marks TLAS dirty");

        // Switching to a swaying instance tracks `swaying_instances`.
        scene.tlas_dirty = false;
        scene.list(0, listed(0.3, 5.0), &mut left);
        assert!(scene.tlas_dirty);
        assert_eq!(scene.swaying_instances, 1);

        // Swaying instance with wind off & unchanged skips; wind on rebuilds.
        scene.tlas_dirty = false;
        assert!(
            !scene.needs_tlas_build_with(true, false, false, eye, 100.0, measure, wind_off, 5.0)
        );
        assert!(scene.needs_tlas_build_with(true, false, false, eye, 100.0, measure, wind_on, 1.0));

        // Re-listing a scatter level part (transform-only move, unchanged key/mask/bend)
        // marks `tlas_dirty` even though it has no standalone Instance.
        let scatter_key = BlasKey {
            mesh: (MeshRef::Static(7), 0),
            first_index: 0,
            index_count: 6,
            owner: 0,
            opaque: true,
        };
        let scatter_listed = || {
            Some((
                Listed {
                    key: Some(scatter_key.clone()),
                    level: Some((MASK_SHADOW | MASK_GI, 0.0)),
                    pooled: None,
                },
                None,
            ))
        };
        scene.list(1, scatter_listed(), &mut left);
        scene.runs_stale = false;
        scene.tlas_dirty = false;
        scene.list(1, scatter_listed(), &mut left);
        assert!(
            !scene.runs_stale,
            "transform-only scatter move does not recreate run tables"
        );
        assert!(
            scene.tlas_dirty,
            "moved scatter level part marks TLAS dirty"
        );

        // Removing the swaying instance drops swaying_instances back to 0.
        scene.list(0, None, &mut left);
        assert_eq!(scene.swaying_instances, 0);
        assert!(scene.tlas_dirty);

        // Pending-only `compact()` is an O(1) no-op when queue is empty and
        // drops stale keys when entries no longer exist in `blases`.
        compact(&gpu, &mut scene);
        assert!(scene.pending_compaction.is_empty());
        let stale_key = BlasKey {
            mesh: (MeshRef::Static(1), 0),
            first_index: 0,
            index_count: 3,
            owner: 0,
            opaque: true,
        };
        scene.pending_compaction.push(stale_key);
        compact(&gpu, &mut scene);
        assert!(
            scene.pending_compaction.is_empty(),
            "stale pending keys are pruned by compact()"
        );
    }

    /// What is kept of the runs for the rays is what reading all of them
    /// again gives.
    #[test]
    fn rows_of_runs_are_read_again_as_they_change() {
        let (_turn, gpu) = crate::gpu::test_device::to_trace();
        let mut renderer = crate::Renderer::new(&gpu, crate::RendererOptions::default());
        renderer.set_ray_scene(true);
        let refused = |readout: RaySceneReadout| readout.refused.is_some();
        if gpu.is_software() || renderer.ray_scene_readout().is_none_or(refused) {
            return;
        }
        let (mut frames, mut met) = (0, 0);
        crate::scatter_select::tests::patches_change(&mut renderer, |renderer| {
            renderer.prepare();
            let mut scene = renderer.ray_scene.take().expect("a ray scene");
            // Some frames draw nothing, and what changed waits for the next.
            frames += 1;
            if frames % 3 != 0 {
                renderer.scatter_tables(&mut scene);
                let kept = std::mem::take(&mut scene.run_rows);
                renderer.scatter_tables(&mut scene);
                assert_eq!(kept, scene.run_rows);
                met += kept.values().flatten().count();
            }
            renderer.ray_scene = Some(scene);
        });
        assert!(met > 100, "{met}");
    }

    /// Copies that turn to the camera are not there for rays: not while an
    /// object draws the same mesh, and not once what that object had is
    /// another mesh's.
    #[test]
    fn copies_rays_do_not_meet_take_nothing_of_an_object_of_their_mesh() {
        use crate::variants::tests::{camera, card, instance, static_mesh};
        use render_model::*;

        let (_turn, gpu) = crate::gpu::test_device::to_trace();
        let mut renderer = crate::Renderer::new(&gpu, crate::RendererOptions::default());
        renderer.set_ray_scene(true);
        renderer.set_ray_reach(Some(50.0));
        let refused = |readout: RaySceneReadout| readout.refused.is_some();
        if gpu.is_software() || renderer.ray_scene_readout().is_none_or(refused) {
            return;
        }
        let target = crate::OffscreenTarget::new(&gpu, 64, 64, renderer.samples());
        let shown = |renderer: &mut crate::Renderer, ops| {
            let frame = RenderFrameDiff { ops };
            assert!(renderer.apply(&frame, &crate::NoResources).is_empty());
            assert!(renderer.settle_prepared().is_empty());
            for _ in 0..3 {
                renderer.render_offscreen(&camera(), &target);
                let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
            }
        };
        let patch = |handle, asset: &str, x| RenderDiff::CreateScatterPatch {
            handle: RenderHandle::new(handle),
            parent: None,
            patch: ScatterPatchDescriptor {
                asset: asset.to_owned(),
                material_overrides: Vec::new(),
                instances: vec![ScatterInstance {
                    translation: [x, 0.0, 0.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: 1.0,
                    tint: [1.0; 3],
                    rank: 0.5,
                }],
                fade: ScatterFade::default(),
                shadow_casting: ShadowCasting::Cast,
                lods: Vec::new(),
                lod_band: 0.0,
                lod_size_band: 0.0,
                casters: Vec::new(),
                thinning: Default::default(),
            },
        };
        let met = |renderer: &mut crate::Renderer, x| {
            let ray = ProbeRay {
                origin: [x, 0.0, 1.0],
                direction: [0.0, 0.0, -1.0],
                reach: 2.0,
                mask: 0xff,
            };
            renderer.trace_rays(&[ray])[0].and_then(|hit| hit.node)
        };

        let mut board = card(false);
        board.billboard = true;
        let mut cut = RenderMaterialDescriptor::plain("cut");
        cut.alpha_mode = MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 };
        let leaf = RenderMaterialDescriptor::plain("leaf");
        let (object, turning, standing) = (1, 2, 3);
        shown(
            &mut renderer,
            vec![
                RenderDiff::DefineMaterial { material: cut },
                RenderDiff::DefineMaterial { material: leaf },
                static_mesh("board", board, "cut", false),
                static_mesh("leaf", card(false), "leaf", false),
                instance(object, "board"),
                patch(turning, "board", 10.0),
            ],
        );
        assert_eq!(met(&mut renderer, 10.0), None, "beside the object");
        let destroy = RenderDiff::Destroy {
            handle: RenderHandle::new(object),
        };
        shown(&mut renderer, vec![destroy]);
        assert_eq!(met(&mut renderer, 10.0), None, "the object is gone");
        shown(&mut renderer, vec![patch(standing, "leaf", -10.0)]);
        assert_eq!(
            met(&mut renderer, -10.0),
            Some(RenderHandle::new(standing)),
            "those that rays meet"
        );
        assert_eq!(met(&mut renderer, 10.0), None, "beside another mesh");
    }

    #[test]
    fn delayed_scatter_counter_readback_recovers_dropped_copies_with_stationary_camera() {
        use render_host_contracts::{
            RendererCameraPose, RendererCameraProjection, RendererCompositionCamera,
        };
        use render_model::*;

        let (_turn, gpu) = crate::gpu::test_device::to_trace();
        if gpu.is_software() {
            return;
        }
        let mut renderer = crate::Renderer::new(&gpu, crate::RendererOptions::default());
        renderer.set_ray_scene(true);
        renderer.set_ray_reach(Some(50.0));
        if renderer
            .ray_scene_readout()
            .is_some_and(|readout| readout.refused.is_some())
        {
            return;
        }

        let target = crate::OffscreenTarget::new(&gpu, 64, 64, renderer.samples());
        let camera_at = |x: f64| RendererCompositionCamera {
            id: "eye".to_owned(),
            pose: RendererCameraPose {
                position: [x, 0.5, 0.0],
                pitch_degrees: 0.0,
                yaw_degrees: 0.0,
            },
            basis: None,
            projection: RendererCameraProjection::Perspective {
                fov_y_degrees: 60.0,
                near: 0.1,
                far: 200.0,
            },
            motion: None,
            viewmodel_fov_y_degrees: 0.0,
        };
        let copy = |x: f32, z: f32| ScatterInstance {
            translation: [x, 0.0, z],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: 1.0,
            tint: [1.0; 3],
            rank: 0.5,
        };

        // Simple 0.5m x 1.0m quad facing +z.
        let quad = MeshPayloadDescriptor {
            texture_space: None,
            distance_field: None,
            layout: MeshBufferLayout {
                vertex_count: 4,
                index_count: 6,
                index_width: MeshIndexWidth::U32,
                attributes: vec![
                    MeshAttribute {
                        name: MeshAttributeName::Position,
                        components: 3,
                        kind: MeshAttributeKind::F32,
                    },
                    MeshAttribute {
                        name: MeshAttributeName::Normal,
                        components: 3,
                        kind: MeshAttributeKind::F32,
                    },
                ],
            },
            groups: vec![MeshGroupDescriptor {
                material_slot: 0,
                start: 0,
                count: 6,
            }],
            bounds: MeshBoundsDescriptor {
                min: [-0.25, 0.0, -0.01],
                max: [0.25, 1.0, 0.01],
            },
            source: MeshPayloadSource::Inline {
                positions: vec![
                    -0.25, 0.0, 0.0, 0.25, 0.0, 0.0, 0.25, 1.0, 0.0, -0.25, 1.0, 0.0,
                ]
                .into(),
                normals: [0.0, 0.0, 1.0].repeat(4).into(),
                uvs: None,
                colors: None,
                indices: vec![0, 1, 2, 0, 2, 3].into(),
            },
            provenance: MeshProvenance::Generated,
            layer_weights: None,
            layer_palette: Vec::new(),
            billboard: false,
            vertex_occlusion: false,
            morph: None,
            product_data: None,
            water_bed: None,
            closed_solid: None,
        };
        let material = RenderMaterialDescriptor::plain("material/scatter-quad");

        // Sparse patch near x = 0 (2 copies) and dense patch near x = 200
        // (1500 copies, exceeding the initial WORKGROUP * 16 = 1024 margin).
        const SPARSE_PATCH: u64 = 10;
        const DENSE_PATCH: u64 = 11;
        let dense_count: usize = 1500;
        let dense_copies: Vec<ScatterInstance> = (0..dense_count)
            .map(|i| {
                let col = (i % 50) as f32;
                let row = (i / 50) as f32;
                copy(185.0 + col * 0.6, -4.0 - row * 0.6)
            })
            .collect();
        let last_copy = dense_copies[dense_count - 1].translation;

        let patch = |instances| ScatterPatchDescriptor {
            asset: "mesh/scatter-quad".to_owned(),
            material_overrides: Vec::new(),
            instances,
            fade: ScatterFade::default(),
            shadow_casting: ShadowCasting::Cast,
            lods: Vec::new(),
            lod_band: 0.0,
            lod_size_band: 0.0,
            casters: Vec::new(),
            thinning: Default::default(),
        };
        let frame = RenderFrameDiff {
            ops: vec![
                RenderDiff::DefineMaterial { material },
                RenderDiff::DefineStaticMesh {
                    asset: StaticMeshAsset {
                        asset: "mesh/scatter-quad".to_owned(),
                        payload: quad,
                        material_slots: vec![MeshMaterialSlot {
                            slot: 0,
                            material: "material/scatter-quad".to_owned(),
                        }],
                        collision: MeshCollisionPolicy::VisualOnly,
                        deferred: false,
                    },
                },
                RenderDiff::Environment(EnvironmentOp::SetWind { wind: None }),
                RenderDiff::CreateScatterPatch {
                    handle: RenderHandle::new(SPARSE_PATCH),
                    parent: None,
                    patch: patch(vec![copy(-1.0, -6.0), copy(1.0, -6.0)]),
                },
                RenderDiff::CreateScatterPatch {
                    handle: RenderHandle::new(DENSE_PATCH),
                    parent: None,
                    patch: patch(dense_copies),
                },
            ],
        };
        assert!(renderer.apply(&frame, &crate::NoResources).is_empty());

        // Settle the sparse view at x = 0: 2 copies in reach, 0 drops.
        let sparse_cam = camera_at(0.0);
        for _ in 0..3 {
            renderer.render_offscreen(&sparse_cam, &target);
            let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        }
        let sparse_readout = renderer.ray_scene_readout().expect("ray scene");
        assert_eq!(sparse_readout.copy_instances, 2, "{sparse_readout:?}");
        assert_eq!(sparse_readout.dropped_instances, 0, "{sparse_readout:?}");

        // Hold the sparse readback (which holds [2, 2, 0] — zero drops) in
        // flight while moving into the dense scatter view at x = 200.
        let release = renderer
            .ray_scene
            .as_mut()
            .expect("ray scene")
            .counters_readback
            .delay_current_for_test(&gpu.device);

        let dense_cam = camera_at(200.0);
        renderer.render_offscreen(&dense_cam, &target);
        let after_jump = renderer.ray_scene.as_ref().expect("ray scene");
        assert!(
            after_jump.scatter_unmeasured,
            "dense scatter build while readback is busy must remain marked unmeasured"
        );
        assert!(
            after_jump.built_rows < dense_count as u32,
            "sparse row budget ({}) must drop dense copies ({dense_count})",
            after_jump.built_rows
        );
        let builds_after_jump = after_jump.tlas_builds;

        // With the camera stationary and the older readback still mapping, do
        // not spin rebuilding unmeasured frames.
        renderer.render_offscreen(&dense_cam, &target);
        assert_eq!(
            renderer.ray_scene.as_ref().expect("ray scene").tlas_builds,
            builds_after_jump,
            "stationary camera waits while the previous readback is still mapping"
        );

        // Release the older sparse readback (reporting 0 drops!) while the
        // camera stays stationary with wind off.
        release.send(Ok(())).unwrap();

        // Stationary frames must capture the real dense demand, grow/rebuild to
        // recover all dropped copies, and then resume skipping.
        for _ in 0..4 {
            renderer.render_offscreen(&dense_cam, &target);
            let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        }
        let recovered = renderer.ray_scene_readout().expect("ray scene");
        assert_eq!(
            recovered.copies_in_reach, dense_count as u32,
            "{recovered:?}"
        );
        assert_eq!(
            recovered.copy_instances, dense_count as u32,
            "{recovered:?}"
        );
        assert_eq!(recovered.dropped_instances, 0, "{recovered:?}");

        // Verify a ray hits the last copy in the dense patch (which had been
        // dropped before recovery).
        let hits = renderer.trace_rays(&[ProbeRay {
            origin: [last_copy[0], 0.5, last_copy[2] + 0.3],
            direction: [0.0, 0.0, -1.0],
            reach: 1.0,
            mask: 0xff,
        }]);
        let hit = hits[0].expect("recovered dense scatter copy must be hit by rays");
        assert_eq!(hit.node, Some(RenderHandle::new(DENSE_PATCH)));

        // Subsequent unchanged stationary frames resume skipping TLAS builds.
        let builds_settled = renderer.ray_scene_readout().expect("ray scene").tlas_builds;
        renderer.render_offscreen(&dense_cam, &target);
        let builds_after = renderer.ray_scene_readout().expect("ray scene").tlas_builds;
        assert_eq!(
            builds_after, builds_settled,
            "stationary frames must resume skipping TLAS rebuild once recovered"
        );
    }
}
