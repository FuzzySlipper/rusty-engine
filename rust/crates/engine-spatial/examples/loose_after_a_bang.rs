//! What the search for loose voxels costs as a bang takes a house apart shell
//! by shell. Timings are observations, not gates.
use core_space::{VoxelCoord, VoxelRegion};
use engine_spatial::{
    LooseSearch, SurfaceMeshOptions, VoxelCollisionScene, VoxelEdit, VoxelEditService,
};
use std::time::Instant;

const STONE: u16 = 1;
const TIMBER: u16 = 2;
const PLASTER: u16 = 3;
const SIZE: [i64; 3] = [160, 72, 128];
const FLOOR: i64 = 8;

/// The same for a cell every time, evenly in 0 to 1.
fn chance([x, y, z]: [i64; 3]) -> f64 {
    let mixed =
        x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663) ^ z.wrapping_mul(83_492_791);
    let mut hash = mixed as u64;
    hash = (hash ^ (hash >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    hash = (hash ^ (hash >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((hash ^ (hash >> 31)) >> 11) as f64 / (1u64 << 53) as f64
}

/// Rooms of 32 by 32 by 24 cells: walls three thick with a timber every so
/// often and a door in each, and floors two thick on beams.
fn house([x, y, z]: [i64; 3]) -> Option<u16> {
    if y < FLOOR {
        return Some(STONE);
    }
    let up = (y - FLOOR) % 24;
    let (along_x, along_z) = (x % 32, z % 32);
    let door = up < 16 && ((12..20).contains(&along_x) || (12..20).contains(&along_z));
    if up >= 22 {
        return Some(TIMBER);
    }
    if up >= 20 && along_x % 6 < 2 {
        return Some(TIMBER);
    }
    if (along_x < 3 || along_z < 3) && !door {
        let timber = along_x % 8 < 2 && along_z % 8 < 2;
        return Some(if timber { TIMBER } else { PLASTER });
    }
    None
}

fn main() {
    let [width, height, depth] = SIZE;
    let cells =
        (0..depth).flat_map(|z| (0..height).flat_map(move |y| (0..width).map(move |x| [x, y, z])));
    let mut solid: std::collections::BTreeMap<[i64; 3], u16> =
        cells.filter_map(|at| Some((at, house(at)?))).collect();
    let mut scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
        0.125,
        16,
        [],
        SurfaceMeshOptions::default(),
    )
    .unwrap();
    let set = |(&address, &material_slot): (&[i64; 3], &u16)| VoxelEdit::SetState {
        address,
        material_slot,
        state: 0,
    };
    VoxelEditService::apply(&mut scene, &solid.iter().map(set).collect::<Vec<_>>()).unwrap();
    println!("{} voxels", solid.len());
    let ground = [VoxelRegion::new(
        VoxelCoord::new(-1_000, -1_000, -1_000),
        VoxelCoord::new(1_000, FLOOR / 2, 1_000),
    )];
    // What other work leaves in the caches, for the searches that find them so.
    let mut other = vec![1_u64; 16 << 20];
    println!("cut; loose; pieces; visited; least us; middle us; least us with cold caches");
    let far = |at: [i64; 3]| {
        let [dx, dy, dz] = [at[0] - 72, at[1] - 14, at[2] - 58].map(|far| far as f64);
        (dx * dx + dy * dy + dz * dz).sqrt() + 7.0 * chance(at)
    };
    for shell in 1..=8 {
        let reach = 8.0 * f64::from(shell);
        let gone = |at: &[i64; 3]| at[1] >= FLOOR - 2 && far(*at) < reach;
        let mut cut: Vec<_> = solid.keys().copied().filter(gone).collect();
        // Not all of a shell breaks: what is left hangs in shreds.
        cut.retain(|at| chance([at[2] / 2, at[0] / 2, at[1] / 2]) < 0.8);
        let search = LooseSearch {
            cut: &cut,
            ground_regions: &ground,
            most_voxels: Some(60_000),
            ..LooseSearch::default()
        };
        let mut found = scene.find_loose(&search);
        let mut took = Vec::new();
        for _ in 0..200 {
            let started = Instant::now();
            found = scene.find_loose(&search);
            took.push(started.elapsed().as_secs_f64() * 1.0e6);
        }
        took.sort_by(f64::total_cmp);
        let mut cold = f64::MAX;
        for _ in 0..12 {
            other
                .iter_mut()
                .for_each(|word| *word = word.rotate_left(1));
            let started = Instant::now();
            found = scene.find_loose(&search);
            cold = cold.min(started.elapsed().as_secs_f64() * 1.0e6);
        }
        println!(
            "{}; {}; {}; {}; {:.0}; {:.0}; {:.0}",
            cut.len(),
            found.voxels.len(),
            found.pieces.len(),
            found.visited,
            took[0],
            took[took.len() / 2],
            cold,
        );
        let leaves: Vec<_> = cut.iter().chain(&found.voxels).copied().collect();
        for at in &leaves {
            solid.remove(at);
        }
        let clear = |&address: &[i64; 3]| VoxelEdit::Clear { address };
        VoxelEditService::apply(&mut scene, &leaves.iter().map(clear).collect::<Vec<_>>()).unwrap();
    }
}
