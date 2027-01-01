//! Voxel bodies drawn as volumes: a body's cells and edits as retained render
//! operations.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use core_space::{ChunkDims, Direction6, LocalVoxelCoord, LocalVoxelRegion};
use core_voxel::VoxelValue;
use engine_spatial::{VoxelBody, VoxelBodyEdit, VoxelBodyId};
use render_model::{
    RenderDiff, RenderHandle, VolumeBox, VolumeCells, VolumeEdit, VolumePaletteEntry, VolumePatch,
    VoxelVolume, VoxelVolumeInstanceDescriptor, MAX_VOLUME_CELLS, VOLUME_TILE_CELLS,
};
use svc_mesh::{relief_cells, state_direction, Reliefs, SurfaceMeshOptions, RELIEF_REACH};
use svc_volume::VoxelChunk;

use crate::{
    voxel_body_drawing::{transform, Place},
    voxel_material_id, RenderHandleNamespace, StableHandleRegistry, VoxelBodyLook,
};

/// What a body's cells are called in the volume drawn from it.
///
/// Values that look alike share an entry, so a body with many states still
/// fits its cells in bytes where they show few looks. An entry keeps its
/// meaning for as long as the volume lives.
#[derive(Debug, Clone, Default)]
struct Looks {
    /// The volume's entry for each entry of the body's own palette.
    of: Vec<u16>,
    /// The same by value, for cells in halves.
    of_value: HashMap<VoxelValue, u16>,
    entries: Vec<VolumePaletteEntry>,
    entry_of: HashMap<VolumePaletteEntry, u16>,
    /// The volume's materials.
    materials: Vec<String>,
}

impl Looks {
    /// Follow the body's palette. It only grows, so what was known stays.
    fn follow(&mut self, body: &VoxelBody, shown: &VoxelBodyLook) {
        self.begin();
        for &value in &body.palette().values()[self.of.len()..] {
            let entry = self.look(value, shown);
            self.of.push(entry);
        }
    }

    fn begin(&mut self) {
        if self.entries.is_empty() {
            self.entries.push(VolumePaletteEntry::default());
        }
    }

    /// The entries of a region's cells in halves.
    fn halves(&mut self, values: &[VoxelValue], shown: &VoxelBodyLook) -> Vec<u16> {
        self.begin();
        let mut entries = Vec::with_capacity(values.len());
        for run in values.chunk_by(|one, other| one == other) {
            let entry = self.value_entry(run[0], shown);
            entries.resize(entries.len() + run.len(), entry);
        }
        entries
    }

    fn value_entry(&mut self, value: VoxelValue, shown: &VoxelBodyLook) -> u16 {
        self.begin();
        match self.of_value.get(&value) {
            Some(entry) => *entry,
            None => {
                let entry = self.look(value, shown);
                self.of_value.insert(value, entry);
                entry
            }
        }
    }

    fn look(&mut self, value: VoxelValue, shown: &VoxelBodyLook) -> u16 {
        let Some(material) = value.material() else {
            return 0;
        };
        // A volume draws whole cubes.
        let state = value.state().plain();
        let faces = Direction6::ALL.map(|face| {
            let (slot, authored) = (material.raw(), state_direction(face, state.raw()));
            // A slot the look has no material for draws in its fallback hue.
            let id = (shown.material(slot, state.raw(), authored))
                .map_or_else(|| voxel_material_id(slot), str::to_owned);
            let known = self.materials.iter().position(|known| *known == id);
            known.unwrap_or_else(|| {
                self.materials.push(id);
                self.materials.len() - 1
            }) as u16
        });
        let look = VolumePaletteEntry {
            faces,
            turns: state.quarter_turns(),
            see_through: Some(material.raw()).filter(|slot| shown.see_through.contains(slot)),
        };
        // A body would need 65,535 looks at once to run out.
        let next = self.entries.len().min(usize::from(u16::MAX)) as u16;
        *self.entry_of.entry(look).or_insert_with(|| {
            self.entries.push(look);
            next
        })
    }

    fn entry(&self, body: &VoxelBody, cell: [u32; 3]) -> u16 {
        let [x, y, z] = cell;
        let value = body.value(LocalVoxelCoord::new(x, y, z));
        body.palette()
            .entry(value)
            .map_or(0, |entry| self.of[entry as usize])
    }
}

#[derive(Debug, Clone)]
struct Drawn {
    volume: String,
    look: Arc<VoxelBodyLook>,
    looks: Looks,
    /// It has its relief: its cells are halves of the body's.
    carved: bool,
    /// Bumped whenever cells change or relief resets, invalidating older async
    /// partial re-carve jobs.
    carve_gen: u64,
    /// Brick-aligned whole-cell boxes awaiting async relief carving.
    pending_carve: Vec<VolumeBox>,
}

/// A body's cells in halves with their relief, as its volume holds them.
#[derive(Debug, Clone)]
pub(crate) struct Carved {
    looks: Looks,
    cells: VolumeCells,
}

/// The most cells of a body that is carved, a volume of eight times as many.
const MOST_CARVED: u64 = 1 << 21;

/// The most cells that an edit carves within the update. Larger edits apply
/// raw doubled cells immediately and schedule async re-carving of only the
/// dirty boxes, preserving untouched relief.
const CARVED_AT_ONCE: u32 = 24 * 24 * 24;

