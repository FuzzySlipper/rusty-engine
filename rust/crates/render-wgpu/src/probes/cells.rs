//! A voxel volume as the probe bake traces it: its cells, which a ray walks,
//! over an empty tile or brick in one step. No triangles are made of them, so
//! an edit costs the bake the tiles it touched.

use std::cmp::Ordering;
use std::sync::Arc;

use glam::Vec3;
use render_model::{VolumeBox, VolumeTile, VoxelVolume, VOLUME_BRICK_CELLS, VOLUME_TILE_CELLS};

use super::bake::parallel;
use super::trace::NEAREST;
use crate::tables::CellLook;

const TILE: i32 = VOLUME_TILE_CELLS as i32;
const BRICK: i32 = VOLUME_BRICK_CELLS as i32;
/// Tiles a thread reads at a time.
const TOGETHER: usize = 64;

/// What a volume is besides its cells.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Head {
    pub dims: [u32; 3],
    /// The edge of a cell in the volume's own space.
    pub cell_size: f32,
    /// The box around its solid cells.
    pub occupied: Option<VolumeBox>,
    /// The material of each face of each entry, by its place among the
    /// volume's.
    pub palette: Vec<[u16; 6]>,
    /// The slot of each entry that hides only the faces of its own
    /// (`VolumePaletteEntry::see_through`), after 0 for the others.
    pub kinds: Vec<u32>,
}

impl Head {
    pub fn of(volume: &VoxelVolume) -> Self {
        Self {
            dims: volume.cells.dims(),
            cell_size: volume.cell_size,
            occupied: volume.occupied,
            palette: volume.palette.iter().map(|entry| entry.faces).collect(),
            kinds: (volume.palette.iter())
                .map(|entry| entry.see_through.map_or(0, |slot| u32::from(slot) + 1))
                .collect(),
        }
    }
}

#[derive(Clone)]
struct Tile {
    cells: Arc<VolumeTile>,
    /// Its bricks with a solid cell, X first.
    bricks: u64,
}

impl Tile {
    fn of(cells: Arc<VolumeTile>) -> Self {
        let bricks = (cells.as_chunks::<{ BRICK as usize }>().0.iter().enumerate())
            .filter(|(_, run)| **run != [0; BRICK as usize])
            .fold(0, |bricks, (run, _)| {
                bricks | 1 << (run % 4 + run / 16 % 4 * 4 + run / 256 * 16)
            });
        Self { cells, bricks }
    }
}

/// A volume's cells.
#[derive(Clone, Default)]
pub(super) struct Cells {
    head: Head,
    /// Its tiles along x and along y.
    across: [usize; 2],
    tiles: Vec<Option<Tile>>,
}

/// Where a ray met a volume.
pub(super) struct Met {
    pub distance: f32,
    /// The face it met: which way it looks, as a palette entry's `faces`.
    face: usize,
    entry: u16,
}

impl Met {
    /// The way out of the volume.
    pub fn normal(&self) -> Vec3 {
        Vec3::AXES[self.face / 2]
            * if self.face.is_multiple_of(2) {
                1.0
            } else {
                -1.0
            }
    }
}

impl Cells {
    /// Hold what `volume` holds now. The tiles it still shares with what it
    /// held are not read again.
    pub fn follow(&mut self, volume: &VoxelVolume) {
        self.begin(Head::of(volume));
        let mut anew = Vec::new();
        for (held, tile) in self.tiles.iter_mut().zip(volume.cells.tiles()) {
            match tile {
                Some(tile)
                    if (held.as_ref()).is_some_and(|held| Arc::ptr_eq(&held.cells, tile)) => {}
                Some(tile) => anew.push((held, tile)),
                None => *held = None,
            }
        }
        let mut shares: Vec<_> = anew.chunks_mut(TOGETHER).collect();
        parallel(&mut shares, |share| {
            for (held, tile) in share.iter_mut() {
                **held = Some(Tile::of(tile.clone()));
            }
        });
    }

