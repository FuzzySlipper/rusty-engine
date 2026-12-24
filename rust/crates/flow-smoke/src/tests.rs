//! What a place holds while it is taken apart.

use voxel_pockets::{Pockets, Voxels, AIR};

use crate::Smoke;

const EDGE: f64 = 0.125;

/// Numbers that are the same in every run.
struct Dice(u32);

impl Dice {
    fn below(&mut self, below: usize) -> usize {
        self.0 = (self.0.wrapping_mul(1_664_525)).wrapping_add(1_013_904_223);
        (self.0 >> 16) as usize % below
    }
}

/// Single voxels burn out of the walls of a hot room: small pockets that open
/// with a rush, and are pressed until there is less than no air in them.
#[test]
fn small_pockets_by_a_fire_hold_no_less_than_nothing() {
    let mut voxels = Voxels::filled([40, 48, 48], AIR);
    voxels.fill([0, 0, 0], [40, 3, 48], 1);
    voxels.fill([5, 3, 6], [35, 43, 44], 2);
    voxels.fill([7, 3, 8], [33, 21, 42], AIR);
    voxels.fill([7, 23, 8], [33, 41, 42], AIR);
    voxels.fill([5, 8, 20], [7, 16, 28], AIR);
    let mut pockets = Pockets::read(&voxels, 8);
    let mut smoke = Smoke::new(EDGE);
    let mut dice = Dice(1);
    let mut least = 0.0_f64;
    for _ in 0..100 {
        let mut fires = Vec::new();
        for _ in 0..30 {
            let at = [dice.below(30) + 5, dice.below(18) + 3, dice.below(28) + 10];
            if let Some(node) = pockets.pocket_at(at) {
                fires.push((node, [1.0e4, 0.4, 1.0e4]));
            }
        }
        smoke.give(&pockets, fires, Vec::new());
        let was = pockets.clone();
        let mut touched = Vec::new();
        for _ in 0..40 {
            let at = [dice.below(32) + 5, dice.below(20) + 1, dice.below(30) + 10];
            if voxels.set(at, AIR) {
                touched.extend(pockets.cells_of(at, at.map(|along| along + 1)));
            }
        }
        let change = pockets.edit(&voxels, touched);
        smoke.edit(&was, &pockets, &change);
        smoke.run(&pockets, 0.1);
        for (air, held) in smoke.network.air.iter().zip(&smoke.transport.air) {
            least = least.min(held / air.volume);
        }
    }
    let held = smoke.readings();
    let left = held.accounts.heat.added - held.accounts.heat.vented - held.accounts.heat.removed;
    println!("{:.1} % of a pocket's air short at most", -100.0 * least);
    println!("{:.4e} J held of {left:.4e}", held.heat);
    assert!((held.heat - left).abs() < 1e-6 * left);
    assert!(least > -0.2);
    assert!(smoke.transport.heat.iter().all(|heat| *heat > -1.0));
}