/// Whole-cell slab edge used when carving large volumes so peak scratch stays
/// around ~4 MiB instead of scaling with the full volume (215+ MiB at 128³).
const CARVE_SLAB: u32 = 32;

/// Whether a volume has room for the body's cells in halves.
pub(crate) fn may_be_carved(body: &VoxelBody) -> bool {
    let dims = body.dims();
    let edges = dims.to_array();
    edges.iter().all(|edge| 2 * edge <= MAX_VOLUME_CELLS) && dims.volume() <= MOST_CARVED
}

fn relief_options(look: &VoxelBodyLook) -> SurfaceMeshOptions {
    SurfaceMeshOptions {
        non_occluding: look.see_through.clone(),
        ..SurfaceMeshOptions::default()
    }
}

fn slab_has_solid(cells: &VoxelChunk, box_: VolumeBox) -> bool {
    let dims = cells.dims().to_array();
    let reach = RELIEF_REACH as u32;
    let min = box_.min.map(|at| at.saturating_sub(reach));
    let max: [u32; 3] = std::array::from_fn(|axis| (box_.max[axis] + reach).min(dims[axis]));
    let xs = min[0] as usize..max[0] as usize;
    for z in min[2]..max[2] {
        for y in min[1]..max[1] {
            if cells
                .row(y, z)
                .columns(xs.clone())
                .iter()
                .any(|value| value.is_solid())
            {
                return true;
            }
        }
    }
    false
}

fn slabs_of(region: VolumeBox) -> Vec<VolumeBox> {
    let mut slabs = Vec::new();
    let mut z = region.min[2];
    while z < region.max[2] {
        let z_end = (z + CARVE_SLAB).min(region.max[2]);
        let mut y = region.min[1];
        while y < region.max[1] {
            let y_end = (y + CARVE_SLAB).min(region.max[1]);
            let mut x = region.min[0];
            while x < region.max[0] {
                let x_end = (x + CARVE_SLAB).min(region.max[0]);
                slabs.push(VolumeBox {
                    min: [x, y, z],
                    max: [x_end, y_end, z_end],
                });
                x = x_end;
            }
            y = y_end;
        }
        z = z_end;
    }
    slabs
}

fn box_cells_u64(b: VolumeBox) -> u64 {
    let [x, y, z] = b.size();
    u64::from(x) * u64::from(y) * u64::from(z)
}

fn intersection_cells_u64(a: VolumeBox, b: VolumeBox) -> u64 {
    let mut vol = 1u64;
    for axis in 0..3 {
        let lo = a.min[axis].max(b.min[axis]);
        let hi = a.max[axis].min(b.max[axis]);
        if lo >= hi {
            return 0;
        }
        vol *= u64::from(hi - lo);
    }
    vol
}

/// Coalesces two boxes only when their bounding-box union equals their exact
/// set union (adding zero untouched cells), preventing corner- or edge-touching
/// disjoint hits from expanding into untouched relief.
fn merge_boxes(mut boxes: Vec<VolumeBox>) -> Vec<VolumeBox> {
    let touches = |a: VolumeBox, b: VolumeBox| {
        (0..3).all(|axis| a.min[axis] <= b.max[axis] && b.min[axis] <= a.max[axis])
    };
    loop {
        let mut changed = false;
        let mut i = 0;
        while i < boxes.len() {
            let mut j = i + 1;
            while j < boxes.len() {
                let (a, b) = (boxes[i], boxes[j]);
                if touches(a, b) {
                    let union = VolumeBox {
                        min: std::array::from_fn(|axis| a.min[axis].min(b.min[axis])),
                        max: std::array::from_fn(|axis| a.max[axis].max(b.max[axis])),
                    };
                    let exact = box_cells_u64(a) + box_cells_u64(b) - intersection_cells_u64(a, b);
                    if box_cells_u64(union) == exact {
                        boxes.swap_remove(j);
                        boxes[i] = union;
                        changed = true;
                        continue;
                    }
                }
                j += 1;
            }
            i += 1;
        }
        if !changed {
            break;
        }
    }
    boxes
}

/// Carve a body's cells in [`CARVE_SLAB`]³ slabs, on a thread.
pub(crate) fn carve(
    cells: &VoxelChunk,
    address: [i64; 3],
    look: &VoxelBodyLook,
    reliefs: &Reliefs,
) -> Carved {
    let dims = cells.dims().to_array();
    let options = relief_options(look);
    let mut looks = Looks::default();
    let mut out = VolumeCells::empty(dims.map(|edge| 2 * edge));
    let whole = VolumeBox {
        min: [0; 3],
        max: dims,
    };
    for slab in slabs_of(whole) {
        if !slab_has_solid(cells, slab) {
            continue;
        }
        let region = LocalVoxelRegion::new(
            LocalVoxelCoord::new(slab.min[0], slab.min[1], slab.min[2]),
            LocalVoxelCoord::new(slab.max[0], slab.max[1], slab.max[2]),
        );
        let values = relief_cells(cells, region, address, reliefs, &options);
        let entries = looks.halves(&values, look);
        if entries.iter().any(|&entry| entry != 0) {
            out.apply(&VolumePatch {
                region: doubled(slab),
                cells: entries,
            });
        }
    }
    Carved { looks, cells: out }
}

