use super::*;
use crate::{
    StaticMeshAssetId, StaticMeshColliderAsset, StaticMeshColliderInstance, VoxelCollisionScene,
};
use svc_collision::StaticMeshInstanceId;

/// Rock filling 0..20 × 0..6 × 0..20 but where `open`.
fn rock(open: impl Fn(i64, i64, i64) -> bool) -> VoxelCollisionScene {
    let mut solids = Vec::new();
    for x in 0..20 {
        for y in 0..6 {
            for z in 0..20 {
                if !open(x, y, z) {
                    solids.push([x, y, z]);
                }
            }
        }
    }
    VoxelCollisionScene::from_solid_voxels(1.0, 8, solids).unwrap()
}

/// A passage two metres square cut along +x from (2, 1, 2) to x = 16, then
/// turning along +z out of the rock at z = 20.
fn bending_passage() -> VoxelCollisionScene {
    rock(|x, y, z| {
        (1..3).contains(&y)
            && (((2..16).contains(&x) && (2..4).contains(&z))
                || ((14..16).contains(&x) && (2..20).contains(&z)))
    })
}

/// Two rooms, x 1..9 and 11..19, parted by rock two metres thick: where
/// `doorway`, a doorway through it at z 15..17, y 1..4; without `wall`, no
/// rock between them at all.
fn two_rooms(doorway: bool, wall: bool) -> VoxelCollisionScene {
    rock(|x, y, z| {
        let room = (1..5).contains(&y) && (1..19).contains(&z);
        let side = (1..9).contains(&x) || (11..19).contains(&x);
        let door = doorway && (9..11).contains(&x) && (15..17).contains(&z) && (1..4).contains(&y);
        let gap = !wall && (9..11).contains(&x);
        room && (side || door || gap)
    })
}

type Mesh = (StaticMeshColliderAsset, StaticMeshColliderInstance);

/// Closed boxes, each `[min, max]`, as one mesh wound outward.
fn box_mesh(id: u64, boxes: &[[[f64; 3]; 2]]) -> Mesh {
    let mut positions = Vec::new();
    let mut triangles = Vec::new();
    for [min, max] in boxes {
        let base = positions.len() as u32;
        for corner in 0..8 {
            positions.push([
                if corner & 1 == 0 { min[0] } else { max[0] },
                if corner & 2 == 0 { min[1] } else { max[1] },
                if corner & 4 == 0 { min[2] } else { max[2] },
            ]);
        }
        for [a, b, c, d] in [
            [0, 2, 6, 4],
            [1, 5, 7, 3],
            [0, 4, 5, 1],
            [2, 3, 7, 6],
            [0, 1, 3, 2],
            [4, 6, 7, 5],
        ] {
            triangles.push([base + a, base + c, base + b]);
            triangles.push([base + a, base + d, base + c]);
        }
    }
    (
        StaticMeshColliderAsset::new(StaticMeshAssetId(id), positions, triangles).unwrap(),
        StaticMeshColliderInstance {
            id: StaticMeshInstanceId(id),
            asset: StaticMeshAssetId(id),
            transform: Default::default(),
        },
    )
}

fn place(scene: &mut VoxelCollisionScene, meshes: Vec<Mesh>) {
    let (assets, instances): (Vec<_>, Vec<_>) = meshes.into_iter().unzip();
    scene
        .replace_static_mesh_colliders(assets, instances)
        .unwrap();
}

fn found(routes: &AirRoutes, index: usize) -> &AirRoute {
    routes.routes[index]
        .as_ref()
        .unwrap_or_else(|failure| panic!("no route: {failure:?} in {routes:?}"))
}

