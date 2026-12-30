//! What stands in a place besides the session's voxels, whose a voxel is that
//! gives way, and what a blast needs to know of a place and gives it back
//! ([`crate::blast`]).

use std::{collections::BTreeMap, sync::Arc};

use csharp_engine_abi::{NativeBlastBreak, NativeBlastBreakKind, NativeVec3, NativeVoxelAddress};
use flow_smoke::{Blow, Puff};
use rayon::prelude::*;
use voxel_pockets::{Label, Pockets, AIR};

use super::{
    air::PlaceAir,
    bodies::Cast,
    space::{Solid, Stamp},
    worker::Reading,
    RuntimeVoxelPlaceBridge,
};

/// The solids and voxel bodies of a place by their ids. A solid holds a fine
/// voxel before a body does, and a later one before an earlier.
#[derive(Debug, Clone, Default)]
pub(super) struct Stands {
    pub(super) solids: BTreeMap<u64, Solid>,
    pub(super) bodies: BTreeMap<u64, Arc<Cast>>,
}

/// Whom a solid fine voxel is of.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Whose {
    /// The session's voxel at an address.
    Ground([i64; 3]),
    Solid(u64),
    Body(u64),
}

/// A solid as a thing that is pushed on, in metres, and in fine voxels where
/// it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Panel {
    pub(crate) slot: u16,
    pub(crate) middle: [f64; 3],
    /// Which way its broad side looks, how much that is and how thick it is.
    pub(crate) normal: [f64; 3],
    pub(crate) area: f64,
    pub(crate) thick: f64,
}

/// Something that gave way: its middle and its side in fine voxels, no side for
/// a solid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Break {
    pub(crate) whose: Whose,
    pub(crate) slot: u16,
    pub(crate) at: [f64; 3],
    pub(crate) size: f64,
    pub(crate) speed: [f32; 3],
}

impl Break {
    /// As calls tell of it, where the place's corner is, of fine voxels so many
    /// metres wide.
    pub(crate) fn told(&self, corner: [f64; 3], fine: f64) -> NativeBlastBreak {
        let (kind, id, [x, y, z]) = match self.whose {
            Whose::Ground(address) => (NativeBlastBreakKind::Voxel, 0, address),
            Whose::Solid(id) => (NativeBlastBreakKind::Solid, id, [0; 3]),
            Whose::Body(id) => (NativeBlastBreakKind::Body, id, [0; 3]),
        };
        let at = [0, 1, 2].map(|axis| (corner[axis] + self.at[axis] * fine) as f32);
        let vector = |[x, y, z]: [f32; 3]| NativeVec3 { x, y, z };
        NativeBlastBreak {
            kind,
            material_slot: u32::from(self.slot),
            address: NativeVoxelAddress { x, y, z },
            id,
            position: vector(at),
            size: (self.size * fine) as f32,
            velocity: vector(self.speed),
        }
    }
}

/// What a blast did to the air and the water of a place.
#[derive(Debug, Default)]
pub(crate) struct Blown {
    pub(crate) puffs: Vec<Puff>,
    pub(crate) blows: Vec<Blow>,
    pub(crate) shoves: Vec<([usize; 3], [f32; 3])>,
}

impl PlaceAir {
    /// Whether the same things stand in it, whatever flows there.
    pub(crate) fn stands_as(&self, other: &Self) -> bool {
        match (&self.reading, &other.reading) {
            (Some(one), Some(two)) => {
                Arc::ptr_eq(&one.pockets, &two.pockets) && Arc::ptr_eq(&one.stands, &two.stands)
            }
            (None, None) => true,
            _ => false,
        }
    }

    /// Whether the same water is in it.
    pub(crate) fn floods_as(&self, other: &Self) -> bool {
        let water = |place: &Self| {
            let water = place.water.as_ref()?.of.as_ref()?;
            Some(Arc::as_ptr(water))
        };
        water(self) == water(other)
    }

    /// Whether there was ever water in it.
    pub(crate) fn floods(&self) -> bool {
        (self.water.as_ref()).is_some_and(|water| water.of.is_some())
    }

