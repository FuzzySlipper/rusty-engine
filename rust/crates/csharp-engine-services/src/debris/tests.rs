//! Scaling tests for 3-4 cm voxel debris: metre-scale ground brick pooling,
//! scaled `way_out` lookup distance, and incremental awake-body ground sync.

use super::{
    ground::{debris_coarsen, Grounds},
    *,
};
use crate::{
    appearance::RuntimeAppearanceBridge,
    composition::{parse_runtime_appearance_catalog, EngineServiceSet, ABI_OK},
    spatial::RuntimeSpatialBridge,
    voxel_bodies::RuntimeVoxelBodiesBridge,
    voxel_scene_presentation::RuntimeVoxelScenePresentationBridge,
};
use core_space::WorldPos;
use render_presentation::{DebrisProjectionOp, PresentationOp};
use runtime_diagnostics::RuntimeDiagnosticsSink;
use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};
use runtime_ui::RuntimeUiRuntimeBinding;
use std::ptr::null_mut;

const STONE: u32 = 3;

fn binding() -> RuntimeUiRuntimeBinding {
    RuntimeUiRuntimeBinding::new(
        RuntimeInstanceId::new(1),
        RuntimeGeneration::new(1),
        RuntimeControlRevision::new(1),
    )
}

fn at(x: f32, y: f32, z: f32) -> NativeVec3 {
    NativeVec3 { x, y, z }
}

macro_rules! ask {
    ($api:expr, $call:ident, $($given:expr),*) => {
        assert_eq!(unsafe { ($api.$call)($api.context, $($given,)* null_mut()) }, ABI_OK)
    };
}

const FLIES: NativeVoxelDebris = NativeVoxelDebris {
    most: 100,
    share: 1.0,
    speed: 3.0,
    spread: 0.4,
    push: NativeVec3 {
        x: 0.0,
        y: 1.0,
        z: 0.0,
    },
    gravity: NativeVec3 {
        x: 0.0,
        y: -9.81,
        z: 0.0,
    },
    seconds: 3.0,
    tumble: 8.0,
};

fn project_scene(
    api: &NativeEngineApi,
    session: NativeSpatialSessionHandle,
) -> NativeVoxelScenePresentationHandle {
    let appearance = unsafe { &mut *api.graphics.context.cast::<RuntimeAppearanceBridge>() };
    let material = crate::appearance::tests::plain_material(appearance);
    let bound = [NativeVoxelSceneMaterialBinding {
        material_slot: STONE,
        material,
    }];
    let mut drawn = NativeVoxelScenePresentationHandle::default();
    let req = NativeProjectVoxelSceneRequest {
        session,
        materials: bound.as_ptr(),
        materials_len: bound.len(),
    };
    ask!(
        api.voxel_scene_presentation,
        project_scene,
        &req,
        &mut drawn
    );
    drawn
}

