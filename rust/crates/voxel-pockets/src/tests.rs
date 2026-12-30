use crate::{Change, Label, Moved, Node, Parting, Pockets, Voxels, AIR};

const SIDE: usize = 8;
const STONE: u8 = 1;
const METAL: u8 = 2;

/// A passage three cells long and one across, along x.
fn passage() -> Voxels {
    Voxels::filled([3 * SIDE, SIDE, SIDE], AIR)
}

/// The cells' air reached from one end of the passage by openings.
fn reaches_far_end(pockets: &Pockets) -> bool {
    let mut seen = vec![Node { cell: 0, index: 0 }];
    let mut next = 0;
    while let Some(&from) = seen.get(next) {
        next += 1;
        for opening in pockets.openings_of(from.cell) {
            for (a, b) in [(opening.low, opening.high), (opening.high, opening.low)] {
                if let (true, Some(to)) = (a == Some(from), b) {
                    if !seen.contains(&to) {
                        seen.push(to);
                    }
                }
            }
        }
    }
    let end = pockets
        .pocket_at([3 * SIDE - 1, SIDE / 2, SIDE / 2])
        .expect("the far end is air");
    seen.contains(&end)
}

#[test]
fn a_wall_one_voxel_thick_parts_the_air_wherever_it_stands() {
    for offset in 1..3 * SIDE - 1 {
        let mut voxels = passage();
        voxels.fill([offset, 0, 0], [offset + 1, SIDE, SIDE], STONE);
        assert!(
            !reaches_far_end(&Pockets::read(&voxels, SIDE)),
            "at {offset}"
        );
        voxels.set([offset, 3, 5], AIR);
        assert!(
            reaches_far_end(&Pockets::read(&voxels, SIDE)),
            "holed at {offset}"
        );
    }
}

#[test]
fn as_many_voxels_in_a_corner_part_nothing() {
    let mut voxels = passage();
    voxels.fill([SIDE, 0, 0], [SIDE + 4, 4, 4], STONE);
    let pockets = Pockets::read(&voxels, SIDE);
    assert_eq!(pockets.pockets(1).len(), 1);
    assert_eq!(pockets.pockets(1)[0].voxels, 512 - 64);
    assert!(reaches_far_end(&pockets));
}

#[test]
fn an_opening_says_its_sill_and_its_lintel() {
    let mut voxels = passage();
    // A wall on the cells' face with a window from layer 2 to layer 5.
    voxels.fill([SIDE - 1, 0, 0], [SIDE, SIDE, SIDE], STONE);
    voxels.fill([SIDE - 1, 2, 1], [SIDE, 5, 4], AIR);
    let pockets = Pockets::read(&voxels, SIDE);
    let opening = pockets
        .openings()
        .find(|opening| {
            opening.low.is_some_and(|low| low.cell == 0)
                && opening.high.is_some_and(|high| high.cell == 1)
        })
        .expect("the window opens into the next cell");
    assert_eq!(opening.faces, 9);
    assert_eq!(opening.by_layer[..SIDE], [0, 0, 3, 3, 3, 0, 0, 0]);
}

#[test]
fn a_plate_has_half_its_thickness_to_either_side() {
    let mut voxels = passage();
    voxels.fill([10, 0, 0], [12, SIDE, SIDE], METAL);
    let pockets = Pockets::read(&voxels, SIDE);
    let contacts: Vec<_> = pockets.contacts().collect();
    assert_eq!(contacts.len(), 2, "one for each side's air: {contacts:?}");
    for contact in contacts {
        assert_eq!(contact.faces, 64);
        assert!((contact.part_depth - 1.0).abs() < 1e-6, "{contact:?}");
        assert!(!contact.other_is_part);
    }
    // Across the faces of cells a plate is one part to the next.
    let mut voxels = Voxels::filled([SIDE, 2 * SIDE, SIDE], AIR);
    voxels.fill([3, 0, 0], [4, 2 * SIDE, SIDE], METAL);
    let pockets = Pockets::read(&voxels, SIDE);
    let between: Vec<_> = pockets
        .contacts()
        .filter(|contact| contact.other_is_part)
        .collect();
    assert_eq!(between.len(), 1);
    assert_eq!(between[0].faces, 8);
    assert_eq!((between[0].part_depth, between[0].other_depth), (4.0, 4.0));
}

