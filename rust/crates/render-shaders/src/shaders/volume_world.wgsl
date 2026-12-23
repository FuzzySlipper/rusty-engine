// The world pass of a voxel volume (VOLUME, render-wgpu `volumes.rs`): the
// box around its solid cells, whose every fragment walks the grid
// (`rusty::volume`) and is lit as a mesh of the cells would be
// (`world.wgsl`).
//
// Where some of its cells can be seen through (MASK) the ray goes on past
// holes and blended faces to what draws opaque. The blended faces are a
// second part of the volume, over the opaque world (BLENDED_CELLS): each
// fragment draws all of them its ray meets in front of it.
//
// Of such a volume, and of any into a multisampled target, a view first keeps
// the face each pixel's own ray meets (`fs_faces`), and both parts read them
// (VOLUME_FACES): no ray is followed twice, nor where nothing is blended. A
// multisampled pixel whose neighbours see what it does is lit as it is kept,
// and one where they do not follows a ray through each of its samples.
//
// The faces that reflect the scene draw after the others, over a copy of what
// is drawn by then (SCREEN_REFLECTION, `rusty::scene_reflection`), as a mesh
// that does; the others leave them out (REFLECTS_APART).

#import rusty::types::Surface
#ifdef REFERENCE
#import rusty::types::{REFERENCE_SURFACE, REFERENCE_UNLIT}
#endif
#import rusty::view::{frame, parts, instances}
#ifdef MOTION
#import rusty::motion::{motion as drawn_motion, previous_model, surface_motion_output, motion_output}
#endif
#import rusty::depth::{DEPTH_FAR, DEPTH_NEAR, depth_behind, depth_nearer, near_plane}
#import rusty::volume::{NEVER, volume_grid, cells_from, volume_corner, volume_direction, volume_trace, volume_sight, volume_next, near_crossing, volume_beside, volume_normal, volume_corner_light, PixelRays, VolumeGrid, VolumeHit}
#ifdef VOLUME_FACES
#import rusty::volume::{box_across, point_across, rays_across, sample_place, Across}
#ifdef BLENDED_CELLS
#import rusty::volume::{DEPTH_HAIR, DEPTH_HAIR_SHARE, kept_hit, is_kept_of, kept_through, kept_clear}
#else
#import rusty::volume::{kept_face, kept_hit, kept_time, kept_reflects, CELLS_BEFORE, is_kept_of, is_one_surface}
#endif
#endif
#import rusty::volume_material::volume_surface
#ifdef FACES_REFLECT
#import rusty::volume_material::face_reflects
#endif
#ifdef SCREEN_REFLECTION
#import rusty::view::projected
#import rusty::scene_reflection::{reflection_viewport, reflection_pixel, viewport_of}
#endif
#ifdef MASK
#import rusty::volume_material::{volume_see, face_seen, SEES_SHOWN, FACE_STOPS, FACE_BLENDED}
#ifdef FOLIAGE
#import rusty::view::turned_dither
#import rusty::volume_material::{foliage_ray, is_leaf}
#endif
#endif
#import rusty::lighting::{weathered, standard_radiance}
#ifdef FOLIAGE
#import rusty::lighting::transmission
#endif
#ifdef GUIDES
#import rusty::lighting::environment_brdf
#endif
#import rusty::finish::finish
#ifdef RAY_SHADOWS
#import rusty::ray::ray_pixel
#else ifdef RAY_DIRECT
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
#ifdef VOLUME_FACES
// The view's kept faces, by target pixel (`rusty::volume` `kept_face`).
@group(2) @binding(6) var volume_faces: texture_2d<u32>;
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

// The rays that follow are sample `index` of a pixel's `samples`, or its own:
// which of them its leaves stop.
fn follow_ray(in: VsOut, index: u32, samples: u32) {
#ifdef MASK
#ifdef FOLIAGE
    foliage_ray = vec3<f32>(turned_dither(in.clip.xy), f32(index), f32(samples));
#endif
#endif
}

