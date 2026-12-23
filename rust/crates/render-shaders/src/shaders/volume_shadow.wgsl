// The caster pass of a voxel volume (VOLUME): its box drawn into a shadow
// layer or a depth pre-pass (`shadow.wgsl`), each fragment at the depth of
// the first solid cell on its ray, found as the world pass finds it
// (`volume_world.wgsl`).

#import rusty::view::{parts, instances, shadow_views}
#import rusty::volume::{volume_grid, volume_corner, volume_direction, volume_trace, near_crossing, volume_beside}

struct Layer {
    index: u32,
};

@group(2) @binding(0) var<uniform> layer: Layer;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) point: vec3<f32>,
    @location(1) @interpolate(flat) grid: vec4<u32>,
    @location(2) @interpolate(flat) eye: vec4<f32>,
    @location(3) @interpolate(flat) clip_z: vec4<f32>,
    @location(4) @interpolate(flat) clip_w: vec4<f32>,
};

@vertex
fn vs_shadow(
    @location(0) corner: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @builtin(instance_index) instance: u32,
) -> VsOut {
    let row = parts[instances[instance]];
    let size = 1.0 / row.emission.w;
    let to_clip = shadow_views[layer.index].view_proj
        * mat4x4<f32>(row.model[0] * size, row.model[1] * size, row.model[2] * size, row.model[3]);
    let placed = volume_corner(volume_grid(row.palette), corner, normal, to_clip);
    let rows = transpose(to_clip);
    return VsOut(placed.clip, placed.point, row.palette, placed.eye, rows[2], rows[3]);
}

struct Met {
    found: bool,
    depth: f32,
    // The most the depth changes to the pixel's right or lower neighbour.
    slope: f32,
};

fn depth_of(in: VsOut, point: vec3<f32>) -> f32 {
    let place = vec4<f32>(point, 1.0);
    return dot(in.clip_z, place) / dot(in.clip_w, place);
}

fn met(in: VsOut, sees_out: bool) -> Met {
    let right = in.point + dpdx(in.point);
    let below = in.point + dpdy(in.point);
    let direction = volume_direction(in.point, in.eye);
    let hit = volume_trace(volume_grid(in.grid), in.point, direction, near_crossing(in.point, direction, in.clip_z), sees_out);
    if !hit.found {
        return Met(false, 1.0, 0.0);
    }
    let depth = depth_of(in, hit.point);
    let slope = max(abs(depth_of(in, volume_beside(hit, right, in.eye)) - depth),
        abs(depth_of(in, volume_beside(hit, below, in.eye)) - depth));
    return Met(depth <= 1.0, depth, slope);
}

// Into a shadow layer: farther by the slope, as the bias of a shadow layer's
// pipeline (render-wgpu `CASTER_SLOPE_BIAS`) sets a mesh, which a written
// depth does not get.
@fragment
#ifdef EARLY_DEPTH
@early_depth_test(greater_equal)
#endif
fn fs_shadow(in: VsOut) -> @builtin(frag_depth) f32 {
    let met = met(in, false);
    if !met.found {
        discard;
    }
    return clamp(met.depth + met.slope, 0.0, 1.0);
}

// Into a depth pre-pass: the depth the world pass writes.
@fragment
#ifdef EARLY_DEPTH
@early_depth_test(greater_equal)
#endif
fn fs_depth(in: VsOut) -> @builtin(frag_depth) f32 {
    let met = met(in, true);
    if !met.found {
        discard;
    }
    return max(met.depth, 0.0);
}