#[test]
fn every_voxel_is_in_one_node() {
    let mut voxels = passage();
    // A sieve with holes, of two materials.
    for z in 0..SIDE {
        for y in 0..SIDE {
            for x in 6..14 {
                if (x * 7 + y * 13 + z * 5) % 3 != 0 {
                    voxels.set([x, y, z], if (x + y + z) % 5 == 0 { METAL } else { STONE });
                }
            }
        }
    }
    let pockets = Pockets::read(&voxels, SIDE);
    let air: u32 = (0..3)
        .flat_map(|cell| pockets.pockets(cell))
        .map(|p| p.voxels)
        .sum();
    let solid: u32 = (0..3)
        .flat_map(|cell| pockets.parts(cell))
        .map(|p| p.voxels)
        .sum();
    let open = voxels
        .materials()
        .iter()
        .filter(|material| **material == AIR)
        .count();
    assert_eq!(
        (air as usize, solid as usize),
        (open, voxels.materials().len() - open)
    );
    for z in 0..SIDE {
        for y in 0..SIDE {
            for x in 0..3 * SIDE {
                let at = [x, y, z];
                assert_eq!(pockets.pocket_at(at).is_some(), voxels.is_air(at));
                assert_eq!(pockets.part_at(at).is_some(), !voxels.is_air(at));
            }
        }
    }
    (0..3).for_each(|cell| counted(&pockets, cell));
}

/// Each node of a cell is what its voxels come to, and they are in the order of
/// their first ones.
fn counted(pockets: &Pockets, cell: u32) {
    let side = pockets.side();
    let corner = pockets.cell_place(cell).map(|along| along * side);
    let nodes = |is_pocket: bool, count: usize| {
        let mut first = 0;
        (0..count as u16)
            .map(|index| {
                let own = if is_pocket {
                    Label::Pocket(index)
                } else {
                    Label::Part(index)
                };
                let voxels: Vec<[usize; 3]> = (pockets.labels(cell).enumerate())
                    .filter(|(_, label)| *label == own)
                    .map(|(voxel, _)| [voxel % side, voxel / side % side, voxel / side.pow(2)])
                    .collect();
                let [x, y, z] = voxels[0];
                let at = x + side * (y + side * z);
                assert!(index == 0 || at > first, "{own:?} of {cell}");
                first = at;
                voxels
            })
            .collect::<Vec<_>>()
    };
    let is_middle = |middle: [f32; 3], voxels: &[[usize; 3]]| {
        for axis in 0..3 {
            let sum: usize = voxels.iter().map(|at| corner[axis] + at[axis]).sum();
            let mean = sum as f32 / voxels.len() as f32 + 0.5;
            assert!((middle[axis] - mean).abs() < 1e-3, "{middle:?} of {cell}");
        }
    };
    let told = pockets.pockets(cell);
    for (pocket, voxels) in told.iter().zip(nodes(true, told.len())) {
        assert_eq!(pocket.voxels as usize, voxels.len());
        for (layer, count) in pocket.by_layer.iter().enumerate() {
            let there = voxels.iter().filter(|at| at[1] == layer).count();
            assert_eq!(usize::from(*count), there);
        }
        is_middle(pocket.middle, &voxels);
    }
    let told = pockets.parts(cell);
    for (part, voxels) in told.iter().zip(nodes(false, told.len())) {
        assert_eq!(part.voxels as usize, voxels.len());
        is_middle(part.middle, &voxels);
    }
}

/// Every voxel of the old and the new nodes of the touched cells is counted
/// once.
fn balanced(before: &Pockets, after: &Pockets, change: &Change) {
    for &cell in &change.cells {
        for (space, side) in [(before, 0), (after, 1)] {
            let count = |moved: &[Moved], node: Node| -> u32 {
                moved
                    .iter()
                    .filter(|moved| [moved.from, moved.to][side] == Some(node))
                    .map(|moved| moved.voxels)
                    .sum()
            };
            for (index, pocket) in space.pockets(cell).iter().enumerate() {
                let node = Node {
                    cell,
                    index: index as u16,
                };
                assert_eq!(count(&change.pockets, node), pocket.voxels);
            }
            for (index, part) in space.parts(cell).iter().enumerate() {
                let node = Node {
                    cell,
                    index: index as u16,
                };
                assert_eq!(count(&change.parts, node), part.voxels);
            }
        }
    }
}

