use super::*;
use svc_mesh::scatter::{surface_points, ChunkSurface, SurfaceSampling};

const FIELD: u64 = 1;
const GRASS: u32 = 3;

fn layout() -> VegetationLayout {
    VegetationLayout {
        tile_size: 16.0,
        tile_cells: 8,
        layer: RenderLayer::Scene,
        scale: 1.0,
    }
}

fn grass() -> VegetationLayer {
    VegetationLayer {
        mesh: "mesh/grass".into(),
        material_overrides: Vec::new(),
        shadow_casting: ShadowCasting::None,
        density: 1.0,
        grounds: 1,
        slope_limit_degrees: 45.0,
        align: 0.5,
        scale: [0.8, 1.2],
        tints: [[0.8; 3], [1.0; 3]],
        seed: 11,
        reach: 40.0,
        fade: 4.0,
        near: 0.0,
        near_fade: 0.0,
        maximum_instances: 1_000_000,
        lods: Vec::new(),
        lod_band: 0.0,
        lod_size_band: 0.0,
        casters: Vec::new(),
        thinning: ScatterThinning::default(),
        collider: None,
    }
}

fn fields(placements: u32) -> VegetationFields {
    let mut fields = VegetationFields::default();
    fields.create(FIELD, layout(), placements).unwrap();
    fields.set_layer(FIELD, GRASS, grass()).unwrap();
    fields
}

/// A tile's samples from a height function of world (x, z).
fn sampled(request: &VegetationRequest, height: impl Fn(f64, f64) -> f32) -> VegetationTileContent {
    let cells = layout().tile_cells as i64;
    let cell = layout().tile_size / cells as f64;
    let mut heights = Vec::new();
    for j in -1..=cells + 1 {
        for i in -1..=cells + 1 {
            heights.push(height(
                request.origin[0] + i as f64 * cell,
                request.origin[1] + j as f64 * cell,
            ));
        }
    }
    VegetationTileContent {
        samples: TileSamples {
            heights,
            ..TileSamples::default()
        },
        cover: None,
        records: Vec::new(),
    }
}

/// Settle, then wait for the field's placements on workers and settle again
/// until none waits; every settle's operations.
fn settle_placed(
    fields: &mut VegetationFields,
    placement: [f64; 3],
    focus: Option<[f64; 3]>,
) -> Vec<RenderDiff> {
    let mut operations = fields.settle(FIELD, placement, focus).unwrap();
    let mut settles = 1;
    while fields.readout(FIELD).unwrap().deferred > 0 {
        fields.wait_for_placement();
        operations.extend(fields.settle(FIELD, placement, focus).unwrap());
        settles += 1;
        assert!(settles < 1_000);
    }
    operations
}

/// Answer every request with `height`, then settle at `focus` until every
/// placement has landed.
fn fill(
    fields: &mut VegetationFields,
    focus: [f64; 3],
    height: impl Fn(f64, f64) -> f32,
) -> Vec<RenderDiff> {
    fields.settle(FIELD, [0.0; 3], Some(focus)).unwrap();
    for request in fields.requests(FIELD, 0) {
        let content = sampled(&request, &height);
        assert!(
            fields
                .commit(FIELD, (request.x, request.z), request.revision, content)
                .unwrap()
                .0
        );
    }
    settle_placed(fields, [0.0; 3], Some(focus))
}

fn patches(operations: &[RenderDiff]) -> Vec<&ScatterPatchDescriptor> {
    operations
        .iter()
        .filter_map(|operation| match operation {
            RenderDiff::CreateScatterPatch { patch, .. } => Some(patch),
            _ => None,
        })
        .collect()
}

fn destroyed(operations: &[RenderDiff]) -> usize {
    operations
        .iter()
        .filter(|operation| matches!(operation, RenderDiff::Destroy { .. }))
        .count()
}

#[test]
fn tiles_in_reach_are_asked_for_nearest_first_and_grow_their_density() {
    let mut fields = fields(1_000);
    fields
        .settle(FIELD, [0.0; 3], Some([8.0, 2.0, 8.0]))
        .unwrap();
    let requests = fields.requests(FIELD, 0);
    assert_eq!((requests[0].x, requests[0].z), (0, 0));
    let distance = |request: &VegetationRequest| {
        let gap = |low: f64| (low - 8.0).max(8.0 - (low + 16.0)).max(0.0);
        gap(request.origin[0]).hypot(gap(request.origin[1]))
    };
    assert!(requests
        .windows(2)
        .all(|pair| distance(&pair[0]) <= distance(&pair[1])));
    // Within the reach, widened by a selection step (a sixteenth of a tile).
    assert!(requests
        .iter()
        .all(|request| distance(request) <= 40.0 + 16.0 * VEGETATION_SELECTION_STEP));
    assert_eq!(fields.requests(FIELD, 3).len(), 3);

    let operations = fill(&mut fields, [8.0, 2.0, 8.0], |_, _| 2.0);
    let readout = fields.readout(FIELD).unwrap();
    assert_eq!(readout.pending_tiles, 0);
    assert_eq!(readout.patches as usize, patches(&operations).len());
    // A whole flat tile at one copy per square metre grows about its area.
    let tile = fields.patch_handle(FIELD, (0, 0), GRASS).unwrap();
    let held = operations
        .iter()
        .find_map(|operation| match operation {
            RenderDiff::CreateScatterPatch { handle, patch, .. } if *handle == tile => Some(patch),
            _ => None,
        })
        .unwrap();
    assert!(
        (230..=280).contains(&held.instances.len()),
        "{}",
        held.instances.len()
    );
    assert!(held
        .instances
        .iter()
        .all(|copy| (copy.translation[1] - 2.0).abs() < 1e-5
            && (0.0..=16.0).contains(&copy.translation[0])
            && (0.0..=16.0).contains(&copy.translation[2])));
    assert_eq!(held.fade.end, 40.0);
    assert_eq!(held.fade.start, 36.0);
    assert_eq!(readout.placed, readout.patches);
    // Nothing changed: nothing more to do.
    let again = fields
        .settle(FIELD, [0.0; 3], Some([8.0, 2.0, 8.0]))
        .unwrap();
    assert!(again.is_empty(), "{again:?}");
    assert_eq!(fields.readout(FIELD).unwrap().placed, 0);
}

#[test]
fn a_layer_grows_the_spots_voxel_scatter_grows_on_the_same_ground() {
    // Voxel scatter's spots on a flat square of ground with the same seed
    // and density: the same x and z, so one can hand copies to the other.
    let (positions, indices) = (
        vec![
            0.0, 2.0, 0.0, 0.0, 2.0, 16.0, 16.0, 2.0, 16.0, 16.0, 2.0, 0.0,
        ],
        vec![0, 1, 2, 0, 2, 3],
    );
    let surface = ChunkSurface {
        positions: &positions,
        indices: &indices,
        groups: &[(0, 0, 6)],
        origin: [0.0; 3],
        band: 1.0,
    };
    let mut voxel: Vec<[u32; 2]> = surface_points(
        &surface,
        &SurfaceSampling {
            density: 1.0,
            seed: 11,
            minimum_normal_y: 0.5,
        },
    )
    .iter()
    .map(|point| [point.position[0].to_bits(), point.position[2].to_bits()])
    .collect();
    let mut fields = fields(1_000);
    let operations = fill(&mut fields, [8.0, 2.0, 8.0], |_, _| 2.0);
    let tile = fields.patch_handle(FIELD, (0, 0), GRASS).unwrap();
    let mut grown: Vec<[u32; 2]> = operations
        .iter()
        .find_map(|operation| match operation {
            RenderDiff::CreateScatterPatch { handle, patch, .. } if *handle == tile => Some(patch),
            _ => None,
        })
        .unwrap()
        .instances
        .iter()
        .map(|copy| [copy.translation[0].to_bits(), copy.translation[2].to_bits()])
        .collect();
    voxel.sort_unstable();
    grown.sort_unstable();
    // The square's far edges hold spots voxel scatter keeps and the next
    // tile owns; within the tile they agree.
    voxel.retain(|spot| f32::from_bits(spot[0]) < 16.0 && f32::from_bits(spot[1]) < 16.0);
    assert_eq!(voxel, grown);
}