/// Carve only `regions` in [`CARVE_SLAB`]³ slabs, on a thread.
pub(crate) fn carve_regions(
    cells: &VoxelChunk,
    regions: &[VolumeBox],
    address: [i64; 3],
    look: &VoxelBodyLook,
    reliefs: &Reliefs,
) -> Vec<(VolumeBox, Vec<VoxelValue>)> {
    let options = relief_options(look);
    let mut out = Vec::new();
    for &box_ in regions {
        for slab in slabs_of(box_) {
            let values = if slab_has_solid(cells, slab) {
                let region = LocalVoxelRegion::new(
                    LocalVoxelCoord::new(slab.min[0], slab.min[1], slab.min[2]),
                    LocalVoxelCoord::new(slab.max[0], slab.max[1], slab.max[2]),
                );
                relief_cells(cells, region, address, reliefs, &options)
            } else {
                vec![VoxelValue::EMPTY; slab.cells() * 8]
            };
            out.push((slab, values));
        }
    }
    out
}

/// A shown body as its volume is defined.
fn define(drawn: &Drawn, body: &VoxelBody, cells: VolumeCells) -> RenderDiff {
    let occupied = body.occupied().map(volume_box);
    let (cell_size, occupied) = match drawn.carved {
        true => (0.5 * body.cell_size(), occupied.map(doubled)),
        false => (body.cell_size(), occupied),
    };
    RenderDiff::DefineVoxelVolume {
        volume: VoxelVolume {
            id: drawn.volume.clone(),
            cell_size: cell_size as f32,
            texture_origin: body.texture_origin().to_array().map(|at| at as i32),
            half_cells: drawn.carved,
            corner_occlusion: drawn.look.corner_occlusion,
            materials: drawn.looks.materials.clone(),
            palette: drawn.looks.entries.clone(),
            occupied,
            cells,
        },
    }
}

fn doubled(cells: VolumeBox) -> VolumeBox {
    VolumeBox {
        min: cells.min.map(|at| 2 * at),
        max: cells.max.map(|at| 2 * at),
    }
}

/// Retained voxel bodies drawn as volumes.
#[derive(Debug, Clone)]
pub(crate) struct Volumes {
    registry: StableHandleRegistry<VoxelBodyId>,
    drawn: BTreeMap<VoxelBodyId, Drawn>,
    /// Keeps two projectors' volumes apart.
    name: String,
}

