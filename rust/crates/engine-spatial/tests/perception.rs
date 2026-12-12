use core_ids::EntityId;
use engine_spatial::{
    SpatialOcclusionCollider, SpatialPerceptionError, SpatialPerceptionObserver,
    SpatialPerceptionPairKind, SpatialPerceptionQuery, SpatialPerceptionService,
    SpatialPerceptionTarget, StaticMeshAssetId, StaticMeshColliderAsset,
    StaticMeshColliderInstance, StaticMeshInstanceId, StaticMeshTransform, VoxelCollisionScene,
};

fn observer(entity: u64, origin: [f64; 3], evidence: f64) -> SpatialPerceptionObserver {
    SpatialPerceptionObserver {
        entity: EntityId::new(entity),
        origin,
        forward: [1.0, 0.0, 0.0],
        maximum_distance: 10.0,
        minimum_facing_cosine: 0.5,
        evidence,
    }
}

fn target(entity: u64, center: [f64; 3]) -> SpatialPerceptionTarget {
    SpatialPerceptionTarget {
        entity: EntityId::new(entity),
        center,
    }
}

fn query<'a>(
    scene: &'a VoxelCollisionScene,
    occluders: &'a [SpatialOcclusionCollider],
    observers: &'a [SpatialPerceptionObserver],
    targets: &'a [SpatialPerceptionTarget],
) -> SpatialPerceptionQuery<'a> {
    SpatialPerceptionQuery {
        scene,
        occluders,
        observers,
        targets,
    }
}

#[test]
fn evaluates_distance_facing_and_deterministic_visible_reduction() {
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();
    let observers = [
        observer(9, [0.0, 0.0, 0.0], 0.25),
        observer(3, [0.0, 0.0, 0.0], 0.75),
    ];
    let targets = [target(22, [4.0, 0.0, 0.0]), target(11, [4.0, 0.0, 0.0])];
    let readout = SpatialPerceptionService
        .evaluate(query(&scene, &[], &observers, &targets))
        .unwrap();

    assert_eq!(readout.selected_observers, 2);
    assert_eq!(readout.selected_targets, 2);
    assert_eq!(readout.selection_comparisons, 4);
    assert_eq!(readout.distance_rejects, 0);
    assert_eq!(readout.facing_rejects, 0);
    assert_eq!(readout.visibility_casts, 4);
    assert_eq!(readout.occlusion_rejects, 0);
    assert_eq!(readout.pairs[0].observer, EntityId::new(3));
    assert_eq!(readout.pairs[0].target, EntityId::new(11));
    assert_eq!(readout.pairs[0].kind, SpatialPerceptionPairKind::Visible);
    assert_eq!(readout.aggregates[0].target, EntityId::new(11));
    assert_eq!(readout.aggregates[0].visible_observer_count, 2);
    assert_eq!(readout.aggregates[0].evidence_total, 1.0);
    assert_eq!(readout.aggregates[1].target, EntityId::new(22));
}

#[test]
fn reports_facing_rejection_and_voxel_occlusion_as_typed_pair_facts() {
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, [[2, 0, 0]]).unwrap();
    let mut behind_observer = observer(1, [0.0, 0.0, 0.0], 1.0);
    behind_observer.forward = [-1.0, 0.0, 0.0];
    let observers = [behind_observer, observer(2, [0.0, 2.0, 0.0], 2.0)];
    let targets = [target(7, [4.0, 0.0, 0.0])];
    let readout = SpatialPerceptionService
        .evaluate(query(&scene, &[], &observers, &targets))
        .unwrap();

    assert_eq!(readout.facing_rejects, 1);
    assert_eq!(readout.visibility_casts, 1);
    assert_eq!(readout.occlusion_rejects, 1);
    assert!(readout.aggregates.is_empty());
    assert_eq!(
        readout.pairs[0].kind,
        SpatialPerceptionPairKind::FacingRejected
    );
    assert_eq!(readout.pairs[1].kind, SpatialPerceptionPairKind::Occluded);
}

#[test]
fn retained_static_mesh_occludes_visibility_while_a_clear_target_remains_visible() {
    let mut scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();
    let asset = StaticMeshColliderAsset::new(
        StaticMeshAssetId(17),
        vec![[2.0, -1.0, -1.0], [2.0, 1.0, -1.0], [2.0, 0.0, 1.0]],
        vec![[0, 1, 2]],
    )
    .unwrap();
    scene
        .replace_static_mesh_colliders(
            [asset],
            [StaticMeshColliderInstance {
                id: StaticMeshInstanceId(23),
                asset: StaticMeshAssetId(17),
                transform: StaticMeshTransform::IDENTITY,
            }],
        )
        .unwrap();
    let observers = [observer(1, [0.0, 0.0, 0.0], 1.0)];
    let targets = [target(7, [4.0, 0.0, 0.0]), target(8, [4.0, 3.0, 0.0])];

    let readout = SpatialPerceptionService
        .evaluate(query(&scene, &[], &observers, &targets))
        .unwrap();

    assert_eq!(readout.visibility_casts, 2);
    assert_eq!(readout.occlusion_rejects, 1);
    assert_eq!(readout.pairs[0].kind, SpatialPerceptionPairKind::Occluded);
    assert_eq!(readout.pairs[1].kind, SpatialPerceptionPairKind::Visible);
    assert_eq!(readout.aggregates.len(), 1);
    assert_eq!(readout.aggregates[0].target, EntityId::new(8));
    assert_eq!(readout.aggregates[0].visible_observer_count, 1);
}