#[test]
fn copies_stand_on_the_surface_a_heightfield_of_the_lattice_draws() {
    let hills = |x: f64, z: f64| (2.0 + (x * 0.3).sin() * 1.5 + (z * 0.2).cos()) as f32;
    let mut fields = fields(1_000);
    let operations = fill(&mut fields, [8.0, 2.0, 8.0], hills);
    let request = VegetationRequest {
        x: 0,
        z: 0,
        revision: 0,
        origin: [0.0, 0.0],
    };
    let heightfield = fields.fields[&FIELD].heightfield.clone();
    let surface = TileSurface::new(&heightfield, 0, sampled(&request, hills).samples);
    let tile = fields.patch_handle(FIELD, (0, 0), GRASS).unwrap();
    let copies = operations
        .iter()
        .find_map(|operation| match operation {
            RenderDiff::CreateScatterPatch { handle, patch, .. } if *handle == tile => Some(patch),
            _ => None,
        })
        .unwrap();
    assert!(!copies.instances.is_empty());
    for copy in &copies.instances {
        let [x, y, z] = copy.translation;
        let (drawn, _) = surface.surface(f64::from(x), f64::from(z)).unwrap();
        assert!((y - drawn).abs() < 1e-4, "{y} {drawn}");
    }
}

#[test]
fn an_edit_samples_and_places_again_only_the_tiles_it_touches() {
    let mut fields = fields(1_000);
    fill(&mut fields, [8.0, 2.0, 8.0], |_, _| 2.0);
    let before = fields.readout(FIELD).unwrap();
    let edited = fields.patch_handle(FIELD, (1, 0), GRASS).unwrap();
    fields.invalidate(FIELD, [20.0, 4.0], [22.0, 6.0]).unwrap();
    let requests = fields.requests(FIELD, 0);
    assert_eq!(requests.len(), 1);
    assert_eq!((requests[0].x, requests[0].z), (1, 0));
    // Until the new samples land, the tile draws what it had.
    let waiting = fields.settle(FIELD, [0.0; 3], None).unwrap();
    assert!(waiting.is_empty());
    assert_eq!(fields.readout(FIELD).unwrap().pending_tiles, 1);
    let content = sampled(&requests[0], |x, _| if x < 24.0 { 3.0 } else { 2.0 });
    assert!(
        fields
            .commit(FIELD, (1, 0), requests[0].revision, content)
            .unwrap()
            .0
    );
    // Placed on a worker: until it lands, the tile draws what it had.
    let placing = fields.settle(FIELD, [0.0; 3], None).unwrap();
    assert!(placing.is_empty(), "{placing:?}");
    assert_eq!(fields.readout(FIELD).unwrap().deferred, 1);
    fields.wait_for_placement();
    let operations = fields.settle(FIELD, [0.0; 3], None).unwrap();
    assert_eq!(destroyed(&operations), 1);
    assert_eq!(patches(&operations).len(), 1);
    assert!(operations
        .iter()
        .any(|operation| matches!(operation, RenderDiff::Destroy { handle } if *handle == edited)));
    let after = fields.readout(FIELD).unwrap();
    assert_eq!(after.placed, 1);
    assert_eq!(after.invalidated_tiles, 1);
    assert_eq!(after.replaced_patches, 1);
    assert_eq!(after.patches, before.patches);
}

#[test]
fn a_commit_for_an_old_revision_is_ignored() {
    let mut fields = fields(1_000);
    fields
        .settle(FIELD, [0.0; 3], Some([8.0, 2.0, 8.0]))
        .unwrap();
    let request = fields.requests(FIELD, 1)[0];
    fields.invalidate(FIELD, [0.0, 0.0], [1.0, 1.0]).unwrap();
    let content = sampled(&request, |_, _| 2.0);
    assert!(
        !fields
            .commit(
                FIELD,
                (request.x, request.z),
                request.revision,
                content.clone()
            )
            .unwrap()
            .0
    );
    let renewed = fields.requests(FIELD, 1)[0];
    assert_ne!(renewed.revision, request.revision);
    assert!(
        fields
            .commit(FIELD, (renewed.x, renewed.z), renewed.revision, content)
            .unwrap()
            .0
    );
}

#[test]
fn a_layer_budget_goes_to_the_nearest_tiles_and_the_rest_are_counted() {
    let mut fields = fields(1_000);
    fields
        .set_layer(
            FIELD,
            GRASS,
            VegetationLayer {
                maximum_instances: 600,
                ..grass()
            },
        )
        .unwrap();
    fill(&mut fields, [8.0, 2.0, 8.0], |_, _| 2.0);
    let readout = fields.readout(FIELD).unwrap();
    assert!(readout.instances <= 600);
    assert!(readout.over_budget > 0);
    assert!(fields.patch_handle(FIELD, (0, 0), GRASS).is_some());
    assert!(fields.patch_handle(FIELD, (-2, -2), GRASS).is_none());
}

#[test]
fn placement_beyond_the_placements_at_once_waits_and_is_counted() {
    let mut fields = fields(2);
    fields
        .settle(FIELD, [0.0; 3], Some([8.0, 2.0, 8.0]))
        .unwrap();
    for request in fields.requests(FIELD, 0) {
        let content = sampled(&request, |_, _| 2.0);
        fields
            .commit(FIELD, (request.x, request.z), request.revision, content)
            .unwrap();
    }
    let tiles = fields.fields[&FIELD].tiles.len();
    // The settle hands two placements to workers and draws nothing new.
    let first = fields.settle(FIELD, [0.0; 3], None).unwrap();
    assert!(patches(&first).is_empty());
    let readout = fields.readout(FIELD).unwrap();
    assert_eq!((readout.placed, readout.deferred as usize), (0, tiles));
    assert_eq!(fields.fields[&FIELD].placing.len(), 2);
    // Each settle takes in what landed and starts as many again.
    fields.wait_for_placement();
    let second = fields.settle(FIELD, [0.0; 3], None).unwrap();
    assert_eq!(patches(&second).len(), 2);
    let readout = fields.readout(FIELD).unwrap();
    assert_eq!((readout.placed, readout.deferred as usize), (2, tiles - 2));
    assert_eq!(fields.fields[&FIELD].placing.len(), 2);
    settle_placed(&mut fields, [0.0; 3], None);
    assert_eq!(fields.readout(FIELD).unwrap().patches as usize, tiles);
}

