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
// A view first keeps the face each pixel's own ray meets (`fs_faces`), and both
// parts read them: no ray is followed twice, nor where nothing is blended. A
// multisampled pixel lights what its own ray met, for the samples that see it
// too; whatever else they see draws after the boxes, a surface at a time
// (`fs_edges`, `volume_edges.wgsl`). Only the offline reference keeps none and
// follows its own (REFERENCE).
//
// The faces that reflect the scene draw after the others, over a copy of what
// is drawn by then (SCREEN_REFLECTION, `rusty::scene_reflection`), as a mesh
// that does; the others leave them out (REFLECTS_APART). So do they those that
// a product's shader shades (PRODUCT_CELLS), which `volume_product.wgsl` draws.

#import rusty::types::Surface
#ifdef REFERENCE
#import rusty::types::{REFERENCE_SURFACE, REFERENCE_UNLIT}
#endif
#import rusty::view::{frame, parts, instances}
#ifdef MOTION
#import rusty::motion::{surface_motion_output, motion_output}
#endif
#import rusty::depth::{DEPTH_FAR, DEPTH_NEAR, depth_behind, near_plane}
#import rusty::volume::{NEVER, volume_grid, volume_direction, volume_sight, volume_next, near_crossing, volume_beside, volume_normal, volume_corner_light, PixelRays, VolumeGrid, VolumeHit}
#import rusty::volume_view::{VolumeFragment, volume_vertex, depth_of, previous_of, cells_origin, follow_ray, first_face}
#ifndef REFERENCE
#import rusty::volume::{box_across, rays_across, kept_face, kept_hit, kept_edge_hit, cell_met}
#import rusty::volume_view::{edge_vertex, hit_drawer, kept_at, samples_kept, samples_beside, samples_midst, blended_rays, blended_place, is_scene, DRAWER_OWN, DRAWER_REFLECTS}
#endif
#import rusty::volume_material::volume_surface
#ifdef SCREEN_REFLECTION
#import rusty::view::projected
#import rusty::scene_reflection::{scene_depth, reflection_viewport, reflection_pixel, reflection_face, viewport_of}
#ifdef BLENDED_CELLS
#import rusty::lighting::mirrored
#endif
#else ifdef GLASS_REFRACTION
#import rusty::view::projected
#import rusty::scene_reflection::{scene_depth, viewport_of}
#endif
#ifdef GLASS_REFRACTION
#import rusty::scene_reflection::glass_behind
#endif
#ifdef SEEN_THROUGH
#import rusty::volume_material::{face_seen, SEES_SHOWN, FACE_STOPS, FACE_BLENDED}
#endif
#import rusty::lighting::{weathered, standard_radiance}
#ifdef CELLS_LEAVES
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
#else
#import rusty::fog_reach::fogged
#ifdef FOG_APART
#import rusty::distance_fog::{apart_of, hidden_at}
#endif
#endif

#ifndef SCENE_COLOR
// The opaque world's depth, as a water material binds it
// (`rusty::scene_reflection`).
@group(2) @binding(0) var scene_depth: texture_depth_2d;
#endif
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

@vertex
fn vs_world(
    @location(0) corner: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @builtin(instance_index) instance: u32,
) -> VolumeFragment {
    return volume_vertex(corner, normal, instance);
}

// The surface of a face a fragment's ray met.
struct Shown {
    unlit: bool,
    // The roughness up to which it reflects the scene.
    reflects: f32,
    // Thin glass refraction strength (0 to 1).
    refraction: f32,
    surface: Surface,
};

// `right` and `below` are points on the neighbouring pixels' rays, for how
// the surface runs on beside this one: taken from the box, which does not
// jump where the cells do.
fn shown_surface(in: VolumeFragment, grid: VolumeGrid, hit: VolumeHit, right: vec3<f32>, below: vec3<f32>) -> Shown {
    let row = parts[in.part];
    let dx = volume_beside(hit, right, in.eye) - hit.point;
    let dy = volume_beside(hit, below, in.eye) - hit.point;
    let drawn = volume_surface(grid, hit, volume_normal(hit), dx, dy,
        cells_origin(in.part));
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
    return Shown(drawn.unlit, drawn.reflects, drawn.refraction, surface);
}