#[test]
fn an_edit_reads_what_a_fresh_reading_does_and_shares_every_voxel() {
    let mut voxels = passage();
    voxels.fill([11, 0, 0], [12, SIDE, SIDE], STONE);
    let mut pockets = Pockets::read(&voxels, SIDE);
    assert_eq!(pockets.pockets(1).len(), 2);

    // A hole joins the two pockets, and a plug parts them again.
    for material in [AIR, METAL] {
        let before = pockets.clone();
        voxels.fill([11, 2, 2], [12, 5, 5], material);
        let touched = pockets.cells_of([11, 2, 2], [12, 5, 5]);
        assert_eq!(touched, [1]);
        let change = pockets.edit(&voxels, touched);
        balanced(&before, &pockets, &change);
        let fresh = Pockets::read(&voxels, SIDE);
        assert_eq!(pockets.pockets(1), fresh.pockets(1));
        assert_eq!(pockets.parts(1), fresh.parts(1));
        assert!(pockets.openings().eq(fresh.openings()));
        assert!(pockets.contacts().eq(fresh.contacts()));
        assert_eq!(pockets.totals(), fresh.totals());
        let again: Vec<u32> = pockets.read_since(&before).collect();
        assert_eq!(again, change.cells);
        // The hole is small: its two sides stay apart, with an opening of its
        // size between them.
        assert_eq!(pockets.pockets(1).len(), 2);
        assert_eq!(reaches_far_end(&pockets), material == AIR);
        let within: Vec<u32> = pockets
            .openings()
            .filter(|opening| opening.low.map(|n| n.cell) == opening.high.map(|n| n.cell))
            .map(|opening| opening.faces)
            .collect();
        assert_eq!(within, if material == AIR { vec![9] } else { vec![] });
        let whole = Pockets::read_by(&voxels, SIDE, Parting::Joined);
        assert_eq!(whole.pockets(1).len(), if material == AIR { 1 } else { 2 });
        // Nine voxels changed between air and solid.
        let turned: u32 = change
            .pockets
            .iter()
            .filter(|moved| moved.from.is_none() || moved.to.is_none())
            .map(|moved| moved.voxels)
            .sum();
        assert_eq!(turned, 9);
    }
}

#[test]
fn a_space_read_by_many_threads_is_as_one_reads_it() {
    const ACROSS: usize = 4;
    let size = [20 * ACROSS, 4 * ACROSS, 20 * ACROSS];
    let mut voxels = Voxels::filled(size, AIR);
    // An edit is read by one thread.
    let mut by_one = Pockets::read(&voxels, ACROSS);
    for at in 0..size.iter().product() {
        let [x, y, z] = [
            at % size[0],
            at / size[0] % size[1],
            at / (size[0] * size[1]),
        ];
        if x % 11 == 0 && z % 7 > 1 || y == 9 && x * z % 5 != 0 {
            voxels.set([x, y, z], if x % 2 == 0 { STONE } else { METAL });
        }
    }
    by_one.edit(&voxels, 0..by_one.cell_count() as u32);
    let by_many = Pockets::read(&voxels, ACROSS);
    for cell in 0..by_many.cell_count() as u32 {
        assert_eq!(by_many.pockets(cell), by_one.pockets(cell));
        assert_eq!(by_many.parts(cell), by_one.parts(cell));
        counted(&by_many, cell);
    }
    assert!(by_many.openings().eq(by_one.openings()));
    assert!(by_many.contacts().eq(by_one.contacts()));
}

/// A wall one voxel thick at 45 degrees to the cells, and a small hole in it:
/// no plane along an axis is narrow there.
#[test]
fn a_hole_in_an_askew_wall_keeps_its_size() {
    let mut voxels = Voxels::filled([3 * SIDE, SIDE, 3 * SIDE], AIR);
    let hole = |z: usize| (11..13).contains(&z);
    for z in 0..3 * SIDE {
        voxels.fill([z, 0, z], [z + 1, SIDE, z + 1], STONE);
        if hole(z) {
            voxels.fill([z, 3, z], [z + 1, 5, z + 1], AIR);
        }
    }
    let middle = |parting| {
        let pockets = Pockets::read_by(&voxels, SIDE, parting);
        let cell = pockets.cell_at([1, 0, 1]);
        assert_eq!(
            pockets.openings_of(cell).count(),
            pockets
                .openings_of(cell)
                .filter(|open| open.area > 0.0)
                .count()
        );
        let inside: Vec<_> = pockets
            .openings_of(cell)
            .filter(|open| open.low.map(|n| n.cell) == open.high.map(|n| n.cell))
            .copied()
            .collect();
        (pockets.pockets(cell).len(), inside)
    };
    assert_eq!(middle(Parting::Planes).0, 1);
    let (pockets, inside) = middle(Parting::Rooms);
    assert_eq!(pockets, 2);
    // Two columns two voxels high show four faces along x and four along z,
    // and are the root of two times two by two across.
    assert_eq!(inside.iter().map(|open| open.faces).sum::<u32>(), 8);
    let area: f32 = inside.iter().map(|open| open.area).sum();
    assert!((area - 4.0 * 2.0_f32.sqrt()).abs() < 1e-3, "{inside:?}");
}

