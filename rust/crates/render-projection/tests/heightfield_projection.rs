use std::collections::BTreeMap;

use render_model::{
    MeshPayloadDescriptor, MeshPayloadSource, RenderDiff, RenderLayer, ShadowCasting,
};
use render_projection::{HeightfieldPlacement, HeightfieldProjector};
use svc_mesh::heightfield::{HeightfieldLayout, HeightfieldRingSpec, TileSamples};
use svc_mesh::heightfield_tiles::HeightfieldTiles;
use svc_mesh::MAX_TERRAIN_LAYERS;

/// A weighted tile's asset holds its samples, shared with the tile, and comes
/// back whole from the JSON a scene snapshot keeps it in, its holes with it.
#[test]
fn a_weighted_tile_with_a_hole_is_its_samples_and_survives_a_snapshot() {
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
                .map(|index| match index {
                    40 => f32::NAN,
                    _ => (index % 5) as f32 * 0.3,
                })
                .collect(),
            layer_weights: Some(weights.into()),
            ..TileSamples::default()
        };
        assert!(tiles.commit(request.key, request.revision, samples));
    }
    tiles.page();
    let changes = tiles.take_changes();
    let mut projector = HeightfieldProjector::default();
    projector.place(
        1,
        HeightfieldPlacement {
            origin: [0.0; 3],
            scale: 1.0,
            layer: RenderLayer::Scene,
            shadow_casting: ShadowCasting::Cast,
            visible: true,
        },
    );
    let materials = BTreeMap::from([(0, "material/ground".to_owned())]);
    let mut carried = 0;
    for key in changes.paged {
        let page = tiles.page_of(key).unwrap();
        let ops = projector.page(
            1,
            key,
            tiles.layout().origin(key),
            page,
            &materials,
            None,
            true,
        );
        for op in ops {
            if let RenderDiff::DefineStaticMesh { asset } = op {
                assert!(asset.payload.layer_weights.is_some());
                assert_eq!(asset.payload.validate(), Ok(()));
                let MeshPayloadSource::Heightfield(source) = &asset.payload.source else {
                    panic!("a tile is its samples");
                };
                assert_eq!(source.heights.as_ptr(), page.heights().as_ptr());
                assert_eq!(source.coarser.is_some(), key.ring == 0);
                let json = serde_json::to_string(&asset.payload).unwrap();
                let back: MeshPayloadDescriptor = serde_json::from_str(&json).unwrap();
                assert_eq!(back, asset.payload);
                carried += 1;
            }
        }
    }
    assert!(carried > 1, "{carried} tiles carried");
}