// The light a surface sends to the eye, finished.
fn shaded(shown: Shown) -> vec3<f32> {
    let surface = shown.surface;
    var light = surface.base.rgb;
    if !shown.unlit {
#ifdef CELLS_LEAVES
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
#ifndef REFERENCE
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

#ifndef REFERENCE
struct FaceOut {
    @location(0) face: vec4<u32>,
    @builtin(frag_depth) depth: f32,
};

// The cull's word of each part (`cull.wgsl` `shown`), or one of none.
@group(2) @binding(10) var<storage, read> shown: array<u32>;
const DRAWN: u32 = 2u;

// The box of a volume whose faces this pass keeps: of the volumes that the
// occluder depth drew they are kept by then (render-wgpu `volume_faces.rs`).
@vertex
fn vs_faces(
    @location(0) corner: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @builtin(instance_index) instance: u32,
) -> VolumeFragment {
    let part = instances[instance];
    if part < arrayLength(&shown) && (shown[part] & DRAWN) != 0u {
        var none: VolumeFragment;
        none.clip = vec4<f32>(0.0, 0.0, 0.0, 1.0);
        return none;
    }
    return volume_vertex(corner, normal, instance);
}

// Keeps the face the pixel's own ray meets, and whether it went through a
// blended one.
@fragment
#ifdef EARLY_DEPTH
@early_depth_test(less_equal)
#endif
fn fs_faces(in: VolumeFragment) -> FaceOut {
    follow_ray(in, 0u, 1u);
    let rays = PixelRays(in.point, in.point + dpdx(in.point), in.point + dpdy(in.point), in.eye);
    let grid = volume_grid(parts[in.part].palette);
    var hit = first_face(in, grid, rays, -NEVER);
    var depth = depth_of(in, vec4<f32>(hit.point, 1.0));
    if !hit.found || depth < DEPTH_FAR {
        // Behind every opaque face there is.
        depth = DEPTH_FAR;
        hit.found = false;
    }
    if !hit.found && !hit.through {
        discard;
    }
    let apart = hit.found && hit_drawer(grid, hit) != DRAWER_OWN;
    return FaceOut(vec4<u32>(kept_face(in.part, hit, apart), 0u), min(depth, DEPTH_NEAR));
}

// Which of the volume's faces this draws.
#ifdef SCREEN_REFLECTION
const DRAWER: u32 = DRAWER_REFLECTS;
#else
const DRAWER: u32 = DRAWER_OWN;
#endif

// The surface that `rays`, `at` so many pixels from the pixel's middle, hit,
// for the samples `covers` of it.
fn lit(in: VolumeFragment, grid: VolumeGrid, hit: VolumeHit, rays: PixelRays, covers: u32, at: vec2<f32>) -> VolumeOut {
    let shown = shown_surface(in, grid, hit, rays.right, rays.below);
#ifdef SCREEN_REFLECTION
    // Any point of the ray is where the fragment is on the screen.
    let model = parts[in.part].model;
    let clip = projected((model * vec4<f32>(in.point / parts[in.part].emission.w, 1.0)).xyz);
    reflection_viewport = viewport_of(clip.xy / clip.w, in.clip.xy);
    reflection_pixel = vec3<f32>(in.clip.xy, shown.reflects);
    reflection_face = normalize((model * vec4<f32>(volume_normal(hit), 0.0)).xyz);
#endif
    let place = vec4<f32>(hit.point, 1.0);
    var out: VolumeOut;
    out.covers = covers;
    out.depth = clamp(depth_of(in, place), 0.0, 1.0);
    out.color = vec4<f32>(shaded(shown), 1.0);
#ifdef GUIDES
    out = guided(out, shown);
#endif
#ifdef MOTION
    out.motion = surface_motion_output(in.clip + vec4<f32>(at, 0.0, 0.0), previous_of(in, place));
#endif
    return out;
}

@fragment
#ifdef EARLY_DEPTH
@early_depth_test(less_equal)
#endif
fn fs_world_opaque(in: VolumeFragment) -> VolumeOut {
    let grid = volume_grid(parts[in.part].palette);
    let face = kept_at(vec2<i32>(in.clip.xy));
    let covers = samples_kept(in, grid, face, DRAWER);
    if covers == 0u {
        discard;
        return VolumeOut();
    }
    let rays = rays_across(box_across(in.point, in.clip_w), vec2<f32>(0.0), in.eye);
    // Match `fs_depth`'s hit point; `box_across` round-trips through `w` and can shift depth by 1 ULP.
    let hit = kept_hit(face, in.point, volume_direction(in.point, in.eye));
    return lit(in, grid, hit, rays, covers, vec2<f32>(0.0));
}

// The surfaces that samples see beside their pixel's own (`edge_vertex`).
@vertex
fn vs_edges(@location(0) surface: vec4<u32>, @builtin(vertex_index) vertex: u32) -> VolumeFragment {
    return edge_vertex(surface, vertex >> 2u, vertex & 3u);
}

@fragment
#ifdef EARLY_DEPTH
@early_depth_test(less_equal)
#endif
fn fs_edges(in: VolumeFragment, @builtin(sample_mask) reached: u32) -> VolumeOut {
    let covers = samples_beside(in);
    if (covers & reached) == 0u {
        discard;
        return VolumeOut();
    }
    let at = samples_midst(covers);
    let grid = volume_grid(parts[in.part].palette);
    let rays = rays_across(box_across(in.point, in.clip_w), at, in.eye);
    let hit = cell_met(grid, kept_edge_hit(grid, in.edge.yz, rays.point, volume_direction(rays.point, rays.eye)));
    return lit(in, grid, hit, rays, covers, at);
}
#else
@fragment
#ifdef EARLY_DEPTH
@early_depth_test(less_equal)
#endif
fn fs_reference(in: VolumeFragment) -> ReferenceOut {
    follow_ray(in, 0u, 1u);
    let rays = PixelRays(in.point, in.point + dpdx(in.point), in.point + dpdy(in.point), in.eye);
    let grid = volume_grid(parts[in.part].palette);
    let hit = first_face(in, grid, rays, -NEVER);
    let depth = depth_of(in, vec4<f32>(hit.point, 1.0));
    if !hit.found || depth < DEPTH_FAR {
        discard;
        var out: ReferenceOut;
        out.depth = depth;
        return out;
    }
    return reference_surface(shown_surface(in, grid, hit, rays.right, rays.below), min(depth, DEPTH_NEAR));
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
#ifdef FOG_APART
    // For the finish (`rusty::distance_fog` `Apart`).
    @location(2) fog_light: vec4<f32>,
    @location(3) fog_hidden: vec4<f32>,
    @location(4) fog_covers: vec4<f32>,
#endif
#ifndef ONE_SAMPLE
    @builtin(sample_mask) covers: u32,
#endif
};

#ifndef REFERENCE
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
#ifdef FOG_APART
    // What the distance fog hides of that light and of that cover, each face's
    // at its own distance (`rusty::distance_fog` `Apart`).
    hidden: vec4<f32>,
#endif
    // Whether what is at `behind` is the cell that stops the ray (`is_scene`).
    ends_there: bool,
};

#ifdef GLASS_REFRACTION
#ifndef SCREEN_REFLECTION
var<private> glass_viewport: vec4<f32>;
#endif
#endif

// Those `rays` meet in front of `behind`.
fn blended_faces(in: VolumeFragment, rays: PixelRays, behind: f32) -> Blended {
    let grid = volume_grid(parts[in.part].palette);
    let direction = volume_direction(rays.point, rays.eye);
    let start = near_crossing(rays.point, direction, near_plane(in.clip_z, in.clip_w));
    var sight = volume_sight(grid, rays.point, direction, start, true);
    var out: Blended;
    // Nearest first, each through those before it: what blending them the
    // other way about, one by one, comes to.
    var through = 1.0;
#ifdef GLASS_REFRACTION
    var refract_strength = 0.0;
    var refract_pos = vec3<f32>(0.0);
    var refract_face = vec3<f32>(0.0, 1.0, 0.0);
    var refract_normal = vec3<f32>(0.0, 1.0, 0.0);
    var refract_depth = 0.0;
#endif
    loop {
        let hit = volume_next(grid, rays.point, direction, &sight);
        let place = vec4<f32>(hit.point, 1.0);
        let is_behind = depth_behind(depth_of(in, place), behind);
#ifdef ONE_SAMPLE
        if !hit.found || is_behind {
            break;
        }
        let seen = face_seen(grid, hit, rays, cells_origin(in.part), SEES_SHOWN);
        if seen == FACE_STOPS {
            break;
        }
#else
        if !hit.found {
            break;
        }
        let seen = face_seen(grid, hit, rays, cells_origin(in.part), SEES_SHOWN);
        if is_behind || seen == FACE_STOPS {
            out.ends_there = seen == FACE_STOPS && is_scene(in, hit, rays, behind);
            break;
        }
#endif
        if seen != FACE_BLENDED || hit_drawer(grid, hit) != DRAWER_OWN {
            continue;
        }
        let shown = shown_surface(in, grid, hit, rays.right, rays.below);
        let alpha = saturate(shown.surface.base.a);
        out.nearest = select(out.nearest, place, through == 1.0);
#ifdef SCREEN_REFLECTION
        let row = parts[in.part];
        let local_face = select(volume_normal(hit), -volume_normal(hit), hit.back);
        let world_face = normalize(mat3x3<f32>(row.normal_x.xyz, row.normal_y.xyz, row.normal_z.xyz) * local_face);
        reflection_pixel = vec3<f32>(in.clip.xy, shown.reflects);
        reflection_face = world_face;
        mirrored = vec4<f32>(0.0);
#else ifdef GLASS_REFRACTION
        let row = parts[in.part];
        let local_face = select(volume_normal(hit), -volume_normal(hit), hit.back);
        let world_face = normalize(mat3x3<f32>(row.normal_x.xyz, row.normal_y.xyz, row.normal_z.xyz) * local_face);
#endif
#ifdef GLASS_REFRACTION
        if refract_strength == 0.0 && shown.refraction > 0.0 {
            refract_strength = shown.refraction;
            refract_pos = shown.surface.world_position;
            refract_face = world_face;
            refract_normal = shown.surface.normal;
            refract_depth = depth_of(in, place);
        }
#endif
        var light = shaded(shown);
        var cover = alpha;
#ifdef SCREEN_REFLECTION
        if shown.reflects > 0.0 && !shown.unlit {
            let share = mirrored.a;
            cover = 1.0 - (1.0 - alpha) * (1.0 - share);
            let combined = (light - mirrored.rgb) * alpha + mirrored.rgb;
            light = combined / max(cover, 1e-4);
        }
#endif
#ifdef SUBMERGED
        light *= submerged_light(shown.surface.world_position - frame.camera.xyz);
#else
        light = fogged(vec4<f32>(light, 1.0), vec3<f32>(in.clip.xy, depth_of(in, place))).rgb;
#endif
        out.light += light * (through * cover);
#ifdef FOG_APART
        out.hidden += vec4<f32>(light, 1.0)
            * (through * cover * hidden_at(vec3<f32>(in.clip.xy, depth_of(in, place))));
#endif
        through *= 1.0 - cover;
        if through < NOTHING_THROUGH {
            break;
        }
    }
#ifdef GLASS_REFRACTION
    if refract_strength > 0.0 && through > NOTHING_THROUGH {
#ifdef SCREEN_REFLECTION
        let vp = reflection_viewport;
#else
        let vp = glass_viewport;
#endif
        let behind_scene = glass_behind(
            refract_pos,
            refract_face,
            refract_normal,
            refract_strength,
            vp,
            in.clip.xy,
            refract_depth,
        );
        if behind_scene.a > 0.0 {
            let straight_behind = behind_scene.rgb / max(behind_scene.a, 1e-4);
#ifdef SUBMERGED
            let behind_light = straight_behind * submerged_light(refract_pos - frame.camera.xyz);
#else
            let behind_light = fogged(vec4<f32>(straight_behind, 1.0), vec3<f32>(in.clip.xy, refract_depth)).rgb;
#endif
            let share = through * behind_scene.a;
            out.light += behind_light * share;
#ifdef FOG_APART
            out.hidden += vec4<f32>(behind_light, 1.0)
                * (share * hidden_at(vec3<f32>(in.clip.xy, refract_depth)));
#endif
            through *= 1.0 - behind_scene.a;
        }
    }
#endif
    out.covers = 1.0 - through;
    return out;
}

@fragment
fn fs_world(in: VolumeFragment) -> BlendedOut {
    let box = box_across(in.point, in.clip_w);
#ifdef SCREEN_REFLECTION
    // Uniform control flow for `viewport_of`'s screen derivatives.
    let reflection_model = parts[in.part].model;
    let reflection_clip = projected((reflection_model * vec4<f32>(in.point / parts[in.part].emission.w, 1.0)).xyz);
    reflection_viewport = viewport_of(reflection_clip.xy / reflection_clip.w, in.clip.xy);
#else ifdef GLASS_REFRACTION
    let glass_model = parts[in.part].model;
    let glass_clip = projected((glass_model * vec4<f32>(in.point / parts[in.part].emission.w, 1.0)).xyz);
    glass_viewport = viewport_of(glass_clip.xy / glass_clip.w, in.clip.xy);
#endif
    var out: BlendedOut;
    let samples = blended_rays(in);
    if samples == 0u {
        discard;
        return out;
    }
    var behind = textureLoad(scene_depth, vec2<i32>(in.clip.xy), 0);
    var light = vec3<f32>(0.0);
    var covers = 0.0;
    var covered = 0u;
    var nearest = vec4<f32>(0.0);
#ifdef FOG_APART
    var hidden = vec4<f32>(0.0);
#endif
    for (var index = 0u; index < samples; index++) {
        follow_ray(in, index, samples);
        let faces = blended_faces(in, rays_across(box, blended_place(index, samples), in.eye), behind);
        behind = select(behind, DEPTH_FAR, index == 0u && faces.ends_there);
        nearest = select(nearest, faces.nearest, covers == 0.0);
        light += faces.light;
        covers += faces.covers;
#ifdef FOG_APART
        hidden += faces.hidden;
#endif
        covered |= u32(faces.covers > 0.0) << index;
    }
    if covers <= 0.0 {
        discard;
        return out;
    }
    out.color = vec4<f32>(light / covers, covers / f32(countOneBits(covered)));
#ifndef ONE_SAMPLE
    out.covers = select(covered, 15u, samples == 1u);
#endif
#ifdef MOTION
    // The nearest one's, by how much they all cover.
    out.motion = motion_output(in.clip, previous_of(in, nearest), out.color.a);
#endif
#ifdef SUBMERGED
    out.surface = submerged_surface(min(depth_of(in, nearest), DEPTH_NEAR), out.color.a);
#endif
#ifdef FOG_APART
    let of_each = f32(countOneBits(covered));
    let fogged_apart = apart_of(vec4<f32>(light / of_each, out.color.a), hidden / of_each);
    out.fog_light = fogged_apart.light;
    out.fog_hidden = fogged_apart.hidden;
    out.fog_covers = fogged_apart.covers;
#endif
    return out;
}
#else
// One of the blended faces a sample, each by its share of what the eye sees
// of them, as `world.wgsl` `fs_reference_blended` chooses.
@fragment
#ifdef EARLY_DEPTH
@early_depth_test(less_equal)
#endif
fn fs_reference_blended(in: VolumeFragment) -> ReferenceOut {
    follow_ray(in, 0u, 1u);
    let right = in.point + dpdx(in.point);
    let below = in.point + dpdy(in.point);
    let grid = volume_grid(parts[in.part].palette);
    let direction = volume_direction(in.point, in.eye);
    let start = near_crossing(in.point, direction, near_plane(in.clip_z, in.clip_w));
    var sight = volume_sight(grid, in.point, direction, start, true);
    loop {
        let hit = volume_next(grid, in.point, direction, &sight);
        let depth = depth_of(in, vec4<f32>(hit.point, 1.0));
        if !hit.found || depth < DEPTH_FAR {
            break;
        }
        let seen = face_seen(grid, hit, PixelRays(in.point, right, below, in.eye), cells_origin(in.part), SEES_SHOWN);
        if seen == FACE_STOPS {
            break;
        }
        if seen != FACE_BLENDED {
            continue;
        }
        let shown = shown_surface(in, grid, hit, right, below);
        let counters = vec4<u32>(u32(in.clip.x) | (u32(in.clip.y) << 16u), in.part, bitcast<u32>(depth), frame.counts.w);
        let chance = random_unit(counters).x;
        let alpha = shown.surface.base.a;
        if chance < alpha {
            return reference_surface(shown, min(depth, DEPTH_NEAR));
        }
        if shown.reflects > 0.0 && !shown.unlit {
            let cosine = clamp(dot(shown.surface.normal, normalize(frame.camera.xyz - shown.surface.world_position)), 0.0, 1.0);
            let head_on = mix(vec3<f32>(0.04), shown.surface.base.rgb, shown.surface.metalness);
            let share = head_on + (1.0 - head_on) * pow(1.0 - cosine, 5.0);
            let most = max(max(share.r, share.g), share.b);
            if chance - alpha < (1.0 - alpha) * most {
                var out = reference_surface(shown, min(depth, DEPTH_NEAR));
                out.base = vec4<f32>(share / most, REFERENCE_SURFACE);
                out.emission = vec4<f32>(0.0, 0.0, 0.0, 1.0);
                return out;
            }
        }
    }
    discard;
    return ReferenceOut();
}
#endif
#endif
