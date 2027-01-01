//! Deciding an edit: which cells a batch of brushes removes and scorches, and
//! which pieces come loose.
//!
//! The whole batch is decided against the body as it was before it. The cells it
//! names come first, and become what it says. Every brush cuts then, each cell against the resistance its material had, so the
//! order of the brushes does not matter. The cells left within a brush's
//! scorch are repainted next, once each. Connectivity is resolved last, for the
//! whole batch at once.

use core_space::{LocalVoxelCoord, LocalVoxelRegion};
use core_voxel::{VoxelMaterialId, VoxelState, VoxelValue};
use std::collections::BTreeMap;

use crate::body::{CellMask, VoxelBody};
use crate::body_apart::{Apart, VoxelJolt, VoxelShatter};
use crate::body_edit::VoxelBodyPlan;
use crate::body_pieces::{fates, Fate, Found, PieceSearch};
use crate::VoxelBodyPose;

/// What a brush covers, about its centre.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VoxelBrushShape {
    /// Every cell whose centre is at most `radius` metres away.
    Sphere { radius: f64 },
    /// Every cell whose centre is in the box, its lower faces included and its
    /// upper ones not.
    Box {
        /// Metres from the centre to each face.
        half_extents: [f64; 3],
        /// Unit quaternion in x/y/z/w order.
        rotation: [f64; 4],
    },
}

/// One hit of a batch, in the body's frame ([`VoxelBrush::into_body`] brings
/// one there from the world).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoxelBrush {
    /// In metres.
    pub center: [f64; 3],
    pub shape: VoxelBrushShape,
    /// The strongest resistance it removes. `None` removes nothing: the brush
    /// only scorches.
    pub power: Option<f32>,
    /// How far beyond its shape it scorches the cells it leaves, in metres. A
    /// brush without one, or a negative one, scorches nothing; at zero it
    /// scorches what it covers and could not remove.
    pub scorch: Option<f64>,
}

impl VoxelBrush {
    /// This brush, placed in the world, in the frame of a body standing at
    /// `pose`.
    pub fn into_body(self, pose: VoxelBodyPose) -> Self {
        let [x, y, z] = self.center;
        let shape = match self.shape {
            VoxelBrushShape::Box {
                half_extents,
                rotation,
            } => {
                let [x, y, z, w] = pose.rotation;
                VoxelBrushShape::Box {
                    half_extents,
                    rotation: multiply([-x, -y, -z, w], rotation),
                }
            }
            sphere => sphere,
        };
        Self {
            center: pose.to_local(core_space::WorldPos::new(x, y, z)),
            shape,
            ..self
        }
    }
}

fn multiply(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

/// What scorching a material looks like.
///
/// A cell keeps its quarter turns. One that keeps its slot and takes another
/// variant only looks different: whatever the product keys by slot, its
/// resistance and density included, stays. Naming another slot changes the
/// material itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoxelScorch {
    pub slot: u16,
    /// The variant it applies to. A rule for variant 0 also applies to every
    /// variant of the slot without a rule of its own, as a face binding does,
    /// except the ones that scorching gives: scorching twice changes nothing
    /// unless a rule says what comes next.
    pub variant: u16,
    pub to_slot: u16,
    pub to_variant: u16,
}

/// What becomes of the pieces a batch leaves unconnected.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum VoxelPieces {
    /// They stay in the body, wherever they are. A later batch that splits
    /// finds them.
    #[default]
    Keep,
    /// Six-connected pieces come apart. Each that holds a support cell stays in
    /// the body; without support, the largest piece is the body, and the one
    /// with the first cell of equal ones. The others leave: as bodies, or as
    /// rubble where they have fewer than `rubble_below` cells. The body itself
    /// becomes rubble when it is that small and nothing supports it.
    Split { rubble_below: u32 },
}

/// One edit: every hit that lands on a body at once, and the product's rules
/// for them.
#[derive(Debug, Clone, Copy, Default)]
pub struct VoxelBodyBatch<'a> {
    /// Solid cells and what each becomes, nothing or another value, whatever
    /// it resists and whether or not it is protected. No brush changes them
    /// after that.
    pub cells: &'a [(LocalVoxelCoord, VoxelValue)],
    pub brushes: &'a [VoxelBrush],
    /// How hard each material slot is to remove. A slot not listed has none
    /// and gives way to any brush that cuts.
    pub resistances: &'a [(u16, f32)],
    /// A material without a rule does not scorch.
    pub scorches: &'a [VoxelScorch],
    /// The brittle materials. What a brush leaves of one within its reach comes
    /// apart in shards, which are pieces like others, whether or not it cuts.
    /// The cracks are the body's own: its pieces do not crack anew.
    pub shatters: &'a [VoxelShatter],
    /// What the glue of a body of [`crate::GluedParts`] has to stand.
    pub jolts: &'a [VoxelJolt],
    pub pieces: VoxelPieces,
}

