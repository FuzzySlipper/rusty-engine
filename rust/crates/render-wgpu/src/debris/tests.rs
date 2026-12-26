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