// The surface of a face a fragment's ray met.
struct Shown {
    unlit: bool,
    // The roughness up to which it reflects the scene.
    reflects: f32,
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
#else ifdef RAY_DIRECT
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
    return Shown(drawn.unlit, drawn.reflects, surface);
}

// The light a surface sends to the eye, finished.
fn shaded(shown: Shown) -> vec3<f32> {
    let surface = shown.surface;
    var light = surface.base.rgb;
    if !shown.unlit {
#ifdef FOLIAGE
        transmission = surface.transmission;
#endif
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

#ifdef VOLUME_FACES
fn kept_at(pixel: vec2<i32>) -> vec2<u32> {
    return textureLoad(volume_faces, pixel, 0).xy;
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
#ifdef VOLUME_FACES
    @builtin(sample_mask) covers: u32,
#endif
};

#ifdef GUIDES
fn guided(drawn: VolumeOut, shown: Shown) -> VolumeOut {
    var out = drawn;
    let surface = shown.surface;
    out.normal_roughness = vec4<f32>(surface.normal, surface.roughness);
    if !shown.unlit {
        let f0 = mix(vec3<f32>(0.04), surface.base.rgb, surface.metalness);
        let n_dot_v = max(dot(surface.normal, normalize(frame.camera.xyz - surface.world_position)), 1e-4);
        out.diffuse_albedo = vec4<f32>(surface.base.rgb * (1.0 - surface.metalness), 1.0);
        out.specular_albedo = vec4<f32>(environment_brdf(f0, surface.roughness, n_dot_v), 1.0);
    }
    return out;
}
#endif

// The first opaque face that `rays`, a pixel's or a sample's, meet from the
// time `start` on.
fn first_face(in: VsOut, grid: VolumeGrid, rays: PixelRays, start: f32) -> VolumeHit {
    let direction = volume_direction(rays.point, rays.eye);
    let near = max(near_crossing(rays.point, direction, near_plane(in.clip_z, in.clip_w, true)), start);
#ifdef MASK
    let row = parts[in.part];
    return volume_see(grid, rays, vec3<f32>(row.normal_x.w, row.normal_y.w, row.normal_z.w), near, true, SEES_SHOWN);
#else
    return volume_trace(grid, rays.point, direction, near, true);
#endif
}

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
    follow_ray(in, 0u, 1u);
    let rays = PixelRays(in.point, in.point + dpdx(in.point), in.point + dpdy(in.point), in.eye);
    let grid = volume_grid(parts[in.part].palette);
    let hit = first_face(in, grid, rays, -NEVER);
    var out: Drawn;
    out.place = vec4<f32>(hit.point, 1.0);
    out.depth = depth_of(in, out.place);
    if !hit.found || out.depth < DEPTH_FAR {
        return out;
    }
    out.found = true;
    out.depth = min(out.depth, DEPTH_NEAR);
    out.shown = shown_surface(in, grid, hit, rays.right, rays.below);
    return out;
}

#ifdef VOLUME_FACES
struct FaceOut {
    @location(0) face: vec2<u32>,
    @builtin(frag_depth) depth: f32,
};

// Keeps the face the pixel's own ray meets, and whether it went through a
// blended one.
@fragment
#ifdef EARLY_DEPTH
@early_depth_test(less_equal)
#endif
fn fs_faces(in: VsOut) -> FaceOut {
    follow_ray(in, 0u, 1u);
    let rays = PixelRays(in.point, in.point + dpdx(in.point), in.point + dpdy(in.point), in.eye);
    var hit = first_face(in, volume_grid(parts[in.part].palette), rays, -NEVER);
    var depth = depth_of(in, vec4<f32>(hit.point, 1.0));
    if !hit.found || depth < DEPTH_FAR {
        // Behind every opaque face there is.
        depth = DEPTH_FAR;
        hit.found = false;
    }
    if !hit.found && !hit.through {
        discard;
    }
    return FaceOut(kept_face(in.part, hit, draws_apart(in, hit)), min(depth, DEPTH_NEAR));
}

// Whether the face that was hit, if one was, draws after the others.
fn draws_apart(in: VsOut, hit: VolumeHit) -> bool {
#ifdef FACES_REFLECT
    return hit.found && face_reflects(volume_grid(parts[in.part].palette), hit.entry, volume_normal(hit));
#else
    return false;
#endif
}

// Whether a kept face is one of those this draw is of.
fn draws(in: VsOut, face: vec2<u32>) -> bool {
#ifdef SCREEN_REFLECTION
    return is_kept_of(face, in.part) && kept_reflects(face);
#else
    return is_kept_of(face, in.part) && !kept_reflects(face);
#endif
}

// When the ray `at` so many pixels from the pixel's middle meets the face kept
// there, if that is of this volume.
fn kept_start(in: VsOut, box: Across, face: vec2<u32>, at: vec2<f32>) -> f32 {
    let point = point_across(box, at);
    return select(NEVER, kept_time(face, point, volume_direction(point, in.eye)), is_kept_of(face, in.part));
}

@fragment
#ifdef EARLY_DEPTH
@early_depth_test(less_equal)
#endif
fn fs_world_opaque(in: VsOut) -> VolumeOut {
    let box = box_across(in.point, in.clip_w);
    let pixel = vec2<i32>(in.clip.xy);
    let own = kept_at(pixel);
    let is_own = draws(in, own);
    // What a pixel of one sample sees is known.
    let samples = frame.counts.z;
    var right = own;
    var left = own;
    var below = own;
    var above = own;
    if samples > 1u {
        right = kept_at(pixel + vec2<i32>(1, 0));
        left = kept_at(pixel - vec2<i32>(1, 0));
        below = kept_at(pixel + vec2<i32>(0, 1));
        above = kept_at(pixel - vec2<i32>(0, 1));
    }
    var out: VolumeOut;
#ifdef SCREEN_REFLECTION
    // Any point of the ray is where the fragment is on the screen.
    let model = parts[in.part].model;
    let clip = projected((model * vec4<f32>(in.point / parts[in.part].emission.w, 1.0)).xyz);
    reflection_viewport = viewport_of(clip.xy / clip.w, in.clip.xy);
#endif
    if !is_own && !draws(in, right) && !draws(in, left) && !draws(in, below) && !draws(in, above) {
        discard;
        return out;
    }
    let grid = volume_grid(parts[in.part].palette);

    // The faces the samples see, and which samples see one.
    var words = vec4<u32>(own.x);
    var cells = vec4<u32>(own.y);
    out.covers = (1u << samples) - 1u;
    var whole = is_one_surface(own, right) && is_one_surface(own, left) && is_one_surface(own, below)
        && is_one_surface(own, above);
#ifdef MASK
#ifdef FOLIAGE
    // A leaf may stop some of the samples alone.
    whole = whole && !(samples > 1u && is_own && is_leaf(grid, kept_hit(grid, own, in.point, volume_direction(in.point, in.eye))));
#endif
#endif
    if !whole {
        out.covers = 0u;
        // What a sample sees is hardly in front of all that is seen beside
        // it: its ray starts there.
        var start = min(kept_start(in, box, own, vec2<f32>(0.0)), kept_start(in, box, right, vec2<f32>(1.0, 0.0)));
        start = min(start, kept_start(in, box, left, vec2<f32>(-1.0, 0.0)));
        start = min(start, kept_start(in, box, below, vec2<f32>(0.0, 1.0)));
        start = min(start, kept_start(in, box, above, vec2<f32>(0.0, -1.0)));
        start -= CELLS_BEFORE / length(volume_direction(in.point, in.eye));
        for (var index = 0u; index < samples; index++) {
            follow_ray(in, index, samples);
            let hit = first_face(in, grid, rays_across(box, sample_place(index, samples), in.eye), start);
            if hit.found && depth_of(in, vec4<f32>(hit.point, 1.0)) >= DEPTH_FAR {
                let face = kept_face(in.part, hit, draws_apart(in, hit));
                words[index] = face.x;
                cells[index] = face.y;
                out.covers |= u32(draws(in, face)) << index;
            }
        }
    }
    if out.covers == 0u {
        discard;
        return out;
    }

    // The pixel's depth is where its own ray ends, or the nearest of its
    // samples' if that misses.
    var place = vec4<f32>(0.0);
    out.depth = DEPTH_FAR;
    if is_own {
        place = vec4<f32>(kept_hit(grid, own, in.point, volume_direction(in.point, in.eye)).point, 1.0);
        out.depth = depth_of(in, place);
    }
    // Each surface is lit once, for all the samples that see it.
    var color = vec3<f32>(0.0);
    var remain = out.covers;
    loop {
        if remain == 0u {
            break;
        }
        let first = countTrailingZeros(remain);
        let face = vec2<u32>(words[first], cells[first]);
        var seen = 0u;
        for (var index = first; index < samples; index++) {
            seen |= u32(is_one_surface(face, vec2<u32>(words[index], cells[index]))) << index;
        }
        seen &= remain;
        remain &= ~seen;
        let at = select(sample_place(first, samples), vec2<f32>(0.0), is_own && is_one_surface(face, own));
        let rays = rays_across(box, at, in.eye);
        let hit = kept_hit(grid, face, rays.point, volume_direction(rays.point, rays.eye));
        if !is_own && depth_behind(out.depth, depth_of(in, vec4<f32>(hit.point, 1.0))) {
            place = vec4<f32>(hit.point, 1.0);
            out.depth = depth_of(in, place);
        }
        let shown = shown_surface(in, grid, hit, rays.right, rays.below);
#ifdef SCREEN_REFLECTION
        reflection_pixel = vec3<f32>(in.clip.xy, shown.reflects);
#endif
        color += shaded(shown) * f32(countOneBits(seen));
#ifdef GUIDES
        out = guided(out, shown);
#endif
    }
    out.depth = clamp(out.depth, 0.0, 1.0);
    out.color = vec4<f32>(color / f32(countOneBits(out.covers)), 1.0);
#ifdef MOTION
    out.motion = surface_motion_output(in.clip, previous_of(in, place));
#endif
    return out;
}
#else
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
    out = guided(out, drawn.shown);
#endif
    return out;
}
#endif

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

