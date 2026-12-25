//! Pieces of a scene of cubes that change to another level of detail
//! (`RenderDiff::ChangeDetail`) do it over a short time, for a crown of leaves
//! that changes its whole pattern between two frames is seen to. The meshes
//! that go are drawn for [`CHANGES_IN`] beside those that come: first the new
//! ones' faces come one after another, then the old ones' go, so there is
//! never a hole (`rusty::cubes::cube_vertex`). Shadows, rays and the baked
//! light have the new ones alone, and from the start.

use std::collections::HashSet;

use render_model::RenderHandle;

use crate::Renderer;

/// Seconds the change takes.
const CHANGES_IN: f64 = 0.2;
/// What a frame counts for that is drawn at the last one's time.
const STANDING: f64 = 1.0 / 240.0;
/// `rusty::cubes::cube_vertex`'s `share` of a mesh that neither comes nor goes.
const WHOLE: f32 = 0.0;

/// The changes under way, oldest first.
#[derive(Default)]
pub(crate) struct PieceChanges {
    under_way: Vec<PieceChange>,
    /// The presentation time they were last drawn at.
    drawn: Option<f64>,
}

struct PieceChange {
    /// Seconds since it was first drawn.
    along: Option<f64>,
    came: HashSet<RenderHandle>,
    /// Destroyed in the scene, and here once they are gone.
    went: Vec<RenderHandle>,
}

impl PieceChanges {
    pub fn start(&mut self, came: HashSet<RenderHandle>, went: Vec<RenderHandle>) {
        self.under_way.push(PieceChange {
            along: None,
            came,
            went,
        });
    }

    /// A node was put elsewhere. When a piece is, by a new world origin, what
    /// goes in its place stays behind, so its change ends.
    pub fn moved(&mut self, handle: RenderHandle) {
        for change in &mut self.under_way {
            if change.came.contains(&handle) {
                change.along = Some(CHANGES_IN);
            }
        }
    }

    /// Seconds since the last frame. While presentation time stands a frame
    /// counts for a little, for a paused game may still be looked around in.
    fn passed(&mut self, time: f64) -> f64 {
        match self.drawn.replace(time) {
            Some(before) if before == time => STANDING,
            Some(before) => (time - before).abs(),
            None => 0.0,
        }
    }
}

impl Renderer {
    /// Whether a node is drawn from the faces of cubes.
    pub(crate) fn is_piece(&self, handle: RenderHandle) -> bool {
        let row = self.tables.payload_meshes.get(&handle);
        row.is_some_and(|row| row.mesh.cubes.is_some())
    }

    /// Draw the pieces that come and go as far as they have by now.
    pub(crate) fn change_pieces(&mut self) {
        let passed = self.piece_changes.passed(self.presentation_time);
        for mut change in std::mem::take(&mut self.piece_changes.under_way) {
            let along = change.along.map_or(0.0, |along| along + passed);
            if self.still || along >= CHANGES_IN {
                self.finish_change(change);
                continue;
            }
            change.along = Some(along);
            let half = (2.0 * along / CHANGES_IN) as f32;
            if half < 1.0 {
                // One that goes may still be coming, by a change before.
                self.set_there(&change.came, half.max(1e-4));
            } else {
                self.set_there(&change.came, WHOLE);
                self.set_there(&change.went, 1.0 - half);
            }
            self.piece_changes.under_way.push(change);
        }
    }

    fn finish_change(&mut self, change: PieceChange) {
        self.set_there(&change.came, WHOLE);
        for handle in change.went {
            self.destroy_node(handle, &mut Default::default());
        }
    }

    fn set_there<'a>(&mut self, pieces: impl IntoIterator<Item = &'a RenderHandle>, share: f32) {
        for handle in pieces {
            let node = self.tables.nodes.get(handle);
            for part in node.into_iter().flat_map(|node| &node.parts) {
                let instance = [share, 0.0, 0.0, 0.0];
                if self.tables.parts.rows[*part as usize].instance != instance {
                    self.tables.parts.set_instance(*part, instance);
                }
            }
        }
    }
}
