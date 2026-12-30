//! Voxel bodies in a place: a wall that can be shot to pieces, a door made of
//! cells, rubble. One that stands still is solid like the voxels of the
//! session; one on the move is not there.

use std::{collections::BTreeMap, sync::Arc};

use core_space::{LocalVoxelCoord, LocalVoxelRegion};
use engine_spatial::{VoxelBody, VoxelBodyId, VoxelBodyRevisions};
use svc_volume::VoxelChunk;
use voxel_pockets::AIR;

use super::space::Area;

/// Fine voxels a body may be from where it was read and still stand there: a
/// world-origin rebase leaves less.
const STILL: f64 = 1e-3;

/// Cells a line goes along an axis in a fine voxel and is taken for level.
const LEVEL: f64 = 1e-9;

/// Where a body's cells are in a place, in fine voxels from its corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Stance {
    /// The corner of the body's grid, and its axes, each as long as a cell.
    corner: [f64; 3],
    axes: [[f64; 3]; 3],
}

impl Stance {
    /// Where a body stands in a place whose corner is at `place`.
    fn of(body: &VoxelBody, place: [f64; 3], fine: f64) -> Self {
        let pose = body.pose();
        let from = pose.translation.to_array();
        let axis = |along: [f64; 3]| {
            let turned = pose.to_world(along) - pose.to_world([0.0; 3]);
            turned.to_array().map(|part| part * body.cell_size() / fine)
        };
        Self {
            corner: [0, 1, 2].map(|along| (from[along] - place[along]) / fine),
            axes: [
                axis([1.0, 0.0, 0.0]),
                axis([0.0, 1.0, 0.0]),
                axis([0.0, 0.0, 1.0]),
            ],
        }
    }

    fn place(&self, cell: [f64; 3]) -> [f64; 3] {
        [0, 1, 2].map(|along| {
            self.corner[along]
                + (0..3)
                    .map(|axis| cell[axis] * self.axes[axis][along])
                    .sum::<f64>()
        })
    }

    /// The box round the cells of `region`.
    fn bounds(&self, region: LocalVoxelRegion) -> [[f64; 3]; 2] {
        let ends = [region.min, region.max].map(|end| end.to_array().map(f64::from));
        let mut bounds = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];
        for corner in 0..8 {
            let at = self.place([0, 1, 2].map(|axis| ends[corner >> axis & 1][axis]));
            for along in 0..3 {
                bounds[0][along] = bounds[0][along].min(at[along]);
                bounds[1][along] = bounds[1][along].max(at[along]);
            }
        }
        bounds
    }

    fn stands_as(&self, other: &Self, region: LocalVoxelRegion) -> bool {
        let far = region.max.to_array().map(f64::from);
        [[0.0; 3], far].into_iter().all(|cell| {
            let (one, two) = (self.place(cell), other.place(cell));
            (0..3).all(|along| (one[along] - two[along]).abs() < STILL)
        }) && (self.axes.iter().flatten())
            .zip(other.axes.iter().flatten())
            .all(|(one, two)| (one - two).abs() < STILL)
    }
}

/// A body as it stands in a place, for the worker to read.
#[derive(Debug, Clone)]
pub(super) struct Block {
    cells: Arc<VoxelChunk>,
    occupied: LocalVoxelRegion,
    stance: Stance,
}

/// A body as a place last saw it.
pub(super) struct Seen {
    revisions: VoxelBodyRevisions,
    /// The place's corner then, and where the body stood from it.
    corner: [f64; 3],
    stance: Stance,
    /// Whether the body was held in place by support cells.
    held: bool,
    /// Whether it was handed to the worker and not taken back since.
    read: bool,
}

impl Seen {
    pub(super) fn held(&self) -> bool {
        self.held
    }
}

