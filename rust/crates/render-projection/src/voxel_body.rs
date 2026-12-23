//! How a voxel body is shown, whichever way it is drawn.

use std::collections::{BTreeMap, BTreeSet};

use core_space::Direction6;
use render_model::{RenderLayer, RenderMetadata, ShadowCasting};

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
    /// A volume draws every cell opaque and has no use for them.
    pub see_through: BTreeSet<u16>,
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
}

#[cfg(test)]
mod tests {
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
}