#[test]
fn a_hole_in_a_floor_parts_what_is_above_from_what_is_below() {
    let mut voxels = Voxels::filled([SIDE; 3], AIR);
    voxels.fill([0, 3, 0], [SIDE, 5, SIDE], STONE);
    voxels.fill([2, 3, 2], [5, 5, 5], AIR);
    let pockets = Pockets::read(&voxels, SIDE);
    // The hole's own nine columns belong to one of the two.
    assert_eq!(pockets.pockets(0).len(), 2);
    let inside: Vec<_> = pockets
        .openings_of(0)
        .filter(|open| open.high.is_some_and(|_| open.low.is_some()))
        .collect();
    assert_eq!(inside.len(), 1);
    assert_eq!((inside[0].axis, inside[0].faces), (1, 9));
    assert!((3.0..=5.0).contains(&inside[0].plane));
}

#[test]
fn a_doorway_as_wide_as_most_of_a_cell_parts_nothing() {
    let mut voxels = Voxels::filled([SIDE; 3], AIR);
    voxels.fill([4, 0, 0], [5, SIDE, 1], STONE);
    assert_eq!(Pockets::read(&voxels, SIDE).pockets(0).len(), 1);
}

#[test]
fn a_doorway_a_cell_wide_parts_the_air_before_it_from_the_air_behind_wherever_it_stands() {
    for wall in 10..14 {
        for across in 4..12 {
            let mut voxels = Voxels::filled([24, 24, 32], AIR);
            voxels.fill([wall, 0, 0], [wall + 1, 24, 32], 1);
            voxels.fill([wall, 0, across], [wall + 1, 16, across + 8], AIR);
            let pockets = Pockets::read(&voxels, 8);
            for z in across..across + 8 {
                let sides = [wall - 2, wall + 2].map(|x| pockets.pocket_at([x, 4, z]));
                assert_ne!(sides[0], sides[1], "a wall at {wall}, a door from {across}");
            }
        }
    }
}

#[test]
fn a_wall_built_beside_open_air_is_read_there_too() {
    // The cell in the middle holds nothing but air, and is a throat once
    // there is solid to two sides of it.
    let mut voxels = Voxels::filled([24, 24, 24], AIR);
    let mut pockets = Pockets::read(&voxels, 8);
    let middle = pockets.cell_at([1, 1, 1]);
    for (min, max) in [
        ([11, 0, 0], [12, 24, 8]),
        ([11, 0, 16], [12, 24, 24]),
        ([11, 16, 8], [12, 24, 16]),
    ] {
        let before = pockets.clone();
        voxels.fill(min, max, STONE);
        let change = pockets.edit(&voxels, pockets.cells_of(min, max));
        balanced(&before, &pockets, &change);
        let fresh = Pockets::read(&voxels, 8);
        for cell in 0..pockets.cell_count() as u32 {
            assert_eq!(pockets.pockets(cell), fresh.pockets(cell));
            assert_eq!(pockets.parts(cell), fresh.parts(cell));
        }
        assert!(pockets.openings().eq(fresh.openings()));
        assert!(pockets.contacts().eq(fresh.contacts()));
    }
    assert_eq!(pockets.pockets(middle).len(), 2);
}

#[test]
fn a_wider_throat_parts_a_metre_doorway_in_six_centimetre_voxels() {
    // 1.0 m doorway in 6 cm fine voxels is 17 voxels wide: `DEFAULT_WIDEST` (4)
    // leaves some placements merged, while `widest = 9` (`ceil(0.5 / 0.06)`)
    // parts every placement.
    let mut default_merged = 0;
    for wall in [20, 24, 28] {
        for across in [8, 16, 20, 24] {
            let mut voxels = Voxels::filled([48, 48, 64], AIR);
            voxels.fill([wall, 0, 0], [wall + 1, 48, 64], STONE);
            voxels.fill([wall, 0, across], [wall + 1, 34, across + 17], AIR);
            let default_pockets = Pockets::read(&voxels, 16);
            if (across..across + 17).any(|z| {
                default_pockets.pocket_at([wall - 2, 10, z])
                    == default_pockets.pocket_at([wall + 2, 10, z])
            }) {
                default_merged += 1;
            }
            let wider = Pockets::read_with_widest(&voxels, 16, 9);
            for z in across..across + 17 {
                assert_ne!(
                    wider.pocket_at([wall - 2, 10, z]),
                    wider.pocket_at([wall + 2, 10, z]),
                    "wall={wall} across={across} z={z} merged"
                );
            }
        }
    }
    assert!(
        default_merged > 0,
        "expected DEFAULT_WIDEST to miss some 1 m doorways"
    );
}
