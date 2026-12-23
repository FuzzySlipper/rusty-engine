#define_import_path rusty::hiz_test

// The occlusion test of a compute pass that binds its view's farthest-depth
// pyramid (render-wgpu `occlusion.rs`): the instance cull (`cull.wgsl`) and
// the scatter selection (`scatter_select.wgsl`).

#import rusty::depth::{DEPTH_NEAR, depth_farther}
#import rusty::hiz_common::{Hiz, hiz_level_size, hiz_index, hiz_box, hiz_hides}

// The pyramid: level 0 covers the view's region from its top-left texel.
#ifdef SCATTER_SELECT
@group(0) @binding(9) var<storage, read> occluders: Hiz;
#else
@group(1) @binding(0) var<storage, read> occluders: Hiz;
#endif

// Whether the box from `low` to `high` lies wholly behind the occluders of
// the view that projects by `view_proj`; `region` as in `hiz_box`.
fn hiz_occluded(view_proj: mat4x4<f32>, region: vec4<u32>, low: vec3<f32>, high: vec3<f32>) -> bool {
    let box = hiz_box(view_proj, region, low, high);
    if !box.tested {
        return false;
    }
    let start = occluders.starts[box.level];
    let width = hiz_level_size(occluders.size, box.level).x;
    var farthest = DEPTH_NEAR;
    for (var y = box.first.y; y <= box.last.y; y++) {
        for (var x = box.first.x; x <= box.last.x; x++) {
            farthest = depth_farther(farthest, occluders.depth[hiz_index(start, width, vec2<u32>(x, y))]);
        }
    }
    return hiz_hides(farthest, box.nearest);
}
