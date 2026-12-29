//! A heightfield collider as a product uses it: tiles sampled when asked,
//! admitted off the update, and read by everything that reads the session's
//! collision, with no static mesh of the product's in the scene.

use super::*;

const CELLS: u32 = 8;
const REACH: f64 = 12.0;

fn ground(x: f64, z: f64) -> f32 {
    (0.8 * (x / 6.0).sin() + 0.5 * (z / 5.0).cos()) as f32
}

fn origin_anchor() -> NativeWorldOriginGlobalPosition {
    NativeWorldOriginGlobalPosition::default()
}

struct Walk {
    bridge: Box<RuntimeSpatialBridge>,
    session: NativeSpatialSessionHandle,
    collider: NativeHeightfieldColliderHandle,
    surface: fn(f64, f64) -> f32,
    tile_cells: u32,
    reach: f64,
}

impl Walk {
    fn new(surface: fn(f64, f64) -> f32, anchor: NativeWorldOriginGlobalPosition) -> Self {
        Self::over(surface, anchor, CELLS, REACH)
    }

    fn over(
        surface: fn(f64, f64) -> f32,
        anchor: NativeWorldOriginGlobalPosition,
        tile_cells: u32,
        reach: f64,
    ) -> Self {
        let mut bridge = Box::new(RuntimeSpatialBridge::new());
        let session = bridge
            .create(NativeSpatialSessionConfig {
                collision_voxel_size: 1.0,
                collision_chunk_size: 8,
                voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
            })
            .unwrap();
        let collider = bridge
            .create_collider(NativeHeightfieldColliderCreateRequest {
                session,
                tile_cells,
                cell_size: 1.0,
                reach,
                anchor,
            })
            .unwrap();
        Self {
            bridge,
            session,
            collider,
            surface,
            tile_cells,
            reach,
        }
    }

    fn focus(&mut self, x: f64, z: f64) {
        let focuses = [NativeHeightfieldColliderFocus { x, z }];
        self.bridge
            .set_focuses(&NativeHeightfieldColliderFocusRequest {
                collider: self.collider,
                focuses: focuses.as_ptr(),
                focuses_len: focuses.len(),
            })
            .unwrap();
    }

    fn requests(&mut self) -> Vec<NativeHeightfieldTileRequest> {
        let result = self
            .bridge
            .read_requests(NativeHeightfieldColliderRequestsRequest {
                collider: self.collider,
                max_requests: 0,
            })
            .unwrap();
        unsafe { std::slice::from_raw_parts(result.requests, result.requests_len) }.to_vec()
    }

    /// Sample every tile asked for, as a streamer would.
    fn sample(&mut self) {
        for tile in self.requests() {
            assert!(self.commit(&tile, self.surface));
        }
    }

    fn commit(
        &mut self,
        tile: &NativeHeightfieldTileRequest,
        surface: fn(f64, f64) -> f32,
    ) -> bool {
        let side = self.tile_cells as usize + 3;
        let heights: Vec<f32> = (0..side * side)
            .map(|index| {
                let (i, j) = ((index % side) as f64 - 1.0, (index / side) as f64 - 1.0);
                surface(
                    tile.origin_x + i * tile.cell_size,
                    tile.origin_z + j * tile.cell_size,
                )
            })
            .collect();
        self.bridge
            .commit_tile(&NativeHeightfieldColliderTileCommit {
                collider: self.collider,
                x: tile.x,
                z: tile.z,
                revision: tile.revision,
                heights: heights.as_ptr(),
                heights_len: heights.len(),
            })
            .unwrap()
            .accepted
    }

    fn read(&mut self, x: f64, z: f64, reach: f64) -> NativeHeightfieldColliderReadout {
        self.bridge
            .read(NativeHeightfieldColliderReadRequest {
                collider: self.collider,
                x,
                z,
                reach,
            })
            .unwrap()
    }

