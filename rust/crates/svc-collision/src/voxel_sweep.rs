//! A character's capsule against the voxels of a body.
//!
//! Parry casts it at every voxel within its box, the buried ones too, each at a
//! microsecond: tens of milliseconds a step beside a body of fine cells
//! (#12319). How far a cell is from the capsule's axis is a few multiplications,
//! and tells both when they touch and where.

use parry3d_f64::bounding_volume::{Aabb, BoundingVolume};
use parry3d_f64::math::{IVector, Pose, Real, Vector};
use parry3d_f64::query::{Contact, ShapeCastHit, ShapeCastStatus};
use parry3d_f64::shape::{Capsule, Shape, Voxels};

/// How near a cell has to be told apart from one that is touched.
const NEARLY: Real = 1.0e-5;

/// How often a capsule is moved up to a cell at most.
const LOOKS: usize = 8;

/// The axis of a capsule in the frame of the voxels.
#[derive(Clone, Copy)]
struct Axis {
    start: Vector,
    along: Vector,
    half_cell: Vector,
}

/// A way out of cells, along `normal` to a place on their surface.
#[derive(Clone, Copy)]
struct WayOut {
    normal: Vector,
    length: Real,
    to: Vector,
}

impl Axis {
    fn new(capsule: &Capsule, place: &Pose, voxels: &Voxels) -> Self {
        let start = place.transform_point(capsule.segment.a);
        Self {
            start,
            along: place.transform_point(capsule.segment.b) - start,
            half_cell: voxels.voxel_size() * 0.5,
        }
    }

    /// The nearest point of the cell about `center` to the axis moved by
    /// `moved`, and the way there from the axis. That is zero if they cross.
    fn gap(&self, moved: Vector, center: Vector) -> (Vector, Vector) {
        let from = self.start + moved - center;
        let half = self.half_cell;
        let past = |at: Real| {
            let point = from + self.along * at;
            point - point.clamp(-half, half)
        };
        // How the squared distance changes along the axis: it only rises, in
        // straight pieces between where the axis passes the planes of the faces.
        let slope = |at: Real| self.along.dot(past(at));
        let (mut low, mut high) = ((0.0, slope(0.0)), (1.0, slope(1.0)));
        let at = if low.1 >= 0.0 {
            0.0
        } else if high.1 <= 0.0 {
            1.0
        } else {
            for axis in 0..3 {
                for face in [-half[axis], half[axis]] {
                    let at = (face - from[axis]) / self.along[axis];
                    if at > low.0 && at < high.0 {
                        let rises = slope(at);
                        *(if rises <= 0.0 { &mut low } else { &mut high }) = (at, rises);
                    }
                }
            }
            low.0 + (high.0 - low.0) * low.1 / (low.1 - high.1)
        };
        let past = past(at);
        (center + from + self.along * at - past, -past)
    }

    /// The shortest way straight out through a face of the cells for all of the
    /// axis, if any of it is in them.
    fn way_out(&self, voxels: &Voxels) -> Option<WayOut> {
        let cell = self.half_cell * 2.0;
        let filled = |at: IVector| {
            let state = voxels.voxel_state(at);
            state.is_some_and(|state| !state.is_empty())
        };
        // Two places in each cell it goes through.
        let steps = (self.along.length() / self.half_cell.min_element()).ceil() as u32;
        let denom = Real::from(steps.max(1));
        let mut inside = Vec::new();
        for step in 0..=steps {
            let point = self.start + self.along * (Real::from(step) / denom);
            let at = voxels.voxel_at_point(point);
            if filled(at) {
                inside.push((point, at));
            }
        }
        if inside.is_empty() {
            return None;
        }
        let mut shortest: Option<WayOut> = None;
        for normal in [Vector::X, Vector::Y, Vector::Z]
            .into_iter()
            .flat_map(|n| [n, -n])
        {
            let step = IVector::new(normal.x as _, normal.y as _, normal.z as _);
            let mut farthest: Option<WayOut> = None;
            for &(point, mut at) in &inside {
                while filled(at) {
                    at += step;
                }
                // The face between the first empty cell and the last filled one.
                let face = voxels.voxel_center(at) - cell * normal * 0.5;
                let length = (face - point).dot(normal);
                if farthest.is_none_or(|way| way.length < length) {
                    let to = point + normal * length;
                    farthest = Some(WayOut { normal, length, to });
                }
            }
            if farthest.is_some_and(|way| shortest.is_none_or(|best| way.length < best.length)) {
                shortest = farthest;
            }
        }
        shortest
    }