#[test]
fn distance_rejected_pairs_are_not_retained_and_repeated_ids_are_evaluated() {
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();
    let observers = [observer(1, [0.0, 0.0, 0.0], 1.0)];
    let targets = [target(2, [100.0, 0.0, 0.0])];
    let readout = SpatialPerceptionService
        .evaluate(query(&scene, &[], &observers, &targets))
        .unwrap();
    assert_eq!(readout.distance_rejects, 1);
    assert!(readout.pairs.is_empty());

    // A repeated observer or target is evaluated like any other entry, in
    // supplied order among equal ids.
    let repeated_observers = [
        observer(1, [0.0, 0.0, 0.0], 1.0),
        observer(1, [1.0, 0.0, 0.0], 0.5),
    ];
    let repeated_targets = [target(2, [4.0, 0.0, 0.0]), target(2, [4.0, 0.0, 0.0])];
    let readout = SpatialPerceptionService
        .evaluate(query(&scene, &[], &repeated_observers, &repeated_targets))
        .unwrap();
    assert_eq!(readout.selected_observers, 2);
    assert_eq!(readout.selected_targets, 2);
    assert_eq!(readout.pairs.len(), 4);
    assert!(readout
        .pairs
        .iter()
        .all(|pair| pair.kind == SpatialPerceptionPairKind::Visible));
    assert_eq!(readout.pairs[0].distance, 4.0);
    assert_eq!(readout.pairs[2].distance, 3.0);
    assert_eq!(readout.aggregates.len(), 1);
    assert_eq!(readout.aggregates[0].visible_observer_count, 4);
    assert_eq!(readout.aggregates[0].evidence_total, 3.0);
}

#[test]
fn qualified_pairs_page_deterministically_without_silent_cap_loss() {
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();
    let observers = [
        observer(9, [0.0, 0.0, 0.0], 0.25),
        observer(3, [0.0, 0.0, 0.0], 0.75),
    ];
    let targets = [target(22, [4.0, 0.0, 0.0]), target(11, [4.0, 0.0, 0.0])];

    let first = SpatialPerceptionService
        .evaluate_page(query(&scene, &[], &observers, &targets), 0, 2)
        .unwrap();
    assert_eq!(first.pair_total, 4);
    assert_eq!(first.next_pair_cursor, Some(2));
    assert_eq!(first.pairs.len(), 2);
    assert_eq!(first.pairs[0].observer, EntityId::new(3));
    assert_eq!(first.pairs[0].target, EntityId::new(11));
    assert_eq!(first.aggregates.len(), 2);

    let second = SpatialPerceptionService
        .evaluate_page(query(&scene, &[], &observers, &targets), 2, 2)
        .unwrap();
    assert_eq!(second.pair_total, 4);
    assert_eq!(second.next_pair_cursor, None);
    assert_eq!(second.pairs.len(), 2);

    let final_empty = SpatialPerceptionService
        .evaluate_page(query(&scene, &[], &observers, &targets), 4, 2)
        .unwrap();
    assert!(final_empty.pairs.is_empty());
    assert_eq!(final_empty.next_pair_cursor, None);
    assert_eq!(final_empty.perceived, None);
    // A cursor past the last pair reads an empty page and names the rule.
    let past = SpatialPerceptionService
        .evaluate_page(query(&scene, &[], &observers, &targets), 5, 2)
        .unwrap();
    assert!(past.pairs.is_empty());
    assert_eq!(
        past.perceived,
        Some(SpatialPerceptionError::InvalidPairCursor {
            cursor: 5,
            total: 4
        })
    );
    // A page of no pairs would never advance its cursor.
    assert_eq!(
        SpatialPerceptionService
            .evaluate_page(query(&scene, &[], &observers, &targets), 0, 0)
            .unwrap_err(),
        SpatialPerceptionError::InvalidPageSize
    );
}

#[test]
fn evaluates_more_observers_targets_and_pairs_than_the_former_caps() {
    // 80 observers and 300 targets, all mutually visible: 24,000 pairs and 300
    // aggregates, past the former 64, 256, 1,024 and 256 caps.
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();
    let observers: Vec<_> = (1..=80)
        .map(|id| observer(id, [0.0, 0.0, 0.0], 1.0))
        .collect();
    let targets: Vec<_> = (1_000..1_300)
        .map(|id| target(id, [4.0, 0.0, 0.0]))
        .collect();
    let readout = SpatialPerceptionService
        .evaluate(query(&scene, &[], &observers, &targets))
        .unwrap();
    assert_eq!(readout.pairs.len(), 80 * 300);
    assert_eq!(readout.aggregates.len(), 300);
}

#[test]
fn entity_occluders_block_sight_except_for_the_observer_and_target_boxes() {
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();
    let observers = [observer(1, [0.0, 0.0, 0.0], 1.0)];
    let targets = [target(7, [4.0, 0.0, 0.0])];
    let cube = |entity, x: f64| SpatialOcclusionCollider {
        entity: EntityId::new(entity),
        min: [x - 0.5, -0.5, -0.5],
        max: [x + 0.5, 0.5, 0.5],
    };
    let kind = |occluders: &[SpatialOcclusionCollider]| {
        SpatialPerceptionService
            .evaluate(query(&scene, occluders, &observers, &targets))
            .unwrap()
            .pairs[0]
            .kind
    };

    assert_eq!(
        kind(&[cube(1, 0.0), cube(7, 4.0)]),
        SpatialPerceptionPairKind::Visible
    );
    assert_eq!(
        kind(&[cube(1, 0.0), cube(7, 4.0), cube(9, 2.0)]),
        SpatialPerceptionPairKind::Occluded
    );
}
