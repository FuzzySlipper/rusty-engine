//! The voxels of a session that a place is read from. Of those drawn as cubes,
//! every fine voxel is what the voxel is. Of smooth ground, one is solid where
//! its middle is inside the surface that the voxels' densities place.

use std::collections::BTreeMap;

use engine_spatial::{
    MaterialSurface, SurfaceCharacter, SurfaceMaterials, SurfaceMeshOptions, SurfaceMode,
    VertexPlacement,
};
use voxel_pockets::{Voxels, AIR};

/// The level of a voxel that is drawn as a cube. Smooth ground beside one
/// takes nothing from it, as its surface is drawn.
const CUBE: f32 = f32::NEG_INFINITY;
/// The level of an empty voxel that says nothing of the surface beside it.
pub(super) const EMPTY: f32 = 0.5;

/// Which materials are drawn as cubes and which with a smooth surface.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct Surfaces {
    mode: SurfaceMode,
    materials: SurfaceMaterials,
}

impl Surfaces {
    pub(super) fn of(options: &SurfaceMeshOptions) -> Self {
        Self {
            mode: options.mode,
            materials: options.materials.clone(),
        }
    }

    fn smooth(&self, slot: u16) -> bool {
        let surface = self.materials.get(slot).copied();
        is_smooth(surface.unwrap_or(MaterialSurface {
            mode: self.mode,
            character: SurfaceCharacter::default(),
        }))
    }

    fn any_smooth(&self) -> bool {
        self.mode != SurfaceMode::GreedyCubes
            || (self.materials.entries().iter()).any(|(_, surface)| is_smooth(*surface))
    }
}

fn is_smooth(surface: MaterialSurface) -> bool {
    surface.mode != SurfaceMode::GreedyCubes
        && surface.character.placement != VertexPlacement::Blocky
}

/// The session's voxels by kind, with where the surface runs between them.
pub(super) struct Ground {
    subdivide: usize,
    kinds: Voxels,
    surfaces: Surfaces,
    /// How far each voxel's middle is from the surface, in voxels and less than
    /// nothing inside. Empty where every voxel is a cube.
    levels: Vec<f32>,
    /// The slots of voxels that let things through as air does, stored sparsely
    /// by `kinds` index so large places with few gratings pay almost nothing.
    open: BTreeMap<usize, u16>,
}

/// What writing a voxel changed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Wrote {
    Same,
    /// How far its middle is from the surface, on the same side of it.
    Depth,
    Other,
}

/// What the fine voxels of a voxel are.
pub(super) enum Fill {
    Whole(u8),
    /// The levels and kinds of the 27 voxels about one the surface runs by.
    Cut(Box<[(f32, u8); 27]>),
}

impl Ground {
    pub(super) fn new(size: [usize; 3], subdivide: usize) -> Self {
        Self {
            subdivide,
            kinds: Voxels::filled(size, AIR),
            surfaces: Surfaces::default(),
            levels: Vec::new(),
            open: BTreeMap::new(),
        }
    }

    /// Whether it may have a voxel that lets things through and is something.
    pub(super) fn may_be_open(&self) -> bool {
        !self.open.is_empty()
    }

    /// The slot of such a voxel.
    pub(super) fn open(&self, at: [usize; 3]) -> Option<u16> {
        self.open.get(&self.kinds.index(at)).copied()
    }

    /// Takes how the session draws its materials now. What is written after
    /// goes by it.
    pub(super) fn draw_by(&mut self, surfaces: Surfaces) {
        // A fine voxel as large as a voxel is that voxel, wherever the surface.
        let smooth = self.subdivide > 1 && surfaces.any_smooth();
        if smooth && self.levels.is_empty() {
            let level = |kind: &u8| if *kind == AIR { EMPTY } else { CUBE };
            self.levels = self.kinds.materials().iter().map(level).collect();
        }
        self.surfaces = surfaces;
    }