    /// How far the axis is from a point, squared.
    fn distance_squared(&self, point: Vector) -> Real {
        let to = point - self.start;
        let length = self.along.length_squared();
        let at = if length > 0.0 {
            (to.dot(self.along) / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (to - self.along * at).length_squared()
    }
}

/// The middles of the cells with a free face in a box.
fn surface<'a>(voxels: &'a Voxels, bounds: &Aabb) -> impl Iterator<Item = Vector> + 'a {
    let [mins, maxs] = voxels.voxel_range_intersecting_local_aabb(bounds);
    voxels
        .voxels_in_range(mins, maxs)
        .filter(|cell| !cell.state.free_faces().is_empty())
        .map(|cell| cell.center)
}

/// When a capsule moving by `motion` first comes within `skin` of the voxels, as
/// `cast_shapes` tells it, by the time `until`. The hit's second side is the
/// voxels', in their frame.
pub(crate) fn cast_capsule_at_voxels(
    place: &Pose,
    motion: Vector,
    capsule: &Capsule,
    voxels_at: &Pose,
    voxels: &Voxels,
    skin: Real,
    until: Real,
) -> Option<ShapeCastHit> {
    let place = voxels_at.inv_mul(place);
    let motion = voxels_at.rotation.inverse() * motion;
    let axis = Axis::new(capsule, &place, voxels);
    let reach = capsule.radius + skin;
    let speed = motion.length();
    let around = axis.half_cell.length() + reach;

    let start = capsule.compute_aabb(&place);
    let end = Aabb::new(start.mins + motion, start.maxs + motion);
    let swept = start.merged(&end).loosened(skin + NEARLY);

    // When, how far the cell then is from the axis, where, and the way there.
    let mut first: Option<(Real, Real, Vector, Vector)> = None;
    for center in surface(voxels, &swept) {
        let latest = first.map_or(until, |(time, ..)| time);
        let farthest = around + speed * latest;
        if axis.distance_squared(center) > farthest * farthest {
            continue;
        }
        let mut time = 0.0;
        let mut looks = LOOKS;
        // Two things with a gap between them stay apart at least until the
        // motion along the gap has closed it, whatever else they do.
        let met = loop {
            let (point, gap) = axis.gap(motion * time, center);
            let width = gap.length();
            let left = width - reach;
            looks -= 1;
            if left <= NEARLY || looks == 0 {
                break Some((time, width, point, gap));
            }
            let closing = gap.dot(motion) / width;
            if closing <= 0.0 {
                break None;
            }
            time += left / closing;
            if time > latest {
                break None;
            }
        };
        // Of those it is at from the start, the one it is deepest in.
        first = match (met, first) {
            (Some(met), Some(first)) if (met.0, met.1) >= (first.0, first.1) => Some(first),
            (Some(met), _) => Some(met),
            (None, first) => first,
        };
    }
    let Some((time, width, point, gap)) = first else {
        let way = axis.way_out(voxels)?;
        return Some(ShapeCastHit {
            time_of_impact: 0.0,
            witness1: Vector::ZERO,
            witness2: way.to,
            normal1: -way.normal,
            normal2: way.normal,
            status: ShapeCastStatus::PenetratingOrWithinTargetDist,
            subshape1: 0,
            subshape2: 0,
        });
    };
    let normal = match axis.way_out(voxels) {
        Some(way) if time == 0.0 => way.normal,
        _ if width > NEARLY => gap * (-1.0 / width),
        _ => -motion.normalize_or(Vector::NEG_Y),
    };
    Some(ShapeCastHit {
        time_of_impact: time,
        witness1: Vector::ZERO,
        witness2: point,
        normal1: -normal,
        normal2: normal,
        status: if time == 0.0 {
            ShapeCastStatus::PenetratingOrWithinTargetDist
        } else {
            ShapeCastStatus::Converged
        },
        subshape1: 0,
        subshape2: 0,
    })
}

