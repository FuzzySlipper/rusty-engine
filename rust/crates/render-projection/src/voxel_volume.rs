//! Voxel bodies drawn as volumes: a body's cells, edits and pose as retained
//! render operations.

use std::collections::{BTreeMap, HashMap};

use core_space::{ChunkDims, Direction6, LocalVoxelCoord, LocalVoxelRegion, WorldPos};
use core_voxel::VoxelValue;
use engine_spatial::{VoxelBodies, VoxelBody, VoxelBodyEdit, VoxelBodyId, VoxelBodyPose};
use render_model::{
    RenderDiff, RenderHandle, RenderLayer, RenderMetadata, ShadowCasting, Transform, VolumeBox,
    VolumeCells, VolumeEdit, VolumePaletteEntry, VolumePatch, VolumeSplit, VoxelVolume,
    VoxelVolumeInstanceDescriptor, VOLUME_TILE_CELLS,
};
use svc_mesh::state_direction;

use crate::{
    voxel_material_id, RenderHandleNamespace, StableHandleRegistry, VoxelMaterialSlotMapping,
};

/// How a body is shown. The pieces that come off it are shown the same way.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VoxelVolumeLook {
    /// The renderer slot each face of a cell draws with, as a voxel scene maps
    /// its groups. A slot's material is `voxel_material_id` of it.
    pub slots: VoxelMaterialSlotMapping,
    pub layer: RenderLayer,
    pub shadow_casting: ShadowCasting,
    pub metadata: RenderMetadata,
}

/// What a body's cells are called in the volume drawn from it.
///
/// Values that look alike share an entry, so a body with many states still
/// fits its cells in bytes where they show few looks. An entry keeps its
/// meaning for as long as the volume lives.
#[derive(Debug, Clone, Default)]
struct Looks {
    /// The volume's entry for each entry of the body's own palette.
    of: Vec<u16>,
    entries: Vec<VolumePaletteEntry>,
    entry_of: HashMap<VolumePaletteEntry, u16>,
    /// The renderer slots the volume's materials are, in their order.
    slots: Vec<u16>,
}

impl Looks {
    /// Follow the body's palette. It only grows, so what was known stays.
    fn follow(&mut self, body: &VoxelBody, mapping: &VoxelMaterialSlotMapping) {
        if self.entries.is_empty() {
            self.entries.push(VolumePaletteEntry::default());
        }
        for &value in &body.palette().values()[self.of.len()..] {
            let entry = self.look(value, mapping);
            self.of.push(entry);
        }
    }

    fn look(&mut self, value: VoxelValue, mapping: &VoxelMaterialSlotMapping) -> u16 {
        let Some(material) = value.material() else {
            return 0;
        };
        let state = value.state();
        let faces = Direction6::ALL.map(|face| {
            let shown = state_direction(face, state.raw());
            let slot = mapping.renderer_slot(material.raw(), state.raw(), Some(shown));
            let known = self.slots.iter().position(|&known| known == slot);
            known.unwrap_or_else(|| {
                self.slots.push(slot);
                self.slots.len() - 1
            }) as u16
        });
        let look = VolumePaletteEntry {
            faces,
            turns: state.quarter_turns(),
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

    fn materials(&self, from: usize) -> Vec<String> {
        self.slots[from..]
            .iter()
            .map(|&slot| voxel_material_id(slot))
            .collect()
    }
}

#[derive(Debug, Clone)]
struct Drawn {
    volume: String,
    look: VoxelVolumeLook,
    looks: Looks,
    parent: Option<RenderHandle>,
    visible: bool,
}

/// Retained voxel bodies drawn as volumes.
///
/// A body is shown once ([`Self::show`]), then follows its edits
/// ([`Self::edit`]) and its pose ([`Self::place`]); its pieces show themselves
/// from the edit that made them.
#[derive(Debug, Clone)]
pub struct VoxelVolumeProjector {
    registry: StableHandleRegistry<VoxelBodyId>,
    drawn: BTreeMap<VoxelBodyId, Drawn>,
    /// The world place the render scene's origin stands at.
    origin: WorldPos,
    /// Keeps two projectors' volumes apart.
    name: String,
}

impl VoxelVolumeProjector {
    /// `name` heads every volume's id, and differs from any other projector's
    /// in the scene.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            registry: StableHandleRegistry::new(RenderHandleNamespace::VOXEL_BODY),
            drawn: BTreeMap::new(),
            origin: WorldPos::ORIGIN,
            name: name.into(),
        }
    }

