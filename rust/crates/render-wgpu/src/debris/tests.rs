use super::*;
use render_presentation::{DebrisGround, DebrisPose, DEBRIS_BRICK_WORDS};

const HERE: DebrisPose = DebrisPose {
    position: [0.0; 3],
    rotation: [0.0, 0.0, 0.0, 1.0],
};

fn look(name: &str) -> Arc<Look> {
    Arc::new(Look {
        descriptor: DebrisLook {
            materials: [name; 6].map(Into::into),
            turns: 0,
            tile_origin: [0.0; 3],
            restitution: 0.3,
            friction: 0.5,
        },
        draws: Vec::new(),
        color: [1.0; 4],
        emission: [0.0; 3],
        before: None,
    })
}

fn throw(count: u16, seconds: f32, look: &Look) -> DebrisThrow {
    DebrisThrow {
        throw: seconds as u64,
        pose: HERE,
        cell_size: 0.1,
        seed: 7,
        spin: [0.0; 3],
        tumble: 0.0,
        gravity: [0.0, -9.8, 0.0],
        seconds: [seconds; 2],
        looks: vec![look.descriptor.clone()],
        pieces: (0..count)
            .map(|cell| {
                DebrisPiece {
                    cell: [cell as i16, 0, 0],
                    look: 0,
                    velocity: [0.0; 3],
                    half: None,
                }
                .pack()
            })
            .collect(),
    }
}

/// Every place is held once at most.
fn assert_apart(debris: &Debris) {
    let mut slots: Vec<_> = debris.lots.iter().map(|lot| lot.slots.clone()).collect();
    slots.sort_unstable_by_key(|slots| slots.start);
    assert!(slots.windows(2).all(|pair| pair[0].end <= pair[1].start));
    assert!(slots.last().is_none_or(|last| last.end <= debris.most));
}

#[test]
fn a_full_pool_gives_the_oldest_ones_places() {
    let mut debris = Debris::new(true);
    let look = look("stone");
    for number in 0..5 {
        debris.throw(
            &throw(700, 1.0 + number as f32, &look),
            &[Some(look.clone())],
        );
        assert_apart(&debris);
        assert!(debris.alive() <= MOST_SOFTWARE_PIECES as usize);
    }
    // The last ones thrown are all there.
    let last = debris.lots.iter().filter(|lot| lot.ends == 5.0);
    assert_eq!(last.map(|lot| lot.slots.len()).sum::<usize>(), 700);
}

/// Those told to go are the ones meant, wherever in the pool they came to be,
/// and not what took their places.
#[test]
fn a_throw_s_pieces_are_known_by_number() {
    let mut debris = Debris::new(true);
    let look = look("stone");
    let going = |debris: &Debris| -> Vec<u32> {
        let set = |place: &u32| {
            let word = debris.hurry.places.get((place / 32) as usize);
            word.is_some_and(|word| word >> (place % 32) & 1 == 1)
        };
        (0..debris.most).filter(set).collect()
    };
    for number in 1..=3 {
        debris.throw(&throw(600, number as f32, &look), &[Some(look.clone())]);
    }
    // The second goes, and one of more pieces than fit there comes in parts.
    let second = (debris.lots.iter()).position(|lot| lot.throw.0 == 2);
    debris.end_lot(second.unwrap());
    debris.throw(&throw(800, 4.0, &look), &[Some(look.clone())]);
    assert!(debris.lots.iter().filter(|lot| lot.throw.0 == 4).count() > 1);
    let hurry = |throw, pieces| DebrisProjectionOp::Hurry { throw, pieces };
    debris.apply(&hurry(4, vec![0, 599, 600, 799]));
    debris.apply(&hurry(2, vec![1]));
    let mut expected: Vec<_> = (debris.lots.iter())
        .filter(|lot| lot.throw.0 == 4)
        .flat_map(|lot| lot.slots.clone().zip(lot.throw.1..))
        .filter(|(_, piece)| [0, 599, 600, 799].contains(piece))
        .map(|(place, _)| place)
        .collect();
    expected.sort_unstable();
    assert_eq!((expected.len(), going(&debris)), (4, expected));
    while let Some(lot) = debris.lots.iter().position(|lot| lot.throw.0 == 4) {
        debris.end_lot(lot);
    }
    assert!(going(&debris).is_empty());
}

