//! Voxels between a scene and a destructible body: copied out as one, and the
//! places a body's cells have in the scene when it settles back.

use core_space::{ChunkDims, LocalVoxelCoord, LocalVoxelRegion, VoxelCoord, VoxelRegion, WorldPos};
use core_voxel::{VoxelState, VoxelValue};
use svc_volume::{BreakSide, EdgeCrossing, SurfaceBreak, SurfaceSample, VoxelBody, VoxelBodyPose};

use crate::density_batch::Batch;
use crate::surface_collision::in_parallel_by;
use crate::{VoxelCollisionScene, VoxelDensityEdit, VoxelSample};

/// Voxels taken out of a scene as a body.
#[derive(Debug, Clone, PartialEq)]
pub struct DetachedVoxels {
    pub body: VoxelBody,
    /// What takes them out of the scene and breaks its surface where they
    /// were; `None` for a body of cubes, which leaves as its voxels are
    /// cleared.
    pub broken: Option<VoxelDensityEdit>,
}

/// A cell of a body and its place in a scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettledCell {
    pub cell: LocalVoxelCoord,
    pub address: [i64; 3],
    /// What it is in the scene, turned with its body.
    pub value: VoxelValue,
}

/// Where a body's solid cells go when it settles into a scene.
#[derive(Debug, Clone, PartialEq)]
pub struct VoxelBodySettling {
    /// The body's pose moved onto the grid, or as it is where its surface was
    /// taken as it lies.
    pub pose: VoxelBodyPose,
    /// The cells whose place is empty.
    pub free: Vec<SettledCell>,
    /// The cells whose place the scene has a voxel in.
    pub blocked: Vec<SettledCell>,
    /// What puts the free cells into the scene with the surface they have,
    /// grown together with the scene's own where the two meet; `None` for a
    /// body that has none, whose cells are set as they are.
    pub surface: Option<VoxelDensityEdit>,
}

/// How far from its place on the grid a body with a surface may lie, in voxels,
/// and still settle as its own cells.
const FITS_GRID: f64 = 0.1;

/// Handing work to a thread takes about as long as sampling this many layers of
/// a body's voxels.
const LAYERS_PER_THREAD: usize = 8;

/// The 24 ways a cube fits a grid, as unit quaternions, each with its quarter
/// turns about +Y when it leaves +Y up.
fn grid_rotations() -> impl Iterator<Item = ([f64; 4], Option<u16>)> {
    const HALF: f64 = std::f64::consts::FRAC_1_SQRT_2;
    const UP: [[f64; 4]; 6] = [
        [0.0, 0.0, 0.0, 1.0],
        [HALF, 0.0, 0.0, HALF],
        [1.0, 0.0, 0.0, 0.0],
        [-HALF, 0.0, 0.0, HALF],
        [0.0, 0.0, HALF, HALF],
        [0.0, 0.0, -HALF, HALF],
    ];
    const TURNS: [[f64; 2]; 4] = [[0.0, 1.0], [HALF, HALF], [1.0, 0.0], [HALF, -HALF]];
    UP.into_iter().enumerate().flat_map(|(up, [x, y, z, w])| {
        // The turn about +Y first, then the tilt.
        (0..).zip(TURNS).map(move |(turns, [ty, tw])| {
            (
                [
                    x * tw - z * ty,
                    y * tw + w * ty,
                    z * tw + x * ty,
                    w * tw - y * ty,
                ],
                (up == 0).then_some(turns),
            )
        })
    })
}

/// The corners of a region, in cells.
fn corners(region: LocalVoxelRegion) -> impl Iterator<Item = [f64; 3]> {
    let ends = [region.min.to_array(), region.max.to_array()];
    (0..8_usize)
        .map(move |corner| std::array::from_fn(|axis| f64::from(ends[corner >> axis & 1][axis])))
}

/// A voxel and the 26 that share a corner with it.
fn around(at: [i64; 3]) -> impl Iterator<Item = [i64; 3]> {
    (0..27).map(move |near| {
        [
            at[0] + near % 3 - 1,
            at[1] + near / 3 % 3 - 1,
            at[2] + near / 9 - 1,
        ]
    })
}