#[test]
fn landed_placements_are_the_copies_placing_makes_in_order() {
    // However many are placed at once, and so whichever order they land
    // in, each patch holds the copies `place` makes of its tile, in order.
    let hills = |x: f64, z: f64| (2.0 + (x * 0.3).sin() * 1.5 + (z * 0.2).cos()) as f32;
    for at_once in [1, 1_000] {
        let mut fields = fields(at_once);
        fields
            .set_layer(
                FIELD,
                7,
                VegetationLayer {
                    density: 0.3,
                    seed: 5,
                    ..grass()
                },
            )
            .unwrap();
        let operations = fill(&mut fields, [8.0, 2.0, 8.0], hills);
        let retained = &fields.fields[&FIELD];
        let mut compared = 0;
        for (&tile, held) in &retained.tiles {
            let content = held.content.as_ref().unwrap();
            for (&key, patch) in &held.patches {
                let made = place(
                    &layout(),
                    tile,
                    content,
                    key,
                    &retained.layers[&key].0,
                    &[],
                    None,
                );
                let drawn = operations
                    .iter()
                    .find_map(|operation| match operation {
                        RenderDiff::CreateScatterPatch {
                            handle,
                            patch: drawn,
                            ..
                        } if *handle == patch.handle => Some(drawn),
                        _ => None,
                    })
                    .unwrap();
                assert_eq!(drawn.instances, made, "{tile:?} layer {key}");
                compared += 1;
            }
        }
        assert_eq!(compared, fields.readout(FIELD).unwrap().patches);
        assert!(compared > 20, "{compared}");
    }
}

#[test]
fn a_placement_for_samples_replaced_while_it_was_placed_is_dropped() {
    let mut fields = fields(1_000);
    fill(&mut fields, [8.0, 2.0, 8.0], |_, _| 2.0);
    fields.invalidate(FIELD, [1.0, 1.0], [2.0, 2.0]).unwrap();
    let request = fields.requests(FIELD, 0)[0];
    let high = sampled(&request, |_, _| 3.0);
    assert!(
        fields
            .commit(FIELD, (0, 0), request.revision, high)
            .unwrap()
            .0
    );
    fields.settle(FIELD, [0.0; 3], None).unwrap();
    // Sampled again while the first placement is on a worker: only the
    // latest samples' copies land.
    fields.invalidate(FIELD, [1.0, 1.0], [2.0, 2.0]).unwrap();
    let request = fields.requests(FIELD, 0)[0];
    let higher = sampled(&request, |_, _| 4.0);
    assert!(
        fields
            .commit(FIELD, (0, 0), request.revision, higher)
            .unwrap()
            .0
    );
    let operations = settle_placed(&mut fields, [0.0; 3], None);
    let created = patches(&operations);
    assert_eq!(created.len(), 1);
    assert!(created[0]
        .instances
        .iter()
        .all(|copy| (copy.translation[1] - 4.0).abs() < 1e-5));
    assert_eq!(fields.readout(FIELD).unwrap().replaced_patches, 1);
}

#[test]
fn ground_classes_and_cover_choose_and_thin_the_spots() {
    let mut fields = fields(1_000);
    fields
        .settle(FIELD, [0.0; 3], Some([8.0, 2.0, 8.0]))
        .unwrap();
    let side = (layout().tile_cells + 1) as usize;
    for request in fields.requests(FIELD, 0) {
        let mut content = sampled(&request, |_, _| 2.0);
        // Tile (0, 0) is stone (class 1) on its left half; tile (1, 0) has
        // half cover; tile (0, 1) none.
        if (request.x, request.z) == (0, 0) {
            content.samples.materials = Some(
                (0..side * side)
                    .map(|at| u32::from(at % side < 4))
                    .collect(),
            );
        }
        if (request.x, request.z) == (1, 0) {
            content.cover = Some(vec![0.5; side * side]);
        }
        if (request.x, request.z) == (0, 1) {
            content.cover = Some(vec![0.0; side * side]);
        }
        fields
            .commit(FIELD, (request.x, request.z), request.revision, content)
            .unwrap();
    }
    let operations = settle_placed(&mut fields, [0.0; 3], None);
    let copies = |tile: (i64, i64)| {
        fields.patch_handle(FIELD, tile, GRASS).map_or(0, |wanted| {
            operations
                .iter()
                .find_map(|operation| match operation {
                    RenderDiff::CreateScatterPatch { handle, patch, .. } if *handle == wanted => {
                        Some(patch.instances.len())
                    }
                    _ => None,
                })
                .unwrap()
        })
    };
    let whole = copies((-1, 0));
    assert!(
        (60..=200).contains(&(whole - copies((0, 0)))),
        "{whole} {}",
        copies((0, 0))
    );
    let half = copies((1, 0));
    assert!(
        half > whole / 3 && half < whole * 2 / 3,
        "{half} of {whole}"
    );
    assert_eq!(copies((0, 1)), 0);
    assert!(fields.patch_handle(FIELD, (0, 1), GRASS).is_none());
}

#[test]
fn records_stand_in_their_layer_as_given() {
    let mut fields = fields(1_000);
    fields
        .set_layer(
            FIELD,
            7,
            VegetationLayer {
                density: 0.0,
                align: 0.0,
                ..grass()
            },
        )
        .unwrap();
    fields
        .settle(FIELD, [0.0; 3], Some([8.0, 2.0, 8.0]))
        .unwrap();
    for request in fields.requests(FIELD, 0) {
        let mut content = sampled(&request, |_, _| 2.0);
        if (request.x, request.z) == (0, 0) {
            content.records = vec![
                VegetationRecord {
                    layer: 7,
                    position: [3.0, 2.0, 5.0],
                    yaw: std::f32::consts::FRAC_PI_2,
                    scale: 2.5,
                },
                VegetationRecord {
                    layer: 99,
                    position: [4.0, 2.0, 5.0],
                    yaw: 0.0,
                    scale: 1.0,
                },
            ];
        }
        fields
            .commit(FIELD, (request.x, request.z), request.revision, content)
            .unwrap();
    }
    let operations = settle_placed(&mut fields, [0.0; 3], None);
    let tree = fields.patch_handle(FIELD, (0, 0), 7).unwrap();
    let placed = operations
        .iter()
        .find_map(|operation| match operation {
            RenderDiff::CreateScatterPatch { handle, patch, .. } if *handle == tree => Some(patch),
            _ => None,
        })
        .unwrap();
    assert_eq!(placed.instances.len(), 1);
    let copy = placed.instances[0];
    assert_eq!(copy.translation, [3.0, 2.0, 5.0]);
    assert_eq!(copy.scale, 2.5);
    let half = std::f32::consts::FRAC_PI_4;
    assert!((copy.rotation[1] - half.sin()).abs() < 1e-6);
    assert!((copy.rotation[3] - half.cos()).abs() < 1e-6);
    // A record of a layer the field lacks grows nothing.
    assert!(fields.patch_handle(FIELD, (1, 0), 7).is_none());
}

#[test]
fn moving_away_drops_far_tiles_and_asks_for_new_ones() {
    let mut fields = fields(1_000);
    fill(&mut fields, [8.0, 2.0, 8.0], |_, _| 2.0);
    let held = fields.fields[&FIELD].tiles.len();
    let operations = fields
        .settle(FIELD, [0.0; 3], Some([200.0, 2.0, 8.0]))
        .unwrap();
    assert_eq!(destroyed(&operations), held);
    let requests = fields.requests(FIELD, 0);
    assert!(!requests.is_empty());
    assert!(requests.iter().all(|request| request.x >= 9));
    // Coming back within the hysteresis keeps what it holds.
    let mut fields = self::fields(1_000);
    fill(&mut fields, [8.0, 2.0, 8.0], |_, _| 2.0);
    let operations = fields
        .settle(FIELD, [0.0; 3], Some([10.0, 2.0, 8.0]))
        .unwrap();
    assert_eq!(destroyed(&operations), 0);
}

