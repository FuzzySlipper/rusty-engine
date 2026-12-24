//! Telling what draws of the water that an eye may be in: a voxel place's or a
//! water field's, whichever draws its surface.

use render_model::{EnvironmentOp, RenderDiff, WaterBodyDescriptor, WaterBodyId};

/// What was last told of one water; none while there is nothing told.
#[derive(Debug, Clone, Default)]
pub(crate) struct Told(Option<WaterBodyDescriptor>);

impl Told {
    /// Tells of the water as it is now, or takes it back when there is none
    /// any more.
    pub(crate) fn tell(
        &mut self,
        id: WaterBodyId,
        body: Option<WaterBodyDescriptor>,
    ) -> Option<RenderDiff> {
        let was = std::mem::replace(&mut self.0, body.clone());
        let op = match body {
            Some(body) => EnvironmentOp::SetWaterBody { id, body },
            None if was.is_some() => EnvironmentOp::RemoveWaterBody { id },
            None => return None,
        };
        Some(RenderDiff::Environment(op))
    }

    /// Tells of the same water with its corner at `origin`, if that is news
    /// (a world-origin rebase moved it).
    pub(crate) fn place(&mut self, id: WaterBodyId, origin: [f32; 3]) -> Option<RenderDiff> {
        let moved = (self.0.as_ref()).filter(|told| told.origin != origin)?;
        let body = WaterBodyDescriptor {
            origin,
            ..moved.clone()
        };
        self.tell(id, Some(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use render_model::{StandingWater, WaterFieldBody};

    /// After a world-origin rebase the water at rest is told of again where it
    /// is now, once; taken back, it is not told of any more.
    #[test]
    fn water_that_moved_is_told_of_once() {
        let id = WaterBodyId::Field(1);
        let body = |x| WaterBodyDescriptor {
            origin: [x, 0.0, 0.0],
            material: "water".into(),
            water: StandingWater::Field(WaterFieldBody {
                width: 1,
                length: 1,
                cell_size: 1.0,
                drawn_depth: 0.01,
                heights: [0.0, 1.0],
                depth: [1.0].into(),
                bed: [0.0].into(),
            }),
        };
        let set = |x| {
            let body = body(x);
            Some(RenderDiff::Environment(EnvironmentOp::SetWaterBody {
                id,
                body,
            }))
        };
        let mut told = Told::default();
        assert_eq!(told.place(id, [5.0, 0.0, 0.0]), None);
        assert_eq!(told.tell(id, Some(body(0.0))), set(0.0));
        assert_eq!(told.place(id, [0.0; 3]), None);
        assert_eq!(told.place(id, [-64.0, 0.0, 0.0]), set(-64.0));
        assert_eq!(told.place(id, [-64.0, 0.0, 0.0]), None);
        assert!(told.tell(id, None).is_some());
        assert_eq!(told.tell(id, None), None);
        assert_eq!(told.place(id, [0.0; 3]), None);
    }
}
