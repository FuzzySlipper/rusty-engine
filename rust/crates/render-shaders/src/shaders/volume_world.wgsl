// The world pass of a voxel volume (VOLUME, render-wgpu `volumes.rs`): the
// box around its solid cells, whose every fragment walks the grid
// (`rusty::volume`) and is lit as a mesh of the cells would be
// (`world.wgsl`).
//
// Where some of its cells can be seen through (MASK) the ray goes on past
// holes and blended faces to what draws opaque. The blended faces are a
// second part of the volume, over the opaque world (BLENDED_CELLS): each
// fragment draws all of them its ray meets in front of it.

#import rusty::types::Surface
#ifdef REFERENCE
#import rusty::types::{REFERENCE_SURFACE, REFERENCE_UNLIT}
#endif
#import rusty::view::{frame, parts, instances}
#ifdef MOTION
#import rusty::motion::{motion as drawn_motion, previous_model, surface_motion_output, motion_output}
#endif
#import rusty::depth::{DEPTH_FAR, DEPTH_NEAR, depth_behind, near_plane}
#import rusty::volume::{volume_grid, cells_from, volume_corner, volume_direction, volume_trace, volume_sight, volume_next, near_crossing, volume_beside, volume_normal, volume_corner_light, VolumeGrid, VolumeHit}
#import rusty::volume_material::volume_surface
#ifdef MASK
#import rusty::volume_material::{volume_see, face_seen, PixelRays, SEES_SHOWN, FACE_STOPS, FACE_BLENDED}
#endif
#import rusty::lighting::{weathered, standard_radiance}
#ifdef GUIDES
#import rusty::lighting::environment_brdf
#endif
#import rusty::finish::finish
#ifdef RAY_SHADOWS
#import rusty::ray::ray_pixel
#endif
#ifdef BLENDED_CELLS
#ifdef REFERENCE
#import rusty::random::random_unit
#endif
#ifdef SUBMERGED
#import rusty::submerged::{submerged_surface, submerged_light}
#endif

// The opaque world's depth, as a water material binds it
// (`rusty::scene_reflection`).
@group(2) @binding(0) var scene_depth: texture_depth_2d;
#else
#import rusty::decals::decaled_across

// As `world.wgsl` binds it.
struct AmbientOcclusion {
    params: vec4<f32>,
};

@group(2) @binding(0) var ambient_occlusion_map: texture_2d<f32>;
@group(2) @binding(1) var ambient_occlusion_sampler: sampler;
@group(2) @binding(2) var<uniform> ambient_occlusion: AmbientOcclusion;
#endif

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    // In cells of the volume (`VolumeCorner`).
    @location(0) point: vec3<f32>,
    @location(1) @interpolate(flat) part: u32,
    @location(2) @interpolate(flat) eye: vec4<f32>,
    // The rows of cells to clip space that give a hit's depth.
    @location(3) @interpolate(flat) clip_z: vec4<f32>,
    @location(4) @interpolate(flat) clip_w: vec4<f32>,
#ifdef MOTION
    // Cells to where they stood in the previous frame, as homogeneous target
    // pixels (`rusty::motion::target_pixel_of`): its rows.
    @location(5) @interpolate(flat) previous_x: vec4<f32>,
    @location(6) @interpolate(flat) previous_y: vec4<f32>,
    @location(7) @interpolate(flat) previous_z: vec4<f32>,
    @location(8) @interpolate(flat) previous_w: vec4<f32>,
#endif
};

@vertex
fn vs_world(
    @location(0) corner: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @builtin(instance_index) instance: u32,
) -> VsOut {
    let part = instances[instance];
    let row = parts[part];
    let size = 1.0 / row.emission.w;
    let to_clip = frame.relative_view_proj * cells_from(row.model, size, frame.camera.xyz);
    let placed = volume_corner(volume_grid(row.palette), corner, normal, to_clip, true);
    let rows = transpose(to_clip);
    var out: VsOut;
    out.clip = placed.clip;
    out.point = placed.point;
    out.part = part;
    out.eye = placed.eye;
    out.clip_z = rows[2];
    out.clip_w = rows[3];
#ifdef MOTION
    let previous = transpose(drawn_motion.to_pixels * drawn_motion.previous_view_proj
        * cells_from(previous_model(part), size, drawn_motion.previous_camera.xyz));
    out.previous_x = previous[0];
    out.previous_y = previous[1];
    out.previous_z = previous[2];
    out.previous_w = previous[3];
#endif
    return out;
}