#[test]
fn a_look_there_is_already_is_one_batch() {
    let mut debris = Debris::new(true);
    let look = look("stone");
    for _ in 0..3 {
        debris.throw(&throw(4, 1.0, &look), &[Some(look.clone())]);
    }
    assert_eq!(debris.batches.len(), 1);
    assert!(debris.look_like(&look.descriptor).is_some());
}

#[test]
fn a_brick_is_found_where_the_shader_looks() {
    let mut ground = Ground::default();
    let cells: Vec<u32> = (0..DEBRIS_BRICK_WORDS as u32).collect();
    let bricks: Vec<[u32; 4]> = (-6i32..6)
        .flat_map(|x| (-6i32..6).map(move |z| [x as u32, 0, z as u32, DebrisGround::SOLID]))
        .chain([[0, 1, 0, DebrisGround::CELLS]])
        .collect();
    let told = DebrisGround {
        grid: 9,
        pose: HERE,
        cell_size: 0.1,
        bricks: bricks.clone(),
        cells: cells.clone(),
    };
    ground.tell(&told);
    let table = ground.table();
    let mask = table.len() as u32 - 1;
    for [x, y, z, _] in bricks {
        let first = super::ground::hash(0, [x, y, z].map(|along| along as i32));
        let found = (0..16)
            .map(|probe| table[(first.wrapping_add(probe) & mask) as usize])
            .take_while(|entry| entry[3] != 0)
            .any(|entry| entry[..3] == [x, y, z]);
        assert!(found, "{:?}", [x, y, z]);
    }
    assert_eq!(ground.cells, cells);
    // One that opens gives its place to the next.
    ground.tell(&DebrisGround {
        bricks: vec![
            [0, 1, 0, DebrisGround::OPEN],
            [3, 3, 3, DebrisGround::CELLS],
        ],
        ..told
    });
    assert_eq!(ground.cells.len(), DEBRIS_BRICK_WORDS);
    ground.drop_grid(9);
    assert!(ground.grids.is_empty());
}