impl Volumes {
    /// `name` heads every volume's id, and differs from any other projector's
    /// in the scene.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            registry: StableHandleRegistry::new(RenderHandleNamespace::VOXEL_BODY),
            drawn: BTreeMap::new(),
            name: name.into(),
        }
    }

    /// The node a shown body draws at.
    pub fn handle(&self, id: VoxelBodyId) -> Option<RenderHandle> {
        self.registry.handle_of(&id)
    }

    /// Show `body` as it now is, `carved` or without relief.
    pub fn show(
        &mut self,
        id: VoxelBodyId,
        body: &VoxelBody,
        look: Arc<VoxelBodyLook>,
        place: Place,
        carved: Option<Carved>,
        ops: &mut Vec<RenderDiff>,
    ) {
        let volume = format!("{}/{}", self.name, id.0);
        self.drawn.insert(
            id,
            Drawn {
                volume: volume.clone(),
                look: look.clone(),
                looks: Looks::default(),
                carved: false,
                carve_gen: 0,
                pending_carve: Vec::new(),
            },
        );
        ops.extend(match carved {
            Some(carved) => self.carve(id, body, carved),
            None => self.smooth(id, body),
        });
        ops.push(RenderDiff::CreateVoxelVolumeInstance {
            handle: self.registry.allocate(id),
            parent: None,
            instance: VoxelVolumeInstanceDescriptor {
                volume,
                transform: transform(body.pose()),
                visible: place.visible,
                layer: look.layer,
                shadow_casting: look.shadow_casting,
                metadata: look.metadata.clone(),
                in_place_of: place.in_place_of,
            },
        });
    }

    /// Give a shown body its relief.
    pub fn carve(
        &mut self,
        id: VoxelBodyId,
        body: &VoxelBody,
        carved: Carved,
    ) -> Option<RenderDiff> {
        let drawn = self.drawn.get_mut(&id)?;
        (drawn.looks, drawn.carved) = (carved.looks, true);
        drawn.carve_gen += 1;
        drawn.pending_carve.clear();
        Some(define(drawn, body, carved.cells))
    }

    /// Show a shown body without relief, as it now is.
    pub fn smooth(&mut self, id: VoxelBodyId, body: &VoxelBody) -> Option<RenderDiff> {
        let drawn = self.drawn.get_mut(&id)?;
        (drawn.looks, drawn.carved) = (Looks::default(), false);
        drawn.carve_gen += 1;
        drawn.pending_carve.clear();
        drawn.looks.follow(body, &drawn.look);
        let cells =
            VolumeCells::from_fn(body.dims().to_array(), |cell| drawn.looks.entry(body, cell));
        Some(define(drawn, body, cells))
    }

    /// Whether a shown body has its relief.
    pub fn is_carved(&self, id: VoxelBodyId) -> bool {
        self.drawn.get(&id).is_some_and(|drawn| drawn.carved)
    }

    /// The generation and dirty brick-aligned boxes awaiting async relief
    /// re-carving, if any.
    pub fn pending_carve(&self, id: VoxelBodyId) -> Option<(u64, Vec<VolumeBox>)> {
        let drawn = self.drawn.get(&id)?;
        (drawn.carved && !drawn.pending_carve.is_empty())
            .then(|| (drawn.carve_gen, drawn.pending_carve.clone()))
    }

    /// Apply async relief patches produced for `gen`; stale generations are
    /// ignored.
    pub fn apply_carved_regions(
        &mut self,
        id: VoxelBodyId,
        gen: u64,
        body: &VoxelBody,
        carved: Vec<(VolumeBox, Vec<VoxelValue>)>,
    ) -> Option<RenderDiff> {
        let drawn = self.drawn.get_mut(&id)?;
        if !drawn.carved || drawn.carve_gen != gen {
            return None;
        }
        drawn.pending_carve.clear();
        let (entries, materials) = (drawn.looks.entries.len(), drawn.looks.materials.len());
        let patches = carved
            .into_iter()
            .map(|(region, values)| VolumePatch {
                region: doubled(region),
                cells: drawn.looks.halves(&values, &drawn.look),
            })
            .collect();
        Some(RenderDiff::UpdateVoxelVolume {
            volume: drawn.volume.clone(),
            edit: VolumeEdit {
                occupied: body.occupied().map(volume_box).map(doubled),
                patches,
                palette: drawn.looks.entries[entries..].to_vec(),
                materials: drawn.looks.materials[materials..].to_vec(),
            },
        })
    }

    /// As [`Self::edit`], for a body with its relief. Disjoint hits stay
    /// separate per-tile boxes; edits exceeding [`CARVED_AT_ONCE`] apply raw
    /// doubled cells immediately inside the dirty boxes and queue async
    /// re-carving instead of wiping untouched relief via `smooth()`.
    fn edit_carved(&mut self, edit: &VoxelBodyEdit, body: &VoxelBody) -> Option<RenderDiff> {
        let drawn = self.drawn.get_mut(&edit.body)?;
        let reliefs = drawn.look.relief.as_deref()?;
        let dims = body.dims().to_array();
        let reach = RELIEF_REACH as u32;
        let regions = merge_boxes(
            edit.changed_regions(VOLUME_TILE_CELLS)
                .into_iter()
                .map(|changed| {
                    let changed = volume_box(changed);
                    let grown = VolumeBox {
                        min: changed.min.map(|at| at.saturating_sub(reach)),
                        max: std::array::from_fn(|axis| {
                            (changed.max[axis] + reach).min(dims[axis])
                        }),
                    };
                    grown.bricks(dims)
                })
                .collect(),
        );
        if regions.is_empty() {
            return None;
        }
        drawn.carve_gen += 1;
        let total: u64 = regions.iter().map(|box_| box_.cells() as u64).sum();
        let (entries, materials) = (drawn.looks.entries.len(), drawn.looks.materials.len());
        let patches = if total <= u64::from(CARVED_AT_ONCE) && drawn.pending_carve.is_empty() {
            let options = relief_options(&drawn.look);
            let address = body.texture_origin().to_array();
            regions
                .into_iter()
                .map(|changed| {
                    let [min, max] =
                        [changed.min, changed.max].map(|[x, y, z]| LocalVoxelCoord::new(x, y, z));
                    let values = relief_cells(
                        body.cells(),
                        LocalVoxelRegion::new(min, max),
                        address,
                        reliefs,
                        &options,
                    );
                    VolumePatch {
                        region: doubled(changed),
                        cells: drawn.looks.halves(&values, &drawn.look),
                    }
                })
                .collect()
        } else {
            let mut pending = std::mem::take(&mut drawn.pending_carve);
            pending.extend(regions.iter().copied());
            drawn.pending_carve = merge_boxes(pending);
            // Immediately apply the un-carved hole inside only the dirty boxes
            // while keeping untouched relief intact until async re-carve lands.
            regions
                .into_iter()
                .map(|changed| {
                    let [rx, ry, rz] = changed.size().map(|edge| edge as usize);
                    let [hx, hy] = [2 * rx, 2 * ry];
                    let mut cells = vec![0u16; rx * ry * rz * 8];
                    for z in 0..rz {
                        for y in 0..ry {
                            for x in 0..rx {
                                let value = body.value(LocalVoxelCoord::new(
                                    changed.min[0] + x as u32,
                                    changed.min[1] + y as u32,
                                    changed.min[2] + z as u32,
                                ));
                                let entry = drawn.looks.value_entry(value, &drawn.look);
                                if entry == 0 {
                                    continue;
                                }
                                for dz in 0..2 {
                                    for dy in 0..2 {
                                        let row = ((2 * z + dz) * hy + (2 * y + dy)) * hx + 2 * x;
                                        cells[row] = entry;
                                        cells[row + 1] = entry;
                                    }
                                }
                            }
                        }
                    }
                    VolumePatch {
                        region: doubled(changed),
                        cells,
                    }
                })
                .collect()
        };
        Some(RenderDiff::UpdateVoxelVolume {
            volume: drawn.volume.clone(),
            edit: VolumeEdit {
                occupied: body.occupied().map(volume_box).map(doubled),
                patches,
                palette: drawn.looks.entries[entries..].to_vec(),
                materials: drawn.looks.materials[materials..].to_vec(),
            },
        })
    }

    /// Bring a shown body to `body`, where `edit` left it, or later.
    pub fn edit(&mut self, edit: &VoxelBodyEdit, body: &VoxelBody) -> Option<RenderDiff> {
        if self.is_carved(edit.body) {
            return self.edit_carved(edit, body);
        }
        let drawn = self.drawn.get_mut(&edit.body)?;
        let (entries, materials) = (drawn.looks.entries.len(), drawn.looks.materials.len());
        drawn.looks.follow(body, &drawn.look);
        let looks = &drawn.looks;
        let patches = edit
            .changed_regions(VOLUME_TILE_CELLS)
            .into_iter()
            .map(|region| patch(volume_box(region), body, looks))
            .collect();
        Some(RenderDiff::UpdateVoxelVolume {
            volume: drawn.volume.clone(),
            edit: VolumeEdit {
                occupied: body.occupied().map(volume_box),
                patches,
                palette: looks.entries[entries..].to_vec(),
                materials: looks.materials[materials..].to_vec(),
            },
        })
    }

    /// Take a body out of the scene.
    pub fn release(&mut self, id: VoxelBodyId) -> Vec<RenderDiff> {
        let (Some(drawn), Some(handle)) = (self.drawn.remove(&id), self.registry.remove(&id))
        else {
            return Vec::new();
        };
        vec![
            RenderDiff::Destroy { handle },
            RenderDiff::ReleaseVoxelVolume {
                volume: drawn.volume,
            },
        ]
    }
}

