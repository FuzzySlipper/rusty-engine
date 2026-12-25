//! Whole grids that one session derived, for another over the same collision.
//!
//! A product's tests start hundreds of sessions in a handful of rooms, and
//! each derived the room's grid anew, which was most of what such a run cost
//! (#12601). Only the test host keeps such grids: a game rarely lays the same
//! one twice, and would hold them for nothing.

use super::*;
use std::sync::{Mutex, PoisonError};
use svc_pathfinding::NavComponents;

/// How many grids are kept. In a run of 472 tests over 32 different grids, 8
/// answered 1,182 of the 1,209 publications that keeping all would have.
pub(super) const KEPT: usize = 8;

/// The grids derived last, for every service set it is given to.
#[derive(Default)]
pub struct SharedNavigationGrids {
    /// The one used longest ago first.
    grids: Mutex<Vec<Arc<SharedGrid>>>,
}

/// A grid, and all that it was derived from.
struct SharedGrid {
    key: DerivationKey,
    bounds: ColumnBounds,
    scene: Arc<VoxelCollisionScene>,
    graph: CollisionNavigationGraph,
    components: NavComponents,
}

impl SharedNavigationGrids {
    /// The grid already derived for `key` over `bounds` of the same collision.
    pub(super) fn find(
        &self,
        key: &DerivationKey,
        bounds: ColumnBounds,
        scene: &VoxelCollisionScene,
    ) -> Option<(CollisionNavigationGraph, NavComponents)> {
        let mut grids = self.grids.lock().unwrap_or_else(PoisonError::into_inner);
        let at = grids.iter().rposition(|grid| {
            grid.bounds == bounds && grid.key == *key && grid.scene.collides_as(scene)
        })?;
        let found = grids.remove(at);
        grids.push(Arc::clone(&found));
        drop(grids);
        Some((found.graph.clone(), found.components.clone()))
    }

    pub(super) fn keep(
        &self,
        cache: &CollisionNavigationCache,
        scene: Arc<VoxelCollisionScene>,
        graph: &CollisionNavigationGraph,
        components: &NavComponents,
    ) {
        let grid = Arc::new(SharedGrid {
            key: cache.key().clone(),
            bounds: cache.bounds(),
            scene,
            graph: graph.clone(),
            components: components.clone(),
        });
        let mut grids = self.grids.lock().unwrap_or_else(PoisonError::into_inner);
        if grids.len() == KEPT {
            grids.remove(0);
        }
        grids.push(grid);
    }
}