#[test]
fn a_route_follows_a_bending_passage_across_chunks() {
    let scene = bending_passage();
    let start = [3.0, 2.0, 3.0];
    let end = [15.0, 2.0, 17.5];
    assert!(!SoundWalls::of(&scene).segment_clear(start, end));
    let graph = AirGraph::around(SoundWalls::of(&scene), &[start, end], 24.0);
    let routes = graph.route(SoundWalls::of(&scene), start, &[end], 60.0);
    let route = found(&routes, 0);
    // Round the inside corner at (14, 4) the path is about 25 m, against
    // 19 m straight through the rock.
    assert!((24.0..28.0).contains(&route.metres), "{route:?}");
    // It leaves the start along +x and arrives at the end along +z.
    let leaves = route.near_start();
    let arrives = route.near_end();
    assert!(leaves[0] > start[0] + 1.5, "{leaves:?}");
    assert!(arrives[2] < end[2] - 1.5, "{arrives:?}");
    assert!(!routes.incomplete);
    // Either way round it is as long.
    let back = graph.route(SoundWalls::of(&scene), end, &[start], 60.0);
    assert!(
        (found(&back, 0).metres - route.metres).abs() < 1e-4,
        "{back:?}"
    );
}

#[test]
fn a_sealed_room_is_unreachable_and_an_unbuilt_one_is_not_known() {
    let scene = rock(|x, y, z| {
        (1..3).contains(&y)
            && (((2..12).contains(&x) && (2..4).contains(&z))
                || ((14..16).contains(&x) && (8..16).contains(&z)))
    });
    let (start, end) = ([3.0, 2.0, 3.0], [15.0, 2.0, 15.0]);
    let graph = AirGraph::around(SoundWalls::of(&scene), &[start, end], 24.0);
    let routes = graph.route(SoundWalls::of(&scene), start, &[end], 60.0);
    assert_eq!(routes.routes[0], Err(AirRouteFailure::Unreachable));
    let only_start = AirGraph::default().with_chunk(
        [0, 0, 0],
        Arc::new(AirChunk::build(SoundWalls::of(&scene), [0, 0, 0])),
    );
    let far = [15.0, 2.0, 40.0];
    assert_eq!(
        only_start
            .route(SoundWalls::of(&scene), start, &[far], 60.0)
            .routes[0],
        Err(AirRouteFailure::NotBuilt)
    );
}

#[test]
fn a_pocket_holds_its_air_and_opens_into_the_next_chunk() {
    let scene = bending_passage();
    let graph = AirGraph::around(SoundWalls::of(&scene), &[[8.0, 2.0, 8.0]], 20.0);
    let id = graph.pocket_at([3.0, 2.0, 3.0]).expect("in the passage");
    assert_eq!(id.chunk, [0, 0, 0]);
    let pocket = graph.pocket(id).unwrap();
    // 14 × 2 × 2 m along x and 2 × 12 × 2 m on along z within the chunk.
    assert!((pocket.volume_m3 - 104.0).abs() < 1e-9, "{pocket:?}");
    assert_eq!(pocket.min, [2.0, 1.0, 2.0]);
    assert_eq!(pocket.max, [16.0, 3.0, 16.0]);
    let openings = graph.openings(id);
    assert_eq!(openings.len(), 1, "{openings:?}");
    assert!((openings[0].area_m2 - 4.0).abs() < 1e-9, "{openings:?}");
    assert_eq!(openings[0].leads_to.len(), 1);
    assert_eq!(openings[0].leads_to[0].chunk, [0, 0, 1]);
    assert!(graph.pocket_at([0.5, 0.5, 0.5]).is_none(), "rock");
    // A chunk with nothing in it is one pocket of open air.
    let open = AirGraph::around(SoundWalls::of(&scene), &[[100.0, 100.0, 100.0]], 1.0);
    let sky = open.pocket_at([100.0, 100.0, 100.0]).unwrap();
    assert!(open.chunk(sky.chunk).unwrap().is_open());
    assert!((open.pocket(sky).unwrap().volume_m3 - 4096.0).abs() < 1e-9);
}