#[test]
fn the_near_band_skips_tiles_the_cut_hides_and_fades_in_past_it() {
    let mut fields = fields(1_000);
    fields
        .set_layer(
            FIELD,
            GRASS,
            VegetationLayer {
                near: 20.0,
                near_fade: 2.0,
                ..grass()
            },
        )
        .unwrap();
    let operations = fill(&mut fields, [8.0, 2.0, 8.0], |_, _| 2.0);
    // The focus's own tile lies wholly within the cut.
    assert!(fields.patch_handle(FIELD, (0, 0), GRASS).is_none());
    let created = patches(&operations);
    assert!(!created.is_empty());
    assert!(created
        .iter()
        .all(|patch| patch.fade.near_start == 20.0 && patch.fade.near_end == 22.0));
    // From above, every copy is past the cut: the near tile grows.
    let operations = settle_placed(&mut fields, [0.0; 3], Some([8.0, 24.0, 8.0]));
    assert!(fields.patch_handle(FIELD, (0, 0), GRASS).is_some());
    assert!(!patches(&operations).is_empty());
}

#[test]
fn removing_a_layer_or_the_field_removes_what_it_drew() {
    let mut fields = fields(1_000);
    fill(&mut fields, [8.0, 2.0, 8.0], |_, _| 2.0);
    let drawn = fields.readout(FIELD).unwrap().patches as usize;
    let operations = fields.remove_layer(FIELD, GRASS).unwrap();
    assert_eq!(destroyed(&operations), drawn);
    let operations = fields.destroy(FIELD);
    assert_eq!(destroyed(&operations), 1);
    assert!(fields.readout(FIELD).is_none());
}

#[test]
fn refuses_layers_and_samples_only_where_placing_would_not_end_or_break() {
    assert_eq!(grass().validate(), Ok(None));
    for refused in [
        VegetationLayer {
            density: 100.0,
            ..grass()
        },
        VegetationLayer {
            density: f32::INFINITY,
            ..grass()
        },
        VegetationLayer {
            reach: f32::INFINITY,
            ..grass()
        },
        VegetationLayer {
            scale: [0.8, f32::NAN],
            ..grass()
        },
        VegetationLayer {
            align: f32::NAN,
            ..grass()
        },
        // A fade or thinning that is not finite would draw NaN copies.
        VegetationLayer {
            fade: f32::INFINITY,
            ..grass()
        },
        VegetationLayer {
            near_fade: f32::NAN,
            ..grass()
        },
        VegetationLayer {
            thinning: ScatterThinning {
                points: vec![[20.0, 1.0], [f32::INFINITY, 0.5]],
                max_scale: 2.0,
            },
            ..grass()
        },
    ] {
        assert!(refused.validate().is_err(), "{refused:?}");
    }
    for (taken, perceived) in [
        (
            VegetationLayer {
                near: 30.0,
                near_fade: 8.0,
                ..grass()
            },
            VegetationLayerError::Distances,
        ),
        (
            VegetationLayer {
                density: -1.0,
                ..grass()
            },
            VegetationLayerError::Density,
        ),
        (
            VegetationLayer {
                tints: [[-0.5; 3], [1.0; 3]],
                ..grass()
            },
            VegetationLayerError::Tint,
        ),
        (
            VegetationLayer {
                lods: vec![
                    ScatterLod {
                        asset: "mesh/grass-far".into(),
                        material_overrides: Vec::new(),
                        start: 10.0,
                        size: 0.0,
                        impostor: None,
                    };
                    4
                ],
                ..grass()
            },
            VegetationLayerError::Detail,
        ),
    ] {
        assert_eq!(taken.validate(), Ok(Some(perceived)));
    }
    let mut fields = fields(1_000);
    fields
        .settle(FIELD, [0.0; 3], Some([8.0, 2.0, 8.0]))
        .unwrap();
    let request = fields.requests(FIELD, 1)[0];
    let mut content = sampled(&request, |_, _| 2.0);
    content.samples.heights.pop();
    assert!(matches!(
        fields.commit(FIELD, (request.x, request.z), request.revision, content),
        Err(VegetationError::SampleCount { .. })
    ));
    let mut content = sampled(&request, |_, _| 2.0);
    content.records = vec![VegetationRecord {
        layer: GRASS,
        position: [1.0, f32::NAN, 1.0],
        yaw: 0.0,
        scale: 1.0,
    }];
    assert_eq!(
        fields.commit(FIELD, (request.x, request.z), request.revision, content),
        Err(VegetationError::Value)
    );
    // A ground class past 63 is no layer's, a cover past 1 keeps every
    // spot and a record of no scale is perceived: the tile is taken.
    let mut content = sampled(&request, |_, _| 2.0);
    content.samples.materials = Some(vec![64; 81]);
    content.cover = Some(vec![1.5; 81]);
    content.records = vec![VegetationRecord {
        layer: GRASS,
        position: [1.0, 2.0, 1.0],
        yaw: 0.0,
        scale: 0.0,
    }];
    assert_eq!(
        fields.commit(FIELD, (request.x, request.z), request.revision, content),
        Ok((true, Some(VegetationError::Value)))
    );
    let operations = settle_placed(&mut fields, [0.0; 3], Some([8.0, 2.0, 8.0]));
    let copies: usize = patches(&operations)
        .iter()
        .map(|patch| patch.instances.len())
        .sum();
    assert_eq!(copies, 1, "the record alone");
}

#[test]
fn a_rebase_moves_the_root_and_nothing_else() {
    let mut fields = fields(1_000);
    fill(&mut fields, [8.0, 2.0, 8.0], |_, _| 2.0);
    // The world's origin moved 1000 m: the root stands at −1000 in the
    // scene and the focus is the same world point.
    let operations = fields
        .settle(FIELD, [-1000.0, 0.0, 0.0], Some([8.0, 2.0, 8.0]))
        .unwrap();
    assert_eq!(operations.len(), 1);
    assert!(matches!(
        &operations[0],
        RenderDiff::Update { transform: Some(transform), .. }
            if transform.translation == [-1000.0, 0.0, 0.0]
    ));
}

#[test]
fn a_hidden_field_hides_its_root_and_holds_its_tiles() {
    let mut fields = fields(1_000);
    fill(&mut fields, [8.0, 2.0, 8.0], |_, _| 2.0);
    let root = fields.fields[&FIELD].root.unwrap();
    let held = held(&fields);
    fields.set_visible(FIELD, false).unwrap();
    fields.set_visible(FIELD, false).unwrap();
    assert!(!fields.readout(FIELD).unwrap().visible);
    // Its focus 2 km below the ground: hidden, it holds still, and the
    // settle hides its root.
    let hidden = fields
        .settle(FIELD, [0.0; 3], Some([8.0, -2048.0, 8.0]))
        .unwrap();
    assert!(
        matches!(
            hidden[..],
            [RenderDiff::Update { handle, visible: Some(false), transform: None, .. }] if handle == root
        ),
        "{hidden:?}"
    );
    assert!(fields.requests(FIELD, 0).is_empty());
    assert_eq!(self::held(&fields), held);
    // Shown again, it draws what it held.
    fields.set_visible(FIELD, true).unwrap();
    let shown = fields
        .settle(FIELD, [0.0; 3], Some([8.0, 2.0, 8.0]))
        .unwrap();
    assert!(
        matches!(
            shown[..],
            [RenderDiff::Update { handle, visible: Some(true), transform: None, .. }] if handle == root
        ),
        "{shown:?}"
    );
    assert!(fields.readout(FIELD).unwrap().visible);
}

