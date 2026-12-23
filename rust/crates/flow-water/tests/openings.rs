//! The walls, holes and heaps a coarse cell must tell apart.

use flow_water::space::{open_mask, open_masks, Space, Split, VOXEL_AREA, VOXEL_VOLUME};

const CELLS: [usize; 3] = [4, 1, 1];
const KNOWING: [Split; 3] = [Split::Pockets, Split::Parted, Split::Rooms];

fn space(split: Split, solid: impl Fn([usize; 3]) -> bool) -> Space {
    Space::new(CELLS, open_masks(CELLS, |at| !solid(at)), split)
}

/// Whether anything can get from one voxel to another over the links.
fn joined(space: &Space, from: [usize; 3], to: [usize; 3]) -> bool {
    let (from, to) = (space.node_at(from).unwrap(), space.node_at(to).unwrap());
    let mut seen = vec![from];
    let mut next = 0;
    while next < seen.len() {
        for link in space.links().iter().flatten() {
            for (a, b) in [(0, 1), (1, 0)] {
                if link.nodes[a] == seen[next] && !seen.contains(&link.nodes[b]) {
                    seen.push(link.nodes[b]);
                }
            }
        }
        next += 1;
    }
    seen.contains(&to)
}

const WEST: [usize; 3] = [1, 6, 7];
const EAST: [usize; 3] = [30, 6, 7];

#[test]
fn a_wall_one_voxel_thick_seals_wherever_it_stands_in_the_cell() {
    for offset in 8..16 {
        let wall = |[x, _, _]: [usize; 3]| x == offset;
        for split in KNOWING {
            assert!(
                !joined(&space(split, wall), WEST, EAST),
                "{split:?} {offset}"
            );
        }
        // A share of solid never seals, and one node a cell only seals where
        // the wall stands on the cell's own face.
        assert!(joined(&space(Split::Fraction, wall), WEST, EAST));
        let on_the_face = offset == 8 || offset == 15;
        assert_eq!(
            !joined(&space(Split::Blocks(8), wall), WEST, EAST),
            on_the_face
        );
    }
}

#[test]
fn a_heap_as_big_as_the_wall_seals_nothing() {
    let heap = |[x, y, z]: [usize; 3]| (8..12).contains(&x) && y < 4 && z < 4;
    let wall = |[x, _, _]: [usize; 3]| x == 11;
    let share = |solid: &dyn Fn([usize; 3]) -> bool| {
        open_mask([1, 0, 0], |at| !solid(at))
            .map(u64::count_ones)
            .iter()
            .sum::<u32>()
    };
    assert_eq!(share(&heap), share(&wall));
    for split in [
        Split::Fraction,
        Split::Blocks(8),
        Split::Pockets,
        Split::Rooms,
    ] {
        assert!(joined(&space(split, heap), WEST, EAST), "{split:?}");
    }
}

#[test]
fn a_half_height_wall_inside_a_cell_parts_what_stands_below_its_top() {
    let wall = |[x, y, _]: [usize; 3]| x == 11 && y < 4;
    let pockets = space(Split::Pockets, wall);
    assert_eq!(pockets.node_at([9, 0, 0]), pockets.node_at([14, 0, 0]));
    let rooms = space(Split::Rooms, wall);
    let sides = [[9, 0, 0], [14, 0, 0]].map(|at| rooms.node_at(at).unwrap());
    assert_ne!(sides[0], sides[1]);
    // The only way from one to the other is over the wall's top.
    let links = rooms.links().iter().flatten();
    let between: Vec<_> = links
        .filter(|link| sides.iter().all(|side| link.nodes.contains(side)))
        .collect();
    assert_eq!(between.len(), 1);
    assert_eq!(between[0].sill, 0.5);
}

