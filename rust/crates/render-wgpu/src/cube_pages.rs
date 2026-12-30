//! Meshes of cubes drawn from their faces (#12391): eight bytes a face where
//! its vertices and indices are 216. A mesh's faces go to the GPU as they are
//! kept (`svc_cube_faces`), into the texture of the heightfield pages
//! (`terrain_pages.rs`), and `rusty::cubes` makes each vertex of the face its
//! index names. Every such mesh draws one index buffer, so those of a material
//! are one multi-draw.
//!
//! A ray reads what it hit from the face too (`rusty::cubes_ray`), and the ray
//! scene is built of corners made for the build alone (`cube_corners.rs`).
//!
//! A mesh draws as streams of its own instead where the texture has no room
//! for it, where it carries what a face does not, where its cells are not
//! once, twice, four times and so on as wide as its pictures', or under
//! `RendererOptions::cube_triangles`. The mesh an impostor is baked of becomes
//! streams for the length of the bake.

use render_model::{CubeFaceRun, CubeFacesPayload};
use svc_cube_faces::FACE_INDICES;

use crate::arena::{BufferRange, Place, Streams};
use crate::terrain_pages::TerrainPages;
use crate::texel_runs::{Texels, TEXEL_BYTES};
use crate::Gpu;

/// `rusty::cubes`: the texels before the faces, and a part's flags.
const HEADER: usize = 2;
const WIDER_AT: u32 = 25;
const SHADED: u32 = 1 << 30;
const BRIGHTER: u32 = 1 << 31;
/// The faces the index buffer has room for at first, and at most: a mesh of
/// more draws as streams.
const FIRST_FACES: u32 = 1 << 14;
const MOST_FACES: u32 = 1 << 21;
/// `Place::chunk` of the shared cube index buffer, past any of the mesh
/// arena's.
const PLACES: u32 = 1 << 31;

/// Where a mesh's faces are.
pub(crate) struct CubePage {
    texels: Texels,
    pub faces: u32,
    flags: u32,
    runs: Vec<CubeFaceRun>,
}

impl CubePage {
    /// The mesh's first texel.
    pub fn first(&self) -> u32 {
        self.texels.first()
    }

    pub fn bytes(&self) -> u64 {
        u64::from(self.texels.count) * TEXEL_BYTES
    }

    /// `Part.palette` of a part whose indices start at `first`: the mesh's
    /// first texel with its flags, and where its pictures' places count from.
    pub fn palette(&self, first: u32) -> [u32; 4] {
        let mut left = first / FACE_INDICES as u32;
        let run = self.runs.iter().find(|run| {
            let within = left < run.faces;
            left = left.saturating_sub(run.faces);
            within
        });
        let [x, y, z] = run
            .map_or([0.0; 3], |run| run.tile_origin)
            .map(|at| (at as f32).to_bits());
        [self.first() | self.flags, x, y, z]
    }

    /// The mesh's first texel, as `palette` says it.
    pub fn first_of(palette: [u32; 4]) -> u32 {
        palette[0] & ((1 << WIDER_AT) - 1)
    }
}

/// The index buffer the meshes draw.
#[derive(Default)]
pub(crate) struct CubePages {
    quads: Option<wgpu::Buffer>,
    faces: u32,
}

/// What draws a mesh from its faces.
pub(crate) struct CubeRanges {
    pub vertices: BufferRange,
    pub indices: BufferRange,
    pub place: Place,
    pub page: CubePage,
}

impl CubePages {
    /// Whether any mesh was ever drawn so.
    pub fn any(&self) -> bool {
        self.quads.is_some()
    }

    /// The current shared index buffer covering every uploaded cube mesh.
    pub fn indices(&self) -> Option<&wgpu::Buffer> {
        self.quads.as_ref()
    }

    /// Put a mesh's faces in `pages`; none where they have no room for it.
    pub fn mesh(
        &mut self,
        gpu: &Gpu,
        pages: &mut TerrainPages,
        cubes: &CubeFacesPayload,
    ) -> Option<CubeRanges> {
        let faces = u32::try_from(cubes.faces.len()).ok()?;
        if faces == 0 || faces > MOST_FACES {
            return None;
        }
        let indices = self.quads(gpu, faces)?;
        let shape = &cubes.shape;
        let halves = (shape.tile_scale * 2.0) as u32;
        if !halves.is_power_of_two() {
            return None;
        }
        let [x, y, z] = shape.base.map(|cell| cell as u32);
        let light = shape.corner_light.unwrap_or([1.0; 4]);
        let count = HEADER + cubes.faces.len().div_ceil(2);
        let mut texels = Vec::with_capacity(count);
        texels.push([x, y, z, (shape.cell_size as f32).to_bits()]);
        texels.push(light.map(f32::to_bits));
        let (pairs, last) = cubes.faces.as_chunks::<2>();
        texels.extend_from_slice(bytemuck::cast_slice(pairs));
        texels.extend(last.iter().map(|[low, high]| [*low, *high, 0, 0]));
        let held = pages.runs.take(gpu, count as u32)?;
        pages.runs.write(gpu, held.first(), &texels);
        let flag = |has: bool, flag: u32| if has { flag } else { 0 };
        Some(CubeRanges {
            vertices: pages.no_vertices(),
            indices: BufferRange::own(indices),
            place: Place {
                chunk: PLACES,
                index_chunk: PLACES,
                streams: Streams::Plain,
                base_vertex: 0,
                first_index: 0,
            },
            page: CubePage {
                texels: held,
                faces,
                flags: (halves.trailing_zeros() << WIDER_AT)
                    | flag(shape.corner_light.is_some(), SHADED)
                    | flag(shape.brighter_diagonal, BRIGHTER),
                runs: cubes.runs.clone(),
            },
        })
    }

    /// The indices of `faces` faces or more.
    fn quads(&mut self, gpu: &Gpu, faces: u32) -> Option<wgpu::Buffer> {
        if let Some(held) = self.quads.as_ref().filter(|_| faces <= self.faces) {
            return Some(held.clone());
        }
        let room = faces.max(FIRST_FACES).next_power_of_two();
        let indices: Vec<u32> = quads(room).collect();
        let made = crate::gpu::allocating(&gpu.device, || {
            crate::gpu::buffer_init(
                &gpu.device,
                &wgpu::util::BufferInitDescriptor {
                    label: Some("render-wgpu cube faces"),
                    contents: bytemuck::cast_slice(&indices),
                    usage: wgpu::BufferUsages::INDEX | crate::arena::mesh_usage(&gpu.device),
                },
            )
        });
        let made = made.ok()?;
        self.faces = room;
        Some(self.quads.insert(made).clone())
    }
}

/// The two triangles of each of `faces` faces, as `rusty::cubes` reads them.
pub(crate) fn quads(faces: u32) -> impl Iterator<Item = u32> {
    (0..faces).flat_map(|face| [0, 1, 2, 0, 2, 3].map(|corner| face * 4 + corner))
}