    /// Calls begin until the ground about (x, z) stands.
    fn admit(&mut self, x: f64, z: f64) {
        for _ in 0..2_000 {
            self.bridge.settle_deferred_residency();
            if self.read(x, z, self.reach).ready {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("the ground never stood: {:?}", self.read(x, z, self.reach));
    }

    fn arrive(&mut self, x: f64, z: f64) {
        self.focus(x, z);
        self.sample();
        self.admit(x, z);
    }

    /// Where a ray straight down over (x, z) meets the world, from `top`.
    fn ground_at(&mut self, x: f64, z: f64, top: f64) -> Option<f64> {
        let hit = self
            .bridge
            .cast_ray(&NativeSpatialRaycastRequest {
                session: self.session,
                origin: NativeVec3 {
                    x: x as f32,
                    y: top as f32,
                    z: z as f32,
                },
                direction: NativeVec3 {
                    x: 0.0,
                    y: -1.0,
                    z: 0.0,
                },
                max_distance: 100.0,
                filter: NativeSpatialQueryFilter {
                    collision_group: u32::MAX,
                    collision_mask: u32::MAX,
                },
                entities: std::ptr::null(),
                entities_len: 0,
                ignored_entities: std::ptr::null(),
                ignored_entities_len: 0,
                hitbox_overrides: std::ptr::null(),
                hitbox_overrides_len: 0,
            })
            .unwrap();
        hit.present.then_some(top - hit.distance)
    }

    /// One step of a character walking straight on.
    fn step(
        &mut self,
        position: NativeVec3,
        motion: NativeCharacterMotion,
        sequence: u64,
    ) -> NativeCharacterStepReceipt {
        let config = self.bridge.default_character_controller_config();
        self.bridge
            .propose_character(NativeCharacterStepRequest {
                dynamics: NativeCharacterDynamics::default(),
                tether: NativeCharacterTetherRequest::default(),
                session: self.session,
                position,
                motion,
                support: NativeCharacterSupport::default(),
                obstacles: std::ptr::null(),
                obstacles_len: 0,
                mesh_instances: std::ptr::null(),
                mesh_instances_len: 0,
                config,
                command: NativeCharacterControllerCommand {
                    movement: Default::default(),
                    planar_intent: NativeVec2 { x: 0.0, y: 1.0 },
                    heading_yaw_radians: -std::f32::consts::FRAC_PI_2,
                    jump_pressed: false,
                    jump_held: false,
                    crouch_requested: false,
                    external_velocity: NativeVec3::default(),
                    external_impulse: NativeVec3::default(),
                    step_seconds: 1.0 / 60.0,
                    sequence,
                },
            })
            .unwrap()
    }
}

/// The height the finest drawn ring draws at (x, z): the triangle of its cell,
/// by the drawn tile's own surface.
fn drawn(x: f64, z: f64) -> f32 {
    use svc_mesh::heightfield::{
        HeightfieldLayout, HeightfieldRingSpec, TileKey, TileSamples, TileSurface,
    };
    let layout = HeightfieldLayout::new(
        CELLS,
        &[
            HeightfieldRingSpec {
                cell_size: 1.0,
                reach: 16.0,
            },
            HeightfieldRingSpec {
                cell_size: 4.0,
                reach: 128.0,
            },
        ],
    )
    .unwrap();
    let side = f64::from(CELLS);
    let key = TileKey {
        ring: 0,
        x: (x / side).floor() as i64,
        z: (z / side).floor() as i64,
    };
    let origin = layout.origin(key);
    let heights = layout.height_side() as i64;
    let surface = TileSurface::new(
        &layout,
        0,
        TileSamples {
            heights: (0..heights * heights)
                .map(|index| {
                    let (i, j) = ((index % heights - 1) as f64, (index / heights - 1) as f64);
                    ground(origin[0] + i, origin[1] + j)
                })
                .collect(),
            ..TileSamples::default()
        },
    );
    surface.surface(x - origin[0], z - origin[1]).unwrap().0
}

#[test]
fn a_character_walks_sampled_ground_onto_tiles_it_had_to_wait_for() {
    let mut walk = Walk::new(ground, origin_anchor());
    walk.arrive(1.0, 1.0);
    let scene = walk.bridge.session_mut(walk.session).unwrap().scene.clone();
    assert!(
        scene.static_mesh_projection().instance_count() > 0,
        "the ground is in the collision scene"
    );
    let mut position = NativeVec3 {
        x: 1.0,
        y: ground(1.0, 1.0) + 2.0,
        z: 1.0,
    };
    let mut motion = NativeCharacterMotion {
        stance: NativeCharacterStance::Standing,
        fall_origin_y: position.y,
        peak_y: position.y,
        ..Default::default()
    };
    let mut feet_error = 0.0_f32;
    let mut walked = 0;
    for sequence in 1..1_200 {
        let receipt = walk.step(position, motion, sequence);
        position = receipt.transform.translation;
        motion = receipt.motion;
        if sequence % 20 == 0 {
            walk.arrive(f64::from(position.x), f64::from(position.z));
        }
        if sequence > 60 && receipt.ground.present {
            walked += 1;
            let feet = receipt.ground.point;
            let under = drawn(f64::from(feet.x), f64::from(feet.z));
            feet_error = feet_error.max((feet.y - under).abs());
        }
    }
    assert!(
        position.x.abs() > 40.0,
        "it walked across tiles: {position:?}"
    );
    assert!(walked > 900, "it stayed on the ground: {walked}");
    eprintln!("FEET {feet_error}");
    assert!(feet_error < 0.01, "feet and drawn ground: {feet_error}");
}

#[test]
fn ground_not_resident_is_not_ready_and_a_character_can_be_held_for_it() {
    let mut walk = Walk::new(ground, origin_anchor());
    walk.arrive(1.0, 1.0);
    assert!(
        walk.ground_at(200.0, 1.0, 20.0).is_none(),
        "nothing there yet"
    );
    assert!(!walk.read(200.0, 1.0, REACH).ready);
    walk.focus(200.0, 1.0);
    assert!(!walk.read(200.0, 1.0, REACH).ready, "wanted, not sampled");
    assert!(walk.read(200.0, 1.0, REACH).pending_tiles > 0);
    walk.sample();
    assert!(!walk.read(200.0, 1.0, REACH).ready, "sampled, not admitted");
    walk.admit(200.0, 1.0);
    let hit = walk.ground_at(200.0, 1.0, 20.0).unwrap();
    assert!((hit - f64::from(ground(200.0, 1.0))).abs() < 0.2);
    assert!(
        walk.ground_at(1.0, 1.0, 20.0).is_none(),
        "the old ground left"
    );
}

#[test]
fn a_ray_a_contact_and_a_navigation_grid_read_the_same_ground() {
    let mut walk = Walk::new(ground, origin_anchor());
    walk.arrive(4.0, 4.0);
    let (x, z) = (3.25, 2.5);
    let under = f64::from(drawn(x, z));
    let hit = walk.ground_at(x, z, 20.0).expect("a ray meets it");
    assert!(
        (hit - under).abs() < 1e-3,
        "ray {hit} against drawn {under}"
    );

    let shape = NativeSpatialShape {
        kind: NativeSpatialShapeKind::Sphere,
        center: NativeVec3::default(),
        half_extents: NativeVec3::default(),
        a: NativeVec3::default(),
        b: NativeVec3::default(),
        radius: 0.25,
    };
    let contacts_at = |walk: &mut Walk, height: f64| {
        let pose = NativeSpatialPose {
            translation: NativeVec3 {
                x: x as f32,
                y: height as f32,
                z: z as f32,
            },
            ..Default::default()
        };
        let api = api(&mut walk.bridge);
        let mut result = NativeSpatialContactResult {
            contacts: std::ptr::null(),
            contacts_len: 0,
            world_contact: false,
            truncated: false,
            projection_version: 0,
            source_revision: 0,
        };
        assert_eq!(
            unsafe {
                (api.overlap_contacts)(
                    api.context,
                    &NativeSpatialContactQueryRequest {
                        session: walk.session,
                        shape,
                        start: pose,
                        end: pose,
                        pivot: NativeVec3::default(),
                        filter: NativeSpatialQueryFilter {
                            collision_group: u32::MAX,
                            collision_mask: u32::MAX,
                        },
                        entities: std::ptr::null(),
                        entities_len: 0,
                        parts: std::ptr::null(),
                        parts_len: 0,
                        ignored_entities: std::ptr::null(),
                        ignored_entities_len: 0,
                        include_triggers: false,
                        exclude_world: false,
                        max_contacts: 0,
                    },
                    &mut result,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        result.world_contact
    };
    assert!(contacts_at(&mut walk, under + 0.1), "touching the ground");
    assert!(!contacts_at(&mut walk, under + 0.5), "above it");

    let api = api(&mut walk.bridge);
    let mut request = collision_navigation_request(walk.session);
    request.world_min = NativeVec3 {
        x: 0.0,
        y: -3.0,
        z: 0.0,
    };
    request.world_max = NativeVec3 {
        x: 8.0,
        y: 3.0,
        z: 8.0,
    };
    request.config.maximum_cells = 256;
    let mut receipt = NativeCollisionNavigationReplaceReceipt::default();
    assert_eq!(
        unsafe {
            (api.replace_collision_navigation)(
                api.context,
                &request,
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert!(
        receipt.walkable_cell_count >= 48,
        "the ground is walkable: {}",
        receipt.walkable_cell_count
    );
}

fn with_hole(x: f64, z: f64) -> f32 {
    if (8.0..16.0).contains(&x) && (0.0..8.0).contains(&z) {
        f32::NAN
    } else {
        ground(x, z)
    }
}

#[test]
fn nan_leaves_a_hole() {
    let mut walk = Walk::new(with_hole, origin_anchor());
    walk.arrive(4.0, 4.0);
    assert!(walk.ground_at(12.0, 4.0, 20.0).is_none(), "a hole");
    assert!(walk.ground_at(4.0, 4.0, 20.0).is_some());
    assert!(walk.ground_at(20.0, 4.0, 20.0).is_some());
    assert!(walk.read(12.0, 4.0, 0.0).ready, "a hole is settled ground");
}

fn raised(x: f64, z: f64) -> f32 {
    ground(x, z) + 3.0
}

#[test]
fn invalidating_resamples_and_the_old_ground_stands_until_the_new_lands() {
    let mut walk = Walk::new(ground, origin_anchor());
    walk.arrive(4.0, 4.0);
    let before = walk.ground_at(4.0, 4.0, 20.0).unwrap();
    walk.bridge
        .invalidate(NativeHeightfieldColliderInvalidateRequest {
            collider: walk.collider,
            min_x: 3.0,
            min_z: 3.0,
            max_x: 5.0,
            max_z: 5.0,
        })
        .unwrap();
    assert_eq!(walk.ground_at(4.0, 4.0, 20.0), Some(before));
    let requests = walk.requests();
    assert_eq!(requests.len(), 1);
    let mut stale = requests[0];
    stale.revision -= 1;
    assert!(!walk.commit(&stale, raised), "a stale revision is ignored");
    assert!(walk.commit(&requests[0], raised));
    walk.bridge.session_mut(walk.session).unwrap().settle();
    let after = walk.ground_at(4.0, 4.0, 20.0).unwrap();
    assert!((after - before - 3.0).abs() < 1e-3, "{before} then {after}");
}

#[test]
fn a_rebase_moves_the_ground_with_the_world_and_new_tiles_land_in_place() {
    let anchor = NativeWorldOriginGlobalPosition {
        cell_x: 100,
        ..Default::default()
    };
    let mut walk = Walk::new(ground, anchor);
    walk.arrive(4.0, 4.0);
    let before = walk.ground_at(104.0, 4.0, 20.0).unwrap();
    let world_origin = crate::world_origin::api(&mut walk.bridge);
    let request = NativeWorldOriginPrepareRequest {
        session: walk.session,
        target_cell_x: 96,
        target_cell_y: 0,
        target_cell_z: 0,
        entities: std::ptr::null(),
        entities_len: 0,
        exclude_outside_envelope: false,
    };
    let mut prepared = NativeWorldOriginPreparedHandle::default();
    assert_eq!(
        unsafe {
            (world_origin.prepare)(
                world_origin.context,
                &request,
                &mut prepared,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut receipt = NativeWorldOriginCommitReceipt::default();
    assert_eq!(
        unsafe {
            (world_origin.commit)(
                world_origin.context,
                NativeWorldOriginCommitRequest { prepared },
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    // The world's 104 now stands at 8 in the session's frame.
    assert_eq!(walk.ground_at(8.0, 4.0, 20.0), Some(before));
    // Nothing moved in the collider's own units: a new tile lands in place.
    walk.arrive(40.0, 4.0);
    let hit = walk.ground_at(44.0, 4.0, 20.0).unwrap();
    assert!((hit - f64::from(drawn(40.0, 4.0))).abs() < 1e-3);
}

#[test]
fn a_destroyed_collider_takes_its_ground() {
    let mut walk = Walk::new(ground, origin_anchor());
    walk.arrive(4.0, 4.0);
    walk.bridge.destroy_collider(walk.collider).unwrap();
    walk.bridge.session_mut(walk.session).unwrap().settle();
    assert!(walk.ground_at(4.0, 4.0, 20.0).is_none());
    assert!(walk
        .bridge
        .read(NativeHeightfieldColliderReadRequest {
            collider: walk.collider,
            ..Default::default()
        })
        .is_err());
}

/// A town's composition of placed artifacts (grid 7) and a wild grid
/// derived from a heightfield collider around the walker (grid 2) stand side
/// by side: publishing either, sync or deferred, leaves the other installed
/// and answering, and only a collision grid on the composition's own id
/// ends it.
#[test]
fn a_heightfield_grid_stands_beside_an_artifact_composition() {
    const TOWN: u64 = 7;
    const WILD: u64 = 2;
    let path = "spatial/town.json";
    let mut content = crate::content::RuntimeContentBridge::new(BTreeMap::from([(
        path.to_owned(),
        spatial_artifact(
            "town",
            0.25,
            &[(0, 0, 0, 0.0), (1, 0, 0, 0.0), (2, 0, 0, 0.0)],
        ),
    )]));
    let artifact = open_content(&mut content, path);
    let mut walk = Walk::new(ground, origin_anchor());
    walk.bridge.bind_content(&content);
    walk.arrive(4.0, 4.0);
    let session = walk.session;

    let place = |walk: &mut Walk, id: u64, column: i64, removed: &[u64], deferred: bool| {
        let admitted = [NativeSpatialContentArtifactInstance {
            id,
            content: artifact,
            column_offset: column,
            level_offset: 0,
            row_offset: 40,
            quarter_turns: 0,
            translation: NativeVec3::default(),
        }];
        walk.bridge
            .apply_content_artifact_residency(&NativeSpatialContentArtifactResidencyRequest {
                session,
                admitted: admitted.as_ptr(),
                admitted_len: usize::from(id != 0),
                removed: removed.as_ptr(),
                removed_len: removed.len(),
                navigation_grid_id: TOWN,
                navigation_chunk_size: 8,
                navigation_max_step_cells: 1,
                deferred,
            })
            .unwrap();
        walk.bridge.settle_deferred(session).unwrap();
    };
    let wild = |walk: &mut Walk, grid_id: u64, min: f32, deferred: bool| {
        let mut request = collision_navigation_request(session);
        request.world_min = NativeVec3 {
            x: min,
            y: -3.0,
            z: min,
        };
        request.world_max = NativeVec3 {
            x: min + 8.0,
            y: 3.0,
            z: min + 8.0,
        };
        request.config.grid_id = grid_id;
        request.config.maximum_cells = 256;
        request.deferred = deferred;
        walk.bridge.replace_collision_navigation(&request).unwrap();
        let started = std::time::Instant::now();
        while walk.bridge.sessions[&session.value]
            .derivations
            .contains_key(&grid_id)
        {
            assert!(started.elapsed().as_secs() < 60, "never derived");
            walk.bridge.settle_deferred_residency();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };
    // Each grid's id, kind, cells and hash.
    let held = |walk: &mut Walk| {
        let grids = walk
            .bridge
            .read_navigation_grids(NativeNavigationGridsRequest { session })
            .unwrap();
        unsafe { std::slice::from_raw_parts(grids.grids, grids.grids_len) }
            .iter()
            .map(|grid| {
                (
                    grid.grid_id,
                    grid.kind,
                    grid.walkable_cell_count,
                    grid.projection_hash,
                )
            })
            .collect::<Vec<_>>()
    };
    let town_step = |walk: &mut Walk, to: f32| {
        walk.bridge
            .evaluate_navigation(NativeNavigationStepRequest {
                session,
                from: NativeVec3 {
                    x: 40.5,
                    y: 0.02,
                    z: 40.5,
                },
                target: NativeVec3 {
                    x: to,
                    y: 0.02,
                    z: 40.5,
                },
                max_step_units: 0.5,
                max_visited: 64,
                grid_id: TOWN,
                ..Default::default()
            })
            .unwrap()
            .outcome
    };
    let composing = |walk: &Walk| walk.bridge.sessions[&session.value].content.active;

    place(&mut walk, 1, 40, &[], false);
    let town = held(&mut walk);
    assert_eq!(town.len(), 1);
    assert_eq!(
        town_step(&mut walk, 42.5),
        NativeNavigationPathOutcome::Reached
    );

    // Publishing the wild grid, in the call or off it, leaves the town.
    for (min, deferred) in [(0.0, false), (2.0, true)] {
        wild(&mut walk, WILD, min, deferred);
        let grids = held(&mut walk);
        assert_eq!(grids.len(), 2, "deferred {deferred}: {grids:?}");
        assert_eq!(grids[0].0, WILD);
        assert_eq!(grids[0].1, NativeNavigationProjectionKind::CollisionDerived);
        assert!(grids[0].2 >= 48, "the ground is walkable: {grids:?}");
        assert_eq!(grids[1], town[0], "deferred {deferred}");
        assert!(composing(&walk));
        assert_eq!(
            town_step(&mut walk, 42.5),
            NativeNavigationPathOutcome::Reached
        );
    }
    let wild_grid = held(&mut walk)[0];

    // Placing and removing artifacts, in the call or off it, leaves the
    // wild grid; the town grows and shrinks.
    for deferred in [false, true] {
        place(&mut walk, 2, 43, &[], deferred);
        let grids = held(&mut walk);
        assert_eq!(grids[0], wild_grid, "deferred {deferred}");
        assert_eq!(grids[1].2, 6, "deferred {deferred}");
        assert_eq!(
            town_step(&mut walk, 45.5),
            NativeNavigationPathOutcome::Reached
        );
        place(&mut walk, 0, 0, &[2], deferred);
        assert_eq!(held(&mut walk), [wild_grid, town[0]], "deferred {deferred}");
    }

    // A wild derivation still running when an artifact is placed installs
    // beside the town.
    let mut request = collision_navigation_request(session);
    request.world_min = NativeVec3 {
        x: 0.0,
        y: -3.0,
        z: 0.0,
    };
    request.world_max = NativeVec3 {
        x: 8.0,
        y: 3.0,
        z: 8.0,
    };
    request.config.grid_id = WILD;
    request.config.maximum_cells = 256;
    request.deferred = true;
    walk.bridge.replace_collision_navigation(&request).unwrap();
    place(&mut walk, 2, 43, &[], false);
    wild(&mut walk, WILD, 0.0, true);
    let grids = held(&mut walk);
    assert_eq!(grids[0].0, WILD);
    assert!(grids[0].2 >= 48);
    assert_eq!(grids[1].2, 6);

    // Collision residency taking an artifact out recomposes the town where
    // it stands; the wild grid stays the one published last.
    let removed = [2_u64];
    walk.bridge
        .apply_collision_residency(&NativeCollisionResidencyRequest {
            session,
            assets: std::ptr::null(),
            assets_len: 0,
            vertices: std::ptr::null(),
            vertices_len: 0,
            triangles: std::ptr::null(),
            triangles_len: 0,
            instances: std::ptr::null(),
            instances_len: 0,
            removed_assets: std::ptr::null(),
            removed_assets_len: 0,
            removed_instances: removed.as_ptr(),
            removed_instances_len: removed.len(),
            deferred: false,
        })
        .unwrap();
    let grids = held(&mut walk);
    assert_eq!(grids[1], town[0]);
    let session_state = &walk.bridge.sessions[&session.value];
    assert_eq!(session_state.grid(0).unwrap().grid_id(), WILD);
    assert!(session_state.content.active);

    // A collision grid on the town's own id replaces it and ends the
    // composition.
    wild(&mut walk, TOWN, 0.0, false);
    let grids = held(&mut walk);
    assert_eq!(grids.len(), 2);
    assert!(grids
        .iter()
        .all(|grid| grid.1 == NativeNavigationProjectionKind::CollisionDerived));
    assert!(!composing(&walk));
}

/// Hills with a steep side here and there, which no walker takes.
fn hills(x: f64, z: f64) -> f32 {
    let steep = 6.0 / (1.0 + (-(x + 0.3 * z - 30.0) * 1.5).exp()) * (z / 9.0).sin().max(0.0);
    (3.0 * (x / 17.0).sin() + 2.0 * (z / 13.0).cos() + 0.3 * (x / 2.5).sin() + steep) as f32
}

/// A walker's grid over the ground about (x, 0), `half` to every side.
fn walking_request(
    session: NativeSpatialSessionHandle,
    x: f64,
    half: f64,
    cell: f64,
) -> NativeCollisionNavigationReplaceRequest {
    let mut request = collision_navigation_request(session);
    let corner = |side: f64, y: f64| NativeVec3 {
        x: (x + side) as f32,
        y: y as f32,
        z: side as f32,
    };
    (request.world_min, request.world_max) = (corner(-half, -10.0), corner(half, 16.0));
    request.config = collision_navigation::flat_config(cell, 1, 0.3, 1.8, 45.0);
    request.config.character.surface.maximum_step_height = 0.35;
    request.config.maximum_drop = 0.35;
    request.config.maximum_cells = 1 << 16;
    request
}

fn walking_grid(
    walk: &mut Walk,
    x: f64,
    half: f64,
    cell: f64,
) -> NativeCollisionNavigationReplaceReceipt {
    let request = walking_request(walk.session, x, half, cell);
    walk.bridge.replace_collision_navigation(&request).unwrap()
}

/// A creature 8 units behind a player who walks 60 units over hills has a
/// grid that goes with them. While tiles come and go each grid is the one
/// derived whole there, only what is new is derived, and the way across the
/// tiles' borders is found.
#[test]
fn a_grid_follows_a_walker_over_ground_that_comes_and_goes() {
    use navigation_boxes::{fingerprint, GRID};
    const HALF: f64 = 11.0;
    let mut walk = Walk::new(hills, origin_anchor());
    walk.arrive(0.0, 0.0);
    let session = walk.session;
    walking_grid(&mut walk, 0.0, HALF, 0.5);
    let whole = |walk: &Walk, x: f64| {
        let mut other = Walk::new(hills, origin_anchor());
        other
            .bridge
            .sessions
            .get_mut(&other.session.value)
            .unwrap()
            .scene = std::sync::Arc::clone(&walk.bridge.sessions[&session.value].scene);
        walking_grid(&mut other, x, HALF, 0.5);
        fingerprint(&other.bridge, other.session)
    };
    for step in 1..=30 {
        let x = f64::from(step) * 2.0;
        // The box goes ahead of the ground, which stands a little later.
        walk.focus(x, 0.0);
        walking_grid(&mut walk, x, HALF, 0.5);
        assert_eq!(fingerprint(&walk.bridge, session), whole(&walk, x));
        walk.sample();
        walk.admit(x, 0.0);
        let receipt = walking_grid(&mut walk, x, HALF, 0.5);
        assert!(receipt.derived_column_count * 3 < receipt.reused_column_count * 2);
        assert_eq!(fingerprint(&walk.bridge, session), whole(&walk, x), "{x}");

        let stand = |walk: &mut Walk, x: f64| {
            let grid = walk.bridge.sessions[&session.value].grid(GRID).unwrap();
            let mapping = grid.vertical_mapping.as_ref().unwrap();
            let (_, height, [x, z]) = mapping
                .stood_on()
                .min_by(|(_, _, a), (_, _, b)| {
                    (a[0] - x).hypot(a[1]).total_cmp(&(b[0] - x).hypot(b[1]))
                })
                .unwrap();
            NativeVec3 {
                x: x as f32,
                y: height as f32,
                z: z as f32,
            }
        };
        let step = NativeNavigationStepRequest {
            session,
            from: stand(&mut walk, x - 8.0),
            target: stand(&mut walk, x),
            max_step_units: 0.5,
            max_visited: 4096,
            grid_id: GRID,
            ..Default::default()
        };
        let step = walk.bridge.evaluate_navigation(step).unwrap();
        assert_eq!(step.outcome, NativeNavigationPathOutcome::Reached, "{x}");
    }
    let tiles = walk.read(60.0, 0.0, REACH);
    assert!(
        tiles.resident_tiles < 40,
        "the ground behind left: {tiles:?}"
    );
}

/// Ledges a little too high to step onto, and grooves across them.
fn broken(x: f64, z: f64) -> f32 {
    let ledge = 1.2 * (x / 5.0).floor().rem_euclid(2.0);
    let groove = if z.rem_euclid(7.0) < 1.0 { -4.0 } else { 0.0 };
    (0.4 * (x / 11.0).sin() + ledge + groove) as f32
}

/// For a body that jumps up ledges and over gaps and goes diagonally the edges
/// between the columns that stay are kept, jumps told from walks.
#[test]
fn a_grid_that_moves_keeps_its_jumps() {
    let grid = |walk: &mut Walk, x: f64| {
        let mut request = walking_request(walk.session, x, 11.0, 0.5);
        let mut character = character_config(request.config.character).unwrap();
        character.vertical.jump_speed = 8.5;
        character.vertical.gravity = 24.0;
        character.ground.forward_speed = 7.0;
        character.air.maximum_speed = 7.0;
        character.air.wish_speed_cap = 7.0;
        character.air.acceleration = 10.0;
        request.config.character = native_character_config(character);
        request.config.maximum_drop = 2.0;
        request.config.jump_ledges = true;
        request.config.jump_gap_cells = 4;
        request.config.diagonal_neighbors = true;
        let receipt = walk.bridge.replace_collision_navigation(&request).unwrap();
        let grid = walk.bridge.sessions[&walk.session.value].grid(navigation_boxes::GRID);
        let grid = grid.unwrap();
        let (admission, kinds) = (&grid.edge_admission, &grid.edge_kinds);
        let (admission, kinds) = (admission.as_ref().unwrap(), kinds.as_ref().unwrap());
        let cells = grid.projection.walkable_cells();
        let edges = cells.flat_map(|from| admission.from(from).map(move |to| (from, to)));
        let edges: Vec<_> = edges
            .map(|(from, to)| (from, to, kinds.is_jump(from, to)))
            .collect();
        (receipt, edges, grid.projection_hash())
    };
    let mut walk = Walk::new(broken, origin_anchor());
    walk.arrive(0.0, 0.0);
    grid(&mut walk, 0.0);
    for step in 1..=8 {
        let x = f64::from(step) * 1.5;
        walk.arrive(x, 0.0);
        let (receipt, edges, hash) = grid(&mut walk, x);
        assert!(receipt.derived_column_count < receipt.reused_column_count);
        let mut other = Walk::new(broken, origin_anchor());
        other.arrive(x, 0.0);
        let (whole, its_edges, its_hash) = grid(&mut other, x);
        assert_eq!((edges.len(), hash), (its_edges.len(), its_hash), "{x}");
        assert!(edges == its_edges, "{x}");
        assert!(receipt.edge_test_count * 2 < whole.edge_test_count);
        let jumps = edges.iter().filter(|(_, _, jump)| *jump).count();
        assert!(jumps > 100, "{jumps} jumps");
    }
}

/// What a grid that goes with a walker costs over such ground:
/// `cargo test --release -p csharp-engine-services --lib measure_a_grid_over_hills -- --ignored --nocapture`.
#[test]
#[ignore = "timing measurement"]
fn measure_a_grid_over_hills() {
    for (half, cell) in [(32.0, 1.0), (32.0, 0.5), (48.0, 0.5)] {
        let mut walk = Walk::over(hills, origin_anchor(), 32, 96.0);
        walk.arrive(0.0, 0.0);
        let first = walking_grid(&mut walk, 0.0, half, cell);
        let mut steps: Vec<_> = (1..=40)
            .map(|step| {
                let x = f64::from(step) * 2.0;
                walk.arrive(x, 0.0);
                let receipt = walking_grid(&mut walk, x, half, cell);
                (
                    receipt.derivation_microseconds,
                    receipt.derived_column_count,
                )
            })
            .collect();
        steps.sort_unstable();
        println!(
            "{0} x {0} at {cell}: {1} columns in {2:.1} ms, {3} walkable; 2 units on {4:.2} ms, at most {5:.2} ms ({6} columns); {7}",
            half * 2.0,
            first.derived_column_count,
            first.derivation_microseconds as f64 / 1000.0,
            first.walkable_cell_count,
            steps[20].0 as f64 / 1000.0,
            steps[39].0 as f64 / 1000.0,
            steps[39].1,
            navigation_boxes::fingerprint(&walk.bridge, walk.session),
        );
    }
}