#[test]
fn a_small_hole_is_a_link_of_its_own_size() {
    let floor = |[x, y, z]: [usize; 3]| y == 3 && !(x == 11 && (3..5).contains(&z));
    let rooms = space(Split::Rooms, floor);
    let [below, above] = [[9, 0, 0], [9, 7, 0]].map(|at| rooms.node_at(at).unwrap());
    assert_ne!(below, above);
    let links = rooms.links().iter().flatten();
    let hole: Vec<_> = links.filter(|link| link.nodes == [below, above]).collect();
    assert_eq!(hole.len(), 1);
    assert_eq!(hole[0].area, 2.0 * VOXEL_AREA);

    // A mouse hole at the foot of a wall, in the middle of the cell.
    let wall = |[x, y, z]: [usize; 3]| x == 11 && !(y < 2 && (3..5).contains(&z));
    let rooms = space(Split::Rooms, wall);
    let sides = [[9, 6, 0], [14, 6, 0]].map(|at| rooms.node_at(at).unwrap());
    let links = rooms.links().iter().flatten();
    let hole: Vec<_> = links.filter(|link| link.nodes == sides).collect();
    assert_eq!(hole.len(), 1);
    assert_eq!(hole[0].area, 4.0 * VOXEL_AREA);
    assert_eq!((hole[0].sill, hole[0].lintel), (0.0, 0.25));
}

#[test]
fn a_hole_across_a_cell_boundary_is_as_large_as_it_is() {
    let cells = [2, 2, 2];
    let hole = |[y, z]: [usize; 2]| (6..10).contains(&y) && (6..10).contains(&z);
    let open = open_masks(cells, |[x, y, z]| x != 11 || hole([y, z]));
    let space = Space::new(cells, open, Split::Rooms);
    let through = space.links().iter().flatten().filter(|link| {
        let sides = link.nodes.map(|id| space.node(id).centre[0]);
        link.axis == 0 && sides[0] < 11.0 * 0.125 && sides[1] > 12.0 * 0.125 && link.min[0] > 1.1
    });
    let area: f32 = through.map(|link| link.area).sum();
    assert_eq!(area, 16.0 * VOXEL_AREA);
}

#[test]
fn an_edit_leaves_what_reading_again_would_find() {
    let cells = [3, 3, 3];
    let mut seed = 7_u64;
    let mut roll = |limit: usize| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as usize % limit
    };
    let mut open = vec![true; 24 * 24 * 24];
    for split in [
        Split::Fraction,
        Split::Blocks(8),
        Split::Blocks(4),
        Split::Pockets,
        Split::Rooms,
        Split::Blocks(1),
    ] {
        let read = |open: &[bool]| open_masks(cells, |[x, y, z]| open[x + 24 * (y + 24 * z)]);
        let mut edited = Space::new(cells, read(&open), split);
        for _ in 0..12 {
            let min: [usize; 3] = std::array::from_fn(|_| roll(20));
            let size: [usize; 3] = std::array::from_fn(|_| 1 + roll(6));
            let to = roll(3) == 0;
            for z in min[2]..(min[2] + size[2]).min(24) {
                for y in min[1]..(min[1] + size[1]).min(24) {
                    for x in min[0]..(min[0] + size[0]).min(24) {
                        open[x + 24 * (y + 24 * z)] = to;
                    }
                }
            }
            edited.edit(read(&open).into_iter().enumerate());
        }
        let again = Space::new(cells, read(&open), split);
        let signature = |space: &Space| {
            let mut links: Vec<_> = (space.links().iter().flatten())
                .map(|link| {
                    let ends = link
                        .nodes
                        .map(|id| (space.node(id).cell, space.node(id).voxels));
                    (
                        ends,
                        link.axis,
                        link.min.map(f32::to_bits),
                        link.area.to_bits(),
                    )
                })
                .collect();
            links.sort_unstable();
            links
        };
        assert_eq!(edited.node_count(), again.node_count(), "{split:?}");
        assert!(signature(&edited) == signature(&again), "{split:?}");
        let volume: f32 = edited
            .nodes()
            .iter()
            .flatten()
            .map(|node| node.volume)
            .sum();
        let count = open.iter().filter(|&&open| open).count();
        assert!((volume - count as f32 * VOXEL_VOLUME).abs() < 1.0e-2);
    }
}