// How deep a place, in cells, is.
fn depth_of(in: VsOut, place: vec4<f32>) -> f32 {
    return dot(in.clip_z, place) / dot(in.clip_w, place);
}

#ifdef MOTION
fn previous_of(in: VsOut, place: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(dot(in.previous_x, place), dot(in.previous_y, place), dot(in.previous_z, place),
        dot(in.previous_w, place));
}
#endif

// The surface of a face a fragment's ray met.
struct Shown {
    unlit: bool,
    surface: Surface,
};

// `right` and `below` are points on the neighbouring pixels' rays, for how
// the surface runs on beside this one: taken from the box, which does not
// jump where the cells do.
fn shown_surface(in: VsOut, grid: VolumeGrid, hit: VolumeHit, right: vec3<f32>, below: vec3<f32>) -> Shown {
    let row = parts[in.part];
    let dx = volume_beside(hit, right, in.eye) - hit.point;
    let dy = volume_beside(hit, below, in.eye) - hit.point;
    let drawn = volume_surface(grid, hit, volume_normal(hit), dx, dy,
        vec3<f32>(row.normal_x.w, row.normal_y.w, row.normal_z.w));
    var surface = drawn.surface;
    let size = 1.0 / row.emission.w;
    let to_world = mat3x3<f32>(row.model[0].xyz * size, row.model[1].xyz * size, row.model[2].xyz * size);
    surface.world_position = to_world * hit.point + row.model[3].xyz;
    surface.normal = normalize(mat3x3<f32>(row.normal_x.xyz, row.normal_y.xyz, row.normal_z.xyz) * surface.normal);
    surface.tint *= vec4<f32>(row.color.rgb, 1.0);
    surface.base *= vec4<f32>(row.color.rgb, 1.0);
#ifdef RAY_SHADOWS
    ray_pixel = vec2<u32>(in.clip.xy);
#endif
    if !drawn.unlit {
        surface.occlusion *= volume_corner_light(grid, hit);
#ifndef BLENDED_CELLS
        let screen_occlusion = textureSampleLevel(ambient_occlusion_map, ambient_occlusion_sampler,
            in.clip.xy * ambient_occlusion.params.yz, 0.0).r;
        surface.occlusion *= mix(1.0, screen_occlusion, ambient_occlusion.params.x);
#endif
        surface = weathered(surface, !drawn.keeps_dry, false, 0.0);
#ifndef BLENDED_CELLS
        surface = decaled_across(surface, to_world * dx, to_world * dy, false, false);
#endif
    }
    return Shown(drawn.unlit, surface);
}

// The light a surface sends to the eye, finished.
fn shaded(shown: Shown) -> vec3<f32> {
    let surface = shown.surface;
    var light = surface.base.rgb;
    if !shown.unlit {
        // A cube's faces are flat, so nothing widens the roughness
        // (`rusty::lighting::filtered_roughness`).
        light = standard_radiance(surface.base.rgb, surface.normal, surface.world_position,
            surface.roughness, surface.metalness, surface.occlusion) + surface.emission;
    }
    return finish(vec4<f32>(light, 1.0), surface.world_position).rgb;
}

#ifdef REFERENCE
// As `world.wgsl` `ReferenceOut`.
struct ReferenceOut {
    @location(0) base: vec4<f32>,
    @location(1) emission: vec4<f32>,
    @location(2) normal: vec4<f32>,
    @builtin(frag_depth) depth: f32,
};