#[test]
fn a_thin_door_closes_a_doorway_and_opening_it_rebuilds_only_its_chunks() {
    let mut scene = two_rooms(true, true);
    place(
        &mut scene,
        vec![box_mesh(1, &[[[9.95, 1.0, 15.0], [10.05, 4.0, 17.0]]])],
    );
    let (source, target) = ([5.0, 2.0, 3.0], [15.0, 2.0, 3.0]);
    let mut watch = AirSceneWatch::default();
    assert_eq!(
        watch.observe(SoundWalls::of(&scene)),
        AirSceneChange::Everything { moved: true }
    );
    let mut graph = AirGraph::around(SoundWalls::of(&scene), &[source, target], 24.0);
    let built = graph.chunk_count();
    assert_eq!(
        graph
            .route(SoundWalls::of(&scene), source, &[target], 60.0)
            .routes[0],
        Err(AirRouteFailure::Unreachable),
        "a door thinner than a cell parts the rooms"
    );

    // The door goes.
    place(&mut scene, Vec::new());
    let change = watch.observe(SoundWalls::of(&scene));
    assert!(matches!(change, AirSceneChange::Regions(_)), "{change:?}");
    let touched: Vec<AirChunkKey> = graph
        .chunk_keys()
        .filter(|key| change.reaches(*key))
        .collect();
    assert!(
        !touched.is_empty() && touched.len() <= 2,
        "{touched:?} of {built}"
    );
    for key in touched {
        graph = graph.with_chunk(key, Arc::new(AirChunk::build(SoundWalls::of(&scene), key)));
    }
    let routes = graph.route(SoundWalls::of(&scene), source, &[target], 60.0);
    let route = found(&routes, 0);
    // Out to the doorway at (10, 16) and back: about 27 m.
    assert!((26.0..31.0).contains(&route.metres), "{route:?}");
    assert!(route.near_start()[2] > source[2] + 1.5, "{route:?}");
}

#[test]
fn a_door_beside_the_scene_closes_what_one_in_it_would() {
    let leaf = TurnedBox::new([9.95, 1.0, 15.0], [10.05, 4.0, 17.0], 0.0);
    let shut = SoundSolids::NONE.changed([(4, leaf)], &[]).unwrap();
    let beside = two_rooms(true, true);
    let mut within = two_rooms(true, true);
    place(
        &mut within,
        vec![box_mesh(1, &[[[9.95, 1.0, 15.0], [10.05, 4.0, 17.0]]])],
    );
    let walls = |solids| SoundWalls {
        scene: &beside,
        solids,
    };
    let (source, target) = ([5.0, 2.0, 3.0], [15.0, 2.0, 3.0]);
    let closed = AirGraph::around(walls(&shut), &[source, target], 24.0);
    let meshed = AirGraph::around(SoundWalls::of(&within), &[source, target], 24.0);
    for key in closed.chunk_keys() {
        for cell in 0..AIR_CHUNK_CELLS.pow(3) {
            let at = [0, 1, 2].map(|axis| {
                let along = cell / AIR_CHUNK_CELLS.pow(axis) % AIR_CHUNK_CELLS;
                chunk_min(key)[axis as usize] + (along as f64 + 0.5) * AIR_CELL_METRES
            });
            assert_eq!(closed.pocket_at(at), meshed.pocket_at(at), "{at:?}");
        }
    }
    let route = |graph: &AirGraph, solids| {
        let routes = graph.route(walls(solids), source, &[target], 60.0);
        routes.routes[0].clone()
    };
    assert_eq!(route(&closed, &shut), Err(AirRouteFailure::Unreachable));

    // Opened, only the chunks it stood in are built again.
    let mut watch = AirSceneWatch::default();
    watch.observe(walls(&shut));
    assert_eq!(watch.observe(walls(&shut)), AirSceneChange::None);
    let open = shut.changed([], &[4]).unwrap();
    let change = watch.observe(walls(&open));
    let touched: Vec<AirChunkKey> = (closed.chunk_keys())
        .filter(|key| change.reaches(*key))
        .collect();
    assert!((1..=2).contains(&touched.len()), "{touched:?}");
    let mut graph = closed;
    for key in touched {
        graph = graph.with_chunk(key, Arc::new(AirChunk::build(walls(&open), key)));
    }
    assert!((26.0..31.0).contains(&route(&graph, &open).unwrap().metres));
}

#[test]
fn a_crack_wider_than_a_cell_stays_open() {
    // The rooms joined across their whole side, but for a static-mesh wall
    // with a 0.6 m slit off the cell grid.
    let mut scene = two_rooms(false, false);
    place(
        &mut scene,
        vec![box_mesh(
            1,
            &[
                [[9.0, 1.0, 1.0], [11.0, 5.0, 8.13]],
                [[9.0, 1.0, 8.73], [11.0, 5.0, 19.0]],
            ],
        )],
    );
    let (source, target) = ([5.0, 2.0, 3.0], [15.0, 2.0, 3.0]);
    let graph = AirGraph::around(SoundWalls::of(&scene), &[source, target], 24.0);
    let routes = graph.route(SoundWalls::of(&scene), source, &[target], 60.0);
    let route = found(&routes, 0);
    assert!((13.0..18.0).contains(&route.metres), "{route:?}");
}