/// 3-4 cm debris pools ground collision cells by 2x (0.0625-0.08 m -> 1.0-1.28 m
/// bricks) and scales `looks_for` so metre-scale rooms stay covered well below
/// `MOST_SENT`.
#[test]
fn fine_voxels_pool_ground_bricks_and_scale_way_out() {
    assert_eq!(debris_coarsen(0.25, Some(16)), 1);
    assert_eq!(debris_coarsen(0.125, Some(16)), 1);
    assert_eq!(debris_coarsen(0.0625, Some(16)), 1);
    assert_eq!(debris_coarsen(0.04, Some(16)), 2);
    assert_eq!(debris_coarsen(0.03125, Some(16)), 2);
    assert_eq!(looks_for(0.25), 8);
    assert_eq!(looks_for(0.125), 8);
    assert_eq!(looks_for(0.0625), 16);
    assert_eq!(looks_for(0.03125), 32);

    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).expect("default catalog"),
        BTreeMap::new(),
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .expect("service set");

    let mut session = NativeSpatialSessionHandle::default();
    services.begin_call(binding());
    {
        let api = services.api();
        let config = NativeSpatialSessionConfig {
            collision_voxel_size: 0.03125,
            collision_chunk_size: 16,
            voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
        };
        ask!(api.spatial, create_session, config, &mut session);
        // 2 m x 2 m floor at y = 0 plus a chip target at (0, 1, 0).
        let mut edits = Vec::new();
        for z in -32..32 {
            for x in -32..32 {
                edits.push(NativeVoxelEdit {
                    state: 0,
                    kind: NativeVoxelEditKind::Set,
                    address: NativeVoxelAddress { x, y: 0, z },
                    material_slot: STONE,
                });
            }
        }
        edits.push(NativeVoxelEdit {
            state: 0,
            kind: NativeVoxelEditKind::Set,
            address: NativeVoxelAddress { x: 0, y: 1, z: 0 },
            material_slot: STONE,
        });
        let tx = NativeVoxelEditTransaction {
            session,
            edits: edits.as_ptr(),
            edits_len: edits.len(),
            ..NativeVoxelEditTransaction::default()
        };
        let mut receipt = NativeVoxelEditReceipt::default();
        ask!(api.voxel, apply_edits, &tx, &mut receipt);
        let _scene = project_scene(&api, session);
    }
    services.finish_call().expect("setup");

    // Break out one voxel with debris enabled and inspect emitted DebrisGround ops.
    services.begin_update_call(binding(), crate::ocean::tests::update(1, 1));
    {
        let api = services.api();
        let edit = NativeVoxelEdit {
            state: 0,
            kind: NativeVoxelEditKind::Clear,
            address: NativeVoxelAddress { x: 0, y: 1, z: 0 },
            material_slot: 0,
        };
        let tx = NativeVoxelEditTransaction {
            session,
            edits: &edit,
            edits_len: 1,
            debris: FLIES,
            ..NativeVoxelEditTransaction::default()
        };
        let mut receipt = NativeVoxelEditReceipt::default();
        ask!(api.voxel, apply_edits, &tx, &mut receipt);
    }
    let mut out = services.finish_call().expect("throw");
    let grounds: Vec<_> = out
        .take_output()
        .presentation
        .into_iter()
        .flat_map(|frame| frame.ops)
        .filter_map(|op| match op {
            PresentationOp::Debris {
                op: DebrisProjectionOp::Ground(g),
                ..
            } => Some(g),
            _ => None,
        })
        .collect();
    assert!(!grounds.is_empty(), "expected pooled DebrisGround emission");
    assert!(
        (grounds[0].cell_size - 0.0625).abs() < 1e-6,
        "expected 2x pooled debris ground cell_size 0.0625 m, got {}",
        grounds[0].cell_size
    );
    assert!(
        !grounds[0].bricks.is_empty() && grounds[0].bricks.len() < 128,
        "expected compact pooled bricks covering the floor, got {}",
        grounds[0].bricks.len()
    );
}