#[test]
fn a_field_hidden_before_it_settles_creates_its_root_hidden() {
    let mut fields = fields(1_000);
    fields.set_visible(FIELD, false).unwrap();
    let operations = fields.settle(FIELD, [0.0; 3], None).unwrap();
    assert!(matches!(
        &operations[..],
        [RenderDiff::Create { node, .. }] if !node.visible
    ));
}

/// Fill every waiting tile flat and settle at `focus`, returning the field's
/// patches by tile after.
fn walk_to(fields: &mut VegetationFields, focus: [f64; 3]) -> Vec<RenderDiff> {
    let mut operations = fields.settle(FIELD, [0.0; 3], Some(focus)).unwrap();
    for request in fields.requests(FIELD, 0) {
        let content = sampled(&request, |_, _| 2.0);
        fields
            .commit(FIELD, (request.x, request.z), request.revision, content)
            .unwrap();
    }
    operations.extend(settle_placed(fields, [0.0; 3], Some(focus)));
    operations
}

fn held(fields: &VegetationFields) -> std::collections::BTreeSet<(i64, i64)> {
    (-8..8)
        .flat_map(|x| (-8..8).map(move |z| (x, z)))
        .filter(|&tile| fields.patch_handle(FIELD, tile, GRASS).is_some())
        .collect()
}

#[test]
fn a_settle_with_nothing_changed_chooses_nothing_again() {
    let mut fields = fields(1_000);
    fill(&mut fields, [8.0, 2.0, 8.0], |_, _| 2.0);
    let before = fields.readout(FIELD).unwrap();
    // Still, and moving within a step: nothing to do.
    for focus in [[8.0, 2.0, 8.0], [8.5, 2.0, 8.3]] {
        let operations = fields.settle(FIELD, [0.0; 3], Some(focus)).unwrap();
        assert!(operations.is_empty(), "{operations:?}");
    }
    let still = fields.readout(FIELD).unwrap();
    assert_eq!(still.settles_skipped, before.settles_skipped + 2);
    assert_eq!(still.settles_reselected, before.settles_reselected);
    assert_eq!(
        (still.patches, still.instances),
        (before.patches, before.instances)
    );
    // Past a step it chooses again; so it does after a change.
    fields
        .settle(FIELD, [0.0; 3], Some([10.0, 2.0, 8.0]))
        .unwrap();
    assert_eq!(
        fields.readout(FIELD).unwrap().settles_reselected,
        before.settles_reselected + 1
    );
    fields.invalidate(FIELD, [0.0, 0.0], [1.0, 1.0]).unwrap();
    fields
        .settle(FIELD, [0.0; 3], Some([10.0, 2.0, 8.0]))
        .unwrap();
    assert_eq!(
        fields.readout(FIELD).unwrap().settles_reselected,
        before.settles_reselected + 2
    );
    let mut sparser = grass();
    sparser.density *= 0.5;
    fields.set_layer(FIELD, GRASS, sparser).unwrap();
    fields
        .settle(FIELD, [0.0; 3], Some([10.0, 2.0, 8.0]))
        .unwrap();
    assert_eq!(
        fields.readout(FIELD).unwrap().settles_reselected,
        before.settles_reselected + 3
    );
}

#[test]
fn a_field_whose_step_passes_its_margin_drains_its_requests_and_keeps_its_fringe() {
    // A step of 1 m against a 5 m reach: a tile 5.75 m away is asked for
    // (within reach and step) and must be kept once it arrives.
    let mut fields = VegetationFields::default();
    fields.create(FIELD, layout(), 1_000).unwrap();
    let mut short = grass();
    (short.reach, short.fade) = (5.0, 1.0);
    fields.set_layer(FIELD, GRASS, short).unwrap();
    let focus = [10.25, 2.0, 8.0];
    let fringe = (1, 0);
    walk_to(&mut fields, focus);
    assert!(fields.requests(FIELD, 0).is_empty());
    let readout = fields.readout(FIELD).unwrap();
    assert_eq!(readout.pending_tiles, 0);
    let retained = &fields.fields[&FIELD];
    assert!((retained.flat_distance(focus, fringe) - 5.75).abs() < 1e-9);
    assert!(retained.tiles[&fringe].content.is_some());
    // Still: every settle is skipped.
    for _ in 0..3 {
        assert!(fields
            .settle(FIELD, [0.0; 3], Some(focus))
            .unwrap()
            .is_empty());
    }
    let still = fields.readout(FIELD).unwrap();
    assert_eq!(still.settles_skipped, readout.settles_skipped + 3);
    assert_eq!(still.settles_reselected, readout.settles_reselected);
    // Within a step toward it, the fringe tile's content is still there.
    let nearer = [11.15, 2.0, 8.0];
    fields.settle(FIELD, [0.0; 3], Some(nearer)).unwrap();
    let moved = fields.readout(FIELD).unwrap();
    assert_eq!(moved.settles_skipped, still.settles_skipped + 1);
    let retained = &fields.fields[&FIELD];
    assert!(retained.flat_distance(nearer, fringe) <= 5.0);
    assert!(retained.tiles[&fringe].content.is_some());
    assert!(fields.requests(FIELD, 0).is_empty());
}

#[test]
fn a_field_walked_in_small_steps_holds_what_a_field_settled_there_holds() {
    // Walked across 30 m in half-step moves, the field holds every tile
    // layer a fresh field settled at the end holds, and nothing past the
    // widened reach.
    let mut walked = fields(1_000);
    let mut fresh = fields(1_000);
    let end = [38.0, 2.0, 8.0];
    let mut x = 8.0;
    while x < end[0] {
        walk_to(&mut walked, [x, 2.0, 8.0]);
        x += 0.5;
    }
    walk_to(&mut walked, end);
    walk_to(&mut fresh, end);
    let (walked, fresh_tiles) = (held(&walked), held(&fresh));
    assert!(
        fresh_tiles.is_subset(&walked),
        "fresh {fresh_tiles:?}, walked {walked:?}"
    );
    let reach = f64::from(grass().reach) * VEGETATION_HYSTERESIS + 16.0 * VEGETATION_SELECTION_STEP;
    let retained = &fresh.fields[&FIELD];
    for tile in &walked {
        assert!(retained.flat_distance(end, *tile) <= reach, "{tile:?}");
    }
}

#[test]
fn a_backdrop_field_roots_in_the_backdrop_scaled_and_gives_its_bands_in_layer_units() {
    // Tiles, reach and fade in field units (metres), drawn at 1:1000.
    let mut fields = VegetationFields::default();
    fields
        .create(
            FIELD,
            VegetationLayout {
                layer: RenderLayer::Backdrop,
                scale: 0.001,
                ..layout()
            },
            1_000,
        )
        .unwrap();
    let mut layer = grass();
    layer.thinning = ScatterThinning {
        points: vec![[10.0, 1.0], [30.0, 0.5]],
        max_scale: 2.0,
    };
    fields.set_layer(FIELD, GRASS, layer).unwrap();
    let mut operations = fields.settle(FIELD, [5.0, 0.0, 0.0], None).unwrap();
    operations.extend(fill(&mut fields, [8.0, 2.0, 8.0], |_, _| 2.0));
    let root = operations
        .iter()
        .find_map(|operation| match operation {
            RenderDiff::Create {
                parent: None, node, ..
            } => Some(node),
            _ => None,
        })
        .expect("the field's root");
    assert_eq!(root.layer, RenderLayer::Backdrop);
    assert_eq!(root.transform.scale, [0.001; 3]);
    let patch = patches(&operations)[0];
    // Reach 40 and fade 4 field units: 0.036 to 0.04 layer units.
    assert!((patch.fade.start - 0.036).abs() < 1e-6, "{:?}", patch.fade);
    assert!((patch.fade.end - 0.04).abs() < 1e-6, "{:?}", patch.fade);
    let points = &patch.thinning.points;
    assert!((points[0][0] - 0.01).abs() < 1e-6 && (points[1][0] - 0.03).abs() < 1e-6);
    assert_eq!((points[1][1], patch.thinning.max_scale), (0.5, 2.0));
    // A scale that is not above 0 is taken and perceived; one that is not
    // finite is refused.
    for (scale, created) in [
        (0.0, Ok(Some(VegetationError::Layout))),
        (f64::NAN, Err(VegetationError::Layout)),
    ] {
        assert_eq!(
            fields.create(2, VegetationLayout { scale, ..layout() }, 1),
            created
        );
    }
}