#ifdef VOLUME_FACES
// The share of the light behind them that the faces drawn so far may leave
// before what is behind them no longer shows.
const NOTHING_THROUGH: f32 = 0.002;

// The blended faces a ray meets: their light, each one's by what of it
// reaches the eye, and how much they cover together.
struct Blended {
    light: vec3<f32>,
    covers: f32,
    // Where the nearest is, in cells.
    nearest: vec4<f32>,
};

// Those `rays` meet in front of `behind`.
fn blended_faces(in: VsOut, rays: PixelRays, behind: f32) -> Blended {
    let row = parts[in.part];
    let grid = volume_grid(row.palette);
    let origin = vec3<f32>(row.normal_x.w, row.normal_y.w, row.normal_z.w);
    let direction = volume_direction(rays.point, rays.eye);
    let start = near_crossing(rays.point, direction, near_plane(in.clip_z, in.clip_w, true));
    var sight = volume_sight(grid, rays.point, direction, start, true);
    var out: Blended;
    // Nearest first, each through those before it: what blending them the
    // other way about, one by one, comes to.
    var through = 1.0;
    loop {
        let hit = volume_next(grid, rays.point, direction, &sight);
        let place = vec4<f32>(hit.point, 1.0);
        if !hit.found || depth_behind(depth_of(in, place), behind) {
            break;
        }
        let seen = face_seen(grid, hit, rays, origin, SEES_SHOWN);
        if seen == FACE_STOPS {
            break;
        }
        if seen != FACE_BLENDED {
            continue;
        }
        let shown = shown_surface(in, grid, hit, rays.right, rays.below);
        let alpha = saturate(shown.surface.base.a);
        out.nearest = select(out.nearest, place, through == 1.0);
        var light = shaded(shown);
#ifdef SUBMERGED
        light *= submerged_light(shown.surface.world_position - frame.camera.xyz);
#endif
        out.light += light * (through * alpha);
        through *= 1.0 - alpha;
        if through < NOTHING_THROUGH {
            break;
        }
    }
    out.covers = 1.0 - through;
    return out;
}