fn reference_surface(shown: Shown, depth: f32) -> ReferenceOut {
    let surface = shown.surface;
    if shown.unlit {
        return ReferenceOut(vec4<f32>(0.0, 0.0, 0.0, REFERENCE_SURFACE), vec4<f32>(surface.base.rgb, 0.0),
            vec4<f32>(surface.normal, REFERENCE_UNLIT), depth);
    }
    return ReferenceOut(vec4<f32>(surface.base.rgb, REFERENCE_SURFACE),
        vec4<f32>(surface.emission, surface.metalness), vec4<f32>(surface.normal, surface.roughness), depth);
}
#endif

#ifndef BLENDED_CELLS
struct VolumeOut {
    @location(0) color: vec4<f32>,
#ifdef MOTION
    @location(1) motion: vec4<f32>,
#endif
#ifdef GUIDES
    // As `world.wgsl` `OpaqueOut`.
    @location(2) diffuse_albedo: vec4<f32>,
    @location(3) specular_albedo: vec4<f32>,
    @location(4) normal_roughness: vec4<f32>,
#endif
    @builtin(frag_depth) depth: f32,
};

// What a fragment of the box shows.
struct Drawn {
    // Its ray met a cell before the far plane.
    found: bool,
    depth: f32,
    // Where, in cells.
    place: vec4<f32>,
    shown: Shown,
};

fn drawn_surface(in: VsOut) -> Drawn {
    let right = in.point + dpdx(in.point);
    let below = in.point + dpdy(in.point);
    var out: Drawn;
    let row = parts[in.part];
    let grid = volume_grid(row.palette);
    let direction = volume_direction(in.point, in.eye);
    let start = near_crossing(in.point, direction, near_plane(in.clip_z, in.clip_w, true));
#ifdef MASK
    let hit = volume_see(grid, PixelRays(in.point, right, below, in.eye),
        vec3<f32>(row.normal_x.w, row.normal_y.w, row.normal_z.w), start, true, SEES_SHOWN);
#else
    let hit = volume_trace(grid, in.point, direction, start, true);
#endif
    out.place = vec4<f32>(hit.point, 1.0);
    out.depth = depth_of(in, out.place);
    if !hit.found || out.depth < DEPTH_FAR {
        return out;
    }
    out.found = true;
    out.depth = min(out.depth, DEPTH_NEAR);
    out.shown = shown_surface(in, grid, hit, right, below);
    return out;
}

@fragment
#ifdef EARLY_DEPTH
@early_depth_test(less_equal)
#endif
fn fs_world_opaque(in: VsOut) -> VolumeOut {
    let drawn = drawn_surface(in);
    var out: VolumeOut;
    out.depth = drawn.depth;
    if !drawn.found {
        discard;
        return out;
    }
    out.color = vec4<f32>(shaded(drawn.shown), 1.0);
#ifdef MOTION
    out.motion = surface_motion_output(in.clip, previous_of(in, drawn.place));
#endif
#ifdef GUIDES
    let surface = drawn.shown.surface;
    out.normal_roughness = vec4<f32>(surface.normal, surface.roughness);
    if !drawn.shown.unlit {
        let f0 = mix(vec3<f32>(0.04), surface.base.rgb, surface.metalness);
        let n_dot_v = max(dot(surface.normal, normalize(frame.camera.xyz - surface.world_position)), 1e-4);
        out.diffuse_albedo = vec4<f32>(surface.base.rgb * (1.0 - surface.metalness), 1.0);
        out.specular_albedo = vec4<f32>(environment_brdf(f0, surface.roughness, n_dot_v), 1.0);
    }
#endif
    return out;
}

#ifdef REFERENCE
@fragment
#ifdef EARLY_DEPTH
@early_depth_test(less_equal)
#endif
fn fs_reference(in: VsOut) -> ReferenceOut {
    let drawn = drawn_surface(in);
    if !drawn.found {
        discard;
        var out: ReferenceOut;
        out.depth = drawn.depth;
        return out;
    }
    return reference_surface(drawn.shown, drawn.depth);
}
#endif
#else

struct BlendedOut {
    @location(0) color: vec4<f32>,
#ifdef MOTION
    // As `world.wgsl` `BlendedOut`.
    @location(1) motion: vec4<f32>,
#endif
#ifdef SUBMERGED
    @location(1) surface: vec4<f32>,
#endif
};