/// Every patch a field draws, by tile and layer: its generations and the
/// copies its last creation gave the renderer; its bare entries; what it is
/// placing; and its readout's counts.
type Drawn = (
    BTreeMap<((i64, i64), u32), ([u64; 2], Vec<ScatterInstance>)>,
    BTreeMap<((i64, i64), u32), ([u64; 2], u32)>,
    Vec<VegetationSlot>,
    [u64; 12],
);

/// Apply `operations` to `scene` (patch handles to their copies) and read
/// the field's drawn state through it.
fn drawn(
    fields: &VegetationFields,
    scene: &mut HashMap<RenderHandle, Vec<ScatterInstance>>,
    operations: Vec<RenderDiff>,
) -> Drawn {
    for operation in operations {
        match operation {
            RenderDiff::CreateScatterPatch { handle, patch, .. } => {
                scene.insert(handle, patch.instances);
            }
            RenderDiff::Destroy { handle } => {
                scene.remove(&handle);
            }
            _ => {}
        }
    }
    let retained = &fields.fields[&FIELD];
    let mut patches = BTreeMap::new();
    let mut bare = BTreeMap::new();
    for (&tile, held) in &retained.tiles {
        for (&key, patch) in &held.patches {
            patches.insert(
                (tile, key),
                (patch.generations, scene[&patch.handle].clone()),
            );
        }
        for (&key, entry) in &held.bare {
            bare.insert((tile, key), *entry);
        }
    }
    let r = fields.readout(FIELD).unwrap();
    let counts = [
        u64::from(r.tiles),
        u64::from(r.pending_tiles),
        u64::from(r.patches),
        r.instances,
        u64::from(r.over_budget),
        u64::from(r.deferred),
        u64::from(r.placed),
        r.placed_instances,
        r.invalidated_tiles,
        r.replaced_patches,
        r.sample_bytes,
        r.settles_reselected,
    ];
    (
        patches,
        bare,
        retained.placing.keys().copied().collect(),
        counts,
    )
}

#[test]
fn a_choice_patched_after_landings_draws_what_a_choice_from_scratch_draws() {
    // One field patches its choice as placements land, the other chooses
    // from scratch every time; both are given the same work, two
    // placements at a time, and must draw the same after every settle.
    let make = |full_choices: bool| {
        let mut fields = VegetationFields {
            full_choices,
            ..VegetationFields::default()
        };
        fields.create(FIELD, layout(), 2).unwrap();
        fields.set_layer(FIELD, GRASS, grass()).unwrap();
        // A budget that leaves the farther tiles out.
        let shrubs = VegetationLayer {
            mesh: "mesh/shrub".into(),
            density: 0.5,
            seed: 23,
            maximum_instances: 700,
            ..grass()
        };
        fields.set_layer(FIELD, 5, shrubs).unwrap();
        // Records alone, and a layer cut near the focus.
        let trees = VegetationLayer {
            mesh: "mesh/tree".into(),
            density: 0.0,
            ..grass()
        };
        fields.set_layer(FIELD, 7, trees).unwrap();
        let far = VegetationLayer {
            mesh: "mesh/far".into(),
            density: 0.2,
            seed: 31,
            near: 12.0,
            near_fade: 2.0,
            ..grass()
        };
        fields.set_layer(FIELD, 9, far).unwrap();
        fields
    };
    let hills = |x: f64, z: f64| (2.0 + (x * 0.21).sin() * 3.0 + (z * 0.13).cos() * 2.0) as f32;
    let side = (layout().tile_cells + 1) as usize;
    // Raised ground thins to a tenth: re-sampled near tiles give up their
    // budget to the farther ones it left out.
    let sample = |request: &VegetationRequest, raised: f32| {
        let mut content = sampled(request, |x, z| hills(x, z) + raised);
        let thinned = raised > 0.0 && request.x.abs() <= 1 && request.z.abs() <= 1;
        content.samples.materials = Some(
            (0..side * side)
                .map(|at| u32::from((at + request.x.unsigned_abs() as usize).is_multiple_of(7)))
                .collect(),
        );
        if thinned {
            content.cover = Some(vec![0.1; side * side]);
        } else if request.z.rem_euclid(2) == 1 {
            content.cover = Some(vec![0.6; side * side]);
        }
        if (request.x + request.z).rem_euclid(3) == 0 {
            content.records = vec![VegetationRecord {
                layer: 7,
                position: [
                    4.0,
                    hills(request.origin[0] + 4.0, request.origin[1] + 4.0),
                    4.0,
                ],
                yaw: 0.3,
                scale: 1.5,
            }];
        }
        content
    };
    let mut patched = make(false);
    let mut full = make(true);
    let mut scenes = [HashMap::new(), HashMap::new()];
    let mut steps = 0;
    let mut settle_both = |patched: &mut VegetationFields,
                           full: &mut VegetationFields,
                           focus: [f64; 3],
                           raised: f32| {
        let operations = [
            patched.settle(FIELD, [0.0; 3], Some(focus)).unwrap(),
            full.settle(FIELD, [0.0; 3], Some(focus)).unwrap(),
        ];
        for fields in [&mut *patched, &mut *full] {
            for request in fields.requests(FIELD, 0) {
                let content = sample(&request, raised);
                fields
                    .commit(FIELD, (request.x, request.z), request.revision, content)
                    .unwrap();
            }
        }
        let [a, b] = operations;
        let [scene_a, scene_b] = &mut scenes;
        let (left, right) = (drawn(patched, scene_a, a), drawn(full, scene_b, b));
        assert_eq!(left, right, "after {steps} settles");
        steps += 1;
    };
    // Landings at a still focus, then within a step of it, then a sample
    // replaced, then a step away, each followed by landings to the end.
    let still = [8.0, 2.0, 8.0];
    let within = [8.6, 2.0, 8.2];
    let moved = [14.0, 2.0, 9.0];
    for (focus, raised) in [(still, 0.0), (within, 0.0), (within, 0.5), (moved, 0.5)] {
        if raised > 0.0 && focus == within {
            for fields in [&mut patched, &mut full] {
                fields
                    .invalidate(FIELD, [-16.0, -16.0], [31.0, 31.0])
                    .unwrap();
            }
        }
        for _ in 0..400 {
            settle_both(&mut patched, &mut full, focus, raised);
            let waiting = |fields: &VegetationFields| {
                let readout = fields.readout(FIELD).unwrap();
                readout.deferred + readout.pending_tiles
            };
            if waiting(&patched) == 0
                && waiting(&full) == 0
                && patched.fields[&FIELD].landed.is_empty()
            {
                break;
            }
            patched.wait_for_placement();
            full.wait_for_placement();
        }
    }
    let readout = patched.readout(FIELD).unwrap();
    assert!(readout.over_budget > 0, "the shrubs' budget binds");
    assert!(readout.patches > 30, "{}", readout.patches);
    assert!(patched.patched_choices > 20, "{}", patched.patched_choices);
    assert_eq!(full.patched_choices, 0);
}