/// Reconcile a single candidate body against `seen`, recording any change for
/// the worker in `changed`.
#[allow(clippy::too_many_arguments)]
fn reconcile_one(
    seen: &mut BTreeMap<VoxelBodyId, Seen>,
    changed: &mut BTreeMap<u64, Option<Block>>,
    size: [f64; 3],
    area: &Area,
    corner: [f64; 3],
    id: VoxelBodyId,
    still: Option<(bool, &VoxelBody)>,
    flowed: bool,
    floats: &impl Fn([[f64; 3]; 2]) -> bool,
) {
    let Some((held, body)) = still else {
        if let Some(last) = seen.remove(&id) {
            if last.read {
                changed.insert(id.0, None);
            }
        }
        return;
    };
    let Some(occupied) = body.occupied() else {
        if let Some(last) = seen.remove(&id) {
            if last.read {
                changed.insert(id.0, None);
            }
        }
        return;
    };
    let revisions = body.revisions();
    let last = seen.remove(&id);
    let known = (last.as_ref()).is_some_and(|last| {
        last.revisions == revisions && last.corner == corner && last.held == held
    });
    if known && (held || !flowed) {
        seen.extend(last.map(|last| (id, last)));
        return;
    }
    let stood = last.filter(|last| last.read);
    let mut stance = Stance::of(body, corner, area.fine());
    let bounds = stance.bounds(occupied);
    let inside = (0..3).all(|along| bounds[1][along] > 0.0 && bounds[0][along] < size[along]);
    let read = inside && (held || !floats(bounds));
    let as_it_was = stood.as_ref().filter(|last| {
        last.revisions.occupancy == revisions.occupancy
            && last.revisions.material == revisions.material
            && last.stance.stands_as(&stance, occupied)
    });
    match (read, as_it_was) {
        // Keeps where it was read, so that small moves add up.
        (true, Some(last)) => stance = last.stance,
        (true, None) => {
            let block = Block {
                cells: body.cells().clone(),
                occupied,
                stance,
            };
            changed.insert(id.0, Some(block));
        }
        (false, _) if stood.is_some() => {
            changed.insert(id.0, None);
        }
        (false, _) => {}
    }
    if inside {
        seen.insert(
            id,
            Seen {
                revisions,
                corner,
                stance,
                held,
                read,
            },
        );
    }
}

/// Initial full scan of all still bodies when a place is first looked over.
pub(super) fn look_all<'a>(
    seen: &mut BTreeMap<VoxelBodyId, Seen>,
    area: &Area,
    corner: [f64; 3],
    still: impl IntoIterator<Item = (VoxelBodyId, bool, &'a VoxelBody)>,
    flowed: bool,
    floats: impl Fn([[f64; 3]; 2]) -> bool,
) -> (BTreeMap<u64, Option<Block>>, usize) {
    let mut changed = BTreeMap::new();
    let size = area.cells().map(|cells| (cells * area.side) as f64);
    let mut visited = 0usize;
    for (id, held, body) in still {
        visited += 1;
        reconcile_one(
            seen,
            &mut changed,
            size,
            area,
            corner,
            id,
            Some((held, body)),
            flowed,
            &floats,
        );
    }
    (changed, visited)
}

/// Incremental reconciliation of only the body ids in `candidates`, leaving
/// untouched sleeping bodies unvisited.
pub(super) fn look_candidates<'a>(
    seen: &mut BTreeMap<VoxelBodyId, Seen>,
    area: &Area,
    corner: [f64; 3],
    candidates: impl IntoIterator<Item = VoxelBodyId>,
    mut lookup: impl FnMut(VoxelBodyId) -> Option<(bool, &'a VoxelBody)>,
    flowed: bool,
    floats: impl Fn([[f64; 3]; 2]) -> bool,
) -> (BTreeMap<u64, Option<Block>>, usize) {
    let mut changed = BTreeMap::new();
    let size = area.cells().map(|cells| (cells * area.side) as f64);
    let mut visited = 0usize;
    for id in candidates {
        visited += 1;
        let still = lookup(id);
        reconcile_one(
            seen,
            &mut changed,
            size,
            area,
            corner,
            id,
            still,
            flowed,
            &floats,
        );
    }
    (changed, visited)
}

#[cfg(test)]
pub(super) fn look(
    seen: &mut BTreeMap<VoxelBodyId, Seen>,
    area: &Area,
    corner: [f64; 3],
    still: &[(VoxelBodyId, bool, &VoxelBody)],
    flowed: bool,
    floats: impl Fn([[f64; 3]; 2]) -> bool,
) -> BTreeMap<u64, Option<Block>> {
    let present: std::collections::BTreeSet<VoxelBodyId> =
        still.iter().map(|&(id, _, _)| id).collect();
    let gone: Vec<VoxelBodyId> = seen
        .keys()
        .copied()
        .filter(|id| !present.contains(id))
        .collect();
    let mut changed = BTreeMap::new();
    let size = area.cells().map(|cells| (cells * area.side) as f64);
    for id in gone {
        reconcile_one(
            seen,
            &mut changed,
            size,
            area,
            corner,
            id,
            None,
            flowed,
            &floats,
        );
    }
    for &(id, held, body) in still {
        reconcile_one(
            seen,
            &mut changed,
            size,
            area,
            corner,
            id,
            Some((held, body)),
            flowed,
            &floats,
        );
    }
    changed
}