#[test]
fn a_watch_names_where_collision_changed() {
    let mut scene = two_rooms(true, true);
    let mut watch = AirSceneWatch::default();
    watch.observe(SoundWalls::of(&scene));
    assert_eq!(watch.observe(SoundWalls::of(&scene)), AirSceneChange::None);
    place(
        &mut scene,
        vec![box_mesh(7, &[[[3.0, 1.0, 3.0], [4.0, 2.0, 4.0]]])],
    );
    let change = watch.observe(SoundWalls::of(&scene));
    assert_eq!(
        change,
        AirSceneChange::Regions(vec![([3.0, 1.0, 3.0], [4.0, 2.0, 4.0])])
    );
    assert!(change.reaches([0, 0, 0]));
    assert!(!change.reaches([1, 0, 0]));
}

#[test]
fn a_watch_names_the_chunks_a_voxel_edit_reaches() {
    let mut scene = two_rooms(true, true);
    let mut watch = AirSceneWatch::default();
    watch.observe(SoundWalls::of(&scene));
    crate::VoxelEditService::apply(
        &mut scene,
        &[crate::VoxelEdit::Set {
            address: [3, 2, 3],
            material_slot: 1,
        }],
    )
    .unwrap();
    let change = watch.observe(SoundWalls::of(&scene));
    assert!(matches!(change, AirSceneChange::Regions(_)), "{change:?}");
    assert!(change.reaches([0, 0, 0]));
    assert!(!change.reaches([2, 0, 0]) && !change.reaches([0, 0, 2]));
}

/// Boxes standing on open ground whose top is at `at`, all moved by it.
fn standing(at: [f64; 3], boxes: &[[[f64; 3]; 2]]) -> VoxelCollisionScene {
    let mut scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();
    let ground = [[-30.0, -1.0, -30.0], [30.0, 0.0, 30.0]];
    let meshes = std::iter::once(&ground)
        .chain(boxes)
        .enumerate()
        .map(|(id, corners)| box_mesh(id as u64 + 1, &[corners.map(|corner| add(corner, at))]))
        .collect();
    place(&mut scene, meshes);
    scene
}

/// The way from `from` to `to`, about as long either way round, and the rows
/// of cells one query of it spread over.
fn way(walls: SoundWalls<'_>, from: [f64; 3], to: [f64; 3]) -> (AirRoute, u32) {
    assert!(!walls.segment_clear(from, to));
    let graph = AirGraph::around(walls, &[from, to], 8.0);
    let routes = graph.route(walls, from, &[to], 60.0);
    let route = found(&routes, 0).clone();
    let back = graph.route(walls, to, &[from], 60.0);
    assert!(
        (found(&back, 0).metres - route.metres).abs() < 0.5,
        "{route:?} {back:?}"
    );
    (route, routes.rows_spread)
}

#[test]
fn a_way_through_a_gateway_is_as_long_as_it_is_wherever_chunks_meet() {
    // Round the post beside them it is about 2.3 m.
    let posts = [
        [[-10.0, 0.0, -0.2], [-0.7, 3.0, 0.2]],
        [[0.7, 0.0, -0.2], [10.0, 3.0, 0.2]],
    ];
    for at in [
        [0.0; 3],
        [6.0, 0.0, 7.0],
        [8.0, 0.0, 0.0],
        [0.3, 0.0, 15.8],
        [15.9, 0.0, 16.1],
    ] {
        let scene = standing(at, &posts);
        let (from, to) = (add([1.2, 1.2, 1.0], at), add([1.2, 1.2, -1.0], at));
        let (open, _) = way(SoundWalls::of(&scene), from, to);
        assert!((2.2..3.2).contains(&open.metres), "{at:?}: {open:?}");
        let gate = TurnedBox::new(add([-0.7, 0.0, -0.1], at), add([0.7, 3.0, 0.1], at), 0.0);
        let shut = SoundSolids::NONE.changed([(1, gate)], &[]).unwrap();
        let walls = SoundWalls {
            scene: &scene,
            solids: &shut,
        };
        let (over, _) = way(walls, from, to);
        assert!(over.metres > open.metres + 1.0, "{at:?}: {over:?}");
    }
}

