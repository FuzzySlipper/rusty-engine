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
            let entry = match self.of_value.get(&run[0]) {
                Some(entry) => *entry,
                None => {
                    let entry = self.look(run[0], shown);
                    self.of_value.insert(run[0], entry);
                    entry
                }
            };
            entries.resize(entries.len() + run.len(), entry);
        }
        entries
    }

    fn look(&mut self, value: VoxelValue, shown: &VoxelBodyLook) -> u16 {
        let Some(material) = value.material() else {
            return 0;
        };
        let state = value.state();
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
}

/// A body's cells in halves with their relief, as its volume holds them.
#[derive(Debug, Clone)]
pub(crate) struct Carved {
    looks: Looks,
    cells: VolumeCells,
}

/// The most cells of a body that is carved, a volume of eight times as many.
const MOST_CARVED: u64 = 1 << 21;

/// The most cells that an edit carves within the update.
const CARVED_AT_ONCE: u32 = 24 * 24 * 24;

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

/// Carve a body's cells, on a thread.
pub(crate) fn carve(
    cells: &VoxelChunk,
    address: [i64; 3],
    look: &VoxelBodyLook,
    reliefs: &Reliefs,
) -> Carved {
    let dims = cells.dims();
    let whole = LocalVoxelRegion::new(
        LocalVoxelCoord::new(0, 0, 0),
        LocalVoxelCoord::new(dims.x(), dims.y(), dims.z()),
    );
    let values = relief_cells(cells, whole, address, reliefs, &relief_options(look));
    let mut looks = Looks::default();
    let mut entries = looks.halves(&values, look).into_iter();
    let cells = VolumeCells::from_fn(dims.to_array().map(|edge| 2 * edge), |_| {
        entries.next().unwrap_or(0)
    });
    Carved { looks, cells }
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
        Some(define(drawn, body, carved.cells))
    }

    /// Show a shown body without relief, as it now is.
    pub fn smooth(&mut self, id: VoxelBodyId, body: &VoxelBody) -> Option<RenderDiff> {
        let drawn = self.drawn.get_mut(&id)?;
        (drawn.looks, drawn.carved) = (Looks::default(), false);
        drawn.looks.follow(body, &drawn.look);
        let cells =
            VolumeCells::from_fn(body.dims().to_array(), |cell| drawn.looks.entry(body, cell));
        Some(define(drawn, body, cells))
    }

    /// Whether a shown body has its relief.
    pub fn is_carved(&self, id: VoxelBodyId) -> bool {
        self.drawn.get(&id).is_some_and(|drawn| drawn.carved)
    }

    /// As [`Self::edit`], for a body with its relief. One changed too widely
    /// for the update loses it.
    fn edit_carved(&mut self, edit: &VoxelBodyEdit, body: &VoxelBody) -> Option<RenderDiff> {
        let drawn = self.drawn.get_mut(&edit.body)?;
        let reliefs = drawn.look.relief.as_deref()?;
        let dims = body.dims().to_array();
        // One box around all of it: what each hit reaches overlaps.
        let changed = edit.changed_regions(u32::MAX).first().map(|changed| {
            let changed = volume_box(*changed);
            let reach = RELIEF_REACH as u32;
            let grown = VolumeBox {
                min: changed.min.map(|at| at.saturating_sub(reach)),
                max: std::array::from_fn(|axis| (changed.max[axis] + reach).min(dims[axis])),
            };
            // Of whole bricks in halves.
            grown.bricks(dims)
        })?;
        if changed.cells() as u32 > CARVED_AT_ONCE {
            return self.smooth(edit.body, body);
        }
        let [min, max] = [changed.min, changed.max].map(|[x, y, z]| LocalVoxelCoord::new(x, y, z));
        let values = relief_cells(
            body.cells(),
            LocalVoxelRegion::new(min, max),
            body.texture_origin().to_array(),
            reliefs,
            &relief_options(&drawn.look),
        );
        let (entries, materials) = (drawn.looks.entries.len(), drawn.looks.materials.len());
        let cells = drawn.looks.halves(&values, &drawn.look);
        Some(RenderDiff::UpdateVoxelVolume {
            volume: drawn.volume.clone(),
            edit: VolumeEdit {
                occupied: body.occupied().map(volume_box).map(doubled),
                patches: vec![VolumePatch {
                    region: doubled(changed),
                    cells,
                }],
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
}