// The share of the light behind them that the faces drawn so far may leave
// before what is behind them no longer shows.
const NOTHING_THROUGH: f32 = 0.002;

@fragment
fn fs_world(in: VsOut) -> BlendedOut {
    let right = in.point + dpdx(in.point);
    let below = in.point + dpdy(in.point);
    let row = parts[in.part];
    let grid = volume_grid(row.palette);
    let origin = vec3<f32>(row.normal_x.w, row.normal_y.w, row.normal_z.w);
    let direction = volume_direction(in.point, in.eye);
    let behind = textureLoad(scene_depth, vec2<i32>(in.clip.xy), 0);
    let start = near_crossing(in.point, direction, near_plane(in.clip_z, in.clip_w, true));
    var sight = volume_sight(grid, in.point, direction, start, true);
    var out: BlendedOut;
    // Nearest first, each through those before it: what blending them the
    // other way about, one by one, comes to.
    var color = vec3<f32>(0.0);
    var through = 1.0;
    var nearest = vec4<f32>(0.0);
    loop {
        let hit = volume_next(grid, in.point, direction, &sight);
        let place = vec4<f32>(hit.point, 1.0);
        if !hit.found || depth_behind(depth_of(in, place), behind) {
            break;
        }
        let seen = face_seen(grid, hit, PixelRays(in.point, right, below, in.eye), origin, SEES_SHOWN);
        if seen == FACE_STOPS {
            break;
        }
        if seen != FACE_BLENDED {
            continue;
        }
        let shown = shown_surface(in, grid, hit, right, below);
        let alpha = saturate(shown.surface.base.a);
        nearest = select(nearest, place, through == 1.0);
        var face = shaded(shown);
#ifdef SUBMERGED
        face *= submerged_light(shown.surface.world_position - frame.camera.xyz);
#endif
        color += face * (through * alpha);
        through *= 1.0 - alpha;
        if through < NOTHING_THROUGH {
            break;
        }
    }
    let covers = 1.0 - through;
    if covers <= 0.0 {
        discard;
        return out;
    }
    out.color = vec4<f32>(color / covers, covers);
#ifdef MOTION
    // The nearest one's, by how much they all cover.
    out.motion = motion_output(in.clip, previous_of(in, nearest), covers);
#endif
#ifdef SUBMERGED
    out.surface = submerged_surface(min(depth_of(in, nearest), DEPTH_NEAR), covers);
#endif
    return out;
}

#ifdef REFERENCE
// One of the blended faces a sample, each by its share of what the eye sees
// of them, as `world.wgsl` `fs_reference_blended` chooses.
@fragment
#ifdef EARLY_DEPTH
@early_depth_test(less_equal)
#endif
fn fs_reference_blended(in: VsOut) -> ReferenceOut {
    let right = in.point + dpdx(in.point);
    let below = in.point + dpdy(in.point);
    let row = parts[in.part];
    let grid = volume_grid(row.palette);
    let origin = vec3<f32>(row.normal_x.w, row.normal_y.w, row.normal_z.w);
    let direction = volume_direction(in.point, in.eye);
    let start = near_crossing(in.point, direction, near_plane(in.clip_z, in.clip_w, true));
    var sight = volume_sight(grid, in.point, direction, start, true);
    loop {
        let hit = volume_next(grid, in.point, direction, &sight);
        let depth = depth_of(in, vec4<f32>(hit.point, 1.0));
        if !hit.found || depth < DEPTH_FAR {
            break;
        }
        let seen = face_seen(grid, hit, PixelRays(in.point, right, below, in.eye), origin, SEES_SHOWN);
        if seen == FACE_STOPS {
            break;
        }
        if seen != FACE_BLENDED {
            continue;
        }
        let shown = shown_surface(in, grid, hit, right, below);
        let counters = vec4<u32>(u32(in.clip.x) | (u32(in.clip.y) << 16u), in.part, bitcast<u32>(depth), frame.counts.w);
        if random_unit(counters).x < shown.surface.base.a {
            return reference_surface(shown, min(depth, DEPTH_NEAR));
        }
    }
    discard;
    return ReferenceOut();
}
#endif
#endif
