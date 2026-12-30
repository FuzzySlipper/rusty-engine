// The caster pass of a voxel volume (VOLUME): its box drawn into a shadow
// layer or a depth pre-pass (`shadow.wgsl`), each fragment at the depth of
// the first solid cell on its ray, found as the world pass finds it
// (`volume_world.wgsl`).

#import rusty::depth::{DEPTH_FAR, DEPTH_NEAR, depth_farther, far_plane, near_plane}
#import rusty::view::{parts, instances, shadow_views}
#import rusty::volume::{NEVER, CELLS_BEFORE, is_kept_of, is_one_surface, kept_hit, volume_grid, cells_from, volume_corner, volume_direction, volume_trace, volume_until, near_crossing, volume_beside, volume_normal, entry_at, box_across, rays_across, sample_place, PixelRays, VolumeHit}
#ifdef SEEN_THROUGH
#import rusty::volume_material::{volume_see, is_whole, SEES_SHOWN, SEES_CASTERS, SEES_TOWARD}
#ifdef SHADOW_TINT
#import rusty::volume::{volume_sight, volume_next, volume_row, NO_AXIS, NO_SLOT}
#import rusty::volume_material::{face_seen, face_of, face_material, face_maps, face_base, volume_material, material_row, material_glass, FACE_STOPS, MATERIAL_TINTED_SHADOW, MATERIAL_TWO_SIDED}
#endif
#ifdef CELLS_LEAVES
#import rusty::view::turned_dither
#import rusty::volume_material::foliage_ray
#endif
#endif

struct Layer {
    index: u32,
};

@group(2) @binding(0) var<uniform> layer: Layer;

// The faces the view kept (`rusty::volume` `kept_face`), by its pixels: what
// its depth pre-passes need not walk to.
@group(3) @binding(0) var volume_faces: texture_2d<u32>;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) point: vec3<f32>,
    @location(1) @interpolate(flat) grid: vec4<u32>,
    @location(2) @interpolate(flat) eye: vec4<f32>,
    @location(3) @interpolate(flat) clip_z: vec4<f32>,
    @location(4) @interpolate(flat) clip_w: vec4<f32>,
    @location(5) @interpolate(flat) part: u32,
#ifdef SEEN_THROUGH
    // The texture-space cell of the volume's first.
    @location(6) @interpolate(flat) origin: vec3<f32>,
#endif
};

@vertex
fn vs_shadow(
    @location(0) corner: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @builtin(instance_index) instance: u32,
) -> VsOut {
    let part = instances[instance];
    let row = parts[part];
    let size = 1.0 / row.emission.w;
    let to_clip = shadow_views[layer.index].view_proj
        * cells_from(row.model, size, shadow_views[layer.index].origin.xyz);
    let placed = volume_corner(volume_grid(row.palette), corner, normal, to_clip);
    let rows = transpose(to_clip);
    var out: VsOut;
    out.clip = placed.clip;
    out.point = placed.point;
    out.grid = row.palette;
    out.eye = placed.eye;
    out.clip_z = rows[2];
    out.clip_w = rows[3];
    out.part = part;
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
    let near = max(near_crossing(rays.point, direction, near_plane(in.clip_z, in.clip_w)), start);
    var grid = volume_grid(in.grid);
    if casts {
        // The near view of a lamp in a room looks no farther than the lamp's
        // own surroundings, and no light than its range.
        grid = volume_until(grid, rays.point, direction,
            near_crossing(rays.point, direction, far_plane(in.clip_z)));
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
    return Met(depth >= DEPTH_FAR, depth, slope);
}

// A shadow layer's slope-scaled bias (render-wgpu `CASTER_SLOPE_BIAS`), which
// a written depth does not get from the pipeline.
const CASTER_SLOPE_BIAS: f32 = 1.5;

// Into a shadow layer: farther by the slope, as a mesh there.
@fragment
#ifdef EARLY_DEPTH
@early_depth_test(less_equal)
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
        return DEPTH_NEAR;
    }
    return clamp(met.depth - met.slope * CASTER_SLOPE_BIAS, DEPTH_FAR, DEPTH_NEAR);
}

#ifdef SHADOW_TINT
#ifdef SEEN_THROUGH
struct TintOut {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
};