    /// The world place the scene is drawn around from now on. Every body needs
    /// placing again after it moves.
    pub fn set_origin(&mut self, origin: WorldPos) {
        self.origin = origin;
    }

    /// The node a shown body draws at.
    pub fn handle(&self, id: VoxelBodyId) -> Option<RenderHandle> {
        self.registry.handle_of(&id)
    }

    /// Show `body` under `parent`, as it now is.
    pub fn show(
        &mut self,
        id: VoxelBodyId,
        body: &VoxelBody,
        look: VoxelVolumeLook,
        parent: Option<RenderHandle>,
    ) -> Vec<RenderDiff> {
        let mut ops = self.release(id);
        self.create(id, body, look, parent, None, &mut ops);
        ops
    }

    fn create(
        &mut self,
        id: VoxelBodyId,
        body: &VoxelBody,
        look: VoxelVolumeLook,
        parent: Option<RenderHandle>,
        split_from: Option<VolumeSplit>,
        ops: &mut Vec<RenderDiff>,
    ) {
        let mut looks = Looks::default();
        looks.follow(body, &look.slots);
        let volume = format!("{}/{}", self.name, id.0);
        ops.push(RenderDiff::DefineVoxelVolume {
            volume: VoxelVolume {
                id: volume.clone(),
                cell_size: body.cell_size() as f32,
                texture_origin: body.texture_origin().to_array().map(|at| at as i32),
                materials: looks.materials(0),
                palette: looks.entries.clone(),
                occupied: body.occupied().map(volume_box),
                cells: VolumeCells::from_fn(body.dims().to_array(), |cell| looks.entry(body, cell)),
            },
        });
        ops.push(RenderDiff::CreateVoxelVolumeInstance {
            handle: self.registry.allocate(id),
            parent,
            instance: VoxelVolumeInstanceDescriptor {
                volume: volume.clone(),
                transform: transform(body.pose(), self.origin),
                visible: true,
                layer: look.layer,
                shadow_casting: look.shadow_casting,
                metadata: look.metadata.clone(),
                split_from,
            },
        });
        self.drawn.insert(
            id,
            Drawn {
                volume,
                look,
                looks,
                parent,
                visible: true,
            },
        );
    }

    /// Bring a shown body to where `edit` left it, and show the pieces that
    /// came off it. `bodies` is as committed, or later: what is read is each
    /// body as it now is.
    pub fn edit(&mut self, edit: &VoxelBodyEdit, bodies: &VoxelBodies) -> Vec<RenderDiff> {
        let mut ops = Vec::new();
        let Some(drawn) = self.drawn.get_mut(&edit.body) else {
            return ops;
        };
        let (look, parent, visible) = (drawn.look.clone(), drawn.parent, drawn.visible);
        let node = self.registry.handle_of(&edit.body);
        if let Some(body) = bodies.get(edit.body) {
            let (entries, slots) = (drawn.looks.entries.len(), drawn.looks.slots.len());
            drawn.looks.follow(body, &drawn.look.slots);
            let looks = &drawn.looks;
            let patches = edit
                .changed_regions(VOLUME_TILE_CELLS)
                .into_iter()
                .map(|region| patch(volume_box(region), body, looks))
                .collect();
            ops.push(RenderDiff::UpdateVoxelVolume {
                volume: drawn.volume.clone(),
                edit: VolumeEdit {
                    occupied: body.occupied().map(volume_box),
                    patches,
                    palette: looks.entries[entries..].to_vec(),
                    materials: looks.materials(slots),
                },
            });
        }
        for child in &edit.children {
            let (Some(body), Some(node)) = (bodies.get(child.id), node) else {
                continue;
            };
            let cell_size = body.cell_size();
            let offset = child
                .offset
                .to_array()
                .map(|cells| (f64::from(cells) * cell_size) as f32);
            let split = VolumeSplit { node, offset };
            self.create(child.id, body, look.clone(), parent, Some(split), &mut ops);
            if !visible {
                ops.extend(self.set_visible(child.id, false));
            }
        }
        // After its pieces, which are placed by where it was.
        if bodies.get(edit.body).is_none() {
            ops.extend(self.release(edit.body));
        }
        ops
    }

