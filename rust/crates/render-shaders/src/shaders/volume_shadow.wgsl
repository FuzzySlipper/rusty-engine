// The caster pass of a voxel volume (VOLUME): its box drawn into a shadow
// layer or a depth pre-pass (`shadow.wgsl`), each fragment at the depth of
// the first solid cell on its ray, found as the world pass finds it
// (`volume_world.wgsl`).

#import rusty::depth::{DEPTH_FAR, DEPTH_NEAR, SHADOW_FAR, SHADOW_NEAR, depth_farther, near_plane, shadow_far_plane}
#import rusty::view::{parts, instances, shadow_views, caster_is_view}
#import rusty::volume::{NEVER, CELLS_BEFORE, volume_grid, cells_from, volume_corner, volume_direction, volume_trace, volume_until, near_crossing, volume_beside, volume_normal, entry_at, box_across, rays_across, sample_place, PixelRays, VolumeHit}
#ifdef SEEN_THROUGH
#import rusty::volume_material::{volume_see, is_whole, SEES_SHOWN, SEES_CASTERS, SEES_TOWARD}
#ifdef CELLS_LEAVES
#import rusty::view::turned_dither
#import rusty::volume_material::foliage_ray
#endif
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
#ifdef SEEN_THROUGH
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
#ifdef SEEN_THROUGH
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

// The first face that stops `rays` from the time `start` on. `sees_out`: one
// that starts in solid cells leaves them first, an eye's or that of a lamp's
// near view. `casts`: it is a light's.
fn first_met(in: VsOut, rays: PixelRays, start: f32, sees_out: bool, casts: bool) -> VolumeHit {
    let direction = volume_direction(rays.point, rays.eye);
    let near = max(near_crossing(rays.point, direction, near_plane(in.clip_z, in.clip_w, !casts)), start);
    var grid = volume_grid(in.grid);
    if casts {
        // The near view of a lamp in a room looks no farther than the lamp's
        // own surroundings, and no light than its range.
        grid = volume_until(grid, rays.point, direction,
            near_crossing(rays.point, direction, shadow_far_plane(in.clip_z, in.clip_w)));
    }
#ifdef SEEN_THROUGH
    return volume_see(grid, rays, in.origin, near, sees_out,
        select(SEES_SHOWN, select(SEES_CASTERS, SEES_TOWARD, sees_out), casts));
#else
    return volume_trace(grid, rays.point, direction, near, sees_out);
#endif
}

fn met(in: VsOut, sees_out: bool, casts: bool) -> Met {
    let right = in.point + dpdx(in.point);
    let below = in.point + dpdy(in.point);
    let hit = first_met(in, PixelRays(in.point, right, below, in.eye), -NEVER, sees_out, casts);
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
#ifdef SEEN_THROUGH
#ifdef CELLS_LEAVES
    foliage_ray = vec3<f32>(turned_dither(in.clip.xy), 0.0, 1.0);
#endif
#endif
    let met = met(in, true, false);
    if !met.found {
        discard;
    }
    return min(met.depth, DEPTH_NEAR);
}

struct Covered {
    @builtin(frag_depth) depth: f32,
    @builtin(sample_mask) covers: u32,
};

// Into a depth pre-pass of several samples to a pixel, from which it is told
// what the view cannot see (render-wgpu `occlusion.rs`): only those samples
// that the world pass covers, where a pixel shows several faces, and at the
// depth of the farthest.
fn covered(in: VsOut, samples: u32) -> Covered {
    let box = box_across(in.point, in.clip_w);
    let own = first_met(in, rays_across(box, vec2<f32>(0.0), in.eye), -NEVER, true, false);
    var out: Covered;
    out.depth = DEPTH_NEAR;
    if !own.found {
        return out;
    }
    let grid = volume_grid(in.grid);
#ifdef SEEN_THROUGH
    // As a mesh with holes hides nothing.
    if !is_whole(grid, own.entry, volume_normal(own)) {
        return out;
    }
#endif
    // What stops a sample's ray is hardly nearer than what stops the pixel's.
    let start = own.time - CELLS_BEFORE / length(volume_direction(in.point, in.eye));
    for (var index = 0u; index < samples; index++) {
        let rays = rays_across(box, sample_place(index, samples), in.eye);
        // Most end at the plane of the face that the pixel's own does.
        var point = volume_beside(own, rays.point, in.eye);
        var cell = vec3<i32>(floor(point));
        cell[own.axis] = own.cell[own.axis];
        let entry = entry_at(grid, cell);
        var ends = !own.back && entry != 0u;
#ifdef SEEN_THROUGH
        ends = ends && is_whole(grid, entry, volume_normal(own));
#endif
        if !ends {
            let hit = first_met(in, rays, start, true, false);
            ends = hit.found;
            point = hit.point;
        }
        let depth = depth_of(in, point);
        if ends && depth >= DEPTH_FAR {
            out.covers |= 1u << index;
            out.depth = depth_farther(out.depth, depth);
        }
    }
    return out;
}

@fragment
#ifdef EARLY_DEPTH
@early_depth_test(less_equal)
#endif
fn fs_depth_2(in: VsOut) -> Covered {
    let covered = covered(in, 2u);
    if covered.covers == 0u {
        discard;
    }
    return covered;
}

@fragment
#ifdef EARLY_DEPTH
@early_depth_test(less_equal)
#endif
fn fs_depth_4(in: VsOut) -> Covered {
    let covered = covered(in, 4u);
    if covered.covers == 0u {
        discard;
    }
    return covered;
}