#[test]
fn a_way_over_a_low_wall_is_as_long_as_it_is() {
    let scene = standing([0.0; 3], &[[[-20.0, 0.0, 3.4], [20.0, 1.25, 3.6]]]);
    let (route, _) = way(SoundWalls::of(&scene), [5.0, 0.3, 4.0], [0.0, 1.65, 3.0]);
    assert!((5.3..6.5).contains(&route.metres), "{route:?}");
}

#[test]
fn a_wall_across_a_chunk_face_is_not_passed_where_chunks_meet() {
    // One pocket has air on both sides of it, joined over its top.
    let scene = standing([0.0; 3], &[[[1.9, 0.0, -20.0], [2.1, 6.0, 20.0]]]);
    let (route, _) = way(SoundWalls::of(&scene), [1.0, 1.0, 3.0], [3.0, 1.0, -3.0]);
    assert!((11.5..14.0).contains(&route.metres), "{route:?}");
}

#[test]
fn a_way_round_a_wall_on_open_ground_searches_little() {
    let scene = standing([0.0; 3], &[[[4.0, 0.0, 7.8], [12.0, 3.0, 8.2]]]);
    for to in [[8.0, 1.6, 10.0], [7.0, 1.6, 9.0], [11.0, 0.5, 13.0]] {
        let (route, searched) = way(SoundWalls::of(&scene), [8.0, 1.0, 6.0], to);
        assert!((4.5..11.0).contains(&route.metres), "{route:?}");
        assert!(searched < 2500, "{searched} rows for {route:?}");
    }
}

/// Whatever chunks are missing, or as they were before a change, a route that
/// is not incomplete is the one over the finished graph, to the last digit.
#[test]
fn a_route_that_is_not_incomplete_is_the_one_of_the_finished_air() {
    let mut seed = 7_u64;
    let mut random = move |low: f64, high: f64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        low + (seed >> 12) as f64 / (1_u64 << 52) as f64 * (high - low)
    };
    let mut boxes = vec![[[-60.0, -1.0, -60.0], [60.0, 0.0, 60.0]]];
    for x in -2..2 {
        for z in -2..2 {
            // Three walls and a roof, open towards -z.
            let (x, z) = (
                f64::from(x) * 10.0 + random(0.0, 3.0),
                f64::from(z) * 10.0 + random(0.0, 3.0),
            );
            let (w, d, h) = (random(4.0, 6.5), random(4.0, 6.5), random(2.8, 5.0));
            boxes.extend([
                [[x, 0.0, z], [x + 0.3, h, z + d]],
                [[x + w - 0.3, 0.0, z], [x + w, h, z + d]],
                [[x, 0.0, z + d - 0.3], [x + w, h, z + d]],
                [[x, h, z], [x + w, h + 0.3, z + d]],
            ]);
        }
    }
    let mut town = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();
    let meshes = (boxes.iter().enumerate())
        .map(|(id, one)| box_mesh(id as u64 + 1, &[*one]))
        .collect();
    place(&mut town, meshes);
    let walls = SoundWalls::of(&town);
    let finished = AirGraph::around(walls, &[[0.0, 2.0, 0.0]], 28.0);
    let bare = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();
    let before = AirGraph::around(SoundWalls::of(&bare), &[[0.0, 2.0, 0.0]], 28.0);
    let mut keys: Vec<AirChunkKey> = finished.chunk_keys().collect();
    keys.sort_unstable();
    let (mut whole, mut round) = (0, 0);
    for turn in 0..400 {
        let mut point = || [random(-12.0, 12.0), random(0.3, 1.7), random(-12.0, 12.0)];
        let (from, targets) = (point(), [point(), point()]);
        let share = random(0.0, 0.3);
        let gone: Vec<_> = keys
            .iter()
            .copied()
            .filter(|_| random(0.0, 1.0) < share)
            .collect();
        let partly = if turn % 2 == 0 {
            finished.without(&gone)
        } else {
            (gone.iter())
                .fold(finished.clone(), |graph, key| {
                    graph.with_chunk(*key, Arc::clone(before.chunk(*key).unwrap()))
                })
                .behind(gone.iter().copied().collect())
        };
        let routes = partly.route(walls, from, &targets, 24.0);
        if !routes.incomplete {
            assert_eq!(routes, finished.route(walls, from, &targets, 24.0));
            whole += 1;
            round += u32::from(!gone.is_empty() && routes.rows_spread > 0);
        }
    }
    assert!(whole > 40 && round > 10, "{whole} {round}");
}