/// Points round the foot of a box, a voxel off and half a voxel up: where water
/// that comes to a body is first.
pub(super) fn beside([min, max]: [[f64; 3]; 2]) -> impl Iterator<Item = [f64; 3]> {
    let along = move |axis: usize| {
        let middle = (min[axis] + max[axis]) * 0.5;
        [min[axis] - 1.0, middle, max[axis] + 1.0]
    };
    let foot = min[1] + 0.5;
    (0..9)
        .filter(|at| *at != 4)
        .map(move |at| [along(0)[at % 3], foot, along(2)[at / 3]])
}

/// A line of fine voxels' middles through a body's cells.
struct Line {
    /// Where it begins and what a fine voxel along it is, in cells.
    from: [f64; 3],
    ahead: [f64; 3],
    /// In fine voxels.
    length: f64,
}

impl Line {
    /// Gives each cell of `region` it passes, with where it enters and leaves.
    fn walk(&self, region: LocalVoxelRegion, mut pass: impl FnMut([f64; 2], LocalVoxelCoord)) {
        let (low, high) = (region.min.to_array(), region.max.to_array());
        let (mut at, mut last) = (0.0_f64, self.length);
        for k in 0..3 {
            let [low, high] = [low[k], high[k]].map(|end| f64::from(end) - self.from[k]);
            if self.ahead[k].abs() < LEVEL {
                if low > 0.0 || high <= 0.0 {
                    return;
                }
            } else {
                let (one, other) = (low / self.ahead[k], high / self.ahead[k]);
                at = at.max(one.min(other));
                last = last.min(one.max(other));
            }
        }
        let mut cell = [0, 1, 2].map(|k| {
            let cell = (self.from[k] + self.ahead[k] * at).floor();
            cell.clamp(f64::from(low[k]), f64::from(high[k]) - 1.0)
        });
        while at < last {
            let leaves = |k: usize| {
                let side = cell[k] + f64::from(u8::from(self.ahead[k] > 0.0));
                (side - self.from[k]) / self.ahead[k]
            };
            let (axis, next) = (0..3)
                .filter(|&k| self.ahead[k].abs() >= LEVEL)
                .map(|k| (k, leaves(k)))
                .fold(
                    (0, last),
                    |first, next| {
                        if next.1 < first.1 {
                            next
                        } else {
                            first
                        }
                    },
                );
            if next > at {
                let [x, y, z] = cell.map(|along| along as u32);
                pass([at, next], LocalVoxelCoord::new(x, y, z));
                at = next;
            }
            cell[axis] += self.ahead[axis].signum();
            if !(f64::from(low[axis])..f64::from(high[axis])).contains(&cell[axis]) {
                return;
            }
        }
    }
}

/// Solid cells a line passes one after another, and the first one's kind.
struct Run {
    start: f64,
    end: f64,
    kind: u8,
}

/// The fine voxels along a line, the middle of voxel n at n + 1.
struct Row<'a> {
    kinds: &'a mut [u8],
    stride: usize,
    count: usize,
}

impl Row<'_> {
    /// Makes the voxels solid whose middles are in a cell.
    fn fill(&mut self, [start, end]: [f64; 2], kind: u8) {
        let mut middle = start.ceil().max(1.0);
        while middle < end && middle <= self.count as f64 {
            self.kinds[(middle as usize - 1) * self.stride] = kind;
            middle += 1.0;
        }
    }

    /// Makes the voxel a run is in solid if none is whose middle it passes.
    fn hold(&mut self, run: Run) {
        let first = (run.start - STILL).ceil().max(1.0) as usize;
        let last = (run.end + STILL).floor().min(self.count as f64) as usize;
        if (first..=last).any(|middle| self.kinds[(middle - 1) * self.stride] != AIR) {
            return;
        }
        let voxel = ((run.start + run.end) * 0.5 - 0.5).floor();
        if (0.0..self.count as f64).contains(&voxel) {
            self.kinds[voxel as usize * self.stride] = run.kind;
        }
    }
}

