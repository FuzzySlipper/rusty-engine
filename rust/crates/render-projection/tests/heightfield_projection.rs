use std::collections::BTreeMap;

use render_model::{
    pack_mesh_resources, RenderDiff, RenderLayer, ShadowCasting, MAX_MESH_RESOURCE_BYTES,
};
use render_projection::{HeightfieldPlacement, HeightfieldProjector};
use svc_mesh::heightfield::{HeightfieldLayout, HeightfieldRingSpec, TileSamples};
use svc_mesh::heightfield_tiles::HeightfieldTiles;
use svc_mesh::MAX_TERRAIN_LAYERS;

/// A weighted tile's skirts carry weights as its grid does, so its mesh
/// packs as a scene snapshot packs it (`pack_mesh_resources`).
#[test]
fn a_skirted_weighted_tile_packs() {
    let layout = HeightfieldLayout::new(
        8,
        &[
            HeightfieldRingSpec {
                cell_size: 1.0,
                reach: 16.0,
            },
            HeightfieldRingSpec {
                cell_size: 2.0,
                reach: 48.0,
            },
        ],
    )
    .unwrap();
    let mut tiles = HeightfieldTiles::new(layout);
    tiles.set_focus(Some([0.0, 0.0]));
    let side = tiles.layout().side();
    let height_side = tiles.layout().height_side();
    for request in tiles.requests(usize::MAX) {
        let mut weights = vec![0.0; side * side * MAX_TERRAIN_LAYERS];
        for (vertex, weight) in weights.chunks_mut(MAX_TERRAIN_LAYERS).enumerate() {
            weight[vertex % MAX_TERRAIN_LAYERS] = 1.0;
            weight[(vertex + 7) % MAX_TERRAIN_LAYERS] = 0.5;
        }
        let samples = TileSamples {
            heights: (0..height_side * height_side)
                .map(|index| (index % 5) as f32 * 0.3)
                .collect(),
            layer_weights: Some(weights),
            ..TileSamples::default()
        };
        assert!(tiles.commit(request.key, request.revision, samples));
    }
    tiles.mesh();
    let changes = tiles.take_changes();
    let mut projector = HeightfieldProjector::default();
    projector
        .place(
            1,
            HeightfieldPlacement {
                origin: [0.0; 3],
                scale: 1.0,
                layer: RenderLayer::Scene,
                shadow_casting: ShadowCasting::Cast,
                visible: true,
            },
        )
        .unwrap();
    let materials = BTreeMap::from([(0, "material/ground".to_owned())]);
    let mut packed = 0;
    for key in changes.meshed {
        let mesh = tiles.mesh_of(key).unwrap();
        let grid = side * side;
        assert!(mesh.positions.len() / 3 > grid, "the tile has a skirt");
        let ops = projector
            .mesh(
                1,
                key,
                tiles.layout().origin(key),
                mesh,
                &materials,
                None,
                true,
            )
            .unwrap();
        for op in ops {
            if let RenderDiff::DefineStaticMesh { asset } = op {
                assert!(asset.payload.layer_weights.is_some());
                assert_eq!(asset.payload.validate(), Ok(()));
                pack_mesh_resources(&[asset.payload], MAX_MESH_RESOURCE_BYTES).unwrap();
                packed += 1;
            }
        }
    }
    assert!(packed > 1, "{packed} tiles packed");
}