/// R13270-1: With active flying debris, `bodies_near` builds the spatial bucket
/// index once, skips distant sleeping bodies completely (0 candidate visits for
/// distant sleepers across idle frames), and incrementally updates only moved
/// bodies.
#[test]
fn sleeping_bodies_are_not_walked_every_frame() {
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).expect("default catalog"),
        BTreeMap::new(),
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .expect("service set");

    let mut distant_ids = Vec::new();
    let near_id;
    services.begin_call(binding());
    {
        let api = services.api();
        let slots = [STONE; 8];
        let make_body = |pos: NativeVec3| {
            let mut body = NativeVoxelBodyHandle::default();
            // SAFETY: zeroed NativeVoxelBodyCreateRequest has null optional slices.
            let mut req: NativeVoxelBodyCreateRequest = unsafe { std::mem::zeroed() };
            req.size = NativeVoxelBodyCell { x: 2, y: 2, z: 2 };
            req.cell_size = 0.125;
            req.material_slots = slots.as_ptr();
            req.material_slots_len = slots.len();
            req.transform = NativeTransform {
                translation: pos,
                rotation: NativeQuat {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    w: 1.0,
                },
                scale: NativeVec3 {
                    x: 1.0,
                    y: 1.0,
                    z: 1.0,
                },
            };
            ask!(api.voxel_bodies, create, &req, &mut body);
            body.value
        };
        // 1 nearby sleeper right beside the debris origin, plus 32 distant
        // sleepers 60..215 m away (well outside the 10 m flight reach).
        near_id = make_body(at(1.5, 0.25, 1.0));
        for i in 0..32 {
            distant_ids.push(make_body(at(60.0 + (i as f32) * 5.0, 0.25, 60.0)));
        }
    }
    services.finish_call().expect("setup");

    let mut grounds = Grounds::default();
    grounds.throw([WorldPos::new(1.0, 0.5, 1.0)].into_iter(), 3.0, 3.0, &FLIES);

    let tick_grounds = |services: &mut EngineServiceSet, grounds: &mut Grounds| {
        services.begin_call(binding());
        let api = services.api();
        // SAFETY: distinct bridge fields inside `EngineServiceSet`.
        let bodies = unsafe { &mut *api.voxel_bodies.context.cast::<RuntimeVoxelBodiesBridge>() };
        let spatial = unsafe { &*api.spatial.context.cast::<RuntimeSpatialBridge>() };
        let scenes = unsafe {
            &*api
                .voxel_scene_presentation
                .context
                .cast::<RuntimeVoxelScenePresentationBridge>()
        };
        let ops = grounds.settle(bodies, spatial, scenes);
        services.finish_call().expect("settle");
        ops
    };

    let initial_ops = tick_grounds(&mut services, &mut grounds);
    assert!(
        !initial_ops.is_empty(),
        "expected ground ops for nearby body on initial throw"
    );
    assert_eq!(grounds.body_cache_rebuilds, 1);
    assert_eq!(
        grounds.candidate_visits, 1,
        "initial tick should visit only the 1 nearby body and skip all 32 distant sleepers"
    );
    let updates_after_init = grounds.body_cache_updates;
    let visits_after_init = grounds.candidate_visits;

    // 10 idle frames with all 33 bodies asleep: zero rebuilds, zero cache
    // updates, and only 10 candidate visits total (1/frame for the 1 nearby
    // body; 0 visits to the 32 distant sleepers, NOT 330).
    for _ in 0..10 {
        grounds.advance(1.0 / 60.0, [0.0; 3]);
        let _ = tick_grounds(&mut services, &mut grounds);
    }
    assert_eq!(grounds.body_cache_rebuilds, 1);
    assert_eq!(grounds.body_cache_updates, updates_after_init);
    assert_eq!(
        grounds.candidate_visits - visits_after_init,
        10,
        "10 idle frames should only visit the 1 nearby body per frame and skip all 32 distant sleepers"
    );

    // Move 1 distant sleeper into range: 0 rebuilds, 1 incremental update, and
    // the next frame visits both nearby bodies (2 candidates) and emits ground
    // ops for the newly moved body.
    let set_pose = |services: &mut EngineServiceSet, id: u64, pos: NativeVec3| {
        services.begin_call(binding());
        {
            let api = services.api();
            let req = NativeVoxelBodyPoseRequest {
                body: NativeVoxelBodyReference { value: id },
                transform: NativeTransform {
                    translation: pos,
                    rotation: NativeQuat {
                        x: 0.0,
                        y: 0.0,
                        z: 0.0,
                        w: 1.0,
                    },
                    scale: NativeVec3 {
                        x: 1.0,
                        y: 1.0,
                        z: 1.0,
                    },
                },
            };
            let mut readout = NativeVoxelBodyReadout::default();
            ask!(api.voxel_bodies, set_pose, req, &mut readout);
        }
        services.finish_call().expect("move");
    };

    let visits_before_move_in = grounds.candidate_visits;
    set_pose(&mut services, distant_ids[0], at(2.0, 0.5, 1.0));
    grounds.advance(1.0 / 60.0, [0.0; 3]);
    let ops_after_move_in = tick_grounds(&mut services, &mut grounds);
    assert_eq!(grounds.body_cache_rebuilds, 1);
    assert_eq!(grounds.body_cache_updates - updates_after_init, 1);
    assert_eq!(grounds.candidate_visits - visits_before_move_in, 2);
    assert!(
        !ops_after_move_in.is_empty(),
        "moved distant sleeper should immediately emit debris ground ops when entering reach"
    );

    // Move the original nearby body far away (120 m): incrementally removed
    // from the near bucket, so the next idle frame drops back to 1 visit.
    let visits_before_move_out = grounds.candidate_visits;
    set_pose(&mut services, near_id, at(120.0, 0.25, 120.0));
    grounds.advance(1.0 / 60.0, [0.0; 3]);
    let _ = tick_grounds(&mut services, &mut grounds);
    assert_eq!(grounds.body_cache_rebuilds, 1);
    assert_eq!(grounds.body_cache_updates - updates_after_init, 2);
    assert_eq!(grounds.candidate_visits - visits_before_move_out, 1);
}