    /// The fine voxels that stand under water.
    pub(crate) fn under_water(&self) -> Vec<[usize; 3]> {
        let water = self.water.as_ref();
        let Some((pockets, water)) =
            water.and_then(|moment| Some((&moment.reading.pockets, moment.of.as_ref()?)))
        else {
            return Vec::new();
        };
        let (side, fine) = (pockets.side(), self.area.fine() as f32);
        let under = water.readings.wet().par_iter().flat_map_iter(|wet| {
            let corner = pockets.cell_place(wet.node.cell).map(|along| along * side);
            let own = Label::Pocket(wet.node.index);
            let under = wet.surface.map(|surface| {
                let labels = pockets.labels(wet.node.cell).enumerate();
                let own = labels.filter(move |(_, label)| *label == own);
                own.filter_map(move |(voxel, _)| {
                    let past = [voxel % side, voxel / side % side, voxel / (side * side)];
                    let [x, _, z] = past.map(|along| (along as f32 + 0.5) / side as f32);
                    let at = [0, 1, 2].map(|axis| corner[axis] + past[axis]);
                    ((at[1] as f32 + 0.5) * fine < surface.at(x, z).0).then_some(at)
                })
            });
            under.into_iter().flatten()
        });
        under.collect()
    }

    /// None until it has been read.
    pub(crate) fn pockets(&self) -> Option<&Arc<Pockets>> {
        self.reading.as_ref().map(|reading| &reading.pockets)
    }

    /// The material slots of its solid voxels, that of kind 1 first.
    pub(crate) fn slots(&self) -> &[u16] {
        (self.reading.as_ref()).map_or(&[], |reading| &reading.materials)
    }

    /// Metres along a fine voxel's side.
    pub(crate) fn fine(&self) -> f64 {
        self.area.fine()
    }

    /// Metres along a session voxel's side.
    pub(crate) fn voxel_edge(&self) -> f64 {
        self.area.voxel
    }

    /// Session voxels pooled along each side of a fine voxel.
    pub(crate) fn coarsen(&self) -> usize {
        self.area.coarsen
    }

    /// Its fine voxels along x, y and z.
    pub(crate) fn size(&self) -> [usize; 3] {
        self.area.cells().map(|cells| cells * self.area.side)
    }

    /// Fine voxels along the side of one of the session's, and of a cell's.
    pub(crate) fn subdivide(&self) -> usize {
        self.area.subdivide
    }

    pub(crate) fn side(&self) -> usize {
        self.area.side
    }

    /// The session's voxel in the place's corner.
    pub(crate) fn min(&self) -> [i64; 3] {
        self.area.min
    }

    pub(crate) fn panel(&self, id: u64) -> Option<Panel> {
        self.reading.as_ref()?.panel(id)
    }

    pub(crate) fn panels(&self) -> impl Iterator<Item = u64> + '_ {
        let stands = self.reading.iter().map(|reading| &reading.stands);
        stands.flat_map(|stands| stands.solids.keys().copied())
    }

    /// The fine voxels that a solid holds with no later one over it.
    pub(crate) fn held_by(&self, id: u64) -> Vec<[usize; 3]> {
        (self.reading.as_ref()).map_or_else(Vec::new, |reading| reading.held_by(id))
    }

    /// What goes as a fine voxel of a material gives way: all of the session's
    /// solid voxels inside it (when coarsened), or the solid/body itself.
    pub(crate) fn breaks_of(&self, voxel: [usize; 3], slot: u16, speed: [f32; 3]) -> Vec<Break> {
        self.reading
            .as_ref()
            .map_or_else(Vec::new, |reading| reading.breaks_of(voxel, slot, speed))
    }
}

impl Reading {
    pub(super) fn panel(&self, id: u64) -> Option<Panel> {
        let solid = self.stands.solids.get(&id)?;
        let sizes = solid.half.map(|half| 2.0 * half * self.area.fine());
        let thin = (0..3).min_by(|a, b| sizes[*a].total_cmp(&sizes[*b]))?;
        Some(Panel {
            slot: solid.material,
            middle: solid.centre,
            normal: solid.axes[thin],
            area: sizes[(thin + 1) % 3] * sizes[(thin + 2) % 3],
            thick: sizes[thin],
        })
    }

    pub(super) fn held_by(&self, id: u64) -> Vec<[usize; 3]> {
        let size = self.area.fine_size();
        let from = self.stands.solids.range(id..);
        let mut stamps = from.map(|(_, solid)| Stamp::of(*solid, size, AIR));
        let Some(own) = stamps.next() else {
            return Vec::new();
        };
        let over: Vec<Stamp> = stamps.collect();
        let [low, high] = own.bounds;
        let rows = (low[2]..high[2]).flat_map(|z| (low[1]..high[1]).map(move |y| [y, z]));
        rows.flat_map(|[y, z]| (low[0]..high[0]).map(move |x| [x, y, z]))
            .filter(|at| own.holds(*at) && !over.iter().any(|stamp| stamp.holds(*at)))
            .collect()
    }