    /// Be the volume `head` tells of, with the tiles there are.
    pub fn begin(&mut self, head: Head) {
        let [x, y, z] = (head.dims).map(|edge| edge.div_ceil(VOLUME_TILE_CELLS) as usize);
        self.tiles.resize(x * y * z, None);
        self.across = [x, y];
        self.head = head;
    }

    /// Replace a tile, as `VolumeCells::tiles` orders them.
    pub fn set(&mut self, tile: usize, cells: Option<Arc<VolumeTile>>) {
        if self.tiles.len() <= tile {
            self.tiles.resize(tile + 1, None);
        }
        self.tiles[tile] = cells.map(Tile::of);
    }

    /// The box around its solid cells in its own space.
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let VolumeBox { min, max } = self.head.occupied?;
        let metres =
            |corner: [u32; 3]| Vec3::from(corner.map(|at| at as f32)) * self.head.cell_size;
        Some((metres(min), metres(max)))
    }

    /// What a ray met is of, by the looks of the volume's materials.
    pub fn look(&self, met: &Met, looks: &[CellLook]) -> CellLook {
        let faces = self.head.palette.get(usize::from(met.entry));
        let material = faces.map_or(0, |faces| usize::from(faces[met.face]));
        looks.get(material).copied().unwrap_or_default()
    }

    /// Whether a cell of palette entry `own` has a face toward one of
    /// `beside` (`rusty::volume` `has_face`).
    fn has_face(&self, own: u16, beside: u16) -> bool {
        let kind = |entry: u16| self.head.kinds.get(usize::from(entry)).copied();
        own != 0 && (beside == 0 || kind(beside) != Some(0) && kind(beside) != kind(own))
    }

    /// The block around a cell of the grid that holds the same throughout as
    /// far as is known: its edge, and the entry of a cell known alone.
    fn block(&self, cell: [i32; 3]) -> (i32, u16) {
        let [across, down] = self.across;
        let [x, y, z] = cell.map(|at| (at / TILE) as usize);
        let Some(tile) = &self.tiles[x + (y + z * down) * across] else {
            return (TILE, 0);
        };
        let [x, y, z] = cell.map(|at| (at % TILE) as usize);
        let brick = x / 4 + y / 4 * 4 + z / 4 * 16;
        if tile.bricks & 1 << brick == 0 {
            return (BRICK, 0);
        }
        (1, tile.cells[x + y * 16 + z * 256])
    }

    /// The first face the ray meets before `limit`, as the mesh of the solid
    /// cells' outsides would have it: one that starts in solid cells comes
    /// out by a face it sees from behind. A face of a material that blends
    /// does not stop it.
    pub fn trace(
        &self,
        origin: Vec3,
        direction: Vec3,
        limit: f32,
        looks: &[CellLook],
    ) -> Option<Met> {
        let occupied = self.head.occupied?;
        let (low, high) = (
            occupied.min.map(|at| at as i32),
            occupied.max.map(|at| at as i32),
        );
        // In cells, and as long in time as it is in metres.
        let origin = (origin / self.head.cell_size).to_array();
        let direction = (direction / self.head.cell_size).to_array();
        let climbs = direction.map(|along| along > 0.0);
        // When the ray crosses a plane between cells; one that runs along it
        // never does.
        let crosses = |axis: usize, plane: i32| {
            if direction[axis] == 0.0 {
                f32::INFINITY
            } else {
                (plane as f32 - origin[axis]) / direction[axis]
            }
        };
        // The cell it is in along an axis at `time`: on a plane, the one it
        // goes on into.
        let along = |axis: usize, time: f32| {
            let at = origin[axis] + direction[axis] * time;
            if direction[axis] < 0.0 {
                at.ceil() as i32 - 1
            } else {
                at.floor() as i32
            }
        };

        let mut time = NEAREST;
        let mut leaves = limit;
        let mut entered = None;
        for axis in 0..3 {
            if direction[axis] == 0.0 {
                if !(low[axis]..high[axis]).contains(&along(axis, time)) {
                    return None;
                }
                continue;
            }
            let (mut near, mut far) = (crosses(axis, low[axis]), crosses(axis, high[axis]));
            if !climbs[axis] {
                std::mem::swap(&mut near, &mut far);
            }
            if near > time {
                time = near;
                entered = Some(axis);
            }
            leaves = leaves.min(far);
        }
        if time >= leaves {
            return None;
        }
        let mut cell: [i32; 3] =
            std::array::from_fn(|axis| along(axis, time).clamp(low[axis], high[axis] - 1));
        let mut axis = entered.unwrap_or(0);
        if entered.is_some() {
            cell[axis] = if climbs[axis] {
                low[axis]
            } else {
                high[axis] - 1
            };
        }
        // What it came from across `axis`, and nothing where it starts.
        let mut left = entered.map(|_| 0);
        loop {
            let gone = !(low[axis]..high[axis]).contains(&cell[axis]);
            let (size, entry) = if gone { (1, 0) } else { self.block(cell) };
            if let Some(left) = left.filter(|left| *left != entry) {
                // The one it leaves by, then the one it comes in by.
                let out = (left, entry, usize::from(!climbs[axis]));
                let into = (entry, left, usize::from(climbs[axis]));
                for (entry, beside, side) in [out, into] {
                    let met = Met {
                        distance: time,
                        face: axis * 2 + side,
                        entry,
                    };
                    if self.has_face(entry, beside) && !self.look(&met, looks).blended {
                        return Some(met);
                    }
                }
            }
            if gone {
                return None;
            }
            left = Some(entry);
            // To the face of the block it leaves by.
            let corner = cell.map(|at| at & -size);
            let out: [f32; 3] = std::array::from_fn(|axis| {
                crosses(axis, corner[axis] + if climbs[axis] { size } else { 0 })
            });
            axis = usize::from(out[1] < out[0]);
            if out[2] < out[axis] {
                axis = 2;
            }
            time = out[axis].max(time);
            if time >= limit {
                return None;
            }
            if size > 1 {
                for other in (0..3).filter(|other| *other != axis) {
                    // Never back, whatever the time rounds to.
                    let (from, to) = if climbs[other] {
                        (cell[other], corner[other] + size - 1)
                    } else {
                        (corner[other], cell[other])
                    };
                    cell[other] = along(other, time).clamp(from, to);
                }
            }
            cell[axis] = if climbs[axis] {
                corner[axis] + size
            } else {
                corner[axis] - 1
            };
        }
    }

    /// Product of sunlight transmittance across every tinted-shadow blended
    /// cell face crossed before `limit`. Counts exit faces (`out`) for
    /// single-sided materials and both faces for `two_sided`, matching RT
    /// and shadow maps.
    pub fn trace_tint(
        &self,
        origin: Vec3,
        direction: Vec3,
        limit: f32,
        looks: &[CellLook],
    ) -> Vec3 {
        let Some(occupied) = self.head.occupied else {
            return Vec3::ONE;
        };
        let (low, high) = (
            occupied.min.map(|at| at as i32),
            occupied.max.map(|at| at as i32),
        );
        let origin = (origin / self.head.cell_size).to_array();
        let direction = (direction / self.head.cell_size).to_array();
        let climbs = direction.map(|along| along > 0.0);
        let crosses = |axis: usize, plane: i32| {
            if direction[axis] == 0.0 {
                f32::INFINITY
            } else {
                (plane as f32 - origin[axis]) / direction[axis]
            }
        };
        let along = |axis: usize, time: f32| {
            let at = origin[axis] + direction[axis] * time;
            if direction[axis] < 0.0 {
                at.ceil() as i32 - 1
            } else {
                at.floor() as i32
            }
        };
        let mut time = NEAREST;
        let mut leaves = limit;
        let mut entered = None;
        for axis in 0..3 {
            if direction[axis] == 0.0 {
                if !(low[axis]..high[axis]).contains(&along(axis, time)) {
                    return Vec3::ONE;
                }
                continue;
            }
            let (mut near, mut far) = (crosses(axis, low[axis]), crosses(axis, high[axis]));
            if !climbs[axis] {
                std::mem::swap(&mut near, &mut far);
            }
            if near > time {
                time = near;
                entered = Some(axis);
            }
            leaves = leaves.min(far);
        }
        if time >= leaves {
            return Vec3::ONE;
        }
        let mut cell: [i32; 3] =
            std::array::from_fn(|axis| along(axis, time).clamp(low[axis], high[axis] - 1));
        let mut axis = entered.unwrap_or(0);
        if entered.is_some() {
            cell[axis] = if climbs[axis] {
                low[axis]
            } else {
                high[axis] - 1
            };
        }
        let mut left = entered.map(|_| 0);
        let mut trans = Vec3::ONE;
        loop {
            let gone = !(low[axis]..high[axis]).contains(&cell[axis]);
            let (size, entry) = if gone { (1, 0) } else { self.block(cell) };
            if let Some(left) = left.filter(|left| *left != entry) {
                let out = (left, entry, usize::from(!climbs[axis]), true);
                let into = (entry, left, usize::from(climbs[axis]), false);
                for (entry, beside, side, is_exit) in [out, into] {
                    let met = Met {
                        distance: time,
                        face: axis * 2 + side,
                        entry,
                    };
                    if self.has_face(entry, beside) {
                        let look = self.look(&met, looks);
                        if look.shadow_transmission.max_element() > 0.0
                            && (is_exit || look.two_sided)
                        {
                            trans *= look.shadow_transmission;
                            if trans.max_element() <= 0.002 {
                                return Vec3::ZERO;
                            }
                        }
                    }
                }
            }
            if gone {
                return trans;
            }
            left = Some(entry);
            let corner = cell.map(|at| at & -size);
            let out: [f32; 3] = std::array::from_fn(|axis| {
                crosses(axis, corner[axis] + if climbs[axis] { size } else { 0 })
            });
            axis = usize::from(out[1] < out[0]);
            if out[2] < out[axis] {
                axis = 2;
            }
            time = out[axis].max(time);
            if time >= limit {
                return trans;
            }
            if size > 1 {
                for other in (0..3).filter(|other| *other != axis) {
                    let (from, to) = if climbs[other] {
                        (cell[other], corner[other] + size - 1)
                    } else {
                        (corner[other], cell[other])
                    };
                    cell[other] = along(other, time).clamp(from, to);
                }
            }
            cell[axis] = if climbs[axis] {
                corner[axis] + size
            } else {
                corner[axis] - 1
            };
        }
    }

    /// An order by what they hold.
    pub fn cmp(&self, other: &Self) -> Ordering {
        let (own, others) = (&self.head, &other.head);
        (own.dims.cmp(&others.dims))
            .then_with(|| own.cell_size.total_cmp(&others.cell_size))
            .then_with(|| own.palette.cmp(&others.palette))
            .then_with(|| own.kinds.cmp(&others.kinds))
            .then_with(|| {
                let cells = |tile: &Option<Tile>| tile.as_ref().map(|tile| tile.cells.clone());
                (self.tiles.iter().map(cells)).cmp(other.tiles.iter().map(cells))
            })
    }
}

