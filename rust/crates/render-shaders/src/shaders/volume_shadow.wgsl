// The caster pass of a voxel volume (VOLUME): its box drawn into a shadow
// layer or a depth pre-pass (`shadow.wgsl`), each fragment at the depth of
// the first solid cell on its ray, found as the world pass finds it
// (`volume_world.wgsl`).

#import rusty::depth::{DEPTH_FAR, DEPTH_NEAR, SHADOW_FAR, SHADOW_NEAR, near_plane}
#import rusty::view::{parts, instances, shadow_views, caster_is_view}
#import rusty::volume::{volume_grid, cells_from, volume_corner, volume_direction, volume_trace, near_crossing, volume_beside}
#ifdef MASK
#import rusty::volume_material::{volume_see, PixelRays, SEES_SHOWN, SEES_CASTERS, SEES_TOWARD}
#endif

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
#ifdef MASK
    // The texture-space cell of the volume's first.
    @location(5) @interpolate(flat) origin: vec3<f32>,
#endif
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
        * cells_from(row.model, size, shadow_views[layer.index].origin.xyz);
    let placed = volume_corner(volume_grid(row.palette), corner, normal, to_clip,
        caster_is_view(layer.index));
    let rows = transpose(to_clip);
    var out: VsOut;
    out.clip = placed.clip;
    out.point = placed.point;
    out.grid = row.palette;
    out.eye = placed.eye;
    out.clip_z = rows[2];
    out.clip_w = rows[3];
#ifdef MASK
    out.origin = vec3<f32>(row.normal_x.w, row.normal_y.w, row.normal_z.w);
#endif
    return out;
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

// `sees_out`: a ray that starts in solid cells leaves them first, an eye's or
// that of a lamp's near view. `casts`: it is a light's.
fn met(in: VsOut, sees_out: bool, casts: bool) -> Met {
    let right = in.point + dpdx(in.point);
    let below = in.point + dpdy(in.point);
    let direction = volume_direction(in.point, in.eye);
    let start = near_crossing(in.point, direction, near_plane(in.clip_z, in.clip_w, !casts));
#ifdef MASK
    let hit = volume_see(volume_grid(in.grid), PixelRays(in.point, right, below, in.eye), in.origin, start, sees_out,
        select(SEES_SHOWN, select(SEES_CASTERS, SEES_TOWARD, sees_out), casts));
#else
    let hit = volume_trace(volume_grid(in.grid), in.point, direction, start, sees_out);
#endif
    if !hit.found {
        return Met(false, 0.0, 0.0);
    }
    let depth = depth_of(in, hit.point);
    let slope = max(abs(depth_of(in, volume_beside(hit, right, in.eye)) - depth),
        abs(depth_of(in, volume_beside(hit, below, in.eye)) - depth));
    return Met(select(depth >= DEPTH_FAR, depth <= SHADOW_FAR, casts), depth, slope);
}

// A shadow layer's slope-scaled bias (render-wgpu `CASTER_SLOPE_BIAS`), which
// a written depth does not get from the pipeline.
const CASTER_SLOPE_BIAS: f32 = 1.5;

// Into a shadow layer: farther by the slope, as a mesh there.
@fragment
#ifdef EARLY_DEPTH
@early_depth_test(greater_equal)
#endif
fn fs_shadow(in: VsOut) -> @builtin(frag_depth) f32 {
    // A lamp's near view, which has no tile, casts from the faces toward the
    // lamp at the nearest depth.
    let near = shadow_views[layer.index].tile.z == 0.0;
    let met = met(in, near, true);
    if !met.found {
        discard;
    }
    if near {
        return SHADOW_NEAR;
    }
    return clamp(met.depth + met.slope * CASTER_SLOPE_BIAS, SHADOW_NEAR, SHADOW_FAR);
}

// Into a depth pre-pass: the depth the world pass writes.
@fragment
#ifdef EARLY_DEPTH
@early_depth_test(less_equal)
#endif
fn fs_depth(in: VsOut) -> @builtin(frag_depth) f32 {
    let met = met(in, true, false);
    if !met.found {
        discard;
    }
    return min(met.depth, DEPTH_NEAR);
}