/// How deep a capsule is in voxels, and the way out, if it is in them.
pub(crate) fn capsule_in_voxels(
    place: &Pose,
    capsule: &Capsule,
    voxels_at: &Pose,
    voxels: &Voxels,
) -> Option<Contact> {
    let place = voxels_at.inv_mul(place);
    let axis = Axis::new(capsule, &place, voxels);
    let near = capsule.radius + axis.half_cell.length();
    let closest = surface(voxels, &capsule.compute_aabb(&place))
        .filter(|&center| axis.distance_squared(center) < near * near)
        .map(|center| axis.gap(Vector::ZERO, center))
        .min_by(|a, b| Real::total_cmp(&a.1.length_squared(), &b.1.length_squared()));
    let (normal, depth, point) = match closest {
        Some((point, gap)) => {
            let width = gap.length();
            if width >= capsule.radius {
                return None;
            }
            match axis.way_out(voxels) {
                Some(way) => (way.normal, way.length + capsule.radius, way.to),
                None if width > NEARLY => (gap * (-1.0 / width), capsule.radius - width, point),
                None => (Vector::Y, capsule.radius, point),
            }
        }
        None => {
            let way = axis.way_out(voxels)?;
            (way.normal, way.length + capsule.radius, way.to)
        }
    };
    let point = voxels_at.transform_point(point);
    let normal = voxels_at.transform_vector(normal);
    Some(Contact {
        point1: point - normal * depth,
        point2: point,
        normal1: -normal,
        normal2: normal,
        dist: -depth,
        subshape1: 0,
        subshape2: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use parry3d_f64::math::Rotation;
    use parry3d_f64::query::{cast_shapes, contact, ShapeCastOptions};
    use parry3d_f64::shape::{Cuboid, SharedShape};

    const CELL: Real = 0.1;

    /// A ball of cells with dents in it, and the same as boxes.
    fn ragged() -> (Voxels, SharedShape) {
        let mut cells = Vec::new();
        for x in -7..7 {
            for y in -7..7 {
                for z in -7..7 {
                    let dent = (x * 7 + y * 13 + z * 5) % 9 == 0;
                    let from_middle = x * x + y * y + z * z;
                    if from_middle < 36 || (from_middle < 49 && !dent) {
                        cells.push(IVector::new(x, y, z));
                    }
                }
            }
        }
        let voxels = Voxels::new(Vector::splat(CELL), &cells);
        let boxes = cells.iter().map(|&cell| {
            let half = SharedShape::new(Cuboid::new(Vector::splat(0.5 * CELL)));
            (Pose::from_translation(voxels.voxel_center(cell)), half)
        });
        let boxes = SharedShape::compound(boxes.collect());
        (voxels, boxes)
    }

    #[test]
    fn a_capsule_meets_cells_when_casting_at_every_one_says() {
        let (voxels, boxes) = ragged();
        let capsule = Capsule::new_y(0.4, 0.3);
        let options = ShapeCastOptions {
            max_time_of_impact: 1.0,
            target_distance: 0.02,
            stop_at_penetration: true,
            compute_impact_geometry_on_penetration: true,
        };
        let mut state = 7_u64;
        let mut random = |from: f64, to: f64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            from + (to - from) * ((state >> 33) as f64 / (1_u64 << 31) as f64)
        };
        let (mut hits, mut touching, mut overlaps, mut stuck) = (0, 0, 0, 0);
        for _ in 0..3000 {
            let place = Pose::translation(random(-1.5, 1.5), random(-1.8, 1.8), random(-1.5, 1.5));
            let turn = Vector::new(random(-3.0, 3.0), random(-3.0, 3.0), random(-3.0, 3.0));
            let mut at = Pose::translation(0.1, -0.2, 0.3);
            at.rotation = Rotation::from_scaled_axis(turn);
            let motion = Vector::new(random(-1.0, 1.0), random(-1.0, 1.0), random(-1.0, 1.0));
            let ours = cast_capsule_at_voxels(&place, motion, &capsule, &at, &voxels, 0.02, 1.0);
            let all = cast_shapes(
                &place,
                motion,
                &capsule,
                &at,
                Vector::ZERO,
                &*boxes,
                options,
            )
            .expect("supported");
            // What just touches at the end, or passes by, may go either way.
            if let (Some(ours), Some(all)) = (&ours, &all) {
                hits += 1;
                let apart = (ours.time_of_impact - all.time_of_impact).abs();
                assert!(apart * motion.length() < 2.0e-3, "{ours:?} {all:?}");
                touching += usize::from(ours.time_of_impact == 0.0);
            } else if let Some(only) = ours.or(all) {
                let late = only.time_of_impact > 0.99;
                let passes = only.normal2.dot(at.rotation.inverse() * motion).abs() < 0.05;
                assert!(late || passes, "{ours:?} {all:?}");
            }

            let inside = capsule_in_voxels(&place, &capsule, &at, &voxels);
            let all = contact(&place, &capsule, &at, &*boxes, 0.0).expect("supported");
            let (inside, all) = (
                inside.map_or(0.0, |found| -found.dist),
                all.map_or(0.0, |found| (-found.dist).max(0.0)),
            );
            if all > 0.0 {
                // Moved the way out as often as a character is, it is out.
                let mut place = place;
                for _ in 0..4 {
                    let found = capsule_in_voxels(&place, &capsule, &at, &voxels);
                    place.translation +=
                        found.map_or(Vector::ZERO, |found| found.normal2 * (1.0e-3 - found.dist));
                }
                let left = capsule_in_voxels(&place, &capsule, &at, &voxels);
                let left = left.map_or(0.0, |found| -found.dist);
                stuck += usize::from(left > 2.0e-3);
            }
            // Deeper than its radius the axis is in them, and boxes tell the way
            // out of one alone.
            if all < 0.29 {
                overlaps += usize::from(all > 0.0);
                assert!((inside - all).abs() < 1.0e-3, "{inside} {all}");
            }
        }
        assert!(touching > 300 && hits - touching > 300, "{hits} {touching}");
        assert!(overlaps > 300, "{overlaps}");
        assert!(stuck == 0, "{stuck}");
    }
}