#[cfg(test)]
mod tests {
    use glam::{EulerRot, Mat4, Quat};
    use render_model::{VolumeCells, VolumeEdit, VolumePaletteEntry, VolumePatch};

    use super::super::trace::{fibonacci, Hit, MeshTree, Placed, Scene, Solid};
    use super::*;
    use crate::tables::Look;

    /// Walls, a floor and scattered cells of two entries, whose faces are of
    /// three materials, with lumps of two more that are seen through: one
    /// with holes, and glass, whose material blends.
    fn volume() -> VoxelVolume {
        let mut seed = 7_u32;
        let cells = VolumeCells::from_fn([37, 21, 26], |[x, y, z]| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let wall = x == 0 || y == 0 || z == 0 || x == 20 && !(9..14).contains(&z);
            let floor = y < 5 && x > 24;
            let scattered = seed >> 16 < 1200;
            let lump = (x / 3 + y / 2 + z / 4) % 11;
            match (wall || floor, scattered) {
                (_, true) => 2,
                (true, false) => 1,
                (false, false) if lump == 3 => 3,
                (false, false) if lump == 4 && x % 5 != 0 => 4,
                (false, false) => 0,
            }
        });
        let entry = |faces| VolumePaletteEntry {
            faces,
            ..VolumePaletteEntry::default()
        };
        let through = |material, slot| VolumePaletteEntry {
            see_through: Some(slot),
            ..entry([material; 6])
        };
        VoxelVolume {
            id: "volume".to_owned(),
            cell_size: 0.25,
            texture_origin: [0; 3],
            half_cells: false,
            corner_occlusion: 0.0,
            materials: ["a", "b", "c", "d", "e"].map(str::to_owned).to_vec(),
            palette: vec![
                entry([0; 6]),
                entry([0, 1, 2, 0, 1, 2]),
                entry([2; 6]),
                through(3, 7),
                through(4, 9),
            ],
            occupied: Some(VolumeBox {
                min: [0; 3],
                max: [37, 21, 26],
            }),
            cells,
        }
    }

    fn looks() -> Arc<[CellLook]> {
        [
            (0.2, false),
            (0.5, false),
            (0.8, false),
            (0.6, false),
            (0.4, true),
        ]
        .map(|(albedo, blended)| CellLook {
            look: Look {
                albedo: Vec3::splat(albedo),
                emission: Vec3::X * (albedo - 0.2),
            },
            blended,
            ..CellLook::default()
        })
        .into()
    }

    /// The outsides of the solid cells, as a mesh of each material that does
    /// not blend.
    fn meshes(volume: &VoxelVolume) -> Vec<(MeshTree, Look)> {
        let dims = volume.cells.dims().map(|edge| edge as i32);
        let entry = |cell: [i32; 3]| {
            if (0..3).all(|axis| (0..dims[axis]).contains(&cell[axis])) {
                volume.cells.get(cell.map(|at| at as u32))
            } else {
                0
            }
        };
        let kind = |entry: u16| volume.palette[usize::from(entry)].see_through;
        let mut sides = vec![Vec::new(); 5];
        for at in 0..dims.iter().product::<i32>() {
            let cell = [at % dims[0], at / dims[0] % dims[1], at / dims[0] / dims[1]];
            let own = entry(cell);
            for face in (0..6).filter(|_| own != 0) {
                let (axis, up) = (face / 2, face % 2 == 0);
                let mut beside = cell;
                beside[axis] += if up { 1 } else { -1 };
                let beside = entry(beside);
                if beside != 0 && (kind(beside).is_none() || kind(beside) == kind(own)) {
                    continue;
                }
                let corner = |(u, v): (f32, f32)| {
                    let mut at = Vec3::from(cell.map(|at| at as f32));
                    at[axis] += f32::from(u8::from(up));
                    at[(axis + 1) % 3] += u;
                    at[(axis + 2) % 3] += v;
                    at * volume.cell_size
                };
                let mut quad = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].map(corner);
                if !up {
                    quad.reverse();
                }
                let [a, b, c, d] = quad;
                let material = usize::from(volume.palette[usize::from(own)].faces[face]);
                sides[material].extend([[a, b, c], [a, c, d]]);
            }
        }
        (sides.into_iter().zip(looks().iter()))
            .filter(|(_, cell)| !cell.blended)
            .filter_map(|(sides, cell)| Some((MeshTree::over(sides.into_iter())?, cell.look)))
            .collect()
    }

    fn placed(model: Mat4) -> Placed {
        Placed {
            model,
            two_sided: false,
        }
    }

    #[test]
    fn a_volume_is_met_where_the_mesh_of_its_cells_is() {
        let volume = volume();
        let mut cells = Cells::default();
        cells.follow(&volume);
        let cells = Arc::new(cells);
        let turn = Quat::from_euler(EulerRot::YXZ, 0.7, -0.4, 1.1);
        for (scale, turn) in [
            (Vec3::ONE, Quat::IDENTITY),
            (Vec3::splat(1.3), turn),
            (Vec3::new(-1.0, 0.7, 2.0), turn),
        ] {
            let at = Vec3::new(9.0, -4.0, 2.0);
            let model = Mat4::from_scale_rotation_translation(scale, turn, at);
            let walked = Solid::Cells(cells.clone(), looks());
            let walked = Scene::new(std::iter::once((walked, placed(model))));
            let mesh = Scene::new((meshes(&volume).into_iter()).map(|(tree, look)| {
                let solid = Solid::Mesh(Arc::new(tree), look);
                (solid, placed(model))
            }));
            let (mut met, mut behind, mut rounded) = (0, 0, 0);
            for (index, direction) in fibonacci(6000).into_iter().enumerate() {
                // From cells, solid and not, from beyond them, and from the
                // faces and corners between them.
                let at = Vec3::new(
                    (index * 7 % 53) as f32 - 7.0,
                    (index * 5 % 31) as f32 - 4.0,
                    (index * 3 % 37) as f32 - 5.0,
                );
                let between = [Vec3::ZERO, Vec3::new(-0.63, 0.0, -0.41), Vec3::splat(-0.58)];
                let at = (at + between[index % 3]) * volume.cell_size;
                let origin = model.transform_point3(at);
                for limit in [100.0, 1.7] {
                    let hits =
                        [&walked, &mesh].map(|scene| scene.trace(origin, direction, limit, false));
                    let any = walked.trace(origin, direction, limit, true);
                    match hits {
                        [Some(a), Some(b)] => {
                            assert!(any.is_some());
                            // One that starts on a plane and all but runs along it
                            // meets it or not by rounding.
                            if a.distance.min(b.distance) < 2.0 * NEAREST {
                                rounded += 1;
                                continue;
                            }
                            assert!((a.distance - b.distance).abs() < 1e-3, "{at} {direction}");
                            assert!(a.normal.dot(b.normal) > 0.999, "{at} {direction}");
                            assert_eq!((a.albedo, a.emission), (b.albedo, b.emission));
                            met += 1;
                            behind += usize::from(a.normal.dot(direction) > 0.0);
                        }
                        [None, None] => assert!(any.is_none()),
                        [a, b] => {
                            let distance = |hit: Option<Hit>| hit.map(|hit| hit.distance);
                            panic!("{at} {direction}: {:?} {:?}", distance(a), distance(b));
                        }
                    }
                }
            }
            assert!(met > 3000 && behind > 300, "{met} met, {behind} behind");
            assert!(rounded < 5, "{rounded}");
        }
    }

    #[test]
    fn an_edit_replaces_the_tiles_it_touches() {
        let mut volume = volume();
        let mut cells = Cells::default();
        cells.follow(&volume);
        let before = cells.clone();
        // A brick in the wall at x = 20, which is in the second tile along x.
        let region = VolumeBox {
            min: [20, 4, 4],
            max: [24, 8, 8],
        };
        volume.apply(&VolumeEdit {
            occupied: volume.occupied,
            patches: vec![VolumePatch {
                region,
                cells: vec![0; region.cells()],
            }],
            palette: Vec::new(),
            materials: Vec::new(),
        });
        let through = |cells: &Cells| {
            let met = cells.trace(Vec3::new(4.9, 1.6, 1.6), Vec3::X, 0.3, &looks());
            met.map(|met| (met.distance, met.normal()))
        };
        let (distance, normal) = through(&cells).expect("the wall");
        assert!((distance - 0.1).abs() < 1e-5 && normal == Vec3::NEG_X);
        cells.follow(&volume);
        assert_eq!(through(&cells), None);
        let kept = (before.tiles.iter().zip(&cells.tiles)).filter(|(before, now)| {
            matches!((before, now), (Some(a), Some(b)) if Arc::ptr_eq(&a.cells, &b.cells))
        });
        let held = cells.tiles.iter().flatten().count();
        assert_eq!(kept.count(), held - 1);
    }
}
