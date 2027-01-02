//! Collision-derived navigation derived off the update: the call returns at
//! once, the grid's previous publication answers until the first call after
//! the worker is done, and dropping the pending derivation cancels it.

use super::*;
use collision_navigation::flat_config;

const WIDTH: i64 = 64;
const GRID: u64 = 7;

/// Uneven ground with a wall across part of it.
fn terrain() -> Arc<VoxelCollisionScene> {
    let mut voxels = Vec::new();
    for x in -4..WIDTH + 4 {
        for z in -4..WIDTH + 4 {
            let height = 2 + ((x * 3 + z * 5).rem_euclid(11) / 3);
            let wall = (20..24).contains(&x) && (4..40).contains(&z);
            for y in 0..height + if wall { 4 } else { 0 } {
                voxels.push([x, y, z]);
            }
        }
    }
    Arc::new(VoxelCollisionScene::from_solid_voxels(1.0, 16, voxels).unwrap())
}

fn bridge_with(
    scene: Arc<VoxelCollisionScene>,
) -> (RuntimeSpatialBridge, NativeSpatialSessionHandle) {
    let mut bridge = RuntimeSpatialBridge::new();
    let session = bridge
        .create(NativeSpatialSessionConfig {
            collision_voxel_size: 1.0,
            collision_chunk_size: 16,
            voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
        })
        .unwrap();
    bridge.sessions.get_mut(&session.value).unwrap().scene = scene;
    (bridge, session)
}

fn request(
    session: NativeSpatialSessionHandle,
    width: i64,
    deferred: bool,
) -> NativeCollisionNavigationReplaceRequest {
    let mut config = flat_config(1.0, 1, 0.3, 1.6, 45.0);
    config.maximum_cells = 1 << 20;
    NativeCollisionNavigationReplaceRequest {
        session,
        world_min: NativeVec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        world_max: NativeVec3 {
            x: width as f32,
            y: 12.0,
            z: width as f32,
        },
        config,
        deferred,
    }
}

fn read(
    bridge: &mut RuntimeSpatialBridge,
    session: NativeSpatialSessionHandle,
) -> NativeCollisionNavigationReadout {
    bridge
        .read_collision_navigation(NativeCollisionNavigationReadRequest {
            session,
            grid_id: GRID,
        })
        .unwrap()
}