    /// Move a shown body to its pose.
    pub fn place(&self, id: VoxelBodyId, pose: VoxelBodyPose) -> Option<RenderDiff> {
        Some(RenderDiff::Update {
            handle: self.handle(id)?,
            transform: Some(transform(pose, self.origin)),
            material: None,
            visible: None,
            metadata: None,
        })
    }

    pub fn set_visible(&mut self, id: VoxelBodyId, visible: bool) -> Option<RenderDiff> {
        self.drawn.get_mut(&id)?.visible = visible;
        Some(RenderDiff::Update {
            handle: self.handle(id)?,
            transform: None,
            material: None,
            visible: Some(visible),
            metadata: None,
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

fn transform(pose: VoxelBodyPose, origin: WorldPos) -> Transform {
    let from = pose.translation - origin;
    Transform {
        translation: [from.x as f32, from.y as f32, from.z as f32],
        rotation: pose.rotation.map(|part| part as f32),
        ..Transform::IDENTITY
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_space::VoxelCoord;
    use core_voxel::VoxelState;
    use engine_spatial::VoxelBodyPlan;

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

    fn look() -> VoxelVolumeLook {
        let mut look = VoxelVolumeLook::default();
        look.slots.base.insert(BRICK, 10);
        look.slots
            .directional
            .insert((BRICK, 0, Direction6::PosX), 11);
        look.slots.base.insert(TRIM, 12);
        look
    }

    fn cut(x: std::ops::Range<u32>) -> Vec<LocalVoxelCoord> {
        x.flat_map(|x| {
            (0..4).flat_map(move |y| (0..4).map(move |z| LocalVoxelCoord::new(x, y, z)))
        })
        .collect()
    }

    #[test]
    fn a_turned_cell_draws_the_face_its_mesh_would() {
        let mut projector = VoxelVolumeProjector::new("body");
        projector.set_origin(WorldPos::new(1000.0, 0.0, 0.0));
        let ops = projector.show(VoxelBodyId(1), &beam(), look(), None);
        let [RenderDiff::DefineVoxelVolume { volume }, RenderDiff::CreateVoxelVolumeInstance { instance, .. }] =
            &ops[..]
        else {
            panic!("{ops:?}")
        };
        assert_eq!(volume.id, "body/1");
        assert_eq!(instance.transform.translation, [0.0, 2.0, 0.0]);
        assert_eq!(volume.texture_origin, [100, 0, -7]);
        let material = |cell, face: usize| {
            let entry = volume.palette[usize::from(volume.cells.get(cell))];
            volume.materials[usize::from(entry.faces[face])].as_str()
        };
        // Unturned, +X shows the directional slot; turned once, the face
        // that `state_direction` sends to +X does.
        assert_eq!(material([5, 0, 0], 0), "voxel-material/11");
        assert_eq!(material([5, 0, 0], 5), "voxel-material/10");
        assert_eq!(state_direction(Direction6::NegZ, 1), Direction6::PosX);
        assert_eq!(material([0, 0, 0], 5), "voxel-material/11");
        assert_eq!(material([0, 0, 0], 0), "voxel-material/10");
    }

    #[test]
    fn an_edit_patches_its_bricks_and_shows_its_pieces() {
        let mut bodies = VoxelBodies::default();
        let id = bodies.insert(beam());
        let mut projector = VoxelVolumeProjector::new("body");
        let mut ops = projector.show(id, bodies.get(id).unwrap(), look(), None);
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
                    repainted: vec![(
                        LocalVoxelCoord::new(2, 0, 0),
                        VoxelValue::solid_raw(TRIM),
                    )],
                    children: vec![cut(10..20)],
                    rubble: Vec::new(),
                },
            )
            .unwrap();
        ops = projector.edit(&edit, &bodies);
        let RenderDiff::UpdateVoxelVolume { edit: sent, .. } = &ops[0] else {
            panic!("{ops:?}")
        };
        assert_eq!(sent.materials, ["voxel-material/12"]);
        assert_eq!(sent.palette.len(), 1);
        for patch in &sent.patches {
            assert!(patch.region.min.iter().all(|at| at % 4 == 0));
        }
        let split = ops.iter().find_map(|op| match op {
            RenderDiff::CreateVoxelVolumeInstance { instance, .. } => instance.split_from,
            _ => None,
        });
        let offset = [1.25, 0.0, 0.0];
        assert_eq!(split, Some(VolumeSplit { node, offset }));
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
