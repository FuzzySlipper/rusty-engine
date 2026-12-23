#define_import_path rusty::depth

// Which way depth runs, said here for shaders and in render-wgpu `depth.rs`
// for the pipelines, and nowhere else.
//
// A view's is 1 at the near plane and falls to 0 at the far plane, as one
// over the distance under a perspective. A float is finest near 0, so two
// surfaces keep their order however far off they stand and however near the
// near plane is. Shaders compare depths and make places of them through these
// names.
//
// A shadow map's runs the other way.

const DEPTH_NEAR: f32 = 1.0;
// Also what a pixel holds that nothing was drawn at.
const DEPTH_FAR: f32 = 0.0;
// The farthest a surface that the far plane does not end is drawn at: before
// a pixel nothing was drawn at.
const DEPTH_LAST: f32 = 1e-10;

const SHADOW_NEAR: f32 = 0.0;
const SHADOW_FAR: f32 = 1.0;

// Whether nothing was drawn at a pixel of this depth.
fn depth_empty(depth: f32) -> bool {
    return depth <= DEPTH_FAR;
}

// Whether `depth` lies behind `other`.
fn depth_behind(depth: f32, other: f32) -> bool {
    return depth < other;
}

fn depth_nearer(a: f32, b: f32) -> f32 {
    return max(a, b);
}

fn depth_farther(a: f32, b: f32) -> f32 {
    return min(a, b);
}

// The depth of clip position `clip`, held between the planes: what a fragment
// that finds its own surface writes.
fn depth_written(clip: vec4<f32>) -> f32 {
    return clamp(clip.z / clip.w, 0.0, 1.0);
}

// The depth where the distance is `share` of what it is at `depth`, under a
// perspective.
fn depth_at_share(depth: f32, share: f32) -> f32 {
    return clamp(depth / share, 0.0, 1.0);
}

// How far along the view, in metres, a place at `depth` is, by its
// projection's `terms` (render-wgpu `depth::distance_terms`).
fn depth_distance(depth: f32, terms: vec4<f32>) -> f32 {
    return (terms.x * depth + terms.y) / (terms.z * depth + terms.w);
}

// How far beyond its near plane a projection whose third and fourth rows are
// `clip_z` and `clip_w` sees a place, as a row: zero on the plane and more
// behind it. `view`: a view's projection, not a shadow map's.
fn near_plane(clip_z: vec4<f32>, clip_w: vec4<f32>, view: bool) -> vec4<f32> {
    return select(clip_z, clip_w - clip_z, view);
}

// And how far in front of a shadow map's far plane.
fn shadow_far_plane(clip_z: vec4<f32>, clip_w: vec4<f32>) -> vec4<f32> {
    return clip_w * SHADOW_FAR - clip_z;
}