    /// Whether any of it may be smooth.
    pub(super) fn smooth(&self) -> bool {
        !self.levels.is_empty()
    }

    /// Writes a row along x from `at` on where every voxel is a cube, by kind,
    /// none of them one that lets things through and is something. Gives the
    /// first and the last of it that changed.
    pub(super) fn write(&mut self, at: [usize; 3], kinds: &[u8]) -> Option<[usize; 2]> {
        debug_assert!(!self.smooth());
        let mut others = self.kinds.write(at, kinds);
        if self.may_be_open() {
            let from = self.kinds.index(at);
            let end = from + kinds.len();
            let cleared: Vec<usize> = self.open.range(from..end).map(|(&idx, _)| idx).collect();
            for idx in cleared {
                self.open.remove(&idx);
                let x = idx - from;
                let [first, last] = others.unwrap_or([x, x]);
                others = Some([first.min(x), last.max(x)]);
            }
        }
        others
    }

    /// Writes a voxel of a material of a kind, with its density.
    pub(super) fn set(
        &mut self,
        at: [usize; 3],
        material: Option<u16>,
        kind: u8,
        density: f32,
    ) -> Wrote {
        let mut wrote = match self.kinds.set(at, kind) {
            true => Wrote::Other,
            false => Wrote::Same,
        };
        let open = material.filter(|_| kind == AIR);
        let index = self.kinds.index(at);
        let changed_open = match open {
            Some(slot) => self.open.insert(index, slot) != Some(slot),
            None => !self.open.is_empty() && self.open.remove(&index).is_some(),
        };
        if changed_open {
            wrote = Wrote::Other;
        }
        if self.smooth() {
            // The mesher reads what is not a finite number as one, too, and a
            // solid voxel is solid however near its surface.
            let far = density.abs().clamp(f32::MIN_POSITIVE, f32::MAX);
            let level = match material {
                None => far,
                // Grass that lets air through.
                Some(_) if kind == AIR => EMPTY,
                Some(slot) if self.surfaces.smooth(slot) => -far,
                Some(_) => CUBE,
            };
            let old = std::mem::replace(&mut self.levels[index], level);
            if (old == CUBE) != (level == CUBE) {
                wrote = Wrote::Other;
            } else if old != level && wrote == Wrote::Same {
                wrote = Wrote::Depth;
            }
        }
        wrote
    }

    /// The fine voxels that may change with the voxels of a box.
    pub(super) fn reach(&self, [min, max]: [[usize; 3]; 2]) -> [[usize; 3]; 2] {
        let by = usize::from(self.smooth());
        let size = self.kinds.size();
        [
            min.map(|along| along.saturating_sub(by) * self.subdivide),
            [0, 1, 2].map(|axis| (max[axis] + by).min(size[axis]) * self.subdivide),
        ]
    }

    /// The kinds of so many voxels along x from `at` on, where every voxel is a
    /// cube.
    pub(super) fn row(&self, at: [usize; 3], count: usize) -> &[u8] {
        let from = self.kinds.index(at);
        &self.kinds.materials()[from..from + count]
    }

    pub(super) fn fill(&self, at: [usize; 3]) -> Fill {
        let (size, own) = (self.kinds.size(), self.kinds.index(at));
        let level = self.levels[own];
        let whole = Fill::Whole(self.kinds.get(at));
        if level == CUBE {
            return whole;
        }
        let mut near = Box::new([(CUBE, AIR); 27]);
        let mut cut = false;
        for (index, near) in near.iter_mut().enumerate() {
            let past = [index % 3, index / 3 % 3, index / 9];
            let beside = [0, 1, 2].map(|axis| (at[axis] + past[axis]).wrapping_sub(1));
            if (0..3).all(|axis| beside[axis] < size[axis]) {
                *near = (
                    self.levels[self.kinds.index(beside)],
                    self.kinds.get(beside),
                );
                cut |= near.0 != CUBE && (near.0 < 0.0) != (level < 0.0);
            }
        }
        if cut {
            Fill::Cut(near)
        } else {
            whole
        }
    }
}

