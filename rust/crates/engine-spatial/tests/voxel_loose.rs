//! What a cut left loose is what following every voxel beside it one by one
//! says, however the pieces lie across chunks.

use std::collections::BTreeSet;

use core_space::{VoxelCoord, VoxelRegion};
use engine_spatial::*;

const STONE: u16 = 1;
const ROOF: u16 = 2;
const WATER: u16 = 3;
const ALL: i64 = 1000;

type At = [i64; 3];

fn scene(chunk: u32, voxels: impl IntoIterator<Item = (At, u16)>) -> VoxelCollisionScene {
    let options = SurfaceMeshOptions::default();
    let mut scene =
        VoxelCollisionScene::from_material_voxels_with_mesh_options(0.25, chunk, [], options)
            .unwrap();
    let edits = voxels
        .into_iter()
        .map(|(address, slot)| VoxelEdit::SetState {
            address,
            material_slot: slot,
            state: 0,
        });
    VoxelEditService::apply(&mut scene, &edits.collect::<Vec<_>>()).unwrap();
    scene
}

fn region(min: At, max: At) -> VoxelRegion {
    let corner = |[x, y, z]: At| VoxelCoord::new(x, y, z);
    VoxelRegion::new(corner(min), corner(max))
}

fn block(min: At, max: At) -> impl Iterator<Item = At> + Clone {
    (min[2]..max[2]).flat_map(move |z| {
        (min[1]..max[1]).flat_map(move |y| (min[0]..max[0]).map(move |x| [x, y, z]))
    })
}

fn beside([x, y, z]: At) -> [At; 6] {
    [
        [x - 1, y, z],
        [x + 1, y, z],
        [x, y - 1, z],
        [x, y + 1, z],
        [x, y, z - 1],
        [x, y, z + 1],
    ]
}

fn pieces(found: &LooseVoxels) -> BTreeSet<Vec<At>> {
    let cells = |piece: &LoosePiece| {
        let mut cells = found.voxels[piece.first..piece.first + piece.count].to_vec();
        assert!(cells.is_sorted_by_key(|&[x, y, z]| [z, y, x]));
        cells.sort_unstable();
        let low = |axis: usize| cells.iter().map(|at| at[axis]).min().unwrap();
        let high = |axis: usize| cells.iter().map(|at| at[axis]).max().unwrap() + 1;
        let about = region([0, 1, 2].map(low), [0, 1, 2].map(high));
        assert_eq!(piece.region, about);
        cells
    };
    let pieces: BTreeSet<_> = found.pieces.iter().map(cells).collect();
    assert_eq!(pieces.len(), found.pieces.len());
    assert_eq!(
        pieces.iter().map(Vec::len).sum::<usize>(),
        found.voxels.len()
    );
    pieces
}

/// The same by looking at one voxel after another.
fn followed(solid: &BTreeSet<At>, ground: &BTreeSet<At>, from: &[At]) -> BTreeSet<Vec<At>> {
    let mut pieces = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for &start in from {
        if !solid.contains(&start) || !seen.insert(start) {
            continue;
        }
        let mut piece = vec![start];
        let mut at = 0;
        while at < piece.len() {
            let next = beside(piece[at]).into_iter();
            piece.extend(next.filter(|next| solid.contains(next) && seen.insert(*next)));
            at += 1;
        }
        if !piece.iter().any(|at| ground.contains(at)) {
            piece.sort_unstable();
            pieces.insert(piece);
        }
    }
    pieces
}

