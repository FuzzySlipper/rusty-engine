//! The vendored tree of boxes behind the broad phase, where it differs from
//! upstream (Engine #12864): what never moves is not asked about when a scene
//! enters it, and a removal does not walk over all of it.

use std::collections::BTreeSet;

use rapier3d_f64::parry::bounding_volume::{Aabb, BoundingVolume};
use rapier3d_f64::parry::partitioning::{Bvh, BvhLeafUpdateStatus, BvhWorkspace};
use rapier3d_f64::prelude::Vector;

struct Rng(u64);

impl Rng {
    fn below(&mut self, most: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 32) as u32) % most
    }

    fn block(&mut self) -> Aabb {
        let mut along = |most| f64::from(self.below(most)) * 0.1;
        let min = Vector::new(along(200), along(40), along(200));
        let size = Vector::new(along(20), along(20), along(20)) + Vector::splat(0.1);
        Aabb::new(min, min + size)
    }
}

/// The pairs the tree reports against those that overlap, one of them changed.
fn check(tree: &Bvh, workspace: &mut BvhWorkspace, leaves: &BTreeSet<u32>, changed: &[u32]) {
    let mut told = BTreeSet::new();
    tree.traverse_bvtt_single_tree::<true>(workspace, &mut |first, second| {
        let new = told.insert((first.min(second), first.max(second)));
        assert!(new, "{first} and {second} are told of once");
    });
    let bounds = |leaf: u32| tree.leaf_node(leaf).expect("a leaf").aabb();
    let mut met = BTreeSet::new();
    for &first in changed.iter().filter(|leaf| leaves.contains(leaf)) {
        for &second in leaves.iter().filter(|second| **second != first) {
            if bounds(first).intersects(&bounds(second)) {
                met.insert((first.min(second), first.max(second)));
            }
        }
    }
    assert_eq!(told, met);
}

/// Boxes that come, move and go keep the tree right with a look at their own
/// ways up only, however many of them went.
#[test]
fn a_tree_that_loses_leaves_needs_no_look_at_the_rest() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for most in [3, 12, 300] {
        let (mut tree, mut workspace) = (Bvh::new(), BvhWorkspace::default());
        let mut leaves = BTreeSet::new();
        let mut before: Vec<u32> = Vec::new();
        for round in 0..1500 {
            for _ in 0..rng.below(4) {
                let gone = rng.below(most);
                leaves.remove(&gone);
                tree.remove(gone);
            }
            let first = leaves.is_empty();
            let mut changed = Vec::new();
            for _ in 0..rng.below(if round == 0 { most * 2 } else { 6 }) {
                let leaf = rng.below(most);
                let block = rng.block();
                let told = tree.reinsert_or_update_with_change_detection(block, leaf, 0.01);
                leaves.insert(leaf);
                if told != BvhLeafUpdateStatus::Unchanged {
                    changed.push(leaf);
                }
            }
            if first {
                tree.refit(&mut workspace);
            } else {
                tree.refit_partial(&before, &changed);
            }
            if leaves.len() > 1 {
                check(&tree, &mut workspace, &leaves, &changed);
            }
            before = changed;
        }
    }
}

/// A leaf whose change is forgotten is still met by one that did change.
#[test]
fn what_never_moves_is_met_and_not_asked_about() {
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    for _ in 0..50 {
        let (mut tree, mut workspace) = (Bvh::new(), BvhWorkspace::default());
        let leaves: BTreeSet<u32> = (0..200).collect();
        for &leaf in &leaves {
            tree.insert(rng.block(), leaf);
        }
        let moving: Vec<u32> = (0..5).map(|_| rng.below(200)).collect();
        for leaf in leaves.iter().filter(|leaf| !moving.contains(leaf)) {
            tree.forget_change(*leaf);
        }
        tree.refit(&mut workspace);
        check(&tree, &mut workspace, &leaves, &moving);
    }
}