impl Fill {
    /// The kind of a fine voxel whose middle is `off` that of the voxel: solid
    /// where the levels blended there are inside, and then as the most of them.
    pub(super) fn kind(&self, off: [f32; 3]) -> u8 {
        let near = match self {
            Self::Whole(kind) => return *kind,
            Self::Cut(near) => near,
        };
        // Along each axis, the two voxels it is between: the step to each in
        // `near`, and its share.
        let ways = [0, 1, 2].map(|axis| {
            let (step, share) = (3_isize.pow(axis), off[axis as usize]);
            let beside = if share > 0.0 { step } else { -step };
            [(0, 1.0 - share.abs()), (beside, share.abs())]
        });
        let (mut level, mut most) = (0.0, (0.0, AIR));
        for (z, share_z) in ways[2] {
            for (y, share_y) in ways[1] {
                for (x, share_x) in ways[0] {
                    let (beside, kind) = near[(13 + x + y + z) as usize];
                    let share = share_x * share_y * share_z;
                    if beside != CUBE {
                        level += share * beside;
                        if beside < 0.0 && share > most.0 {
                            most = (share, kind);
                        }
                    }
                }
            }
        }
        if level < 0.0 {
            most.1
        } else {
            AIR
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use core_space::{ChunkCoord, ChunkDims, GridId, LocalVoxelCoord, VoxelGridSpec};
    use core_voxel::VoxelValue;
    use svc_mesh::mesh_chunk_in_world_with_options;
    use svc_spatial::VoxelWorld;
    use svc_volume::VoxelChunk;

    const SIZE: usize = 16;
    const FINE: usize = 8;
    const ROCK: u16 = 4;
    const BRICK: u16 = 6;

    /// Rock with a cave in it that is so far from solid at a point.
    fn cave([x, y, z]: [f32; 3]) -> f32 {
        let [x, y, z] = [x - 7.3, y - 6.8, z - 8.1];
        // A round room with a level floor, and a passage out along x.
        let room = (5.2 - (x * x + y * y + z * z).sqrt()).min(y + 2.6);
        let passage = 1.4 - (y * y + z * z).sqrt();
        room.max(passage)
    }

    pub(in super::super) fn options() -> SurfaceMeshOptions {
        let blocky = SurfaceCharacter {
            placement: VertexPlacement::Blocky,
            ..SurfaceCharacter::default()
        };
        let brick = MaterialSurface {
            mode: SurfaceMode::DualContouring,
            character: blocky,
        };
        SurfaceMeshOptions {
            materials: SurfaceMaterials::new([(BRICK, brick)]).unwrap(),
            ..SurfaceMeshOptions::with_mode(SurfaceMode::DualContouring)
        }
    }

    /// The ground and the world of one chunk with these voxels.
    fn both(voxel: impl Fn([usize; 3]) -> (Option<u16>, f32)) -> (Ground, VoxelWorld) {
        let dims = ChunkDims::cubic(SIZE as u32).unwrap();
        let mut chunk = VoxelChunk::new(GridId::new(1), dims);
        let mut ground = Ground::new([SIZE; 3], FINE);
        ground.draw_by(Surfaces::of(&options()));
        for index in 0..SIZE.pow(3) {
            let at = [index % SIZE, index / SIZE % SIZE, index / (SIZE * SIZE)];
            let (material, density) = voxel(at);
            let [x, y, z] = at.map(|along| along as u32);
            let local = LocalVoxelCoord::new(x, y, z);
            let value = material.map_or(VoxelValue::EMPTY, VoxelValue::solid_raw);
            chunk.set(local, value).unwrap();
            chunk.set_density(local, density).unwrap();
            let kind = material.map_or(AIR, |slot| slot as u8);
            ground.set(at, material, kind, density);
        }
        let mut world = VoxelWorld::new(VoxelGridSpec::new(GridId::new(1), 1.0, dims).unwrap());
        world.insert_shared(ChunkCoord::new(0, 0, 0), chunk.into());
        (ground, world)
    }

    fn fine(ground: &Ground, at: [usize; 3]) -> u8 {
        let off = at.map(|along| ((along % FINE) as f32 + 0.5) / FINE as f32 - 0.5);
        ground.fill(at.map(|along| along / FINE)).kind(off)
    }

    /// Fine voxels from a point to the middle of the nearest that is rock or to
    /// that of the nearest that is air, whichever is farther: less than 0.87
    /// where the surface runs through the point.
    fn from_surface(ground: &Ground, point: [f32; 3]) -> f32 {
        const LOOK: usize = 9;
        let low = point.map(|along| along as usize - LOOK / 2);
        let mut nearest = [f32::INFINITY; 2];
        for index in 0..LOOK.pow(3) {
            let past = [index % LOOK, index / LOOK % LOOK, index / (LOOK * LOOK)];
            let at = [0, 1, 2].map(|axis| low[axis] + past[axis]);
            let away = (0..3).map(|axis| (at[axis] as f32 + 0.5 - point[axis]).powi(2));
            let kind = usize::from(fine(ground, at) == AIR);
            nearest[kind] = nearest[kind].min(away.sum::<f32>().sqrt());
        }
        nearest[0].max(nearest[1])
    }

    #[test]
    fn a_cave_is_as_it_is_drawn_to_a_fine_voxel_and_rounder_at_its_edges() {
        let (ground, world) = both(|at| {
            let far = cave(at.map(|along| along as f32 + 0.5));
            ((far < 0.0).then_some(ROCK), far)
        });
        let mesh = mesh_chunk_in_world_with_options(&world, ChunkCoord::new(0, 0, 0), &options());
        let mesh = mesh.unwrap().unwrap();
        // Off the chunk's border, past which the mesh takes all for air.
        let inside = |at: &f32| (1.0..SIZE as f32 - 1.0).contains(at);
        let mut away: Vec<f32> = (mesh.positions.as_chunks::<3>().0.iter())
            .filter(|corner| corner.iter().all(inside))
            .map(|corner| from_surface(&ground, corner.map(|along| along * FINE as f32)))
            .collect();
        away.sort_by(f32::total_cmp);
        assert!(away.len() > 300, "{}", away.len());
        // One past where it runs, but for one in fifty: where the floor meets
        // the wall the mesh is sharp, and the densities round that off.
        let most = away[away.len() * 49 / 50 - 1];
        assert!(most < 1.87, "{most}");
        // Nowhere is it half a voxel off the cave itself.
        let last = SIZE * FINE;
        for index in (0..last.pow(3)).step_by(7) {
            let at = [index % last, index / last % last, index / (last * last)];
            let far = cave(at.map(|along| (along as f32 + 0.5) / FINE as f32));
            if far.abs() > 0.5 {
                assert_eq!(fine(&ground, at) == AIR, far > 0.0, "{far} at {at:?}");
            }
        }
    }

    #[test]
    fn a_wall_of_cubes_stands_whole_on_smooth_ground_that_runs_up_to_it() {
        let level = 5.3;
        let (ground, _) = both(|[x, y, _]| match x {
            8 => (Some(BRICK), 0.5),
            _ => {
                let far = y as f32 + 0.5 - level;
                ((far < 0.0).then_some(ROCK), far)
            }
        });
        for x in 0..SIZE * FINE {
            for y in 0..SIZE * FINE {
                let height = (y as f32 + 0.5) / FINE as f32;
                let expected = match x / FINE {
                    8 => BRICK as u8,
                    _ if height < level => ROCK as u8,
                    _ => AIR,
                };
                assert_eq!(fine(&ground, [x, y, 60]), expected, "at {x}, {y}");
            }
        }
    }
}
