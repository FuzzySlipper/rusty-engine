//! Which way depth runs, said here for the pipelines and in `rusty::depth`
//! for shaders, and nowhere else.
//!
//! It is 1 at the near plane and falls to 0 at the far plane, as one over the
//! distance under a perspective. A float is finest near 0, so two surfaces
//! keep their order however far off they stand and however near the near
//! plane is: at 1 the far half of any view would share a few thousand steps.
//!
//! A shadow map's runs the same way as a view's. An NVIDIA GPU then rejects
//! more of it early: maps full of voxel volumes take an RTX 3080 3.6 ms, and
//! 5.0 the other way round.

use glam::camera::rh::proj::directx;
use glam::{Mat4, Vec2, Vec4};

pub(crate) const NEAR: f32 = 1.0;
/// Also what a pixel holds that nothing was drawn at.
pub(crate) const FAR: f32 = 0.0;
pub(crate) const CLEAR: wgpu::LoadOp<f32> = wgpu::LoadOp::Clear(FAR);
/// Passes a fragment no farther than what is drawn.
pub(crate) const NO_FARTHER: wgpu::CompareFunction = wgpu::CompareFunction::GreaterEqual;
/// Passes a fragment nearer than what is drawn: of two in one place the first stays.
pub(crate) const NEARER: wgpu::CompareFunction = wgpu::CompareFunction::Greater;

/// Orders two depths, the farther first.
pub(crate) fn farther_first(a: f32, b: f32) -> std::cmp::Ordering {
    a.total_cmp(&b)
}

/// The slope-scaled bias that takes a surface `slopes` times its slope farther.
pub(crate) fn farther_bias(slopes: f32) -> wgpu::DepthBiasState {
    wgpu::DepthBiasState {
        constant: 0,
        slope_scale: -slopes,
        clamp: 0.0,
    }
}

/// A perspective projection, a view's or a light's.
pub(crate) fn perspective(fov_y: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    // The planes change places, which turns the depth round.
    directx::perspective(fov_y, aspect, far, near)
}

/// An orthographic projection of `half_width` and `half_height` metres each
/// way.
pub(crate) fn orthographic(half_width: f32, half_height: f32, near: f32, far: f32) -> Mat4 {
    orthographic_around(Vec2::ZERO, Vec2::new(half_width, half_height), near, far)
}

/// And one around `centre`.
pub(crate) fn orthographic_around(centre: Vec2, half: Vec2, near: f32, far: f32) -> Mat4 {
    let (low, high) = (centre - half, centre + half);
    directx::orthographic(low.x, high.x, low.y, high.y, far, near)
}

/// A view's perspective `projection` with other planes.
pub(crate) fn with_planes(mut projection: Mat4, near: f32, far: f32) -> Mat4 {
    let planes = perspective(1.0, 1.0, near, far);
    projection.z_axis.z = planes.z_axis.z;
    projection.w_axis.z = planes.w_axis.z;
    projection
}

/// The near and far planes of a view's projection, and whether it is
/// orthographic.
pub(crate) fn near_far(projection: &Mat4) -> (f32, f32, bool) {
    let (scale, offset) = (
        f64::from(projection.z_axis.z),
        f64::from(projection.w_axis.z),
    );
    if projection.w_axis.w == 1.0 {
        // scale = 1 / (far - near), offset = far * scale.
        let far = offset / scale;
        ((far - 1.0 / scale) as f32, far as f32, true)
    } else {
        // scale = near / (far - near), offset = far * scale.
        (
            (offset / (scale + 1.0)) as f32,
            (offset / scale) as f32,
            false,
        )
    }
}

/// What `rusty::depth::depth_distance` makes a distance along the view of, from
/// a depth of a view's `projection`.
pub(crate) fn distance_terms(projection: &Mat4) -> [f32; 4] {
    let (scale, offset) = (projection.z_axis.z, projection.w_axis.z);
    if projection.w_axis.w == 1.0 {
        // depth = offset - scale * distance
        [-1.0, offset, 0.0, scale]
    } else {
        // depth = offset / distance - scale
        [0.0, offset, 1.0, scale]
    }
}

/// The terms where there is no view: every distance 0.
pub(crate) const NO_DISTANCE: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

/// How far beyond its near plane a projection sees a place, as a row:
/// zero on the plane and more behind it (`rusty::depth::near_plane`).
pub(crate) fn near_plane(view_proj: &Mat4) -> Vec4 {
    view_proj.row(3) - view_proj.row(2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    #[test]
    fn a_projection_gives_its_planes_back_and_runs_from_near_to_far() {
        for (near, far) in [(0.01, 20_000.0), (0.1, 5_000.0), (0.5, 40.0)] {
            for (projection, parallel) in [
                (perspective(1.0, 1.5, near, far), false),
                (orthographic(2.0, 1.0, near, far), true),
                (
                    with_planes(perspective(1.0, 1.5, 1.0, 2.0), near, far),
                    false,
                ),
            ] {
                let (found_near, found_far, orthographic) = near_far(&projection);
                // Without a perspective both planes are held to the range.
                let held = if parallel { far * 1e-6 } else { near * 1e-4 };
                assert!((found_near - near).abs() < held, "{found_near} {near}");
                assert!((found_far / far - 1.0).abs() < 1e-3, "{found_far} {far}");
                assert_eq!(orthographic, parallel);
                let at = |z: f32| projection.project_point3(Vec3::new(0.0, 0.0, -z)).z;
                assert!((at(near) - NEAR).abs() < 1e-4 && (at(far) - FAR).abs() < 1e-4);
                let [a, b, c, d] = distance_terms(&projection);
                for distance in [near, 0.5 * (near + far), far] {
                    let depth = at(distance);
                    let back = (a * depth + b) / (c * depth + d);
                    assert!(
                        (back - distance).abs() < held + distance * 1e-2,
                        "{back} {distance}"
                    );
                }
            }
        }
    }

    /// Two surfaces a hand apart keep their order two kilometres off, seen
    /// from a near plane of a centimetre.
    #[test]
    fn distant_surfaces_keep_their_order() {
        let projection = perspective(1.0, 1.5, 0.01, 20_000.0);
        let at = |z: f32| projection.project_point3(Vec3::new(3.0, 2.0, -z)).z;
        for distance in [1.0f32, 10.0, 100.0, 500.0, 2_000.0, 15_000.0] {
            let gap = (distance * 1e-6).max(0.001);
            assert!(at(distance) > at(distance + gap), "{distance}");
        }
    }
}