impl VoxelCollisionScene {
    /// The solid voxels of a half-open box.
    pub fn solid_voxels_within(
        &self,
        region: VoxelRegion,
    ) -> impl Iterator<Item = ([i64; 3], VoxelValue)> + '_ {
        let grid = self.voxel_world.grid();
        let (min, max) = (region.min.to_array(), region.max.to_array());
        let non_empty = (0..3).all(|axis| min[axis] < max[axis]);
        let chunks: Vec<_> = if !non_empty {
            Vec::new()
        } else {
            let min_chunk = grid.voxel_to_chunk(region.min);
            let max_chunk =
                grid.voxel_to_chunk(VoxelCoord::new(max[0] - 1, max[1] - 1, max[2] - 1));
            let span = [
                max_chunk.x.saturating_sub(min_chunk.x).saturating_add(1) as u128,
                max_chunk.y.saturating_sub(min_chunk.y).saturating_add(1) as u128,
                max_chunk.z.saturating_sub(min_chunk.z).saturating_add(1) as u128,
            ];
            let bbox_count = span[0].saturating_mul(span[1]).saturating_mul(span[2]);
            if bbox_count < self.voxel_world.resident_len() as u128 {
                let mut found = Vec::new();
                for z in min_chunk.z..=max_chunk.z {
                    for y in min_chunk.y..=max_chunk.y {
                        for x in min_chunk.x..=max_chunk.x {
                            let at = core_space::ChunkCoord::new(x, y, z);
                            if let Some(chunk) = self.voxel_world.get(at) {
                                found.push((at, chunk));
                            }
                        }
                    }
                }
                found
            } else {
                self.voxel_world.resident_chunks().collect()
            }
        };
        chunks.into_iter().flat_map(move |(at, chunk)| {
            let origin = grid.chunk_origin_voxel(at).to_array();
            let dims = grid.chunk_dims().to_array();
            // The box in this chunk's cells; empty where it does not reach.
            let within = |corner: VoxelCoord| {
                let [x, y, z] = std::array::from_fn(|axis| {
                    let local = corner.to_array()[axis].saturating_sub(origin[axis]);
                    local.clamp(0, i64::from(dims[axis])) as u32
                });
                LocalVoxelCoord::new(x, y, z)
            };
            LocalVoxelRegion::new(within(region.min), within(region.max))
                .iter()
                .filter_map(move |local| {
                    let value = chunk.get(local)?;
                    let address = grid.chunk_local_to_voxel(at, local).to_array();
                    (!value.is_empty()).then_some((address, value))
                })
        })
    }

    /// Whether a slot is drawn as the faces of its voxels, so a body made of
    /// it looks as it did in the scene.
    pub fn draws_cubes(&self, slot: u16) -> bool {
        let surface = self.mesh_options.surface(slot);
        surface.mode == svc_mesh::SurfaceMode::GreedyCubes || surface.draws_exact_blocks()
    }

    /// Where a body's cells go when it settles where it is: turned to the
    /// nearest way a cube fits the grid and moved to the nearest place, by the
    /// middle of its cells. The scene is not changed, and nothing says whether
    /// their cells are of one size.
    ///
    /// A body that stands upright takes its quarter turns along into its cells'
    /// states. A cell state cannot say that a voxel lies on its side, so the
    /// cells of one that fell keep the state they had.
    ///
    /// A body that is all reconstructed surface stays where it lies instead:
    /// unless it fits the grid as it is, the scene's voxels take its surface
    /// there, and each names the cell of the body it is most of.
    pub fn settle_voxel_body(&self, body: &VoxelBody) -> VoxelBodySettling {
        let grid = self.voxel_world.grid();
        let pose = body.pose();
        let near = |rotation: [f64; 4]| {
            let along = std::iter::zip(rotation, pose.rotation).map(|(a, b)| a * b);
            along.sum::<f64>().abs()
        };
        let (rotation, turns) = grid_rotations()
            .max_by(|(a, _), (b, _)| near(*a).total_cmp(&near(*b)))
            .expect("24 rotations");
        let snapped = VoxelBodyPose {
            translation: WorldPos::ORIGIN,
            rotation,
        };
        // Which way of the scene each axis of the body points.
        let axes: [[i64; 3]; 3] = std::array::from_fn(|axis| {
            let mut one = [0.0; 3];
            one[axis] = 1.0;
            let to = snapped.to_world(one);
            [to.x, to.y, to.z].map(|part| part.round() as i64)
        });
        let turned = |local: [f64; 3]| -> [f64; 3] {
            std::array::from_fn(|to| (0..3).map(|from| axes[from][to] as f64 * local[from]).sum())
        };
        let occupied = body.occupied().map_or([0.0; 3], |region| {
            let (min, max) = (region.min.to_array(), region.max.to_array());
            std::array::from_fn(|axis| 0.5 * (f64::from(min[axis]) + f64::from(max[axis])))
        });
        let middle = pose.to_world(occupied.map(|at| at * body.cell_size())) - grid.origin_world();
        let middle = [middle.x, middle.y, middle.z].map(|at| at / grid.voxel_size());
        // The grid corner the body's origin comes to.
        let corner: [i64; 3] =
            std::array::from_fn(|axis| (middle[axis] - turned(occupied)[axis]).round() as i64);
        let mut settling = VoxelBodySettling {
            pose: VoxelBodyPose {
                translation: grid.voxel_min_world(VoxelCoord::new(corner[0], corner[1], corner[2])),
                rotation,
            },
            free: Vec::new(),
            blocked: Vec::new(),
            surface: None,
        };
        let smooth = |cell| {
            let slot = body.value(cell).material();
            slot.is_some_and(|slot| !self.draws_cubes(slot.raw()))
        };
        let moved = |local: [f64; 3]| {
            let away = settling.pose.to_world(local) - pose.to_world(local);
            (away.x * away.x + away.y * away.y + away.z * away.z).sqrt() / grid.voxel_size()
        };
        if let Some(region) = body.occupied().filter(|_| body.has_surface()) {
            let off = corners(region)
                .map(|corner| moved(corner.map(|at| at * body.cell_size())))
                .fold(0.0, f64::max);
            if off > FITS_GRID && body.solid().iter().all(smooth) {
                return self.settle_as_it_lies(body, region);
            }
        }
        let address = |cell: LocalVoxelCoord| -> [i64; 3] {
            let at = cell.to_array().map(i64::from);
            std::array::from_fn(|to| {
                let along = (0..3).map(|from| match axes[from][to] {
                    0 => 0,
                    1 => at[from],
                    _ => -at[from] - 1,
                });
                corner[to] + along.sum::<i64>()
            })
        };
        for cell in body.solid().iter() {
            let address = address(cell);
            let mut value = body.value(cell);
            if let VoxelValue::Solid { state, .. } = &mut value {
                *state = state.with_shape(state.shape().turned(axes));
            }
            if let (VoxelValue::Solid { state, .. }, Some(turns)) = (&mut value, turns) {
                let raw = state.raw() & !3 | (state.raw() + turns) & 3;
                *state = VoxelState::from_raw(raw).expect("only its turns changed");
            }
            let cells = if self.material_voxel(address).is_some() {
                &mut settling.blocked
            } else {
                &mut settling.free
            };
            cells.push(SettledCell {
                cell,
                address,
                value,
            });
        }
        if body.has_surface() && body.solid().iter().any(smooth) {
            let axes = axes.map(|axis| axis.map(|part| part as f32));
            settling.surface = Some(self.settled_surface(body, &settling.free, address, axes));
        }
        settling
    }

    /// The settling of a body whose surface is read where the scene's voxels
    /// are: between the middles of its cells the density runs evenly from one
    /// to the next.
    fn settle_as_it_lies(&self, body: &VoxelBody, solid: LocalVoxelRegion) -> VoxelBodySettling {
        let grid = self.voxel_world.grid();
        let (pose, size) = (body.pose(), body.cell_size());
        let (mut low, mut high) = ([i64::MAX; 3], [i64::MIN; 3]);
        for corner in corners(solid) {
            let at = grid.world_to_voxel(pose.to_world(corner.map(|at| at * size)));
            for (axis, at) in at.to_array().into_iter().enumerate() {
                low[axis] = low[axis].min(at - 1);
                high[axis] = high[axis].max(at + 2);
            }
        }
        let [x, y, z] = std::array::from_fn(|axis| (high[axis] - low[axis]) as u32);
        let dims = ChunkDims::new(x, y, z).expect("the size of a body");
        let min = VoxelCoord::new(low[0], low[1], low[2]);
        // Where a voxel's middle is among those of the body's cells.
        let place = |[x, y, z]: [i64; 3]| {
            let middle = grid.voxel_center_world(VoxelCoord::new(x, y, z));
            pose.to_local(middle).map(|at| at / size - 0.5)
        };
        let first = place(low);
        let steps: [[f64; 3]; 3] = std::array::from_fn(|axis| {
            let mut next = low;
            next[axis] += 1;
            let next = place(next);
            std::array::from_fn(|along| next[along] - first[along])
        });
        let own = body.dims().to_array().map(|size| size as usize);
        let last = own.map(|size| (size - 1) as f64);
        let cell_densities = (body.cells().densities()).expect("a body with a surface");
        // What a voxel takes of the body, and of which cell the most.
        let sample = |at: [f64; 3]| -> (f32, Option<LocalVoxelCoord>) {
            if (0..3).any(|axis| at[axis] < -1.0 || at[axis] > last[axis] + 1.0) {
                return (1.0, None);
            }
            // Around the solid cells are empty ones, which go on for ever.
            let at: [f64; 3] = std::array::from_fn(|axis| at[axis].clamp(0.0, last[axis]));
            let from = at.map(|at| at as usize);
            let past: [f32; 3] = std::array::from_fn(|axis| (at[axis] - from[axis] as f64) as f32);
            let corners: [([usize; 3], f32); 8] = std::array::from_fn(|corner| {
                let up = [corner & 1, corner >> 1 & 1, corner >> 2];
                let share = |axis: usize| [1.0 - past[axis], past[axis]][up[axis]];
                let cell = std::array::from_fn(|axis| (from[axis] + up[axis]).min(own[axis] - 1));
                (cell, share(0) * share(1) * share(2))
            });
            let of = |[x, y, z]: [usize; 3]| cell_densities[x + own[0] * (y + own[1] * z)];
            let density: f32 = corners.iter().map(|(cell, share)| share * of(*cell)).sum();
            let solid = corners.iter().filter(|(cell, _)| of(*cell) < 0.0);
            let most = solid.max_by(|a, b| a.1.total_cmp(&b.1));
            let most = most.filter(|_| density < 0.0);
            let cell = most.map(|(cell, _)| cell.map(|at| at as u32));
            (density, cell.map(|[x, y, z]| LocalVoxelCoord::new(x, y, z)))
        };
        let layers = in_parallel_by(LAYERS_PER_THREAD, &(0..z).collect::<Vec<_>>(), |k| {
            let rows = (0..y).flat_map(|j| (0..x).map(move |i| [i, j, k].map(f64::from)));
            let along = |at: [f64; 3], along: usize| {
                first[along]
                    + (0..3)
                        .map(|axis| at[axis] * steps[axis][along])
                        .sum::<f64>()
            };
            rows.map(|at| sample(std::array::from_fn(|axis| along(at, axis))))
                .collect::<Vec<_>>()
        });
        let (densities, cells): (Vec<f32>, Vec<_>) = layers.into_iter().flatten().unzip();
        let values = cells
            .iter()
            .map(|cell| cell.map_or(VoxelValue::EMPTY, |cell| body.value(cell)));
        let values: Vec<_> = values.collect();
        let lies = VoxelBody::new(dims, grid.voxel_size(), &values)
            .and_then(|body| body.with_surface(&densities, []))
            .expect("a value and a density for every cell")
            .with_pose(VoxelBodyPose::at(grid.voxel_min_world(min)));
        let mut settling = self.settle_voxel_body(&lies);
        settling.pose = pose;
        for settled in settling.free.iter_mut().chain(&mut settling.blocked) {
            let at = settled.cell;
            settled.cell =
                cells[(at.x + x * (at.y + y * at.z)) as usize].expect("a cell of what is solid");
        }
        settling
    }

    /// Both surfaces as one: what is inside either is inside it.
    fn settled_surface(
        &self,
        body: &VoxelBody,
        free: &[SettledCell],
        address: impl Fn(LocalVoxelCoord) -> [i64; 3],
        axes: [[f32; 3]; 3],
    ) -> VoxelDensityEdit {
        let scene = Batch::new(&self.voxel_world);
        let cells = body.cells();
        let density = |cell| cells.density(cell).expect("a cell of the body");
        let near = body.solid().grown();
        // Whether a cell is as the body has it once both are one. The density
        // of air counts only where it shares a corner with something solid.
        let is_own = |cell: LocalVoxelCoord, at: [i64; 3]| {
            let before = scene.read(at);
            if before.material.is_some_and(|slot| self.draws_cubes(slot)) {
                return false;
            }
            if before.material.is_some() || body.solid().contains(cell) {
                return density(cell) < before.density;
            }
            let scenes = || around(at).any(|near| scene.read(near).material.is_some());
            near.contains(cell) && (density(cell) < before.density || !scenes())
        };
        // Whether the scene has a cell as the body does, whoever's it is: the
        // air above a piece's rim is the same in both.
        let is_same = |cell: LocalVoxelCoord, at: [i64; 3]| {
            let before = scene.read(at);
            before.material.is_some() == body.solid().contains(cell)
                && before.density == density(cell)
        };
        let mut placed = free.iter().peekable();
        let (mut voxels, mut crossings) = (Vec::new(), Vec::new());
        // Air of the body is in the scene already, but near what is solid.
        for cell in near.iter() {
            let at = address(cell);
            let settled = placed.next_if(|settled| settled.cell == cell);
            let own = is_own(cell, at);
            if own {
                let before = scene.read(at);
                voxels.push(VoxelSample {
                    address: at,
                    value: match (settled, before.material) {
                        (Some(settled), _) => settled.value,
                        (None, Some(slot)) => VoxelValue::solid_raw(slot).with_state(before.state),
                        (None, None) => VoxelValue::EMPTY,
                    },
                    density: density(cell),
                });
            }
            for axis in 0..3 {
                let Some(crossing) = cells.edge_crossing(cell, axis) else {
                    continue;
                };
                let mut upper = cell.to_array();
                upper[axis] += 1;
                let [x, y, z] = upper;
                let upper = LocalVoxelCoord::new(x, y, z);
                let to = address(upper);
                // Between two cells as the body has them, one of them anew.
                let upper_own = is_own(upper, to);
                if !(own || upper_own && is_same(cell, at)) || !(upper_own || is_same(upper, to)) {
                    continue;
                }
                let along = (0..3).find(|axis| to[*axis] != at[*axis]);
                let along = along.expect("neighbours stay neighbours");
                let forward = to[along] > at[along];
                let normal = crossing.normal;
                let part = |to: usize| (0..3).map(move |from| axes[from][to] * normal[from]);
                crossings.push((
                    if forward { at } else { to },
                    along,
                    EdgeCrossing {
                        at: match forward {
                            true => crossing.at,
                            false => 1.0 - crossing.at,
                        },
                        normal: std::array::from_fn(|to| part(to).sum()),
                    },
                ));
            }
        }
        VoxelDensityEdit::Voxels { voxels, crossings }
    }

    /// The solid voxels among `addresses` as a body standing where they stand,
    /// or `None` when none is solid. The scene keeps its voxels.
    ///
    /// The body is cropped to them. Each cell keeps its slot and state, so the
    /// scene's face bindings and quarter turns still apply to it, and its
    /// texture origin is the address its first cell has, so its textures stay
    /// where the scene drew them.
    ///
    /// A body with a voxel the scene does not draw as cubes has the scene's
    /// surface ([`VoxelBody::with_surface`]), one empty cell around its voxels,
    /// and a face where it broke off that the scene's `broken` edit fits.
    pub fn detach_voxels(
        &self,
        addresses: impl IntoIterator<Item = [i64; 3]>,
    ) -> Option<DetachedVoxels> {
        let grid = self.voxel_world.grid();
        let mut region: Option<VoxelRegion> = None;
        let mut voxels = Vec::new();
        for [x, y, z] in addresses {
            let address = VoxelCoord::new(x, y, z);
            let (chunk, local) = grid.voxel_to_chunk_local(address);
            let value = self
                .voxel_world
                .get(chunk)
                .and_then(|chunk| chunk.get(local))
                .unwrap_or_default();
            if value.is_empty() {
                continue;
            }
            voxels.push((address, value));
            let one = VoxelRegion::from_inclusive_corners(address, address);
            region = Some(region.map_or(one, |region| {
                VoxelRegion::new(
                    VoxelCoord::new(
                        region.min.x.min(x),
                        region.min.y.min(y),
                        region.min.z.min(z),
                    ),
                    VoxelCoord::new(
                        region.max.x.max(x + 1),
                        region.max.y.max(y + 1),
                        region.max.z.max(z + 1),
                    ),
                )
            }));
        }
        let VoxelRegion { min, max } = region?;
        let slot = |value: VoxelValue| value.material().map(|slot| slot.raw());
        let mut drawn: Option<(u16, bool)> = None;
        let reconstructed = voxels
            .iter()
            .filter_map(|(_, value)| slot(*value))
            .any(|slot| {
                let (_, cubes) = *drawn.insert(
                    drawn
                        .filter(|(last, _)| *last == slot)
                        .unwrap_or_else(|| (slot, self.draws_cubes(slot))),
                );
                !cubes
            });
        let margin = i64::from(reconstructed);
        let min = VoxelCoord::new(min.x - margin, min.y - margin, min.z - margin);
        let max = VoxelCoord::new(max.x + margin, max.y + margin, max.z + margin);
        let dims = ChunkDims::new(
            (max.x - min.x) as u32,
            (max.y - min.y) as u32,
            (max.z - min.z) as u32,
        )?;
        let mut values = vec![Default::default(); dims.volume() as usize];
        for (address, value) in voxels {
            let [x, y, z] = [address.x - min.x, address.y - min.y, address.z - min.z];
            let index = x + i64::from(dims.x()) * (y + i64::from(dims.y()) * z);
            values[index as usize] = value;
        }
        let body = VoxelBody::new(dims, self.voxel_size, &values)
            .expect("a value for every cell")
            .with_pose(VoxelBodyPose::at(grid.voxel_min_world(min)))
            .with_texture_origin(min);
        Some(match reconstructed {
            true => self.break_surface(body),
            false => DetachedVoxels { body, broken: None },
        })
    }

    /// Give a body cut from the scene the surface it has there, broken where it
    /// was held.
    fn break_surface(&self, body: VoxelBody) -> DetachedVoxels {
        let scene = Batch::new(&self.voxel_world);
        let (min, size) = (body.texture_origin().to_array(), body.dims().to_array());
        let max: [i64; 3] = std::array::from_fn(|axis| min[axis] + i64::from(size[axis]));
        let see_through = &self.mesh_options.non_occluding;
        // A surface meets what is see-through as it meets air.
        let sample = |at| {
            let voxel = scene.read(at);
            let slot = voxel.material.filter(|slot| !see_through.contains(slot));
            SurfaceSample {
                solid: slot.is_some(),
                density: match slot {
                    Some(_) => voxel.density,
                    None => voxel.density.abs(),
                },
            }
        };
        let leaves = |at: [i64; 3]| {
            let cell = std::array::from_fn(|axis| u32::try_from(at[axis] - min[axis]).ok());
            let [Some(x), Some(y), Some(z)] = cell else {
                return false;
            };
            body.solid().contains(LocalVoxelCoord::new(x, y, z))
        };
        let crossing = |lower: [i64; 3], axis: usize| {
            let [x, y, z] = lower;
            let (chunk, local) =
                (self.voxel_world.grid()).voxel_to_chunk_local(VoxelCoord::new(x, y, z));
            self.voxel_world.get(chunk)?.edge_crossing(local, axis)
        };
        // The body's own cells: all but the empty ones around them.
        let (first, end) = (min.map(|at| at + 1), max.map(|at| at - 1));
        let cut = SurfaceBreak::new(first, end, sample, leaves);
        let [piece, rest] =
            [BreakSide::Piece, BreakSide::Rest].map(|side| cut.side(side, crossing));

        let mut densities = Vec::with_capacity(body.dims().volume() as usize);
        let mut crossings = Vec::new();
        let mut voxels = Vec::with_capacity(body.solid().count() as usize + rest.densities.len());
        for (cell, value) in body.cells().iter() {
            let offset = cell.to_array().map(i64::from);
            let at: [i64; 3] = std::array::from_fn(|axis| min[axis] + offset[axis]);
            let density = scene.read(at).density;
            densities.push(density);
            if value.is_solid() {
                voxels.push(VoxelSample {
                    address: at,
                    value: VoxelValue::EMPTY,
                    density,
                });
            }
            for axis in 0..3 {
                let mut upper = at;
                upper[axis] += 1;
                if leaves(at) != leaves(upper) {
                    crossings.extend(crossing(at, axis).map(|crossing| (cell, axis, crossing)));
                }
            }
        }
        for (address, density) in rest.densities {
            let voxel = scene.read(address);
            let stays = !leaves(address);
            // Cubes have no use for a density.
            if stays && voxel.material.is_some_and(|slot| self.draws_cubes(slot)) {
                continue;
            }
            voxels.push(VoxelSample {
                address,
                value: match voxel.material.filter(|_| stays) {
                    Some(slot) => VoxelValue::solid_raw(slot).with_state(voxel.state),
                    None => VoxelValue::EMPTY,
                },
                density,
            });
        }
        let body = body
            .with_surface(&densities, crossings)
            .expect("a density for every cell")
            .with_break(&piece);
        DetachedVoxels {
            body,
            broken: Some(VoxelDensityEdit::Voxels {
                voxels,
                crossings: rest.crossings,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use core_space::{ChunkCoord, GridId, LocalVoxelCoord, VoxelGridSpec, WorldPos, WorldVec};
    use core_voxel::{VoxelMaterialId, VoxelState, VoxelValue};
    use svc_mesh::texture_mapping::voxel_tile_offset;
    use svc_mesh::{mesh_chunk_in_world_with_options, MeshGroup, SurfaceMeshOptions};
    use svc_spatial::VoxelWorld;

    use super::*;
    use crate::{
        MaterialVoxel, WorldOrigin, WorldOriginRebaseRequest, WorldOriginRebaseService,
        WorldOriginState,
    };

    /// Two arms across a chunk corner, turned and in several variants.
    fn scene_voxels() -> Vec<MaterialVoxel> {
        [
            ([-2, 7, 7], 5, (3 << 2) | 1),
            ([-1, 7, 7], 5, (3 << 2) | 1),
            ([0, 7, 7], 300, 2),
            ([0, 8, 7], 300, 2),
            ([0, 8, 8], 7, 0),
        ]
        .map(|(address, material_slot, state)| MaterialVoxel {
            address,
            material_slot,
            state,
        })
        .to_vec()
    }

    fn scene(voxels: Vec<MaterialVoxel>) -> VoxelCollisionScene {
        VoxelCollisionScene::from_material_voxels(0.5, 8, voxels).unwrap()
    }

    /// Every corner of every drawn triangle: where it is in the scene, in
    /// millimetres, with its group's slot, state and face and its absolute tile
    /// coordinates.
    type Corner = ([i64; 3], u16, u16, u8, [i64; 2]);

    fn corners(
        groups: &[MeshGroup],
        indices: &[u32],
        positions: &[f32],
        tiles: &[f32],
        origin_voxel: [i64; 3],
        origin: WorldPos,
    ) -> BTreeSet<Corner> {
        let mut corners = BTreeSet::new();
        for group in groups {
            let direction = group.direction.unwrap();
            let offset =
                voxel_tile_offset(direction, group.state, origin_voxel.map(|at| at as f64));
            for &vertex in &indices[group.start as usize..(group.start + group.count) as usize] {
                let vertex = vertex as usize;
                let at = |axis: usize| f64::from(positions[vertex * 3 + axis]);
                corners.insert((
                    [origin.x + at(0), origin.y + at(1), origin.z + at(2)]
                        .map(|metres| (metres * 1000.0).round() as i64),
                    group.material_slot,
                    group.state,
                    direction as u8,
                    std::array::from_fn(|axis| {
                        (f64::from(tiles[vertex * 2 + axis]) + offset[axis]).round() as i64
                    }),
                ));
            }
        }
        corners
    }

    #[test]
    fn a_body_draws_the_faces_and_textures_its_voxels_drew_in_the_scene() {
        let voxels = scene_voxels();
        let scene = scene(voxels.clone());
        let mut drawn = BTreeSet::new();
        for chunk in scene.mesh_chunks() {
            let groups: Vec<_> = chunk
                .groups
                .iter()
                .map(|group| MeshGroup {
                    state: group.state,
                    material_slot: group.material_slot,
                    direction: group.direction,
                    surface_mode: group.surface_mode,
                    start: group.start,
                    count: group.count,
                })
                .collect();
            let [x, y, z] = chunk.translation.map(f64::from);
            let triangles = chunk.triangles();
            drawn.extend(corners(
                &groups,
                &triangles.indices,
                &triangles.positions,
                &triangles.tile_coordinates,
                chunk.origin_voxel,
                WorldPos::new(x, y, z),
            ));
        }

        let body = scene
            .detach_voxels(voxels.iter().map(|v| v.address))
            .unwrap()
            .body;
        // The body meshed as the one chunk of a world of its own.
        let grid = VoxelGridSpec::new(GridId::new(0), body.cell_size(), body.dims()).unwrap();
        let mut world = VoxelWorld::new(grid);
        world.insert_shared(ChunkCoord::ORIGIN, body.cells().clone());
        let options = SurfaceMeshOptions::default();
        let mesh = mesh_chunk_in_world_with_options(&world, ChunkCoord::ORIGIN, &options)
            .unwrap()
            .unwrap();
        let taken = corners(
            &mesh.groups,
            &mesh.indices,
            &mesh.positions,
            &mesh.tile_coordinates,
            body.texture_origin().to_array(),
            body.pose().translation,
        );
        assert!(!taken.is_empty());
        // The scene cuts its faces at chunk borders, so it has corners the body
        // does not; every corner the body has, the scene drew the same.
        assert_eq!(taken.difference(&drawn).collect::<Vec<_>>(), [] as [&_; 0]);
    }

    #[test]
    fn a_body_is_cropped_to_the_solid_voxels_named_and_keeps_their_values() {
        let voxels = scene_voxels();
        let scene = scene(voxels.clone());
        assert!(scene.detach_voxels([[100, 0, 0], [1, 7, 7]]).is_none());
        let named = voxels.iter().map(|v| v.address).chain([[40, 40, 40]]);
        let body = scene.detach_voxels(named).unwrap().body;
        assert_eq!(body.dims().to_array(), [3, 2, 2]);
        assert_eq!(body.texture_origin(), VoxelCoord::new(-2, 7, 7));
        assert_eq!(
            body.pose(),
            VoxelBodyPose::at(WorldPos::new(-1.0, 3.5, 3.5))
        );
        assert_eq!(body.solid().count(), 5);
        assert_eq!(body.support().count(), 0);
        for voxel in voxels {
            let [x, y, z] = voxel.address;
            let cell = LocalVoxelCoord::new((x + 2) as u32, (y - 7) as u32, (z - 7) as u32);
            assert_eq!(
                body.value(cell),
                VoxelValue::solid(VoxelMaterialId::new(voxel.material_slot))
                    .with_state(VoxelState::from_raw(voxel.state).unwrap())
            );
        }
        assert_eq!(scene.solid_voxel_count(), 5, "the scene keeps its voxels");
    }

    #[test]
    fn the_solid_voxels_of_a_box_are_found_across_chunks() {
        let scene = scene(scene_voxels());
        let found = |min: [i64; 3], max: [i64; 3]| {
            let corner = |[x, y, z]: [i64; 3]| VoxelCoord::new(x, y, z);
            let region = VoxelRegion::new(corner(min), corner(max));
            let voxels = scene.solid_voxels_within(region);
            BTreeSet::from_iter(voxels.map(|(address, value)| (address, value.material())))
        };
        let all = BTreeSet::from_iter(scene_voxels().iter().map(|voxel| {
            let slot = VoxelMaterialId::new(voxel.material_slot);
            (voxel.address, Some(slot))
        }));
        assert_eq!(found([i64::MIN; 3], [i64::MAX; 3]), all);
        let slot = Some(VoxelMaterialId::new(300));
        let one = BTreeSet::from([([0, 7, 7], slot)]);
        assert_eq!(found([0, 7, 7], [1, 8, 8]), one);
        assert!(found([0, 7, 7], [0, 8, 8]).is_empty());
    }

    /// However a body has turned, its cells go where the scene's grid is
    /// nearest to them, each to a place of its own, and an upright one's faces
    /// still look the way they did.
    #[test]
    fn a_body_settles_onto_the_nearest_cells_of_the_grid() {
        // Slopes, an outer corner and an inner one.
        let mut voxels = scene_voxels();
        let shapes: Vec<_> = core_voxel::VoxelShape::all().step_by(7).collect();
        for (voxel, shape) in voxels.iter_mut().zip(shapes.into_iter().cycle()) {
            let state = VoxelState::from_raw(voxel.state).unwrap();
            voxel.state = state.with_shape(shape).raw();
        }
        let scene = scene(voxels.clone());
        let taken = scene
            .detach_voxels(voxels.iter().map(|v| v.address))
            .unwrap()
            .body;
        let empty = VoxelCollisionScene::from_material_voxels(0.5, 8, []).unwrap();
        // The direction a cell's own texture has for a direction of the grid.
        let authored = |state: VoxelState, mut to: [i64; 3]| {
            for _ in 0..state.quarter_turns() {
                to = [-to[2], to[1], to[0]];
            }
            to
        };
        let whole = |at: WorldPos| [at.x, at.y, at.z].map(|part| part.round() as i64);
        let mut ways = BTreeSet::new();
        for (rotation, turns) in grid_rotations() {
            // A little off the grid, in place and in angle.
            let [x, y, z, w] = rotation;
            let off = [x + 0.03, y - 0.02, z + 0.04, w - 0.01];
            let length = off.iter().map(|part| part * part).sum::<f64>().sqrt();
            let body = taken.clone().with_pose(VoxelBodyPose {
                translation: WorldPos::new(20.1, -7.2, 3.15),
                rotation: off.map(|part| part / length),
            });
            let settling = empty.settle_voxel_body(&body);
            assert!(settling.blocked.is_empty());
            let turned = VoxelBodyPose {
                translation: WorldPos::ORIGIN,
                ..settling.pose
            };
            let axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
            ways.insert(axes.map(|axis| whole(turned.to_world(axis))));
            let places = BTreeSet::from_iter(settling.free.iter().map(|cell| cell.address));
            assert_eq!(places.len(), voxels.len());
            for settled in &settling.free {
                let [x, y, z] = settled.address;
                let place = empty.voxel_world().grid();
                let place = place.voxel_center_world(VoxelCoord::new(x, y, z));
                let snapped = settling.pose.to_world(body.cell_center(settled.cell));
                assert!((snapped - place).length() < 1e-9);
                let before = body.pose().to_world(body.cell_center(settled.cell));
                assert!(
                    (before - place).length() < 0.6,
                    "moved less than a voxel's diagonal"
                );

                let (was, is) = (body.value(settled.cell), settled.value);
                assert_eq!(was.material(), is.material());
                assert_eq!(was.state().variant(), is.state().variant());
                let (cut, now) = (was.state().shape(), is.state().shape());
                assert!(!cut.is_cube() && cut.is_inner() == now.is_inner());
                let faces = whole(turned.to_world(cut.faces().map(f64::from)));
                assert_eq!(faces, now.faces().map(i64::from));
                let [a, b, c] = axes.map(|axis| whole(turned.to_world(axis)));
                let same = [([1, 0, 0], a), ([0, 1, 0], b), ([0, 0, 1], c)]
                    .iter()
                    .all(|&(from, to)| authored(was.state(), from) == authored(is.state(), to));
                assert_eq!(same, turns.is_some());
            }
        }
        assert_eq!(ways.len(), 24);
    }

    #[test]
    fn a_body_settles_back_where_it_was_taken_from_and_names_what_is_in_its_way() {
        let voxels = scene_voxels();
        let scene = scene(voxels.clone());
        let body = scene
            .detach_voxels(voxels.iter().map(|v| v.address))
            .unwrap()
            .body;
        let settling = scene.settle_voxel_body(&body);
        assert!(settling.free.is_empty(), "every voxel is still there");
        assert_eq!(settling.pose, body.pose());
        for settled in settling.blocked {
            let voxel = scene.material_voxel(settled.address).unwrap();
            let slot = VoxelMaterialId::new(voxel.material_slot);
            let state = VoxelState::from_raw(voxel.state).unwrap();
            assert_eq!(settled.value, VoxelValue::solid(slot).with_state(state));
        }
    }

    #[test]
    fn a_body_from_a_rebased_scene_stands_in_the_moved_frame() {
        let address = [-2, 7, 7];
        let mut scene = scene(scene_voxels());
        let before = scene.detach_voxels([address]).unwrap().body;
        let mut origin = WorldOriginState::default();
        let request = WorldOriginRebaseRequest {
            target_origin: WorldOrigin::new([4, 0, -2]),
            entities: Vec::new(),
            exclude_outside_envelope: false,
        };
        let prepared = WorldOriginRebaseService.prepare(&origin, request).unwrap();
        (scene, _) = WorldOriginRebaseService
            .commit(&mut origin, &scene, &prepared)
            .unwrap();
        let after = scene.detach_voxels([address]).unwrap().body;
        assert_eq!(
            after.pose().translation,
            before.pose().translation - WorldVec::new(4.0, 0.0, -2.0)
        );
        assert_eq!(after.texture_origin(), before.texture_origin());
    }
}