@fragment
fn fs_world(in: VsOut) -> BlendedOut {
    let box = box_across(in.point, in.clip_w);
    let pixel = vec2<i32>(in.clip.xy);
    let own = kept_at(pixel);
    // The part that kept what the volume's rays met.
    let kept_by = u32(parts[in.part].instance.x);
    var out: BlendedOut;
    // The edge of what is blended: every sample has a ray.
    var samples = 1u;
    if frame.counts.z > 1u {
        let right = kept_at(pixel + vec2<i32>(1, 0));
        let left = kept_at(pixel - vec2<i32>(1, 0));
        let below = kept_at(pixel + vec2<i32>(0, 1));
        let above = kept_at(pixel - vec2<i32>(0, 1));
        let starts = kept_through(right, kept_by) || kept_through(left, kept_by)
            || kept_through(below, kept_by) || kept_through(above, kept_by);
        let ends = kept_clear(right, kept_by) || kept_clear(left, kept_by)
            || kept_clear(below, kept_by) || kept_clear(above, kept_by);
        if (starts && kept_clear(own, kept_by)) || (ends && kept_through(own, kept_by)) {
            samples = frame.counts.z;
        }
    }
    if samples == 1u && kept_clear(own, kept_by) {
        discard;
        return out;
    }
    var behind = textureLoad(scene_depth, pixel, 0);
    if samples > 1u && is_kept_of(own, kept_by) {
        // The volume's own cells end each sample's ray where they do; the
        // pixel's one depth may be of a cell the others see past.
        let hit = kept_hit(volume_grid(parts[in.part].palette), own, in.point, volume_direction(in.point, in.eye));
        let ends = depth_of(in, vec4<f32>(hit.point, 1.0));
        let hair = select(DEPTH_HAIR, ends * DEPTH_HAIR_SHARE, in.eye.w > 0.0);
        behind = select(behind, DEPTH_FAR, !depth_behind(ends + hair, behind));
    }
    var light = vec3<f32>(0.0);
    var covers = 0.0;
    var nearest = vec4<f32>(0.0);
    for (var index = 0u; index < samples; index++) {
        let at = select(sample_place(index, samples), vec2<f32>(0.0), samples == 1u);
        follow_ray(in, index, samples);
        let faces = blended_faces(in, rays_across(box, at, in.eye), behind);
        nearest = select(nearest, faces.nearest, covers == 0.0);
        light += faces.light;
        covers += faces.covers;
    }
    if covers <= 0.0 {
        discard;
        return out;
    }
    out.color = vec4<f32>(light / covers, covers / f32(samples));
#ifdef MOTION
    // The nearest one's, by how much they all cover.
    out.motion = motion_output(in.clip, previous_of(in, nearest), out.color.a);
#endif
#ifdef SUBMERGED
    out.surface = submerged_surface(min(depth_of(in, nearest), DEPTH_NEAR), out.color.a);
#endif
    return out;
}
#endif

#ifdef REFERENCE
// One of the blended faces a sample, each by its share of what the eye sees
// of them, as `world.wgsl` `fs_reference_blended` chooses.
@fragment
#ifdef EARLY_DEPTH
@early_depth_test(less_equal)
#endif
fn fs_reference_blended(in: VsOut) -> ReferenceOut {
    follow_ray(in, 0u, 1u);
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