    /// Whom a fine voxel is of, being solid.
    fn whose(&self, voxel: [usize; 3]) -> Whose {
        let stands = &self.stands;
        let size = [0, 1, 2].map(|axis| voxel[axis] + 1);
        let holds = |solid: &Solid| Stamp::of(*solid, size, AIR).holds(voxel);
        if let Some((id, _)) = stands.solids.iter().rev().find(|(_, solid)| holds(solid)) {
            return Whose::Solid(*id);
        }
        let holds = |cast: &Cast| {
            let [low, high] = cast.bounds();
            (0..3).all(|axis| (low[axis]..high[axis]).contains(&voxel[axis]))
                && cast.kind(voxel) != AIR
        };
        if let Some((id, _)) = stands.bodies.iter().rev().find(|(_, cast)| holds(cast)) {
            return Whose::Body(*id);
        }
        let at = voxel.map(|along| (along * self.area.coarsen / self.area.subdivide) as i64);
        Whose::Ground([0, 1, 2].map(|axis| self.area.min[axis] + at[axis]))
    }

    /// What goes as a fine voxel of a material gives way: every solid (non-open)
    /// session voxel inside its `coarsen³` block when coarsened, or the single
    /// session voxel / solid / body otherwise.
    pub(super) fn breaks_of(&self, voxel: [usize; 3], slot: u16, speed: [f32; 3]) -> Vec<Break> {
        let whose = self.whose(voxel);
        let middle = voxel.map(|along| along as f64 + 0.5);
        if let Whose::Ground(low) = whose {
            let k = self.area.coarsen;
            if k > 1 {
                if let Some(chunks) = &self.chunks {
                    let edge = self.area.chunk;
                    let corner = low.map(|along| along.div_euclid(edge) * edge);
                    if let Some(chunk) = chunks.get(&corner) {
                        let [lx0, ly0, lz0] =
                            [0, 1, 2].map(|axis| (low[axis] - corner[axis]) as usize);
                        let inv_k = 1.0 / k as f64;
                        let mut out = Vec::new();
                        for dz in 0..k {
                            let rz = (lz0 + dz) as u32;
                            for dy in 0..k {
                                let ry = (ly0 + dy) as u32;
                                let row = chunk.row(ry, rz);
                                for dx in 0..k {
                                    let Some(raw) =
                                        row.at(lx0 + dx).material().map(|mat| mat.raw())
                                    else {
                                        continue;
                                    };
                                    if self.open_slots.contains(&raw) {
                                        continue;
                                    }
                                    let d = [dx, dy, dz];
                                    out.push(Break {
                                        whose: Whose::Ground(
                                            [0, 1, 2].map(|axis| low[axis] + d[axis] as i64),
                                        ),
                                        slot: raw,
                                        at: [0, 1, 2].map(|axis| {
                                            voxel[axis] as f64 + (d[axis] as f64 + 0.5) * inv_k
                                        }),
                                        size: inv_k,
                                        speed,
                                    });
                                }
                            }
                        }
                        return out;
                    }
                }
            }
        }
        let (at, size) = match whose {
            Whose::Ground(_) => {
                let size = self.area.subdivide;
                let corner = voxel.map(|along| along / size * size);
                let size = size as f64;
                (corner.map(|along| along as f64 + 0.5 * size), size)
            }
            Whose::Solid(id) => (self.panel(id).map_or(middle, |panel| panel.middle), 0.0),
            Whose::Body(_) => (middle, 1.0),
        };
        vec![Break {
            whose,
            slot,
            at,
            size,
            speed,
        }]
    }

    /// The same of a solid that goes as one.
    pub(super) fn burst(&self, id: u64, speed: [f32; 3]) -> Option<Break> {
        let panel = self.panel(id)?;
        Some(Break {
            whose: Whose::Solid(id),
            slot: panel.slot,
            at: panel.middle,
            size: 0.0,
            speed,
        })
    }
}

impl RuntimeVoxelPlaceBridge {
    /// Gives a place, if it still lives, what a blast did there: wind for the
    /// smoke if there is any, and a push for the water.
    pub(crate) fn blow(&mut self, place: u64, blown: Blown) {
        let Some(place) = self.places.get_mut(&place) else {
            return;
        };
        place.smokes |= !blown.puffs.is_empty();
        if place.smokes && !(blown.puffs.is_empty() && blown.blows.is_empty()) {
            place.smoke.change(|changes| {
                changes.of.puff(blown.puffs.into_iter());
                changes.of.blow(blown.blows);
            });
        }
        if place.kept.is_some() && !blown.shoves.is_empty() {
            let shove = super::water::Put::Shove(blown.shoves);
            place.water.change(|changes| changes.of.puts.push(shove));
        }
    }

    /// Has a place read again as soon as anything of it changes: a blast goes
    /// on in it.
    pub(crate) fn hurry(&mut self, place: u64) {
        if let Some(place) = self.places.get_mut(&place) {
            place.hurries = true;
        }
    }
}