/// Fast 3.125 cm debris (~35 m/s) fired directly at a single-voxel-thick
/// 3.125 cm wall and downward at a single-voxel-thick 3.125 cm floor does not
/// tunnel past either barrier.
#[test]
fn fast_fine_debris_does_not_tunnel_through_thin_wall_or_floor() {
    use render_host_contracts::{
        RendererCameraPose, RendererCameraProjection, RendererCompositionCamera,
    };
    use render_model::{RenderDiff, RenderFrameDiff, RenderMaterialDescriptor};
    use render_presentation::{
        PresentationFrameDiff, PresentationOp, PresentationOpMeta, PresentationWorld,
    };

    let (_turn, gpu) = crate::gpu::test_device::shared();
    let mut renderer = crate::Renderer::new(&gpu, crate::RendererOptions::default());
    let resources = crate::NoResources;
    let mut world = PresentationWorld::default();
    let delta = world
        .apply(RenderFrameDiff {
            ops: vec![RenderDiff::DefineMaterial {
                material: RenderMaterialDescriptor::plain("stone"),
            }],
        })
        .expect("define stone");
    let mat_issues = renderer.apply(&delta, &resources);
    assert!(mat_issues.is_empty(), "{mat_issues:?}");
    let target = crate::OffscreenTarget::new(&gpu, 64, 64, 1);
    let cell = 0.03125_f32;
    // 1-cell-thick floor at y = 0 (y in [0, 0.03125)) spanning x in [-4.0, 0.5) m
    // so pieces that bounce off the wall stay over the thin floor the whole time;
    // plus a 1-cell-thick wall at x = 12 in brick (0, 0, 0) (x in [0.375, 0.40625)).
    let mut floor_only = vec![0_u32; DEBRIS_BRICK_WORDS];
    for z in 0..16 {
        for x in 0..16 {
            let bit = x + 16 * 16 * z;
            floor_only[bit / 32] |= 1 << (bit % 32);
        }
    }
    let mut floor_and_wall = floor_only.clone();
    for z in 0..16 {
        for y in 0..16 {
            let bit = 12 + 16 * (y + 16 * z);
            floor_and_wall[bit / 32] |= 1 << (bit % 32);
        }
    }
    let mut bricks = Vec::new();
    let mut cells = Vec::new();
    for bx in -8..0_i32 {
        bricks.push([bx as u32, 0, 0, DebrisGround::CELLS]);
        cells.extend_from_slice(&floor_only);
    }
    bricks.push([0, 0, 0, DebrisGround::CELLS]);
    cells.extend_from_slice(&floor_and_wall);
    let ground_op = DebrisProjectionOp::Ground(DebrisGround {
        grid: 1,
        pose: HERE,
        cell_size: cell,
        bricks,
        cells,
    });
    // Throw 16 pieces at x = 0.125 m, y = 0.25 m moving +35 m/s into the wall
    // (x = 0.375 m) and 16 pieces moving -35 m/s straight into the floor (y = 0.03125 m).
    let mut pieces = Vec::new();
    for i in 0..16_i16 {
        let z = (i % 4) + 2;
        pieces.push(
            DebrisPiece {
                cell: [0, i / 4, z],
                look: 0,
                velocity: [35.0, 0.0, 0.0],
                half: None,
            }
            .pack(),
        );
        pieces.push(
            DebrisPiece {
                cell: [2 + (i % 4), 4, z + 4],
                look: 0,
                velocity: [0.0, -35.0, 0.0],
                half: None,
            }
            .pack(),
        );
    }
    let throw_op = DebrisProjectionOp::Throw(DebrisThrow {
        throw: 1,
        pose: DebrisPose {
            position: [0.10, 0.16, 0.10],
            rotation: [0.0, 0.0, 0.0, 1.0],
        },
        cell_size: cell,
        seed: 42,
        spin: [0.0; 3],
        tumble: 0.0,
        gravity: [0.0, -9.8, 0.0],
        seconds: [5.0; 2],
        looks: vec![DebrisLook {
            materials: ["stone"; 6].map(Into::into),
            turns: 0,
            tile_origin: [0.0; 3],
            restitution: 0.2,
            friction: 0.5,
        }],
        pieces,
    });
    let meta = PresentationOpMeta::new(0);
    let frame = PresentationFrameDiff::from_ops(vec![
        PresentationOp::Debris {
            meta,
            op: ground_op,
        },
        PresentationOp::Debris { meta, op: throw_op },
    ]);
    let issues = renderer.apply_presentation(&frame, &resources, &|_| None);
    assert!(issues.is_empty(), "{issues:?}");
    renderer.settle_prepared();

    let camera = RendererCompositionCamera {
        id: "eye".to_owned(),
        pose: RendererCameraPose {
            position: [0.0, 0.5, -5.0],
            pitch_degrees: 0.0,
            yaw_degrees: 0.0,
        },
        basis: None,
        projection: RendererCameraProjection::Perspective {
            fov_y_degrees: 60.0,
            near: 0.05,
            far: 100.0,
        },
        motion: None,
        viewmodel_fov_y_degrees: 0.0,
    };
    for _ in 0..30 {
        renderer.advance_effects(1.0 / 60.0, &|_| None);
        renderer.render_offscreen(&camera, &target);
    }
    let positions = renderer.read_debris();
    assert_eq!(positions.len(), 32);
    let wall_x = 12.0 * cell;
    let floor_y = cell;
    for (place, half) in &positions {
        assert!(
            place.x < wall_x + 0.005,
            "piece tunneled past 3.125 cm wall (x={wall_x}): pos={place}, half={half}"
        );
        assert!(
            place.y > floor_y - 0.005,
            "piece tunneled below 3.125 cm floor (y={floor_y}): pos={place}, half={half}"
        );
    }
}