// Coloured sunlight transmitted through the volume's tinted glass cells before
// any opaque cell stops the ray. Multiplied into the cascade's sun-tint atlas
// with read-only depth testing against the cascade's opaque depth.
@fragment
fn fs_shadow_tint(in: VsOut) -> TintOut {
    let direction = volume_direction(in.point, in.eye);
    let near = near_crossing(in.point, direction, near_plane(in.clip_z, in.clip_w));
    var grid = volume_grid(in.grid);
    grid = volume_until(grid, in.point, direction,
        near_crossing(in.point, direction, far_plane(in.clip_z)));
    var sight = volume_sight(grid, in.point, direction, near, false);
    var transmittance = vec3<f32>(1.0);
    var any_tinted = false;
    var first_depth = DEPTH_FAR;
    let rays = PixelRays(in.point, in.point, in.point, in.eye);
    loop {
        let hit = volume_next(grid, in.point, direction, &sight);
        if !hit.found || hit.axis == NO_AXIS {
            break;
        }
        let palette = volume_row(grid.palette + hit.entry);
        let normal = volume_normal(hit);
        let index = face_material(palette, face_of(normal));
        let flags = volume_row(material_row(index)).w;
        if (flags & MATERIAL_TINTED_SHADOW) != 0u {
            // Ray runs from the sun: count the sun-facing entry face (`!hit.back`),
            // or both faces when the material is two-sided.
            if !hit.back || (flags & MATERIAL_TWO_SIDED) != 0u {
                var tint = material_glass(index).rgb;
                let material = volume_material(index);
                if material.maps.x != NO_SLOT {
                    let maps = face_maps(material, palette.w, hit.point, normal, vec3<f32>(0.0), vec3<f32>(0.0),
                        grid.tile, in.origin);
                    let tex = face_base(material, index, maps).color;
                    tint = mix(vec3<f32>(1.0), tint * tex.rgb, tex.a);
                }
                if !any_tinted {
                    first_depth = clamp(depth_of(in, hit.point), DEPTH_FAR, DEPTH_NEAR);
                    any_tinted = true;
                }
                transmittance *= tint;
                if all(transmittance <= vec3<f32>(1e-4)) {
                    transmittance = vec3<f32>(0.0);
                    break;
                }
            }
            continue;
        }
        if face_seen(grid, hit, rays, in.origin, SEES_CASTERS) == FACE_STOPS {
            break;
        }
    }
    if !any_tinted {
        discard;
    }
    return TintOut(vec4<f32>(transmittance, 1.0), first_depth);
}
#endif
#endif

fn kept_at(pixel: vec2<i32>) -> vec3<u32> {
    return textureLoad(volume_faces, pixel, 0).xyz;
}

// The face kept where the fragment is, and whether it is what its ray meets:
// that of the view's own pixel, or where the ray passes between its pixels'
// rays, one that the four around it see alike.
struct KeptThere {
    face: vec3<u32>,
    is_met: bool,
};

fn kept_there(in: VsOut) -> KeptThere {
    let kept = shadow_views[layer.index].params;
    let place = in.clip.xy * kept.xy + kept.zw - 0.5;
    let first = vec2<i32>(floor(place));
    let last = vec2<i32>(ceil(place));
    let face = kept_at(first);
    return KeptThere(face, kept.x > 0.0
        && is_one_surface(face, kept_at(vec2<i32>(last.x, first.y)))
        && is_one_surface(face, kept_at(vec2<i32>(first.x, last.y)))
        && is_one_surface(face, kept_at(last)));
}

// Into a depth pre-pass: the depth the world pass writes.
@fragment
#ifdef EARLY_DEPTH
@early_depth_test(less_equal)
#endif
fn fs_depth(in: VsOut) -> @builtin(frag_depth) f32 {
    let kept = kept_there(in);
    if kept.is_met {
        if !is_kept_of(kept.face.xy, in.part) {
            discard;
        }
        let hit = kept_hit(volume_grid(in.grid), kept.face.xy, in.point, volume_direction(in.point, in.eye));
        return clamp(depth_of(in, hit.point), DEPTH_FAR, DEPTH_NEAR);
    }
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
    var out: Covered;
    out.depth = DEPTH_NEAR;
    let pixel = vec2<i32>(in.clip.xy);
    let face = kept_at(pixel);
    if !is_kept_of(face.xy, in.part) {
        return out;
    }
    let grid = volume_grid(in.grid);
    let own = kept_hit(grid, face.xy, in.point, volume_direction(in.point, in.eye));
#ifdef SEEN_THROUGH
    // As a mesh with holes hides nothing.
    if !is_whole(grid, own.entry, volume_normal(own)) {
        return out;
    }
#endif
    // Where the pixels beside it see the surface it does, so do its samples.
    let whole = is_one_surface(face, kept_at(pixel + vec2<i32>(1, 0)))
        && is_one_surface(face, kept_at(pixel - vec2<i32>(1, 0)))
        && is_one_surface(face, kept_at(pixel + vec2<i32>(0, 1)))
        && is_one_surface(face, kept_at(pixel - vec2<i32>(0, 1)));
    // What stops a sample's ray is hardly nearer than what stops the pixel's.
    let start = own.time - CELLS_BEFORE / length(volume_direction(in.point, in.eye));
    for (var index = 0u; index < samples; index++) {
        let rays = rays_across(box, sample_place(index, samples), in.eye);
        // Most end at the plane of the face that the pixel's own does.
        var point = volume_beside(own, rays.point, in.eye);
        var ends = whole;
        if !ends {
            var cell = vec3<i32>(floor(point));
            cell[own.axis] = own.cell[own.axis];
            let entry = entry_at(grid, cell);
            ends = !own.back && entry != 0u;
#ifdef SEEN_THROUGH
            ends = ends && is_whole(grid, entry, volume_normal(own));
#endif
        }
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