/// The fine voxels a body holds in a place, by kind.
#[derive(Debug, Clone)]
pub(super) struct Cast {
    min: [usize; 3],
    size: [usize; 3],
    kinds: Vec<u8>,
}

impl Cast {
    /// A fine voxel is solid if its middle is in a cell. Where cells lie between
    /// two middles, on a line along any axis, the voxel they are in is solid as
    /// well: air goes from middle to middle and so never through a cell, however
    /// a wall is turned and however thin it is.
    pub(super) fn of(
        block: &Block,
        size: [usize; 3],
        mut kind: impl FnMut(u16) -> u8,
    ) -> Option<Self> {
        let Block {
            cells,
            occupied,
            stance,
        } = block;
        let clip = |along: usize, to: f64| to.clamp(0.0, size[along] as f64) as usize;
        let [low, high] = stance.bounds(*occupied);
        let min = [0, 1, 2].map(|along| clip(along, low[along].floor()));
        let max = [0, 1, 2].map(|along| clip(along, high[along].ceil()));
        if (0..3).any(|along| min[along] >= max[along]) {
            return None;
        }
        let mut cast = Self {
            min,
            size: [0, 1, 2].map(|along| max[along] - min[along]),
            kinds: Vec::new(),
        };
        cast.kinds = vec![AIR; cast.size.iter().product()];
        let mut kind_of = |cell: LocalVoxelCoord| {
            let material = cells.get(cell).and_then(|value| value.material());
            material.map_or(AIR, |material| kind(material.raw()))
        };
        // Cells along each axis from a place: the axes stand square.
        let long: f64 = stance.axes[0].iter().map(|part| part * part).sum();
        let [wide, high, _] = cast.size;
        let strides = [1, wide, wide * high];
        for axis in 0..3 {
            let [one, other] = [(axis + 1) % 3, (axis + 2) % 3];
            let ahead = stance.axes.map(|to| to[axis] / long);
            for line in 0..cast.size[one] * cast.size[other] {
                let (a, b) = (line % cast.size[one], line / cast.size[one]);
                let base = a * strides[one] + b * strides[other];
                // From the middle before the line's first: voxel n's is at n + 1.
                let mut from = [0, 1, 2].map(|along| min[along] as f64 + 0.5);
                from[axis] -= 1.0;
                from[one] += a as f64;
                from[other] += b as f64;
                let line = Line {
                    from: (stance.axes).map(|to| {
                        let part = |along| (from[along] - stance.corner[along]) * to[along];
                        (0..3).map(part).sum::<f64>() / long
                    }),
                    ahead,
                    length: (cast.size[axis] + 1) as f64,
                };
                let mut row = Row {
                    kinds: &mut cast.kinds[base..],
                    stride: strides[axis],
                    count: cast.size[axis],
                };
                let mut run: Option<Run> = None;
                line.walk(*occupied, |[start, end], cell| {
                    let kind = kind_of(cell);
                    if kind == AIR {
                        return;
                    }
                    if axis == 0 {
                        row.fill([start, end], kind);
                    }
                    match &mut run {
                        Some(run) if run.end == start => run.end = end,
                        _ => {
                            let next = Run { start, end, kind };
                            run.replace(next).into_iter().for_each(|run| row.hold(run));
                        }
                    }
                });
                run.into_iter().for_each(|run| row.hold(run));
            }
        }
        Some(cast)
    }

    fn place_of(&self, index: usize) -> [usize; 3] {
        let [wide, high, _] = self.size;
        [
            self.min[0] + index % wide,
            self.min[1] + index / wide % high,
            self.min[2] + index / (wide * high),
        ]
    }

    pub(super) fn bounds(&self) -> [[usize; 3]; 2] {
        [
            self.min,
            [0, 1, 2].map(|along| self.min[along] + self.size[along]),
        ]
    }

    /// What it holds at a fine voxel inside its bounds.
    pub(super) fn kind(&self, at: [usize; 3]) -> u8 {
        let [x, y, z] = [0, 1, 2].map(|along| at[along] - self.min[along]);
        self.kinds[x + self.size[0] * (y + self.size[1] * z)]
    }