#[test]
fn it_finds_what_following_each_voxel_finds() {
    let mut state = 12_394_u64;
    let mut random = move |below: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 20) % below
    };
    let (low, high) = ([-9, -6, -7], [9, 10, 8]);
    let mut fell = [0; 2];
    for chunk in [4, 5, 8, 64].into_iter().cycle().take(120) {
        // From crumbs to rock with holes.
        let full = 25 + random(50);
        let voxels: Vec<(At, u16)> = block(low, high)
            .filter_map(|at| {
                let solid = random(100) < full;
                solid.then(|| (at, 1 + random(12).min(2) as u16))
            })
            .collect();
        let scene = scene(chunk, voxels.iter().copied());
        let middle: At =
            std::array::from_fn(|axis| low[axis] + random((high[axis] - low[axis]) as u64) as i64);
        let hole = region(middle.map(|at| at - 2), middle.map(|at| at + 3));
        let inside =
            |[x, y, z]: At, region: &VoxelRegion| region.contains(VoxelCoord::new(x, y, z));
        let cut: Vec<At> = block(hole.min.to_array(), hole.max.to_array())
            .filter(|_| random(8) > 0)
            .collect();
        let floor = region([-ALL, -ALL, -ALL], [ALL, -4, ALL]);
        let ledge = region([6, 2, -3], [8, 3, 4]);
        let sky = region([-ALL, 7, -ALL], [ALL, ALL, ALL]);
        let by_slot = random(2) == 0;
        let ground =
            |at: At, slot: u16| inside(at, &floor) || inside(at, &ledge) || by_slot && slot == ROOF;
        let gone: BTreeSet<At> = cut.iter().copied().collect();
        let held: BTreeSet<At> = (voxels.iter())
            .filter(|(at, slot)| ground(*at, *slot) && !gone.contains(at))
            .map(|(at, _)| *at)
            .collect();
        let solid: BTreeSet<At> = (voxels.iter())
            .filter(|(at, slot)| {
                let ignored = *slot == WATER || inside(*at, &sky);
                !gone.contains(at) && (held.contains(at) || !ignored)
            })
            .map(|(at, _)| *at)
            .collect();
        let slots = [ROOF];
        let ask = LooseSearch {
            cut: &cut,
            ground_regions: &[floor, ledge],
            ground_slots: if by_slot { &slots } else { &[] },
            ignored_regions: &[sky],
            ignored_slots: &[WATER],
            ..LooseSearch::default()
        };
        let from: Vec<At> = cut.iter().flat_map(|at| beside(*at)).collect();
        let wanted = followed(&solid, &held, &from);
        assert_eq!(pieces(&scene.find_loose(&ask)), wanted, "chunks of {chunk}");
        fell[0] += wanted.len();

        // The same with the voxels taken out first, and a box in their place.
        let left = self::scene(
            chunk,
            voxels.iter().copied().filter(|(at, _)| !gone.contains(at)),
        );
        assert_eq!(pieces(&left.find_loose(&ask)), wanted, "chunks of {chunk}");
        let boxed = LooseSearch {
            cut: &[],
            cut_regions: &[hole],
            ..ask
        };
        let from: Vec<At> = block(
            hole.min.to_array().map(|at| at - 1),
            hole.max.to_array().map(|at| at + 1),
        )
        .collect();
        let wanted = followed(&solid, &held, &from);
        assert_eq!(
            pieces(&left.find_loose(&boxed)),
            wanted,
            "chunks of {chunk}"
        );
        fell[1] += wanted.len();
    }
    assert!(fell.iter().all(|fell| *fell > 300), "{fell:?}");
}

#[test]
fn what_is_larger_than_the_limit_stands() {
    let slab = block([0, 10, 0], [40, 11, 40]).map(|at| (at, STONE));
    let scene = scene(16, slab.chain([([20, 12, 20], STONE)]));
    let search = |most| {
        scene.find_loose(&LooseSearch {
            cut: &[[20, 11, 20]],
            most_voxels: Some(most),
            ..LooseSearch::default()
        })
    };
    let all = search(1600);
    assert_eq!((all.pieces.len(), all.too_large), (2, 0));
    let some = search(1599);
    assert_eq!((some.voxels, some.too_large), (vec![[20, 12, 20]], 1));
}