fn patch(changed: VolumeBox, body: &VoxelBody, looks: &Looks) -> VolumePatch {
    let dims: ChunkDims = body.dims();
    let region = changed.bricks(dims.to_array());
    let mut cells = Vec::with_capacity(region.cells());
    for z in region.min[2]..region.max[2] {
        for y in region.min[1]..region.max[1] {
            for x in region.min[0]..region.max[0] {
                cells.push(looks.entry(body, [x, y, z]));
            }
        }
    }
    VolumePatch { region, cells }
}

fn volume_box(region: LocalVoxelRegion) -> VolumeBox {
    VolumeBox {
        min: region.min.to_array(),
        max: region.max.to_array(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_space::{VoxelCoord, WorldPos};
    use core_voxel::VoxelState;
    use engine_spatial::{VoxelBodies, VoxelBodyPlan, VoxelBodyPose};
    use render_model::InPlaceOf;
    use svc_mesh::SurfaceMeshOptions;

    use crate::{VoxelBodyDrawing, VoxelBodyDrawings};

    const BRICK: u16 = 1;
    const TRIM: u16 = 2;

    /// A 20-cell beam of brick, 4 by 4 across, turned once at one end.
    fn beam() -> VoxelBody {
        let dims = ChunkDims::new(20, 4, 4).unwrap();
        let values: Vec<_> = (0..20 * 4 * 4)
            .map(|at| {
                let turned = VoxelState::from_raw(u16::from(at % 20 == 0)).unwrap();
                VoxelValue::solid_raw(BRICK).with_state(turned)
            })
            .collect();
        VoxelBody::new(dims, 0.125, &values)
            .unwrap()
            .with_texture_origin(VoxelCoord::new(100, 0, -7))
            .with_pose(VoxelBodyPose::at(WorldPos::new(1000.0, 2.0, 0.0)))
    }

    fn look() -> VoxelBodyLook {
        VoxelBodyLook {
            materials: BTreeMap::from([(BRICK, "brick".into()), (TRIM, "trim".into())]),
            face_materials: BTreeMap::from([((BRICK, 0, Direction6::PosX), "rings".into())]),
            ..VoxelBodyLook::default()
        }
    }

    fn cut(x: std::ops::Range<u32>) -> Vec<LocalVoxelCoord> {
        x.flat_map(|x| (0..4).flat_map(move |y| (0..4).map(move |z| LocalVoxelCoord::new(x, y, z))))
            .collect()
    }

    #[test]
    fn a_turned_cell_draws_the_face_its_mesh_would() {
        let mut projector = VoxelBodyDrawings::new("body", 16, SurfaceMeshOptions::default());
        let ops = projector.show(
            VoxelBodyId(1),
            &beam(),
            look(),
            VoxelBodyDrawing::Volume,
            None,
            |_| true,
        );
        let [RenderDiff::DefineVoxelVolume { volume }, RenderDiff::CreateVoxelVolumeInstance { instance, .. }] =
            &ops[..]
        else {
            panic!("{ops:?}")
        };
        assert_eq!(volume.id, "body/1");
        assert_eq!(instance.transform.translation, [1000.0, 2.0, 0.0]);
        assert_eq!(volume.texture_origin, [100, 0, -7]);
        let material = |cell, face: usize| {
            let entry = volume.palette[usize::from(volume.cells.get(cell))];
            volume.materials[usize::from(entry.faces[face])].as_str()
        };
        // Unturned, +X shows its own material; turned once, the face that
        // `state_direction` sends to +X does.
        assert_eq!(material([5, 0, 0], 0), "rings");
        assert_eq!(material([5, 0, 0], 5), "brick");
        assert_eq!(state_direction(Direction6::NegZ, 1), Direction6::PosX);
        assert_eq!(material([0, 0, 0], 5), "rings");
        assert_eq!(material([0, 0, 0], 0), "brick");
    }

    #[test]
    fn an_edit_patches_its_bricks_and_shows_its_pieces() {
        let mut bodies = VoxelBodies::default();
        let id = bodies.insert(beam());
        let mut projector = VoxelBodyDrawings::new("body", 16, SurfaceMeshOptions::default());
        let mut ops = projector.show(
            id,
            bodies.get(id).unwrap(),
            look(),
            VoxelBodyDrawing::Volume,
            None,
            |_| true,
        );
        let node = projector.handle(id).unwrap();
        let mut volumes = BTreeMap::new();
        let mut follow = |ops: &[RenderDiff]| {
            for op in ops {
                match op {
                    RenderDiff::DefineVoxelVolume { volume } => {
                        volumes.insert(volume.id.clone(), volume.clone());
                    }
                    RenderDiff::UpdateVoxelVolume { volume, edit } => {
                        volumes.get_mut(volume).unwrap().apply(edit);
                    }
                    RenderDiff::ReleaseVoxelVolume { volume } => {
                        volumes.remove(volume);
                    }
                    _ => {}
                }
            }
            volumes.clone()
        };
        follow(&ops);
        // Cut the beam at 9, take 10 on as a piece, and trim one cell.
        let edit = bodies
            .commit(
                id,
                &VoxelBodyPlan {
                    destroyed: cut(9..10),
                    repainted: vec![(LocalVoxelCoord::new(2, 0, 0), VoxelValue::solid_raw(TRIM))],
                    children: vec![cut(10..20)],
                    ..VoxelBodyPlan::default()
                },
            )
            .unwrap();
        ops = projector.edit(&edit, &bodies);
        let RenderDiff::UpdateVoxelVolume { edit: sent, .. } = &ops[0] else {
            panic!("{ops:?}")
        };
        assert_eq!(sent.materials, ["trim"]);
        assert_eq!(sent.palette.len(), 1);
        for patch in &sent.patches {
            assert!(patch.region.min.iter().all(|at| at % 4 == 0));
        }
        let split = ops.iter().find_map(|op| match op {
            RenderDiff::CreateVoxelVolumeInstance { instance, .. } => instance.in_place_of,
            _ => None,
        });
        let offset = [1.25, 0.0, 0.0];
        assert_eq!(split, Some(InPlaceOf::Node { node, offset }));
        // What the scene holds is each body, cell for cell.
        let volumes = follow(&ops);
        for (id, body) in bodies.iter() {
            let volume = &volumes[&format!("body/{}", id.0)];
            assert_eq!(volume.occupied, body.occupied().map(volume_box));
            for (cell, value) in body.cells().iter() {
                let entry = volume.cells.get(cell.to_array());
                assert_eq!(entry != 0, value.is_solid(), "{cell:?}");
            }
        }
        // Nothing left of the first: its node and volume go.
        let left = (bodies.get(id).unwrap().solid().iter()).collect();
        let edit = bodies
            .commit(
                id,
                &VoxelBodyPlan {
                    destroyed: left,
                    ..VoxelBodyPlan::default()
                },
            )
            .unwrap();
        ops = projector.edit(&edit, &bodies);
        assert_eq!(follow(&ops).len(), 1);
        assert_eq!(projector.handle(id), None);
    }

    #[test]
    fn large_carved_edit_keeps_relief_and_queues_async_regions() {
        let picture = {
            let cut = (0..64)
                .map(|at| (3..5).contains(&(at % 8)) || (3..5).contains(&(at / 8)))
                .collect();
            Arc::new(svc_mesh::CubeRelief::new(8, cut, 2, 0.2).unwrap())
        };
        let reliefs = Arc::new(Reliefs::of([(BRICK, picture)]));
        let look = Arc::new(VoxelBodyLook {
            relief: Some(reliefs.clone()),
            materials: BTreeMap::from([(BRICK, "brick".into())]),
            ..VoxelBodyLook::default()
        });
        let dims = ChunkDims::new(96, 56, 8).unwrap();
        let values = vec![VoxelValue::solid_raw(BRICK); dims.volume() as usize];
        let mut bodies = VoxelBodies::default();
        let id = bodies.insert(VoxelBody::new(dims, 0.03125, &values).unwrap());
        let body = bodies.get(id).unwrap();
        let carved = carve(
            body.cells(),
            body.texture_origin().to_array(),
            &look,
            &reliefs,
        );
        // Verify slabbed carve matches whole-volume relief_cells exactly.
        let whole_region = LocalVoxelRegion::new(
            LocalVoxelCoord::new(0, 0, 0),
            LocalVoxelCoord::new(dims.x(), dims.y(), dims.z()),
        );
        let whole = relief_cells(
            body.cells(),
            whole_region,
            body.texture_origin().to_array(),
            &reliefs,
            &relief_options(&look),
        );
        let [hx, hy, hz] = dims.to_array().map(|e| 2 * e);
        for (z, y, x) in [
            (0, 0, 0),
            (15, 40, 120),
            (hz - 1, hy - 1, hx - 1),
            (8, 63, 64),
        ] {
            let idx = (x + hx * (y + hy * z)) as usize;
            assert_eq!(carved.cells.get([x, y, z]) != 0, whole[idx].is_solid());
        }

        let mut volumes = Volumes::new("body");
        let mut ops = Vec::new();
        volumes.show(
            id,
            body,
            look.clone(),
            Place {
                visible: true,
                in_place_of: None,
            },
            Some(carved),
            &mut ops,
        );
        // Two disjoint simultaneous hits spanning > CARVED_AT_ONCE total cells.
        let mut destroyed = Vec::new();
        for cx in [14u32, 80u32] {
            for z in 0..8 {
                for y in 12..44 {
                    for x in cx.saturating_sub(8)..(cx + 8).min(96) {
                        destroyed.push(LocalVoxelCoord::new(x, y, z));
                    }
                }
            }
        }
        let edit = bodies
            .commit(
                id,
                &VoxelBodyPlan {
                    destroyed,
                    ..VoxelBodyPlan::default()
                },
            )
            .unwrap();
        let body = bodies.get(id).unwrap();
        let op = volumes.edit(&edit, body).expect("partial update");
        assert!(
            matches!(op, RenderDiff::UpdateVoxelVolume { .. }),
            "must not wipe to smooth(): {op:?}"
        );
        assert!(volumes.is_carved(id));
        let (gen, regions) = volumes.pending_carve(id).expect("queued async re-carve");
        assert_eq!(regions.len(), 2, "disjoint hits stay separate regions");
        let stale = volumes.apply_carved_regions(id, gen - 1, body, Vec::new());
        assert!(stale.is_none());
        let done = carve_regions(
            body.cells(),
            &regions,
            body.texture_origin().to_array(),
            &look,
            &reliefs,
        );
        let op = volumes
            .apply_carved_regions(id, gen, body, done)
            .expect("apply carved regions");
        assert!(matches!(op, RenderDiff::UpdateVoxelVolume { .. }));
        assert!(volumes.pending_carve(id).is_none());
    }

    #[test]
    fn diagonal_corner_touching_hits_keep_off_diagonal_relief_intact() {
        let dims = ChunkDims::new(96, 96, 8).unwrap();
        let values = vec![VoxelValue::solid_raw(1); 96 * 96 * 8];
        let body = VoxelBody::new(dims, 0.03125, &values).unwrap();
        let mut bodies = VoxelBodies::default();
        let id = bodies.insert(body);

        let cut: Vec<bool> = (0..64).map(|i| (i % 8) % 2 == 0).collect();
        let relief = Arc::new(svc_mesh::CubeRelief::new(8, cut, 1, 0.0).unwrap());
        let reliefs = Arc::new(Reliefs::of([(1, relief)]));
        let look = Arc::new(VoxelBodyLook {
            materials: [(1, "stone".to_owned())].into(),
            relief: Some(reliefs.clone()),
            ..VoxelBodyLook::default()
        });

        let body = bodies.get(id).unwrap();
        let carved = carve(
            body.cells(),
            body.texture_origin().to_array(),
            &look,
            &reliefs,
        );
        let mut volumes = Volumes::new("wall");
        let mut ops = Vec::new();
        volumes.show(
            id,
            body,
            look.clone(),
            Place {
                visible: true,
                in_place_of: None,
            },
            Some(carved),
            &mut ops,
        );
        let mut live = match ops.into_iter().find_map(|op| match op {
            RenderDiff::DefineVoxelVolume { volume } => Some(volume),
            _ => None,
        }) {
            Some(volume) => volume,
            None => panic!("defined initial carved volume"),
        };

        // Six diagonal hits whose 16x16x8 brick-rounded boxes touch only at corners.
        let destroyed: Vec<_> = (0..6)
            .map(|i| LocalVoxelCoord::new(8 + 16 * i, 8 + 16 * i, 0))
            .collect();
        let edit = bodies
            .commit(
                id,
                &VoxelBodyPlan {
                    destroyed,
                    ..VoxelBodyPlan::default()
                },
            )
            .unwrap();
        let body = bodies.get(id).unwrap();
        let op = volumes.edit(&edit, body).expect("partial update");
        let RenderDiff::UpdateVoxelVolume { edit: vol_edit, .. } = op else {
            panic!("must stay partial UpdateVoxelVolume");
        };
        assert_eq!(
            vol_edit.patches.len(),
            6,
            "corner-touching brick boxes must not collapse into the whole wall"
        );
        let dirty_cells: u64 = vol_edit
            .patches
            .iter()
            .map(|patch| {
                let [x, y, z] = patch.region.size();
                u64::from(x / 2) * u64::from(y / 2) * u64::from(z / 2)
            })
            .sum();
        assert_eq!(dirty_cells, 6 * 16 * 16 * 8);

        // Off-diagonal surface relief must remain untouched by the immediate patch.
        let sample_half_cells = |vol: &render_model::VoxelVolume, cell: [u32; 3]| {
            let mut out = [false; 8];
            for dz in 0..2 {
                for dy in 0..2 {
                    for dx in 0..2 {
                        let idx = (dz * 4 + dy * 2 + dx) as usize;
                        out[idx] =
                            vol.cells
                                .get([2 * cell[0] + dx, 2 * cell[1] + dy, 2 * cell[2] + dz])
                                != 0;
                    }
                }
            }
            out
        };
        let off_diag_before = [
            sample_half_cells(&live, [0, 88, 0]),
            sample_half_cells(&live, [88, 0, 0]),
        ];
        // Confirm the off-diagonal cells actually have carved half-cube relief (not all-solid).
        assert!(
            off_diag_before
                .iter()
                .all(|bits| bits.iter().any(|&b| b) && bits.iter().any(|&b| !b)),
            "off-diagonal cells should carry carved relief: {off_diag_before:?}"
        );
        live.apply(&vol_edit);
        let off_diag_after = [
            sample_half_cells(&live, [0, 88, 0]),
            sample_half_cells(&live, [88, 0, 0]),
        ];
        assert_eq!(
            off_diag_after, off_diag_before,
            "off-diagonal relief must survive immediate update"
        );
        // Because the 6 diagonal hits stay 12,288 cells (<= CARVED_AT_ONCE)
        // instead of collapsing to 73,728, they carve synchronously.
        assert!(volumes.pending_carve(id).is_none());

        // On a 144x144x8 wall, 9 diagonal corner-touching hits total 18,432
        // cells (> CARVED_AT_ONCE): they queue async re-carve as 9 separate
        // regions and leave off-diagonal relief intact immediately, and a
        // follow-up edit accumulates into pending_carve without collapsing.
        let wide_dims = ChunkDims::new(144, 144, 8).unwrap();
        let wide_values = vec![VoxelValue::solid_raw(1); 144 * 144 * 8];
        let wide_id = bodies.insert(VoxelBody::new(wide_dims, 0.03125, &wide_values).unwrap());
        let wide_body = bodies.get(wide_id).unwrap();
        let wide_carved = carve(
            wide_body.cells(),
            wide_body.texture_origin().to_array(),
            &look,
            &reliefs,
        );
        let mut wide_ops = Vec::new();
        volumes.show(
            wide_id,
            wide_body,
            look.clone(),
            Place {
                visible: true,
                in_place_of: None,
            },
            Some(wide_carved),
            &mut wide_ops,
        );
        let mut wide_live = wide_ops
            .into_iter()
            .find_map(|op| match op {
                RenderDiff::DefineVoxelVolume { volume } => Some(volume),
                _ => None,
            })
            .expect("defined wide carved volume");
        let wide_off_before = [
            sample_half_cells(&wide_live, [0, 136, 0]),
            sample_half_cells(&wide_live, [136, 0, 0]),
        ];
        assert!(wide_off_before
            .iter()
            .all(|bits| bits.iter().any(|&b| b) && bits.iter().any(|&b| !b)));

        let destroyed_9: Vec<_> = (0..9)
            .map(|i| LocalVoxelCoord::new(8 + 16 * i, 8 + 16 * i, 0))
            .collect();
        let edit_9 = bodies
            .commit(
                wide_id,
                &VoxelBodyPlan {
                    destroyed: destroyed_9,
                    ..VoxelBodyPlan::default()
                },
            )
            .unwrap();
        let wide_body = bodies.get(wide_id).unwrap();
        let RenderDiff::UpdateVoxelVolume {
            edit: vol_edit_9, ..
        } = volumes.edit(&edit_9, wide_body).expect("partial update")
        else {
            panic!("must stay partial UpdateVoxelVolume");
        };
        assert_eq!(vol_edit_9.patches.len(), 9);
        wide_live.apply(&vol_edit_9);
        let wide_off_after = [
            sample_half_cells(&wide_live, [0, 136, 0]),
            sample_half_cells(&wide_live, [136, 0, 0]),
        ];
        assert_eq!(
            wide_off_after, wide_off_before,
            "off-diagonal relief must survive immediate async-queued update"
        );
        let (_, pending_9) = volumes.pending_carve(wide_id).expect("queued 9 regions");
        assert_eq!(pending_9.len(), 9);

        // A second corner-touching edit accumulates into pending_carve without
        // merging into untouched off-diagonal space.
        let edit_10 = bodies
            .commit(
                wide_id,
                &VoxelBodyPlan {
                    destroyed: vec![LocalVoxelCoord::new(24, 56, 0)],
                    ..VoxelBodyPlan::default()
                },
            )
            .unwrap();
        let wide_body = bodies.get(wide_id).unwrap();
        let RenderDiff::UpdateVoxelVolume {
            edit: vol_edit_10, ..
        } = volumes
            .edit(&edit_10, wide_body)
            .expect("second partial update")
        else {
            panic!("must stay partial UpdateVoxelVolume");
        };
        wide_live.apply(&vol_edit_10);
        let wide_off_after_2 = [
            sample_half_cells(&wide_live, [0, 136, 0]),
            sample_half_cells(&wide_live, [136, 0, 0]),
        ];
        assert_eq!(wide_off_after_2, wide_off_before);
        let (_, pending_10) = volumes.pending_carve(wide_id).expect("queued 10 regions");
        assert_eq!(pending_10.len(), 10);
    }
}