    /// The boxes in which a body that was `old` and is `new` may differ.
    pub(super) fn apart(old: Option<&Self>, new: Option<&Self>) -> Vec<[[usize; 3]; 2]> {
        if let (Some(old), Some(new)) = (old, new) {
            if old.bounds() == new.bounds() {
                let mut apart: Option<[[usize; 3]; 2]> = None;
                for index in (0..old.kinds.len()).filter(|&at| old.kinds[at] != new.kinds[at]) {
                    let at = old.place_of(index);
                    let [low, high] = apart.get_or_insert([at, at]);
                    for along in 0..3 {
                        low[along] = low[along].min(at[along]);
                        high[along] = high[along].max(at[along] + 1);
                    }
                }
                return apart.into_iter().collect();
            }
        }
        (old.into_iter().chain(new)).map(Self::bounds).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_space::{ChunkDims, WorldPos};
    use core_voxel::VoxelValue;
    use engine_spatial::VoxelBodyPose;

    const AREA: Area = Area {
        min: [0; 3],
        size: [32, 16, 24],
        subdivide: 1,
        coarsen: 1,
        side: 8,
        chunk: 16,
        voxel: 0.25,
    };

    fn crate_at(x: f64, y: f64, z: f64) -> VoxelBody {
        let dims = ChunkDims::cubic(4).unwrap();
        let cells = [VoxelValue::solid_raw(5); 64];
        let body = VoxelBody::new(dims, 0.25, &cells).unwrap();
        body.with_pose(VoxelBodyPose::at(WorldPos::new(x, y, z)))
    }

    #[test]
    fn a_body_is_read_where_it_stands_still_and_only_when_that_changes() {
        let mut seen = BTreeMap::new();
        let id = VoxelBodyId(1);
        let mut look = |corner: [f64; 3], bodies: &[(VoxelBodyId, bool, &VoxelBody)], wet| {
            let read = super::look(&mut seen, &AREA, corner, bodies, false, |_| wet);
            read.get(&1).map(Option::is_some)
        };
        let mut body = crate_at(2.0, 0.0, 2.0);
        assert_eq!(look([0.0; 3], &[(id, false, &body)], false), Some(true));
        assert_eq!(look([0.0; 3], &[(id, false, &body)], false), None);

        // The world's origin is put elsewhere, and all with it.
        body.set_pose(VoxelBodyPose::at(WorldPos::new(-998.1, 0.0, 2.0)));
        assert_eq!(
            look([-1000.1, 0.0, 0.0], &[(id, false, &body)], false),
            None
        );

        // It moves on, comes to rest elsewhere, and is set down outside.
        assert_eq!(look([-1000.1, 0.0, 0.0], &[], false), Some(false));
        assert_eq!(look([-1000.1, 0.0, 0.0], &[], false), None);
        let mut body = crate_at(3.0, 0.0, 2.0);
        assert_eq!(look([0.0; 3], &[(id, false, &body)], false), Some(true));
        body.set_pose(VoxelBodyPose::at(WorldPos::new(3.1, 0.0, 2.0)));
        assert_eq!(look([0.0; 3], &[(id, false, &body)], false), Some(true));
        body.set_pose(VoxelBodyPose::at(WorldPos::new(30.0, 0.0, 2.0)));
        assert_eq!(look([0.0; 3], &[(id, false, &body)], false), Some(false));
        assert_eq!(look([0.0; 3], &[(id, true, &body)], false), None);
    }

    #[test]
    fn water_that_comes_to_a_loose_body_finds_it_gone_and_one_held_in_place_there() {
        let (loose, held) = (crate_at(2.0, 0.0, 2.0), crate_at(5.0, 0.0, 2.0));
        let still = [
            (VoxelBodyId(1), false, &loose),
            (VoxelBodyId(2), true, &held),
        ];
        let mut seen = BTreeMap::new();
        let mut look = |wet, flowed| {
            let read = super::look(&mut seen, &AREA, [0.0; 3], &still, flowed, |_| wet);
            [1, 2].map(|id| read.get(&id).map(Option::is_some))
        };
        assert_eq!(look(false, false), [Some(true), Some(true)]);
        assert_eq!(look(true, true), [Some(false), None]);
        assert_eq!(look(true, true), [None, None]);
        assert_eq!(look(true, false), [None, None]);
        assert_eq!(look(false, true), [Some(true), None]);
    }
}