/// A brush in cell units, ready to test cell centres.
pub(crate) struct Stamp {
    center: [f64; 3],
    shape: VoxelBrushShape,
}

impl Stamp {
    fn new(brush: &VoxelBrush, cell_size: f64) -> Self {
        Self {
            center: brush.center.map(|at| at / cell_size),
            shape: match brush.shape {
                VoxelBrushShape::Sphere { radius } => VoxelBrushShape::Sphere {
                    radius: radius / cell_size,
                },
                VoxelBrushShape::Box {
                    half_extents,
                    rotation,
                } => VoxelBrushShape::Box {
                    half_extents: half_extents.map(|at| at / cell_size),
                    rotation,
                },
            },
        }
    }

    /// Visit the solid cells whose centres are in the shape grown by `grow`
    /// cells on every side, X-fastest.
    pub fn cells(&self, solid: &CellMask, grow: f64, mut visit: impl FnMut(LocalVoxelCoord)) {
        let (reach, turn) = match self.shape {
            VoxelBrushShape::Sphere { radius } => ([radius + grow; 3], None),
            VoxelBrushShape::Box {
                half_extents,
                rotation: [x, y, z, w],
            } => {
                let half = half_extents.map(|at| at + grow);
                let turned = [x, y, z] != [0.0; 3];
                let reach = if turned {
                    // The box's edges, each turned and laid along the axes.
                    let mut reach = [0.0; 3];
                    for (axis, half) in half.into_iter().enumerate() {
                        let mut edge = [0.0; 3];
                        edge[axis] = half;
                        for (reach, edge) in reach
                            .iter_mut()
                            .zip(crate::body::rotate([x, y, z, w], edge))
                        {
                            *reach += edge.abs();
                        }
                    }
                    reach
                } else {
                    half
                };
                (reach, turned.then_some([-x, -y, -z, w]))
            }
        };
        let holds = |offset: [f64; 3]| match self.shape {
            VoxelBrushShape::Sphere { radius } => {
                let radius = radius + grow;
                offset.iter().map(|at| at * at).sum::<f64>() <= radius * radius
            }
            VoxelBrushShape::Box { half_extents, .. } => {
                let offset = turn.map_or(offset, |turn| crate::body::rotate(turn, offset));
                (0..3).all(|axis| {
                    let half = half_extents[axis] + grow;
                    (-half..half).contains(&offset[axis])
                })
            }
        };
        if reach.iter().any(|&at| at < 0.0) {
            return;
        }
        let dims = solid.dims().to_array();
        let from: [u32; 3] =
            std::array::from_fn(|axis| (self.center[axis] - reach[axis]).floor().max(0.0) as u32);
        let to: [u32; 3] = std::array::from_fn(|axis| {
            (self.center[axis] + reach[axis])
                .ceil()
                .max(0.0)
                .min(f64::from(dims[axis])) as u32
        });
        for z in from[2]..to[2] {
            for y in from[1]..to[1] {
                let row = solid.row(y, z);
                for x in from[0]..to[0] {
                    if row[(x / 64) as usize] >> (x % 64) & 1 == 0 {
                        continue;
                    }
                    let offset = [
                        f64::from(x) + 0.5 - self.center[0],
                        f64::from(y) + 0.5 - self.center[1],
                        f64::from(z) + 0.5 - self.center[2],
                    ];
                    if holds(offset) {
                        visit(LocalVoxelCoord::new(x, y, z));
                    }
                }
            }
        }
    }
}

/// The working space of deciding an edit, kept between edits.
#[derive(Debug, Clone, Default)]
pub(crate) struct CutScratch {
    /// Cells already taken by this batch; empty between batches.
    taken: Vec<u64>,
    search: PieceSearch,
}