#[test]
fn a_colliding_layer_keeps_its_placed_copies_within_its_collider_reach() {
    let trunk = VegetationCollider {
        radius: 0.3,
        height: 3.0,
        reach: 12.0,
    };
    let mut fields = fields(1_000);
    fields
        .set_layer(
            FIELD,
            GRASS,
            VegetationLayer {
                collider: Some(trunk),
                ..grass()
            },
        )
        .unwrap();
    let operations = fill(&mut fields, [8.0, 2.0, 8.0], |_, _| 2.0);
    let colliders = fields.colliders(FIELD, None).unwrap().1;
    // Tiles within 12 m of (8, 8): the one holding it and its eight
    // neighbours, whose nearest corners are 11.3 m off; none farther.
    let tiles: std::collections::BTreeSet<_> =
        colliders.iter().map(|((_, tile), _)| *tile).collect();
    assert_eq!(tiles.len(), 9);
    assert!(tiles
        .iter()
        .all(|(x, z)| (-1..=1).contains(x) && (-1..=1).contains(z)));
    // Each holds the copies its patch draws, at their feet.
    let drawn = patches(&operations);
    for ((key, tile), colliders) in &colliders {
        assert_eq!(*key, GRASS);
        assert_eq!(colliders.collider, trunk);
        assert_eq!(
            colliders.origin,
            [tile.0 as f64 * 16.0, tile.1 as f64 * 16.0]
        );
        let handle = fields.patch_handle(FIELD, *tile, GRASS).unwrap();
        let patch = operations
            .iter()
            .find_map(|operation| match operation {
                RenderDiff::CreateScatterPatch {
                    handle: made,
                    patch,
                    ..
                } if *made == handle => Some(patch),
                _ => None,
            })
            .unwrap();
        assert!(drawn.contains(&patch));
        assert_eq!(colliders.copies.len(), patch.instances.len());
        assert!(colliders
            .copies
            .iter()
            .zip(&patch.instances)
            .all(|(copy, drawn)| copy.foot == drawn.translation && copy.scale == drawn.scale));
    }
    // Read again with nothing changed, they are what the caller holds.
    let (stamp, _) = fields.colliders(FIELD, None).unwrap();
    assert!(fields.colliders(FIELD, Some(&stamp)).is_none());
    // Hidden, the field collides nowhere; shown, it collides again.
    fields.set_visible(FIELD, false).unwrap();
    assert!(fields.colliders(FIELD, Some(&stamp)).unwrap().1.is_empty());
    assert!(fields.colliders(FIELD, None).unwrap().1.is_empty());
    fields.set_visible(FIELD, true).unwrap();
    assert_eq!(fields.colliders(FIELD, None).unwrap().1.len(), 9);
    // A layer that no longer collides, or is removed, has none.
    fields.set_layer(FIELD, GRASS, grass()).unwrap();
    assert!(fields.colliders(FIELD, None).unwrap().1.is_empty());
    fields
        .set_layer(
            FIELD,
            GRASS,
            VegetationLayer {
                collider: Some(trunk),
                ..grass()
            },
        )
        .unwrap();
    settle_placed(&mut fields, [0.0; 3], Some([8.0, 2.0, 8.0]));
    assert_eq!(fields.colliders(FIELD, None).unwrap().1.len(), 9);
    fields.remove_layer(FIELD, GRASS).unwrap();
    assert!(fields.colliders(FIELD, None).unwrap().1.is_empty());
}

#[test]
fn a_collider_not_finite_and_above_zero_is_perceived() {
    for collider in [
        VegetationCollider {
            radius: 0.0,
            height: 3.0,
            reach: 10.0,
        },
        VegetationCollider {
            radius: 0.3,
            height: f32::NAN,
            reach: 10.0,
        },
        VegetationCollider {
            radius: 0.3,
            height: 3.0,
            reach: -1.0,
        },
    ] {
        assert_eq!(
            VegetationLayer {
                collider: Some(collider),
                ..grass()
            }
            .validate(),
            Ok(Some(VegetationLayerError::Collider))
        );
    }
}

#[test]
fn a_reach_past_its_tiles_stands_tiles_only_that_far_and_is_perceived() {
    // A 1 cm tile under a 10 km reach once looped over and inserted ~4e12
    // tiles in one settle.
    let mut fields = VegetationFields::default();
    let layout = VegetationLayout {
        tile_size: 0.01,
        ..layout()
    };
    fields.create(FIELD, layout, 1_000).unwrap();
    let far = VegetationLayer {
        reach: 1.0e4,
        fade: 0.0,
        ..grass()
    };
    assert_eq!(
        fields.set_layer(FIELD, GRASS, far),
        Ok(Some(VegetationLayerError::Distances))
    );
    fields.settle(FIELD, [0.0; 3], Some([0.0; 3])).unwrap();
    let requests = fields.requests(FIELD, 0);
    let widest = MAX_VEGETATION_TILE_REACH as i64 + 1;
    assert!(!requests.is_empty());
    assert!(requests
        .iter()
        .all(|request| request.x.abs() <= widest && request.z.abs() <= widest));
    let near = VegetationLayer {
        reach: 1.0,
        fade: 0.0,
        ..grass()
    };
    assert_eq!(fields.set_layer(FIELD, GRASS, near), Ok(None));
}

#[test]
fn a_density_past_its_spots_across_is_spaced_wider_and_perceived() {
    // 64 copies a square metre on a 2 km tile, none kept (no ground class
    // matches), once visited ~2.7e8 spots on the placing worker.
    let mut fields = VegetationFields::default();
    let layout = VegetationLayout {
        tile_size: 2048.0,
        ..layout()
    };
    fields.create(FIELD, layout, 1_000).unwrap();
    let dense = VegetationLayer {
        density: MAX_VEGETATION_DENSITY,
        grounds: 0,
        reach: 1.0,
        fade: 0.0,
        ..grass()
    };
    assert_eq!(
        fields.set_layer(FIELD, GRASS, dense),
        Ok(Some(VegetationLayerError::Density))
    );
    let operations = fill(&mut fields, [1024.0, 2.0, 1024.0], |_, _| 2.0);
    assert!(patches(&operations).is_empty());
    assert_eq!(fields.fields[&FIELD].tiles.len(), 1);
}

#[test]
fn fade_bands_past_f32_in_layer_units_stay_finite() {
    // A finite reach and near band times a finite field scale overflowed
    // f32: infinite bands, a NaN copy scale through `smoothstep`.
    let far = VegetationLayer {
        reach: 3.0e38,
        fade: 1.0e38,
        near: 2.0e38,
        near_fade: 2.0e38,
        ..grass()
    };
    let band = far.fade_band(4.0);
    let values = [band.start, band.end, band.near_start, band.near_end];
    assert!(values.iter().all(|value| value.is_finite()), "{band:?}");
    assert!(band.start <= band.end && band.near_start <= band.near_end);
    // Within f32 the band is as before.
    assert_eq!(
        grass().fade_band(2.0),
        ScatterFade {
            start: 72.0,
            end: 80.0,
            near_start: 0.0,
            near_end: 0.0,
        }
    );
}

