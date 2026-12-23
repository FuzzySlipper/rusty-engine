#define_import_path rusty::hiz_common

#import rusty::depth::{DEPTH_FAR, DEPTH_NEAR, depth_behind, depth_nearer}

// A farthest-depth pyramid (`hiz.wgsl`, render-wgpu `occlusion.rs`) in a
// storage buffer: level 0 `size` texels, each level above half as many each
// way (at least one), the levels one after another from `starts[level]`,
// each row by row.
struct Hiz {
    size: vec2<u32>,
    levels: u32,
    pad: u32,
    starts: array<u32, 16>,
    depth: array<f32>,
};

// The size of `level` of a pyramid whose level 0 is `size`.
fn hiz_level_size(size: vec2<u32>, level: u32) -> vec2<u32> {
    return max(size >> vec2<u32>(level), vec2<u32>(1u));
}

// Where texel `at` of the level starting at `start`, `width` texels wide,
// lies in `depth`.
fn hiz_index(start: u32, width: u32, at: vec2<u32>) -> u32 {
    return start + at.y * width + at.x;
}

// The most texels across an occlusion test reads at its level (up to one
// more than this each way): the finer the level, the closer the farthest
// depth follows what is tested.
const OCCLUSION_SPAN: f32 = 4.0;
// How far behind the occluders, as a share of the distance, a box must lie
// (about 5 cm at 50 m). The box projects from its world corners, the
// occluder depth from places the camera is taken from first, so far from the
// origin a surface flush with an occluder's face may round in front of or
// behind it; such a surface stays drawn, as it is drawn without the test.
const OCCLUSION_MARGIN: f32 = 1e-3;

// Where a box stands in a view's pyramid.
struct HizBox {
    // Its first and last texel at `level`.
    first: vec2<u32>,
    last: vec2<u32>,
    level: u32,
    // Its nearest depth.
    nearest: f32,
    // Whether there is anything to test: false draws the box.
    tested: bool,
};

// The box from `low` to `high` in the world, in the pyramid of the view
// that projects by `view_proj`: `region` is the view's size in level-0
// texels (x, y) and its levels (z; 0: no occlusion test). It covers the
// texels its projection does, widened by one level-0 texel, at the level
// where they span at most `OCCLUSION_SPAN`. A box that crosses the near
// plane, or is wider than the pyramid's top level, is not tested.
fn hiz_box(view_proj: mat4x4<f32>, region: vec4<u32>, low: vec3<f32>, high: vec3<f32>) -> HizBox {
    var box: HizBox;
    box.tested = false;
    if region.z == 0u {
        return box;
    }
    var low_xy = vec2<f32>(1e30);
    var high_xy = vec2<f32>(-1e30);
    var nearest = DEPTH_FAR;
    for (var corner = 0u; corner < 8u; corner++) {
        let point = select(
            low,
            high,
            vec3<bool>((corner & 1u) != 0u, (corner & 2u) != 0u, (corner & 4u) != 0u),
        );
        let clip = view_proj * vec4<f32>(point, 1.0);
        if clip.w <= 1e-4 {
            return box;
        }
        let ndc = clip.xyz / clip.w;
        low_xy = min(low_xy, ndc.xy);
        high_xy = max(high_xy, ndc.xy);
        nearest = depth_nearer(nearest, ndc.z);
    }
    if !depth_behind(nearest, DEPTH_NEAR) {
        return box;
    }
    let size = vec2<f32>(region.xy);
    let top_left = vec2<f32>(low_xy.x, -high_xy.y) * 0.5 + 0.5;
    let bottom_right = vec2<f32>(high_xy.x, -low_xy.y) * 0.5 + 0.5;
    let a = clamp(top_left * size - 1.0, vec2<f32>(0.0), size - 1.0);
    let b = clamp(bottom_right * size + 1.0, vec2<f32>(0.0), size - 1.0);
    box.level = u32(ceil(log2(max(max(b.x - a.x, b.y - a.y) / OCCLUSION_SPAN, 1.0))));
    box.first = vec2<u32>(a) >> vec2<u32>(box.level);
    box.last = vec2<u32>(b) >> vec2<u32>(box.level);
    box.nearest = nearest;
    box.tested = box.level < region.z;
    return box;
}

// Whether a box whose nearest depth is `nearest` lies wholly behind
// occluders no farther than `farthest`. A depth is as one over the distance
// (`rusty::depth`), so the margin is a share of it.
fn hiz_hides(farthest: f32, nearest: f32) -> bool {
    return depth_behind(nearest, farthest * (1.0 - OCCLUSION_MARGIN));
}