impl CutScratch {
    /// What `batch` does to `body`, and how many pieces the body is in after
    /// it, if that is known.
    pub(crate) fn decide(
        &mut self,
        body: &VoxelBody,
        batch: &VoxelBodyBatch<'_>,
    ) -> (VoxelBodyPlan, Option<u32>) {
        let mut plan = VoxelBodyPlan::default();
        let stamps: Vec<_> = batch
            .brushes
            .iter()
            .map(|brush| Stamp::new(brush, body.cell_size()))
            .collect();
        let resistances: BTreeMap<u16, f32> = batch.resistances.iter().copied().collect();
        let solid = body.solid();
        if self.taken.len() < solid.words().len() {
            self.taken.resize(solid.words().len(), 0);
        }

        // What each cut takes, and the box about it.
        let mut holes: Vec<LocalVoxelRegion> = Vec::new();
        let mut painted = Vec::new();
        let mut hole: Option<LocalVoxelRegion> = None;
        for (&(cell, value), cut) in batch.cells.iter().zip(0..) {
            if !solid.contains(cell) {
                continue;
            }
            let (word, bit) = solid.at(cell);
            if self.taken[word] & bit != 0 {
                continue;
            }
            self.taken[word] |= bit;
            if value.is_solid() {
                painted.push(cell);
                if value != body.value(cell) {
                    plan.repainted.push((cell, value));
                }
            } else {
                plan.destroyed.push(cell);
                plan.cuts.push(cut);
                hole = Some(hole.map_or(LocalVoxelRegion::of(cell), |hole| hole.including(cell)));
            }
        }
        holes.extend(hole);
        for ((brush, stamp), cut) in batch
            .brushes
            .iter()
            .zip(&stamps)
            .zip(batch.cells.len() as u32..)
        {
            let Some(power) = brush.power else { continue };
            let mut known: Option<(u16, bool)> = None;
            let mut hole: Option<LocalVoxelRegion> = None;
            stamp.cells(solid, 0.0, |cell| {
                let slot = body.value(cell).material().map_or(0, VoxelMaterialId::raw);
                let gives = match known {
                    Some((last, gives)) if last == slot => gives,
                    _ => resistances.get(&slot).copied().unwrap_or(0.0) <= power,
                };
                known = Some((slot, gives));
                let (word, bit) = solid.at(cell);
                if gives && self.taken[word] & bit == 0 && !body.protected().contains(cell) {
                    self.taken[word] |= bit;
                    plan.destroyed.push(cell);
                    plan.cuts.push(cut);
                    hole =
                        Some(hole.map_or(LocalVoxelRegion::of(cell), |hole| hole.including(cell)));
                }
            });
            holes.extend(hole);
        }

        for (brush, stamp) in batch.brushes.iter().zip(&stamps) {
            let Some(scorch) = brush.scorch.filter(|&scorch| scorch >= 0.0) else {
                continue;
            };
            stamp.cells(solid, scorch / body.cell_size(), |cell| {
                let (word, bit) = solid.at(cell);
                if self.taken[word] & bit != 0 {
                    return;
                }
                if let Some(value) = scorched(batch.scorches, body.value(cell)) {
                    self.taken[word] |= bit;
                    painted.push(cell);
                    plan.repainted.push((cell, value));
                }
            });
        }
        // Paint takes nothing from connectivity.
        for cell in painted {
            let (word, bit) = solid.at(cell);
            self.taken[word] &= !bit;
        }

        let pieces = match batch.pieces {
            VoxelPieces::Keep if plan.destroyed.is_empty() => body.pieces,
            VoxelPieces::Keep => None,
            VoxelPieces::Split { rubble_below } => {
                match Apart::of(body, batch, &stamps, &self.taken) {
                    Some(apart) => come_apart(&apart.pieces(&self.taken), rubble_below, &mut plan),
                    None => (self.search).split(body, &self.taken, holes, rubble_below, &mut plan),
                }
            }
        };
        for &cell in &plan.destroyed {
            self.taken[solid.at(cell).0] = 0;
        }
        (plan, pieces)
    }
}

/// Add to `plan` what leaves of a body that comes apart in `pieces`. Returns how
/// many it is in after that, if that is known: some that stay may touch.
fn come_apart(
    pieces: &[(Found, Vec<LocalVoxelCoord>)],
    rubble_below: u32,
    plan: &mut VoxelBodyPlan,
) -> Option<u32> {
    let found: Vec<_> = pieces.iter().map(|(found, _)| *found).collect();
    let unsupported = !found.iter().any(|piece| piece.supported);
    let mut stay = 0;
    for (fate, (_, cells)) in fates(&found, unsupported, rubble_below).iter().zip(pieces) {
        match fate {
            Fate::Stays => stay += 1,
            Fate::Child => plan.children.push(cells.clone()),
            Fate::Rubble => plan.rubble.push(cells.clone()),
        }
    }
    (stay < 2).then_some(stay)
}

/// The value `value` scorches to, if a rule changes it.
fn scorched(rules: &[VoxelScorch], value: VoxelValue) -> Option<VoxelValue> {
    let slot = value.material()?.raw();
    let state = value.state();
    let rule = |variant| {
        rules
            .iter()
            .find(|rule| rule.slot == slot && rule.variant == variant)
    };
    // A look that scorching gave stays as it is, unless a rule of its own takes
    // it further.
    let given = |rule: &VoxelScorch| rule.to_slot == slot && rule.to_variant == state.variant();
    let rule = rule(state.variant()).or_else(|| rule(0).filter(|_| !rules.iter().any(given)))?;
    let raw = u32::from(rule.to_variant) << 2 | u32::from(state.quarter_turns());
    let cut = state.shape();
    let state = VoxelState::from_raw(u16::try_from(raw).ok()?)?.with_shape(cut);
    let after = VoxelValue::solid(VoxelMaterialId::new(rule.to_slot)).with_state(state);
    (after != value).then_some(after)
}
