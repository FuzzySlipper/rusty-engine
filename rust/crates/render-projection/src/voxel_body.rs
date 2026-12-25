//! How a voxel body is shown, whichever way it is drawn.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_space::{ChunkDims, Direction6};
use core_voxel::{VoxelState, VoxelValue};
use engine_spatial::VoxelBody;
use render_model::{RenderLayer, RenderMetadata, ShadowCasting};
use svc_mesh::{Reliefs, SurfaceMeshOptions};

/// What a body's cells are drawn with. The pieces that come off a body are
/// shown the same way.
///
/// Materials are catalog ids, so one the product changes shows on every body
/// drawn with it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VoxelBodyLook {
    /// The material of each of a body's material slots.
    pub materials: BTreeMap<u16, String>,
    /// The materials of single faces, by slot, variant and the face as the
    /// cell was authored. An entry of variant 0 is for every variant without
    /// one of its own, as in a voxel scene.
    pub face_materials: BTreeMap<(u16, u16, Direction6), String>,
    /// How dark the corners between its cells are, 0 (not, the default) to 1:
    /// what `svc_mesh::SurfaceMeshOptions::vertex_occlusion` is to a scene.
    pub corner_occlusion: f32,
    /// The slots that do not hide the face of a cell beside them, such as
    /// glass: what `svc_mesh::SurfaceMeshOptions::non_occluding` is to a scene.
    pub see_through: BTreeSet<u16>,
    /// The slots that glow, for a mesh of wider cubes ([`crate::cube_mesh`]):
    /// what `svc_mesh::SurfaceMeshOptions::glowing` is to a scene.
    pub glowing: BTreeSet<u16>,
    /// The relief of its materials' cubes, which a body near the viewer shows.
    pub relief: Option<Arc<Reliefs>>,
    /// How a body that has a surface ([`VoxelBody::has_surface`]) draws it: as
    /// the scene did that it came from. Its limits and corner shade are not
    /// read.
    pub surface: Option<Arc<SurfaceMeshOptions>>,
    pub layer: RenderLayer,
    pub shadow_casting: ShadowCasting,
    pub metadata: RenderMetadata,
}

impl VoxelBodyLook {
    /// The material of a cell's face: `direction` is the authored one, which
    /// `svc_mesh::state_direction` gives and mesh groups carry. `None` for a
    /// slot the look has no material for.
    pub fn material(&self, slot: u16, state: u16, direction: Direction6) -> Option<&str> {
        let of = |variant| self.face_materials.get(&(slot, variant, direction));
        of(state >> 2)
            .or_else(|| of(0))
            .or_else(|| self.materials.get(&slot))
            .map(String::as_str)
    }

    /// The slots whose cells a volume does not show as meshes do. `by_volumes`
    /// says whether it does the catalog material of an id.
    pub(crate) fn beyond_volumes(&self, by_volumes: impl Fn(&str) -> bool) -> BTreeSet<u16> {
        let slots = self.materials.iter().map(|(&slot, id)| (slot, id));
        let faces = (self.face_materials.iter()).map(|(&(slot, ..), id)| (slot, id));
        slots
            .chain(faces)
            .filter(|(_, id)| !by_volumes(id))
            .map(|(slot, _)| slot)
            .collect()
    }

    /// A body that shows every material of the look, each cell apart from the
    /// others: kept in the scene out of sight, it has the shaders made that
    /// bodies shown this way draw with, before the first of them is seen.
    /// `None` for a look without materials.
    pub fn swatch(&self) -> Option<VoxelBody> {
        let slots = self.materials.keys().map(|&slot| (slot, 0));
        let faces = self.face_materials.keys();
        let shown: BTreeSet<_> = slots
            .chain(faces.map(|&(slot, variant, _)| (slot, variant)))
            .collect();
        let count = shown.len() as u32;
        let across = |cells: u32| (2 * cells).saturating_sub(1);
        let dims = ChunkDims::new(
            across(count.min(SWATCH_ROW)),
            1,
            across(count.div_ceil(SWATCH_ROW)),
        )?;
        let mut values = vec![VoxelValue::EMPTY; dims.volume() as usize];
        for (index, (slot, variant)) in (0..).zip(shown) {
            let (x, z) = (2 * (index % SWATCH_ROW), 2 * (index / SWATCH_ROW));
            let state = VoxelState::from_raw(variant << 2).unwrap_or_default();
            values[(x + z * dims.x()) as usize] = VoxelValue::solid_raw(slot).with_state(state);
        }
        VoxelBody::new(dims, 1.0, &values).ok()
    }
}

/// The cells in a row of a look's swatch: as many as a body drawn as one mesh
/// has room for.
const SWATCH_ROW: u32 = 16;

#[cfg(test)]
mod tests {
    use core_space::LocalVoxelCoord;

    use super::*;

    #[test]
    fn a_face_draws_with_its_variants_material_then_any_then_the_slots() {
        let look = VoxelBodyLook {
            materials: BTreeMap::from([(7, "wood".into())]),
            face_materials: BTreeMap::from([
                ((7, 0, Direction6::PosY), "rings".into()),
                ((7, 3, Direction6::PosY), "burnt rings".into()),
            ]),
            ..VoxelBodyLook::default()
        };
        let turned = |variant: u16| variant << 2 | 1;
        let top = |state| look.material(7, state, Direction6::PosY);
        assert_eq!(top(turned(3)), Some("burnt rings"));
        assert_eq!(top(turned(2)), Some("rings"));
        assert_eq!(look.material(7, turned(3), Direction6::NegY), Some("wood"));
        assert_eq!(look.material(8, 0, Direction6::PosY), None);
    }

    #[test]
    fn a_swatch_shows_each_material_of_a_look() {
        let look = VoxelBodyLook {
            materials: (0..40).map(|slot| (slot, format!("{slot}"))).collect(),
            face_materials: BTreeMap::from([((7, 3, Direction6::PosY), "burnt rings".into())]),
            ..VoxelBodyLook::default()
        };
        let swatch = look.swatch().unwrap();
        let shown: BTreeSet<_> = (swatch.solid().iter())
            .map(|cell| {
                for step in [[1, 0, 0], [0, 0, 1]] {
                    let [x, y, z] = std::array::from_fn(|axis| cell.to_array()[axis] + step[axis]);
                    assert!(swatch.value(LocalVoxelCoord::new(x, y, z)).is_empty());
                }
                let value = swatch.value(cell);
                let slot = value.material().unwrap().raw();
                look.material(slot, value.state().raw(), Direction6::PosY)
                    .unwrap()
            })
            .collect();
        assert_eq!(shown.len(), 41);
        assert!(VoxelBodyLook::default().swatch().is_none());
    }
}
