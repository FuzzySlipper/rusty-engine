use crate::geometry::{Contact, ContactManifold};
use crate::math::Real;

/// What a contact that only just matters counts for beside one that touches.
const LEAST_WEIGHT: Real = 0.05;

/// What a contact that held the body in the last step counts for beside one that did not.
const HELD: Real = 1.5;

/// Where the two sides of a contact are when the step ends.
pub(crate) struct ContactAfterStep {
    /// How far apart, or how near they are now if that is nearer.
    pub gap: Real,
    /// How far one has moved past the other.
    pub moved: Real,
}

/// Selects up to 4 contacts: the deepest one, and those furthest from it of the ones that matter for
/// this step. `matters` tells how each stands then, and `None` for one that does not matter.
///
/// Of two that are as far, the one that touches is taken before one up to `prediction` away, and one
/// that held the body in the last step, if it does not slide, before one that did not. A body that lies on many points of a
/// ragged side would otherwise be held by some that do not touch, sink on to others, be held by
/// those, and never come to rest.
pub(crate) fn reduce_manifold_naive(
    manifold: &ContactManifold,
    selected: &mut [usize; 4],
    num_selected: &mut usize,
    prediction: Real,
    matters: impl Fn(&Contact) -> Option<ContactAfterStep>,
) {
    if manifold.points.len() <= 4 {
        return;
    }

    let weight = |pt: &Contact| {
        matters(pt).map(|after| {
            let held = pt.data.impulse > 0.0 && after.moved < prediction;
            let held = if held { HELD } else { 1.0 };
            held * (1.0 - after.gap / prediction).clamp(LEAST_WEIGHT, 1.0)
        })
    };

    // 1. Find the deepest contact.
    *selected = [usize::MAX; 4];

    let mut deepest_dist = Real::MAX;
    for (i, pt) in manifold.points.iter().enumerate() {
        if pt.dist < deepest_dist {
            deepest_dist = pt.dist;
            selected[0] = i;
        }
    }

    if selected[0] == usize::MAX {
        *num_selected = 0;
        return;
    }

    // 2. Find the point that is the furthest from the deepest point.
    let selected_a = manifold.points[selected[0]].local_p1;
    let mut furthest_dist = -Real::MAX;
    for (i, pt) in manifold.points.iter().enumerate() {
        if i == selected[0] {
            continue;
        }
        let Some(weight) = weight(pt) else { continue };
        let dist = (pt.local_p1 - selected_a).length_squared() * weight * weight;
        if dist > furthest_dist {
            furthest_dist = dist;
            selected[1] = i;
        }
    }

    if selected[1] == usize::MAX {
        *num_selected = 1;
        return;
    }

    // 3. Now find the two points furthest from the segment we built so far.
    let selected_b = manifold.points[selected[1]].local_p1;

    if selected_a == selected_b {
        *num_selected = 1;
        return;
    }

    let selected_ab = selected_b - selected_a;
    let tangent = selected_ab.cross(manifold.local_n1);

    // Find the points that minimize and maximize the dot product with the tangent.
    let mut min_dot = Real::MAX;
    let mut max_dot = -Real::MAX;
    for (i, pt) in manifold.points.iter().enumerate() {
        if i == selected[0] || i == selected[1] {
            continue;
        }
        let Some(weight) = weight(pt) else { continue };

        let dot = (pt.local_p1 - selected_a).dot(tangent) * weight;
        if dot < min_dot {
            min_dot = dot;
            selected[2] = i;
        }

        if dot > max_dot {
            max_dot = dot;
            selected[3] = i;
        }
    }

    if selected[2] == usize::MAX {
        *num_selected = 2;
    } else if selected[2] == selected[3] {
        *num_selected = 3;
    } else {
        *num_selected = 4;
    }
}