/// Who else is asked about changes no answer, near or far, so a caller may
/// ask about many in as many calls as it likes.
#[test]
fn a_way_is_the_same_whoever_else_is_asked_about() {
    let mut seed = 7_u64;
    let mut random = move |low: f64, high: f64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        low + (seed >> 12) as f64 / (1_u64 << 52) as f64 * (high - low)
    };
    // Houses of four walls and a roof, each with a doorway.
    let mut houses = Vec::new();
    for (x, z) in (0..9).map(|at| {
        (
            f64::from(at % 3) * 11.0 - 16.0,
            f64::from(at / 3) * 11.0 - 16.0,
        )
    }) {
        let (w, d, h) = (random(4.0, 7.0), random(4.0, 7.0), random(2.8, 6.0));
        let door = random(0.5, w - 1.9);
        houses.extend([
            [[x, 0.0, z], [x + 0.3, h, z + d]],
            [[x + w - 0.3, 0.0, z], [x + w, h, z + d]],
            [[x, 0.0, z + d - 0.3], [x + w, h, z + d]],
            [[x, 0.0, z], [x + door, h, z + 0.3]],
            [[x + door + 1.4, 0.0, z], [x + w, h, z + 0.3]],
            [[x + door, 2.2, z], [x + door + 1.4, h, z + 0.3]],
            [[x, h, z], [x + w, h + 0.3, z + d]],
        ]);
    }
    let scene = standing([0.0; 3], &houses);
    let walls = SoundWalls::of(&scene);
    let graph = AirGraph::around(walls, &[[0.0, 2.0, 0.0]], 45.0);
    let (mut near, mut far) = (0, 0);
    for _ in 0..12 {
        let from = [random(-18.0, 18.0), 1.5, random(-18.0, 18.0)];
        let targets: Vec<[f64; 3]> = (0..24)
            .map(|_| [random(-20.0, 20.0), random(0.3, 1.7), random(-20.0, 20.0)])
            .collect();
        let together = graph.route(walls, from, &targets, 50.0);
        for (target, route) in targets.iter().zip(&together.routes) {
            let alone = graph.route(walls, from, &[*target], 50.0);
            assert_eq!(
                alone.routes[0].as_ref().ok(),
                route.as_ref().ok(),
                "{from:?} to {target:?}"
            );
            match route {
                Ok(_) if distance(from, *target) <= NEAR_METRES => near += 1,
                Ok(_) => far += 1,
                Err(_) => {}
            }
        }
    }
    assert!(near > 40 && far > 40, "{near} near, {far} far");
}

/// Wherever in its chunk a way starts, it is the same: here from every cell
/// along x, with the air built well past what a way between near points reads.
#[test]
fn a_near_way_is_the_same_from_every_place_in_a_chunk() {
    let mut lengths = Vec::new();
    for cell in 0..N {
        let east = cell as f64 * AIR_CELL_METRES;
        let wall = [[east - 3.0, 0.0, 2.0], [east + 3.0, 6.0, 2.3]];
        let scene = standing([0.0; 3], &[wall]);
        let walls = SoundWalls::of(&scene);
        let from = [east + 0.25, 1.25, 0.25];
        let graph = AirGraph::around(walls, &[from], 45.0);
        let routes = graph.route(walls, from, &[[east + 0.25, 1.25, 4.25]], 50.0);
        lengths.push(found(&routes, 0).metres);
    }
    let (least, most) = (lengths.iter()).fold((f64::INFINITY, 0.0_f64), |(least, most), one| {
        (least.min(*one), most.max(*one))
    });
    assert!(least > 6.0 && most - least < 0.01, "{lengths:?}");
}