#[test]
fn a_tile_size_past_f32_places_tiles_and_copies_at_finite_positions_and_is_perceived() {
    // A tile size of 1e39 cast the tile at x = -1 to -inf and its copies'
    // tile-local x and z to inf in their retained rows.
    let mut fields = VegetationFields::default();
    let layout = VegetationLayout {
        tile_size: 1.0e39,
        ..layout()
    };
    assert_eq!(
        fields.create(FIELD, layout, 1_000),
        Ok(Some(VegetationError::Layout))
    );
    fields.set_layer(FIELD, GRASS, grass()).unwrap();
    let operations = fill(&mut fields, [-5.0e38, 2.0, -5.0e38], |_, _| 2.0);
    let tiles: Vec<_> = operations
        .iter()
        .filter_map(|operation| match operation {
            RenderDiff::Create { node, .. } => Some(node.transform.translation),
            _ => None,
        })
        .collect();
    assert!(tiles.iter().any(|at| at[0] < 0.0), "{tiles:?}");
    assert!(tiles.iter().flatten().all(|value| value.is_finite()));
    let copies = patches(&operations);
    assert!(!copies.is_empty());
    assert!(copies
        .iter()
        .flat_map(|patch| &patch.instances)
        .all(|copy| copy.translation.iter().all(|value| value.is_finite())));
}

#[test]
fn a_tile_whose_far_edge_passes_f64_visits_only_its_own_spots() {
    // Tile x = 1 of a 1e308 tile size ends past f64: its last spot index
    // was i64::MAX and the placing worker walked ~2^63 spots, none kept.
    let mut fields = VegetationFields::default();
    let layout = VegetationLayout {
        tile_size: 1.0e308,
        ..layout()
    };
    fields.create(FIELD, layout, 1_000).unwrap();
    let dense = VegetationLayer {
        density: MAX_VEGETATION_DENSITY,
        grounds: 0,
        reach: 1.0,
        fade: 0.0,
        ..grass()
    };
    fields.set_layer(FIELD, GRASS, dense).unwrap();
    let operations = fill(&mut fields, [1.5e308, 2.0, 0.5e308], |_, _| 2.0);
    assert!(patches(&operations).is_empty());
    let tiles = &fields.fields[&FIELD].tiles;
    assert!(tiles.len() == 1 && tiles.contains_key(&(1, 0)));
}

#[test]
fn a_focus_whose_reach_passes_f64_stands_only_the_tiles_about_it() {
    // A focus near f64's edge on a 1e307 tile: its reach widened by a step
    // passed f64, the last tile index was i64::MAX and a settle walked
    // ~2^63 tiles.
    let mut fields = VegetationFields::default();
    let layout = VegetationLayout {
        tile_size: 1.0e307,
        ..layout()
    };
    fields.create(FIELD, layout, 1_000).unwrap();
    fields.set_layer(FIELD, GRASS, grass()).unwrap();
    fields
        .settle(FIELD, [0.0; 3], Some([1.7975e308, 2.0, 0.0]))
        .unwrap();
    let tiles = &fields.fields[&FIELD].tiles;
    assert!(!tiles.is_empty());
    assert!(tiles
        .keys()
        .all(|&(x, z)| (15..=19).contains(&x) && z.abs() <= 2));
}

/// Where every drawn copy of `GRASS` stands, by the operations so far.
fn standing(operations: &[RenderDiff]) -> Vec<[f64; 3]> {
    let mut nodes = std::collections::HashMap::new();
    let mut patches = BTreeMap::new();
    for operation in operations {
        match operation {
            RenderDiff::Create { handle, node, .. } => {
                nodes.insert(*handle, node.transform.translation);
            }
            RenderDiff::CreateScatterPatch {
                handle,
                parent,
                patch,
            } => {
                patches.insert(*handle, (parent.unwrap(), patch.instances.clone()));
            }
            RenderDiff::Destroy { handle } => {
                patches.retain(|patch, (parent, _)| patch != handle && parent != handle);
            }
            _ => {}
        }
    }
    let mut feet = Vec::new();
    for (parent, copies) in patches.values() {
        let tile = nodes[parent];
        feet.extend(copies.iter().map(|copy| {
            std::array::from_fn(|axis| f64::from(tile[axis]) + f64::from(copy.translation[axis]))
        }));
    }
    feet
}

#[test]
fn a_copy_taken_away_goes_with_the_next_settle_and_never_grows_back() {
    let focus = [8.0, 2.0, 8.0];
    let mut fields = fields(1_000);
    let mut operations = fill(&mut fields, focus, |_, _| 2.0);
    let before = standing(&operations);
    let felled = *(before.iter())
        .find(|foot| (0.0..16.0).contains(&foot[0]) && (0.0..16.0).contains(&foot[2]))
        .unwrap();
    let at = [felled[0], felled[2]];
    let taken = fields.remove_copies(FIELD, GRASS, at, 0.01).unwrap();
    assert_eq!(taken.len(), 1);
    assert_eq!(taken[0].position, felled);
    // One settle, no wait for a worker: only its tile's patch is replaced.
    let settled = fields.settle(FIELD, [0.0; 3], Some(focus)).unwrap();
    assert_eq!((patches(&settled).len(), destroyed(&settled)), (1, 1));
    operations.extend(settled);
    let after = standing(&operations);
    assert_eq!(after.len(), before.len() - 1);
    assert!(!after.contains(&felled));
    // Nothing there to take twice.
    assert!(fields
        .remove_copies(FIELD, GRASS, at, 0.01)
        .unwrap()
        .is_empty());
    // Out of reach and back, sampled again, it is still gone.
    for focus in [[4_000.0, 2.0, 8.0], focus] {
        operations.extend(fields.settle(FIELD, [0.0; 3], Some(focus)).unwrap());
        operations.extend(fill(&mut fields, focus, |_, _| 2.0));
    }
    let again = standing(&operations);
    assert_eq!(again.len(), after.len());
    assert!(!again.contains(&felled));
    // Restored, it stands as it did.
    assert_eq!(fields.restore_copies(FIELD, GRASS, at, 1.0).unwrap(), 2);
    operations.extend(settle_placed(&mut fields, [0.0; 3], Some(focus)));
    let mut restored = standing(&operations);
    let mut first = before;
    let order = |a: &[f64; 3], b: &[f64; 3]| a.partial_cmp(b).unwrap();
    restored.sort_by(order);
    first.sort_by(order);
    assert_eq!(restored, first);
}

#[test]
fn ground_cleared_across_tiles_before_it_is_sampled_grows_nothing_there() {
    let focus = [8.0, 2.0, 8.0];
    let mut fields = fields(1_000);
    // A house's plot over the corner of four tiles, cleared first.
    assert!(fields
        .remove_copies(FIELD, GRASS, [16.0, 16.0], 5.0)
        .unwrap()
        .is_empty());
    let operations = fill(&mut fields, focus, |_, _| 2.0);
    let apart = |foot: &[f64; 3]| (foot[0] - 16.0).hypot(foot[2] - 16.0);
    let feet = standing(&operations);
    assert!(feet.iter().all(|foot| apart(foot) > 5.0));
    assert!(feet.iter().any(|foot| apart(foot) < 6.0));
    // Cleared again wider, what stood in the ring is given back.
    let ring = feet.iter().filter(|foot| apart(foot) <= 7.0).count();
    let taken = fields
        .remove_copies(FIELD, GRASS, [16.0, 16.0], 7.0)
        .unwrap();
    assert_eq!(taken.len(), ring);
}