/// Begin calls until the grid's derivation is installed.
fn settle(
    bridge: &mut RuntimeSpatialBridge,
    session: NativeSpatialSessionHandle,
) -> NativeCollisionNavigationReadout {
    let started = Instant::now();
    loop {
        bridge.settle_deferred_residency();
        let readout = read(bridge, session);
        if !readout.pending {
            return readout;
        }
        assert!(
            started.elapsed().as_secs() < 60,
            "the derivation never finished"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// A grid's hash, walkable cells and support heights.
type Held = (u64, usize, Vec<(VoxelCoord, u64)>);

/// What the installed grid holds, beyond revision numbers.
fn installed(bridge: &RuntimeSpatialBridge, session: NativeSpatialSessionHandle) -> Option<Held> {
    let navigation = bridge.sessions[&session.value].grid(GRID)?;
    let heights = navigation
        .vertical_mapping
        .as_ref()
        .unwrap()
        .stood_on()
        .map(|(cell, height, _)| (cell, height.to_bits()))
        .collect();
    Some((
        navigation.projection_hash(),
        navigation.projection.walkable_len(),
        heights,
    ))
}

/// The pending derivation's cancel flag.
fn cancel_flag(
    bridge: &RuntimeSpatialBridge,
    session: NativeSpatialSessionHandle,
) -> Arc<AtomicBool> {
    Arc::clone(&bridge.sessions[&session.value].derivations[&GRID]._cancel.0)
}

#[test]
fn a_deferred_grid_installs_what_a_synchronous_one_publishes_and_the_previous_answers_until_then() {
    let scene = terrain();
    let (mut synchronous, sync_session) = bridge_with(Arc::clone(&scene));
    let expected = synchronous
        .replace_collision_navigation(&request(sync_session, WIDTH, false))
        .unwrap();

    let (mut bridge, session) = bridge_with(scene);
    let previous = bridge
        .replace_collision_navigation(&request(session, 8, false))
        .unwrap();
    let before = installed(&bridge, session).unwrap();
    let receipt = bridge
        .replace_collision_navigation(&request(session, WIDTH, true))
        .unwrap();
    assert!(receipt.pending);
    assert_eq!(receipt.walkable_cell_count, 0);
    assert_eq!(receipt.navigation_revision, 0);

    // Until a call begins after the worker is done, the previous grid answers.
    let readout = read(&mut bridge, session);
    assert!(readout.pending);
    assert!(!readout.refused);
    assert_eq!(
        readout.installed.navigation_revision,
        previous.navigation_revision
    );
    assert_eq!(readout.installed.projection_hash, previous.projection_hash);
    while !bridge.sessions[&session.value].derivations[&GRID]
        .worker
        .is_finished()
    {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(installed(&bridge, session).unwrap(), before);
    let spatial = api(&mut bridge);
    let mut column = NativeCollisionNavigationColumnResult::default();
    let mut refusal = crate::operation_diagnostics::empty_receipt();
    let status = unsafe {
        (spatial.explain_collision_navigation_column)(
            spatial.context,
            &NativeCollisionNavigationColumnRequest {
                session,
                x: 2,
                z: 2,
                grid_id: GRID,
            },
            &mut column,
            &mut refusal,
        )
    };
    assert_eq!(status, ABI_OK);
    assert_eq!(column.navigation_revision, previous.navigation_revision);

    let readout = settle(&mut bridge, session);
    assert!(!readout.refused);
    let receipt = readout.installed;
    assert!(!receipt.pending);
    assert_eq!(
        receipt.navigation_revision,
        bridge.sessions[&session.value].navigation_revision
    );
    assert!(receipt.navigation_revision > previous.navigation_revision);
    assert_eq!(
        (
            receipt.walkable_cell_count,
            receipt.projection_hash,
            receipt.derived_column_count,
            receipt.reused_column_count,
            receipt.edge_test_count,
            receipt.component_count,
        ),
        (
            expected.walkable_cell_count,
            expected.projection_hash,
            expected.derived_column_count,
            0,
            expected.edge_test_count,
            expected.component_count,
        )
    );
    assert!(receipt.derivation_microseconds > 0);
    assert_eq!(
        installed(&bridge, session),
        installed(&synchronous, sync_session)
    );

    // The installed grid's cache serves the next synchronous publication.
    let again = bridge
        .replace_collision_navigation(&request(session, WIDTH, false))
        .unwrap();
    assert_eq!(again.derived_column_count, 0);
    assert_eq!(again.projection_hash, expected.projection_hash);
}

#[test]
fn a_deferred_grid_neither_waits_for_nor_includes_a_deferred_collision_batch() {
    let (mut bridge, session) = bridge_with(terrain());
    // A floor tile 6 m up over the terrain, admitted deferred and not yet
    // installed.
    collision_residency(
        &mut bridge,
        session,
        &[0],
        &[placed(1, 0)],
        &[],
        &[],
        6.0,
        true,
    )
    .unwrap();
    bridge
        .replace_collision_navigation(&request(session, WIDTH, true))
        .unwrap();
    assert!(!bridge.sessions[&session.value].static_deferred.is_empty());
    assert_eq!(
        bridge
            .read_collision_residency(NativeCollisionResidencyReadRequest { session })
            .unwrap()
            .pending_batches,
        1
    );
    settle(&mut bridge, session);
    settle_collision(&mut bridge, session);

    // The grid is the collision as it was at the call, without the tile.
    let (mut before, before_session) = bridge_with(terrain());
    before
        .replace_collision_navigation(&request(before_session, WIDTH, false))
        .unwrap();
    assert_eq!(
        installed(&bridge, session),
        installed(&before, before_session)
    );
    // The tile is live now, and a publication over it differs.
    let (mut after, after_session) =
        bridge_with(Arc::clone(&bridge.sessions[&session.value].scene));
    after
        .replace_collision_navigation(&request(after_session, WIDTH, false))
        .unwrap();
    assert_ne!(
        installed(&after, after_session),
        installed(&before, before_session)
    );
}

/// Takes one voxel away.
fn dig(bridge: &mut RuntimeSpatialBridge, session: NativeSpatialSessionHandle, at: [i64; 3]) {
    let edits = [NativeVoxelEdit {
        state: 0,
        kind: NativeVoxelEditKind::Clear,
        address: NativeVoxelAddress {
            x: at[0],
            y: at[1],
            z: at[2],
        },
        material_slot: 0,
    }];
    let voxel = crate::voxel::api(bridge);
    let mut edited = NativeVoxelEditReceipt::default();
    let mut refusal = crate::operation_diagnostics::empty_receipt();
    let status = unsafe {
        (voxel.apply_edits)(
            voxel.context,
            &NativeVoxelEditTransaction {
                session,
                edits: edits.as_ptr(),
                edits_len: edits.len(),
                ..Default::default()
            },
            &mut edited,
            &mut refusal,
        )
    };
    assert_eq!(status, ABI_OK);
}

/// Takes one chunk of voxels out of the session.
fn unload(bridge: &mut RuntimeSpatialBridge, session: NativeSpatialSessionHandle, chunk: [i64; 3]) {
    let [x, y, z] = chunk;
    let evict = [NativeVoxelResidencyOperation {
        kind: NativeVoxelResidencyOperationKind::Evict,
        chunk: NativeVoxelChunkIdentity { x, y, z },
        ..Default::default()
    }];
    let voxel = crate::voxel::api(bridge);
    let mut receipt = NativeVoxelResidencyReceipt::default();
    let status = unsafe {
        (voxel.apply_residency)(
            voxel.context,
            &NativeVoxelResidencyTransaction {
                states: std::ptr::null(),
                states_len: 0,
                session,
                operations: evict.as_ptr(),
                operations_len: evict.len(),
                material_slots: std::ptr::null(),
                material_slots_len: 0,
                densities: std::ptr::null(),
                densities_len: 0,
                deferred: false,
                crossings: std::ptr::null(),
                crossings_len: 0,
                cells: std::ptr::null(),
                cells_len: 0,
            },
            &mut receipt,
            std::ptr::null_mut(),
        )
    };
    assert_eq!((status, receipt.evicted_count), (ABI_OK, 1));
}

#[test]
fn a_grid_says_how_many_of_its_columns_the_ground_changed_near() {
    const BOX: i64 = 24;
    let (mut bridge, session) = bridge_with(terrain());
    let changed = |bridge: &mut _| read(bridge, session).changed_column_count;
    let publish = |bridge: &mut RuntimeSpatialBridge, deferred| {
        let request = request(session, BOX, deferred);
        bridge.replace_collision_navigation(&request).unwrap()
    };
    assert_eq!(changed(&mut bridge), 0, "there is no grid");
    publish(&mut bridge, false);
    assert_eq!(changed(&mut bridge), 0);

    // Ground elsewhere is dug and unloaded.
    dig(&mut bridge, session, [40, 1, 40]);
    unload(&mut bridge, session, [3, 0, 3]);
    assert_eq!(changed(&mut bridge), 0);

    // Under the grid, it is what the next publication derives.
    dig(&mut bridge, session, [8, 1, 8]);
    let dug = changed(&mut bridge);
    assert!((1..=25).contains(&dug), "{dug} columns");
    assert_eq!(publish(&mut bridge, false).derived_column_count, dug);
    assert_eq!(changed(&mut bridge), 0);
    unload(&mut bridge, session, [0, 0, 0]);
    let unloaded = changed(&mut bridge);
    assert!((256..=400).contains(&unloaded), "{unloaded} columns");

    // A derivation asked for has that in it, and not what comes after.
    publish(&mut bridge, true);
    assert_eq!(changed(&mut bridge), 0);
    dig(&mut bridge, session, [20, 1, 2]);
    let later = changed(&mut bridge);
    assert!((1..=25).contains(&later), "{later} columns");
    assert_eq!(settle(&mut bridge, session).changed_column_count, later);

    // What bodies pass through is no change of any one place.
    let passable = [NativeVoxelMaterialCollision {
        material_slot: 9,
        collidable: false,
    }];
    let voxel = crate::voxel::api(&mut bridge);
    let request = NativeVoxelMaterialCollisionRequest {
        session,
        materials: passable.as_ptr(),
        materials_len: passable.len(),
    };
    let status = unsafe {
        (voxel.configure_material_collision)(voxel.context, &request, std::ptr::null_mut())
    };
    assert_eq!(status, ABI_OK);
    assert_eq!(changed(&mut bridge), (BOX * BOX) as u64);
}

/// Lays a stand of 4 by 4 m with its corner here, 9 m up, or moves it there.
fn stand(bridge: &mut RuntimeSpatialBridge, session: NativeSpatialSessionHandle, at: [f32; 2]) {
    let one = |x, y, z| NativeVec3 { x, y, z };
    let vertices = [[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]].map(|[x, z]| one(x, 0.0, z));
    let triangles = [
        NativeTriangle { a: 0, b: 2, c: 1 },
        NativeTriangle { a: 0, b: 3, c: 2 },
    ];
    let asset = NativeStaticMeshAsset {
        id: 1,
        mesh_resource: NativeMeshResourceReference { value: 0 },
        first_vertex: 0,
        vertex_count: vertices.len() as u32,
        first_triangle: 0,
        triangle_count: triangles.len() as u32,
    };
    let instance = NativeStaticMeshInstance {
        id: 100,
        asset: 1,
        transform: NativeTransform {
            translation: one(at[0], 9.0, at[1]),
            rotation: NativeQuat {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 1.0,
            },
            scale: one(1.0, 1.0, 1.0),
        },
    };
    let request = NativeCollisionResidencyRequest {
        session,
        assets: &asset,
        assets_len: 1,
        vertices: vertices.as_ptr(),
        vertices_len: vertices.len(),
        triangles: triangles.as_ptr(),
        triangles_len: triangles.len(),
        instances: &instance,
        instances_len: 1,
        removed_assets: std::ptr::null(),
        removed_assets_len: 0,
        removed_instances: std::ptr::null(),
        removed_instances_len: 0,
        deferred: false,
    };
    bridge.apply_collision_residency(&request).unwrap();
}

/// Moves the world's origin this many cells along X.
fn move_origin(bridge: &mut RuntimeSpatialBridge, session: NativeSpatialSessionHandle, to: i64) {
    let api = crate::world_origin::api(bridge);
    let request = NativeWorldOriginPrepareRequest {
        session,
        target_cell_x: to,
        target_cell_y: 0,
        target_cell_z: 0,
        entities: std::ptr::null(),
        entities_len: 0,
        exclude_outside_envelope: false,
    };
    let mut prepared = NativeWorldOriginPreparedHandle::default();
    let mut moved = NativeWorldOriginCommitReceipt::default();
    // SAFETY: the requests and what they are answered in outlive the calls.
    unsafe {
        let status = (api.prepare)(api.context, &request, &mut prepared, std::ptr::null_mut());
        assert_eq!(status, ABI_OK);
        let request = NativeWorldOriginCommitRequest { prepared };
        let status = (api.commit)(api.context, request, &mut moved, std::ptr::null_mut());
        assert_eq!(status, ABI_OK);
    }
}

/// A game that keeps what it was told of a grid's columns.
#[derive(Default)]
struct Knows {
    revision: u64,
    columns: BTreeMap<[i64; 2], Vec<(VoxelCoord, u64)>>,
}

impl Knows {
    fn ask(
        bridge: &mut RuntimeSpatialBridge,
        session: NativeSpatialSessionHandle,
        [x, z]: [i64; 2],
    ) -> Vec<(VoxelCoord, u64)> {
        let spatial = api(bridge);
        let request = NativeCollisionNavigationColumnRequest {
            session,
            x,
            z,
            grid_id: GRID,
        };
        let mut column = NativeCollisionNavigationColumnResult::default();
        let samples = unsafe {
            let status = (spatial.explain_collision_navigation_column)(
                spatial.context,
                &request,
                &mut column,
                std::ptr::null_mut(),
            );
            assert_eq!(status, ABI_OK);
            borrowed_slice(column.samples, column.samples_len, "samples").unwrap()
        };
        let stood = (samples.iter())
            .filter(|sample| sample.outcome == NativeCollisionNavigationSampleOutcome::Support);
        stood
            .map(|sample| (nav_cell(sample.cell), sample.standing_y.to_bits()))
            .collect()
    }

    /// Asks for all it does not know, in the box and around it.
    fn fill(&mut self, bridge: &mut RuntimeSpatialBridge, session: NativeSpatialSessionHandle) {
        for at in (-4..32).flat_map(|x| (-4..32).map(move |z| [x, z])) {
            let known = self.columns.entry(at);
            known.or_insert_with(|| Self::ask(bridge, session, at));
        }
    }

    /// Forgets what the grid's last publication changed, and finds the rest as
    /// it knows it. How many columns were named, or `None` for all of them.
    fn follow(
        &mut self,
        bridge: &mut RuntimeSpatialBridge,
        session: NativeSpatialSessionHandle,
    ) -> Option<usize> {
        let request = NativeCollisionNavigationChangesRequest {
            session,
            since_revision: self.revision,
            grid_id: GRID,
        };
        let changes = bridge.read_collision_navigation_changes(request).unwrap();
        let named = unsafe { borrowed_slice(changes.columns, changes.columns_len, "columns") };
        let named = named.unwrap().to_vec();
        self.revision = changes.navigation_revision;
        for column in &named {
            self.columns.remove(&[column.x, column.z]);
        }
        if changes.everything {
            assert!(named.is_empty());
            self.columns.clear();
        }
        let of_the_box = |[x, z]: [i64; 2]| (0..24).contains(&x) && (0..24).contains(&z);
        for (&at, known) in self.columns.iter().filter(|(at, _)| of_the_box(**at)) {
            assert_eq!(*known, Self::ask(bridge, session, at), "{at:?}");
        }
        self.fill(bridge, session);
        (!changes.everything).then_some(named.len())
    }
}

#[test]
fn a_grid_names_the_columns_that_a_publication_changed() {
    const BOX: i64 = 24;
    let (mut bridge, session) = bridge_with(terrain());
    let publish_at = |bridge: &mut RuntimeSpatialBridge, x: f32, deferred| {
        let mut request = request(session, BOX, deferred);
        request.world_min.x += x;
        request.world_max.x += x;
        bridge.replace_collision_navigation(&request).unwrap()
    };
    let publish = |bridge: &mut _, deferred| publish_at(bridge, 0.0, deferred);
    stand(&mut bridge, session, [16.0, 16.0]);
    publish(&mut bridge, false);
    let mut knows = Knows::default();
    assert_eq!(knows.follow(&mut bridge, session), None, "it knew of none");
    assert_eq!(knows.follow(&mut bridge, session), Some(0), "it has these");
    publish(&mut bridge, false);
    assert_eq!(knows.follow(&mut bridge, session), Some(0), "none changed");

    // A voxel, of which the game asks before the grid is derived again.
    dig(&mut bridge, session, [8, 1, 8]);
    dig(&mut bridge, session, [8, 2, 8]);
    knows.columns.clear();
    knows.fill(&mut bridge, session);
    dig(&mut bridge, session, [8, 0, 8]);
    let derived = publish(&mut bridge, false).derived_column_count as usize;
    assert!((1..=25).contains(&derived), "{derived} columns");
    assert_eq!(knows.follow(&mut bridge, session), Some(derived));

    // A static mesh that moves, from where it was to where it is.
    stand(&mut bridge, session, [4.0, 16.0]);
    publish(&mut bridge, false);
    let named = knows.follow(&mut bridge, session).expect("some");
    assert!((32..=128).contains(&named), "{named} columns");

    // Derived on a worker, with a change before it was asked for, one between
    // two that were, and one that it has not seen.
    dig(&mut bridge, session, [2, 1, 2]);
    publish(&mut bridge, true);
    dig(&mut bridge, session, [12, 1, 2]);
    publish(&mut bridge, true);
    dig(&mut bridge, session, [20, 1, 2]);
    settle(&mut bridge, session);
    let named = knows.follow(&mut bridge, session).expect("some");
    assert!((3..=75).contains(&named), "{named} columns");
    let left = publish(&mut bridge, false).derived_column_count as usize;
    assert_eq!(knows.follow(&mut bridge, session), Some(left));

    // The box moves with who walks in it: a strip comes and a strip goes.
    for (x, deferred) in [(3.0, false), (0.0, true)] {
        publish_at(&mut bridge, x, deferred);
        settle(&mut bridge, session);
        let named = knows.follow(&mut bridge, session);
        assert_eq!(named, Some(2 * 3 * BOX as usize), "to {x}");
    }

    // Whoever missed a publication hears that it may be anything.
    dig(&mut bridge, session, [8, 1, 12]);
    publish(&mut bridge, false);
    publish(&mut bridge, false);
    assert_eq!(knows.follow(&mut bridge, session), None);

    // So does everyone once the origin moved, which numbers all columns anew.
    move_origin(&mut bridge, session, 8);
    publish_at(&mut bridge, -8.0, false);
    assert_eq!(knows.follow(&mut bridge, session), None);

    let request = NativeCollisionNavigationChangesRequest {
        session,
        since_revision: 0,
        grid_id: GRID + 1,
    };
    let none = bridge.read_collision_navigation_changes(request).unwrap();
    assert!(none.everything && none.navigation_revision == 0);
}

#[test]
fn a_collision_edit_while_deriving_is_rederived_by_the_next_publication() {
    let (mut bridge, session) = bridge_with(terrain());
    bridge
        .replace_collision_navigation(&request(session, WIDTH, true))
        .unwrap();
    // The worker still holds the scene or has let it go; either way the
    // edit is recorded for the grid deriving.
    dig(&mut bridge, session, [30, 1, 30]);
    settle(&mut bridge, session);

    let receipt = bridge
        .replace_collision_navigation(&request(session, WIDTH, false))
        .unwrap();
    assert!(
        (1..=25).contains(&receipt.derived_column_count),
        "derived {} columns",
        receipt.derived_column_count
    );
    let (mut fresh, fresh_session) =
        bridge_with(Arc::clone(&bridge.sessions[&session.value].scene));
    fresh
        .replace_collision_navigation(&request(fresh_session, WIDTH, false))
        .unwrap();
    assert_eq!(
        installed(&bridge, session),
        installed(&fresh, fresh_session)
    );
}

#[test]
fn replacing_clearing_rebasing_or_disposing_drops_a_pending_derivation() {
    let scene = terrain();
    type Drop = fn(&mut RuntimeSpatialBridge, NativeSpatialSessionHandle);
    let drops: [(&str, Drop); 5] = [
        ("replace", |bridge, session| {
            bridge
                .replace_collision_navigation(&request(session, 8, false))
                .unwrap();
        }),
        ("clear grid", |bridge, session| {
            bridge
                .clear_navigation(NativeNavigationClearRequest {
                    session,
                    grid_id: GRID,
                })
                .unwrap();
        }),
        ("clear every grid", |bridge, session| {
            bridge
                .clear_navigation(NativeNavigationClearRequest {
                    session,
                    grid_id: 0,
                })
                .unwrap();
        }),
        ("rebase", |bridge, session| {
            let session = bridge.sessions.get_mut(&session.value).unwrap();
            let scene = Arc::clone(&session.scene);
            session.rebase_collision(scene, [0; 3], [0; 3]);
        }),
        ("dispose", |bridge, session| {
            let api = api(bridge);
            assert_eq!(
                unsafe { (api.destroy_session)(api.context, session, std::ptr::null_mut()) },
                ABI_OK
            );
        }),
    ];
    for (name, drop_it) in drops {
        let (mut bridge, session) = bridge_with(Arc::clone(&scene));
        bridge
            .replace_collision_navigation(&request(session, WIDTH, true))
            .unwrap();
        let cancel = cancel_flag(&bridge, session);
        assert!(!cancel.load(Ordering::Relaxed));
        drop_it(&mut bridge, session);
        assert!(cancel.load(Ordering::Relaxed), "{name}");
        if name == "dispose" {
            assert!(bridge.sessions.is_empty());
            continue;
        }
        bridge.settle_deferred_residency();
        let readout = read(&mut bridge, session);
        assert!(!readout.pending, "{name}");
        let expected = match name {
            "replace" => 64,
            _ => 0,
        };
        assert_eq!(
            readout.installed.walkable_cell_count, expected,
            "{name}: the grid is as the drop left it"
        );
    }

    // A second deferred request cancels the first and derives in its place.
    let (mut bridge, session) = bridge_with(scene);
    bridge
        .replace_collision_navigation(&request(session, WIDTH, true))
        .unwrap();
    let first = cancel_flag(&bridge, session);
    bridge
        .replace_collision_navigation(&request(session, 8, true))
        .unwrap();
    assert!(first.load(Ordering::Relaxed));
    assert_eq!(
        settle(&mut bridge, session).installed.walkable_cell_count,
        64
    );
}

#[test]
fn a_cancelled_worker_stops_between_runs() {
    let scene = terrain();
    let config = request(NativeSpatialSessionHandle { value: 0 }, WIDTH, true).config;
    let (policy, _) = CollisionNavigationPolicy::from_native(&config).unwrap();
    let grid = policy.grid().unwrap();
    let bounds = ColumnBounds {
        min_x: 0,
        max_x: WIDTH - 1,
        min_z: 0,
        max_z: WIDTH - 1,
    };
    let cancelled = AtomicBool::new(true);
    let derived = derive_collision_navigation(
        &scene,
        grid,
        DerivationKey {
            policy,
            world_min_y: 0.0,
            world_max_y: 12.0,
        },
        bounds,
        None,
        Lane::Worker(&cancelled),
    )
    .unwrap();
    assert!(derived.is_none());
}

/// What a collision edit made while a deferred derivation holds the scene
/// pays for copying it, against the same edit with the scene unshared, on
/// voxel ground of growing size:
/// `cargo test --release -p csharp-engine-services --lib measure_edit_while_deriving -- --ignored --nocapture`.
#[test]
#[ignore = "timing measurement"]
fn measure_edit_while_deriving() {
    for side in [64_i64, 256, 512] {
        let mut voxels = Vec::new();
        for x in 0..side {
            for z in 0..side {
                for y in 0..2 + (x + z) % 3 {
                    voxels.push([x, y, z]);
                }
            }
        }
        let count = voxels.len();
        let scene = VoxelCollisionScene::from_solid_voxels(1.0, 16, voxels).unwrap();
        let edit = |held: bool| {
            let (mut bridge, session) = bridge_with(Arc::new(scene.clone()));
            // What a deferred derivation's worker holds.
            let worker = held.then(|| Arc::clone(&bridge.sessions[&session.value].scene));
            let started = Instant::now();
            bridge
                .edit_scene(session, |session| {
                    session.change_collision(|_| ((), Vec::new()))
                })
                .unwrap();
            let elapsed = started.elapsed();
            drop(worker);
            elapsed
        };
        println!(
            "EDIT_WHILE_DERIVING side={side} voxels={count} edit_held_ms={:.2} edit_unshared_ms={:.2}",
            edit(true).as_secs_f64() * 1e3,
            edit(false).as_secs_f64() * 1e3,
        );
    }
}

/// Asks for the grid in one call and takes it in with the next, which in a
/// replay comes before the worker is done. What was installed.
fn on_tape(mut tape: runtime_replay::Tape, scene: &Arc<VoxelCollisionScene>) -> Option<Held> {
    let (mut bridge, session) = bridge_with(Arc::clone(scene));
    let replays = tape.is_replay();
    for call in 0..2_u64 {
        if replays {
            let next = tape.next(std::time::Duration::MAX);
            assert_eq!(next.map(|(_, call)| call), Some(call));
        } else {
            tape.asked(std::time::Duration::from_millis(call), &call, false);
        }
        let mut slot = Some(tape);
        let held = runtime_replay::hold(&mut slot);
        runtime_replay::begin_call("update", call);
        bridge.settle_deferred_residency();
        if call == 0 {
            bridge
                .replace_collision_navigation(&request(session, WIDTH, true))
                .unwrap();
            let worker = &bridge.sessions[&session.value].derivations[&GRID].worker;
            while !replays && !worker.is_finished() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        runtime_replay::end_call();
        drop(held);
        tape = slot.expect("given back");
        tape.done();
    }
    installed(&bridge, session)
}

#[test]
fn a_replay_waits_for_the_grid_the_recording_had() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("session.jsonl.zst");
    let scene = terrain();
    let recorded = on_tape(runtime_replay::Tape::record(&path).unwrap(), &scene);
    assert!(recorded.is_some());
    let replayed = on_tape(runtime_replay::Tape::replay(&path).unwrap(), &scene);
    assert!(replayed == recorded);
}

fn set_areas(
    bridge: &mut RuntimeSpatialBridge,
    session: NativeSpatialSessionHandle,
    areas: &[NativeNavigationArea],
    removed: &[u64],
) {
    let api = api(bridge);
    let request = NativeNavigationAreasRequest {
        session,
        areas: areas.as_ptr(),
        areas_len: areas.len(),
        removed: removed.as_ptr(),
        removed_len: removed.len(),
        grid_id: GRID,
    };
    let set = unsafe { (api.set_navigation_areas)(api.context, &request, std::ptr::null_mut()) };
    assert_eq!(set, ABI_OK);
}

/// The columns of the grid that are closed, and those that cost nine.
fn ruled(
    bridge: &RuntimeSpatialBridge,
    session: NativeSpatialSessionHandle,
) -> (Vec<[i64; 2]>, Vec<[i64; 2]>) {
    let rules = bridge.sessions[&session.value].grid(GRID).unwrap();
    let cells = rules.traversal().cells();
    let (closed, dear): (Vec<&svc_pathfinding::NavTraversalCell>, Vec<_>) =
        cells.partition(|cell| !cell.allowed);
    assert!(dear.iter().all(|cell| cell.cost == 9), "{dear:?}");
    let columns = |cells: Vec<&svc_pathfinding::NavTraversalCell>| {
        (cells.iter())
            .map(|cell| [cell.coord.x, cell.coord.z])
            .collect()
    };
    (columns(closed), columns(dear))
}

fn corner([x, y, z]: [f32; 3]) -> NativeVec3 {
    NativeVec3 { x, y, z }
}

#[test]
fn areas_count_on_every_grid_that_is_laid_under_their_id() {
    let floor = (-2..34).flat_map(|x| (-2..34).map(move |z| [x, 0, z]));
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 16, floor).unwrap();
    let (mut bridge, session) = bridge_with(Arc::new(scene));
    let door = NativeNavigationArea {
        id: 1,
        min: corner([4.0, 1.0, 6.45]),
        max: corner([6.0, 3.0, 6.5]),
        ..Default::default()
    };
    let square = NativeNavigationArea {
        id: 2,
        min: corner([5.0, 0.0, 6.0]),
        max: corner([7.0, 2.0, 8.0]),
        kind: NativeNavigationAreaKind::Dear,
        traversal_cost: 9,
        ..Default::default()
    };
    // Before there is any grid, and one upstairs that nobody stands in.
    let upstairs = NativeNavigationArea {
        id: 3,
        min: corner([0.0, 4.0, 0.0]),
        max: corner([9.0, 6.0, 9.0]),
        ..door
    };
    set_areas(&mut bridge, session, &[square, door, upstairs], &[]);
    let expected = (vec![[4, 6], [5, 6]], vec![[5, 7], [6, 6], [6, 7]]);
    let lay = |bridge: &mut RuntimeSpatialBridge, width: i64, deferred: bool| {
        bridge
            .replace_collision_navigation(&request(session, width, deferred))
            .unwrap()
    };
    lay(&mut bridge, 12, false);
    assert_eq!(ruled(&bridge, session), expected);
    // One that is changed while the next grid is being derived counts on both.
    lay(&mut bridge, 20, true);
    let wide = NativeNavigationArea {
        max: corner([7.0, 3.0, 6.5]),
        ..door
    };
    set_areas(&mut bridge, session, &[wide], &[]);
    let expected = (vec![[4, 6], [5, 6], [6, 6]], vec![[5, 7], [6, 7]]);
    assert_eq!(ruled(&bridge, session), expected);
    settle(&mut bridge, session);
    let grid = bridge.sessions[&session.value].grid(GRID).unwrap();
    assert_eq!(grid.projection.walkable_len(), 400);
    assert_eq!(ruled(&bridge, session), expected);
    // They go with the world, and lie right on a grid laid afterwards.
    navigation_grids::commit_world_origin(&mut bridge, session, [30, 0, -7]);
    assert_eq!(ruled(&bridge, session), expected);
    let mut moved = request(session, 20, false);
    (moved.world_min.x, moved.world_max.x) = (-30.0, -10.0);
    (moved.world_min.z, moved.world_max.z) = (7.0, 27.0);
    bridge.replace_collision_navigation(&moved).unwrap();
    let shifted = |columns: &[[i64; 2]]| columns.iter().map(|[x, z]| [x - 30, z + 7]).collect();
    assert_eq!(
        ruled(&bridge, session),
        (shifted(&expected.0), shifted(&expected.1))
    );
    // A door that opens is gone, and a grid that is cleared takes the rest.
    set_areas(&mut bridge, session, &[], &[1]);
    assert_eq!(ruled(&bridge, session).0, Vec::<[i64; 2]>::new());
    assert_eq!(ruled(&bridge, session).1.len(), 4);
    let clear = NativeNavigationClearRequest {
        session,
        grid_id: GRID,
    };
    bridge.clear_navigation(clear).unwrap();
    bridge.replace_collision_navigation(&moved).unwrap();
    assert_eq!(ruled(&bridge, session), (vec![], vec![]));
}
