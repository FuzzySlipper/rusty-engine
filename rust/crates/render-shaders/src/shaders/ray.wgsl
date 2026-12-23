enable wgpu_ray_query;
enable wgpu_binding_array;
#define_import_path rusty::ray

// The sun's shadow traced as a ray against the ray scene (render-wgpu
// `ray_scene.rs`, `ray_shadows.rs`), in place of its cascades
// (RAY_SHADOWS). One ray toward the sun, offset along the normal; masked
// materials pass a candidate loop that reads the hit triangle's uvs from
// the scene's pooled geometry and its base texture's alpha, against its
// cutoff, as the shadow pass's `fs_shadow` does. A voxel volume is a box in
// the scene, and the ray that comes to it walks its cells
// (`rusty::volume`). Under a temporal stage the ray leans within the sun's
// disc by a blue noise that changes each frame, so the stage gathers a soft
// penumbra; otherwise it aims at the sun's centre.
//
// The mask pass (`ray_mask.wgsl`) traces one ray per pixel from the view's
// opaque depth; the world pass reads it (`ray_sun_shadow`) where its
// fragment is that surface, hidden behind it or beside it; only a blended
// part, which the mask does not hold, traces its own ray (RAY_TRACE).

#import rusty::surface::voxel_uv
#ifdef RAY_TRACE
#import rusty::terrain_ray::{terrain_alpha, terrain_block_hit, terrain_uv}
#import rusty::volume::{volume_grid, volume_trace, VolumeHit}
#import rusty::volume_material::{volume_see, PixelRays, SEES_OPAQUE, SEES_CASTERS, SEES_SOLID}
#endif

// A part a ray may hit, by part id (the instance's custom data). Only a
// masked part's row is read, or under ray-traced global illumination
// (`ray_gi.wgsl`) every part's, and a voxel volume's.
struct RayPart {
    // x: the first of its range's indices in `ray_indices`; y: its mesh's
    // first vertex in `ray_vertices`; z: its base texture's slot
    // (`NO_TEXTURE`: none); w: `PART_MASKED` when its material is masked,
    // and `PART_VOXEL` when a voxel surface, which tiles by `tile` and
    // `sample_rect`, `PART_PAGE` when a heightfield tile's page, which has
    // no place in the pools, and `PART_WHOLE` when its vertices' alpha is not
    // coverage.
    slots: vec4<u32>,
    // The base uv transform's rows (`rusty::surface::transform_uv`), then
    // the alpha cutoff (u.w) and the part's colour alpha (v.w), which
    // scales the vertices' and the texture's.
    uv_u: vec4<f32>,
    uv_v: vec4<f32>,
    tile: vec4<f32>,
    sample_rect: vec4<f32>,
    // Read by global illumination. rgb: its albedo factor, its material's
    // mean colour where no slot holds its texture; w: its roughness.
    surface: vec4<f32>,
    // rgb: the radiance it leaves with; w: its metalness.
    emission: vec4<f32>,
    // x: its triangles when it is a light source, else 0; y: 1 for a part
    // drawn in scatter copies, which has no one previous place.
    source: vec4<u32>,
    // A volume's `slots` are its grid (`rusty::volume` `volume_grid`), and
    // its `tile` its texture space's first cell and, in w, its cells' size.
    // It fills nothing else in.
};

struct RayParams {
    // x: the tangent of the cone the rays lean within (0: aimed at the
    // sun's centre); y: the frame's noise index; z: the normal offset at
    // the camera, metres; w: how much it grows a metre away.
    shape: vec4<f32>,
};

@group(4) @binding(0) var ray_scene: acceleration_structure;
@group(4) @binding(1) var<storage, read> ray_parts: array<RayPart>;
@group(4) @binding(2) var<storage, read> ray_vertices: array<f32>;
@group(4) @binding(3) var<storage, read> ray_indices: array<u32>;
@group(4) @binding(4) var ray_textures: binding_array<texture_2d<f32>, 256>;
// Each texture's own sampler, as its material binds it.
@group(4) @binding(5) var ray_samplers: binding_array<sampler, 256>;
@group(4) @binding(6) var<storage, read> ray_params: RayParams;
// Per pixel, the distance from the camera to the opaque surface the mask
// pass traced from, negative where the sun is hidden from it.
@group(4) @binding(7) var ray_mask: texture_2d<f32>;
// A 64×64 tile of two-channel blue noise, 8 bits a channel.
@group(4) @binding(8) var<storage, read> ray_blue_noise: array<u32>;

// The fragment's pixel, which the world pass's fragment stage sets.
var<private> ray_pixel: vec2<u32>;

// The instance mask bits of what casts shadows and what is opaque
// (`ray_scene::MASK_SHADOW`, `MASK_GI`), and what a path stops at
// (`MASK_PATH`).
const RAY_MASK_SHADOW: u32 = 1u;
const RAY_MASK_OPAQUE: u32 = 2u;
const RAY_MASK_PATH: u32 = 4u;
const RAY_MASK_SOLID: u32 = 8u;
const NO_TEXTURE: u32 = 0xffffffffu;
const PART_MASKED: u32 = 1u;
const PART_VOXEL: u32 = 2u;
const PART_PAGE: u32 = 4u;
const PART_WHOLE: u32 = 8u;
// The table offset a voxel volume's instance carries, which nothing else
// does (`ray_scene::VOLUME_OFFSET`): its box is a volume's, not a page's.
const RAY_VOLUME: u32 = 1u;
// Floats in a pooled vertex, and where its uv and its colour's alpha are
// (`pipelines.rs`).
const VERTEX_FLOATS: u32 = 12u;
const UV_FLOAT: u32 = 6u;
const ALPHA_FLOAT: u32 = 11u;
const RAY_FAR: f32 = 10000.0;
const BLUE_NOISE_SIZE: u32 = 64u;

// Where `part`'s base texture is read at the mesh's `uv`.
fn ray_voxel_uv(part: RayPart, uv: vec2<f32>) -> vec2<f32> {
    let tiled = select(uv, voxel_uv(uv, part.tile, part.sample_rect), (part.slots.w & PART_VOXEL) != 0u);
    let point = vec3<f32>(tiled, 1.0);
    return vec2<f32>(dot(part.uv_u.xyz, point), dot(part.uv_v.xyz, point));
}

#ifdef RAY_TRACE

// Whether a candidate hit on a masked triangle is opaque where it was hit.
fn ray_hit_opaque(candidate: RayIntersection) -> bool {
    let part = ray_parts[candidate.instance_custom_data];
    if (part.slots.w & PART_MASKED) == 0u {
        return true;
    }
    let first = part.slots.x + candidate.primitive_index * 3u;
    let b = candidate.barycentrics;
    let weights = vec3<f32>(1.0 - b.x - b.y, b.x, b.y);
    var uv = vec2<f32>(0.0);
    var alpha = 0.0;
    for (var corner = 0u; corner < 3u; corner++) {
        let at = (part.slots.y + ray_indices[first + corner]) * VERTEX_FLOATS;
        uv += weights[corner] * vec2<f32>(ray_vertices[at + UV_FLOAT], ray_vertices[at + UV_FLOAT + 1u]);
        alpha += weights[corner] * ray_vertices[at + ALPHA_FLOAT];
    }
    return ray_covered(part, uv, alpha);
}

// Whether a masked part covers its base texture's `uv`, where its vertices'
// alpha is `alpha`.
fn ray_covered(part: RayPart, uv: vec2<f32>, alpha: f32) -> bool {
    var coverage = part.uv_v.w * select(alpha, 1.0, (part.slots.w & PART_WHOLE) != 0u);
    if part.slots.z != NO_TEXTURE {
        let at = ray_voxel_uv(part, uv);
        coverage *= textureSampleLevel(ray_textures[part.slots.z], ray_samplers[part.slots.z], at, 0.0).a;
    }
    return coverage >= part.uv_u.w;
}

// The most cut-outs of one block of a page a ray passes: it crosses at most
// eight of its cells, each of two triangles.
const PAGE_CUTS: u32 = 16u;

// How far along the ray a candidate box's piece of a heightfield page is met,
// within `far`; negative for not at all. A cut-out lets the ray on to the
// block's next triangle.
fn ray_page_hit(candidate: RayIntersection, origin: vec3<f32>, direction: vec3<f32>, far: f32) -> f32 {
    let id = candidate.instance_custom_data;
    let block = candidate.primitive_index;
    let start = candidate.world_to_object * vec4<f32>(origin, 1.0);
    let along = candidate.world_to_object * vec4<f32>(direction, 0.0);
    let masked = (ray_parts[id].slots.w & PART_MASKED) != 0u;
    var near = 0.0;
    for (var passed = 0u; passed < PAGE_CUTS; passed++) {
        let time = terrain_block_hit(id, block, start, along, near, far);
        if time < 0.0 || !masked {
            return time;
        }
        let local = start + along * time;
        let uv = terrain_uv(id, local);
        let alpha = terrain_alpha(id, block, local);
        if ray_covered(ray_parts[id], uv, alpha) {
            return time;
        }
        near = time * 1.000001 + 1e-6;
    }
    return -1.0;
}

// The first solid cell a ray that `sees` has bits of, from `origin` along
// `direction`, meets in the volume whose box is `candidate`. The scene holds
// the box around the solid cells as the unit cube, so distances along the ray
// are the world's. A ray that starts in a solid cell stops there, unless it
// is one that is seen through.
fn ray_volume(candidate: RayIntersection, sees: u32, origin: vec3<f32>, direction: vec3<f32>) -> VolumeHit {
    let part = ray_parts[candidate.instance_custom_data];
    let grid = volume_grid(part.slots);
    let low = vec3<f32>(grid.low);
    let size = vec3<f32>(grid.high) - low;
    let at = candidate.world_to_object * vec4<f32>(origin, 1.0);
    let along = candidate.world_to_object * vec4<f32>(direction, 0.0);
    let point = low + at * size;
    if grid.see_through {
        let stops = select(select(SEES_OPAQUE, SEES_CASTERS, sees == RAY_MASK_SHADOW), SEES_SOLID,
            sees == RAY_MASK_SOLID);
        let rays = PixelRays(point, point, point, vec4<f32>(-along * size, 0.0));
        return volume_see(grid, rays, part.tile.xyz, 0.0, false, stops);
    }
    return volume_trace(grid, point, along * size, 0.0, false);
}

// What a ray met. A `RayIntersection` does not cross modules, so the passes
// in others read this.
struct RayHit {
    hit: bool,
    t: f32,
    part: u32,
    // Its triangle and the place on it, or a page's block.
    primitive: u32,
    barycentrics: vec2<f32>,
    object_to_world: mat4x3<f32>,
    world_to_object: mat4x3<f32>,
    // It is this hit of a voxel volume, which has no triangle.
    in_volume: bool,
    volume: VolumeHit,
};

// The nearest thing within `reach` of `origin` along `direction` that `sees`
// has a bit of (or, by `flags`, the first found): triangles, masked ones
// where they are opaque, heightfield pages where their blocks draw, and
// volumes where they have a cell.
fn ray_trace(flags: u32, sees: u32, origin: vec3<f32>, direction: vec3<f32>, reach: f32) -> RayHit {
    var query: ray_query;
    rayQueryInitialize(&query, ray_scene, RayDesc(flags, sees, 0.0, reach, origin, direction));
    var volume: VolumeHit;
    // The nearest box's piece so far; the query keeps the nearest triangle.
    var far = reach;
    while rayQueryProceed(&query) {
        let candidate = rayQueryGetCandidateIntersection(&query);
        if candidate.kind != RAY_QUERY_INTERSECTION_AABB {
            if ray_hit_opaque(candidate) {
                rayQueryConfirmIntersection(&query);
            }
        } else if candidate.sbt_record_offset == RAY_VOLUME {
            let met = ray_volume(candidate, sees, origin, direction);
            // Named first: naga loses an argument worked out in the call.
            let time = met.time;
            if met.found && time < far {
                volume = met;
                far = time;
                rayQueryGenerateIntersection(&query, time);
            }
        } else {
            let time = ray_page_hit(candidate, origin, direction, far);
            if time >= 0.0 {
                far = time;
                rayQueryGenerateIntersection(&query, time);
            }
        }
    }
    let hit = rayQueryGetCommittedIntersection(&query);
    return RayHit(
        hit.kind != RAY_QUERY_INTERSECTION_NONE,
        hit.t,
        hit.instance_custom_data,
        hit.primitive_index,
        hit.barycentrics,
        hit.object_to_world,
        hit.world_to_object,
        hit.kind == RAY_QUERY_INTERSECTION_GENERATED && hit.sbt_record_offset == RAY_VOLUME,
        volume,
    );
}

// Two numbers in [0, 1) at `pixel`: its blue noise, turned each frame by a
// low-discrepancy step (the R2 sequence, 16 bits) so a temporal stage
// gathers every value while each frame stays blue.
fn ray_noise(pixel: vec2<u32>) -> vec2<f32> {
    let at = pixel % vec2<u32>(BLUE_NOISE_SIZE);
    let texel = ray_blue_noise[at.y * BLUE_NOISE_SIZE + at.x];
    let frame = u32(ray_params.shape.y);
    let turn = vec2<u32>((frame * 49471u) & 0xffffu, (frame * 37345u) & 0xffffu);
    return fract(vec2<f32>(f32(texel & 0xffu), f32((texel >> 8u) & 0xffu)) / 256.0 + vec2<f32>(turn) / 65536.0);
}

// How far apart two depths may be and mean one place: the pre-pass rounds
// each vertex's own.
const DEPTH_SLACK: f32 = 4.8e-7;

// A ray's start off a surface `away` metres from the camera.
fn ray_lift(away: f32) -> f32 {
    return ray_params.shape.z + ray_params.shape.w * away;
}

// The same off a surface read from the depth buffer, which places it less
// exactly the farther it is: `place` from the camera, where the depth `d` is
// and `inverse` turns clip space into places from the camera.
fn ray_lift_at_depth(place: vec3<f32>, normal: vec3<f32>, d: f32, inverse: mat4x4<f32>) -> f32 {
    let nearness = inverse[2].w * d + inverse[3].w;
    return ray_lift(length(place)) + abs(dot(normal, place) * inverse[2].w / nearness) * DEPTH_SLACK;
}

// How much of the sun reaches `position` (normal `normal`, at `pixel`) along
// `toward`, by a ray that starts `lift` metres off it.
fn ray_sun_visibility(pixel: vec2<u32>, position: vec3<f32>, normal: vec3<f32>, toward: vec3<f32>, lift: f32) -> f32 {
    var direction = toward;
    let spread = ray_params.shape.x;
    if spread > 0.0 {
        // A point of the sun's disc, uniform over it.
        let side = normalize(select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 0.0, 1.0), abs(toward.x) > 0.9));
        let across = normalize(cross(toward, side));
        let up = cross(across, toward);
        let noise = ray_noise(pixel);
        let radius = spread * sqrt(noise.x);
        let angle = 6.2831853 * noise.y;
        direction = normalize(toward + (across * cos(angle) + up * sin(angle)) * radius);
    }
    let origin = position + normal * lift;
    let blocked = ray_trace(RAY_FLAG_TERMINATE_ON_FIRST_HIT, RAY_MASK_SHADOW, origin, direction, RAY_FAR);
    return select(1.0, 0.0, blocked.hit);
}

// How far along `direction` from `origin` the nearest opaque surface lies,
// `reach` when none is nearer.
fn ray_distance(origin: vec3<f32>, direction: vec3<f32>, reach: f32) -> f32 {
    let nearest = ray_trace(RAY_FLAG_NONE, RAY_MASK_OPAQUE, origin, direction, reach);
    return select(reach, nearest.t, nearest.hit);
}

// The nearest surface a path stops at along `direction`, within `reach`.
fn ray_closest(origin: vec3<f32>, direction: vec3<f32>, reach: f32) -> RayHit {
    return ray_trace(RAY_FLAG_NONE, RAY_MASK_PATH, origin, direction, reach);
}

// Whether nothing that casts shadows stands along `direction` within
// `reach`.
fn ray_clear(origin: vec3<f32>, direction: vec3<f32>, reach: f32) -> bool {
    return !ray_trace(RAY_FLAG_TERMINATE_ON_FIRST_HIT, RAY_MASK_SHADOW, origin, direction, reach).hit;
}

// Whether nothing a path stops at stands along `direction` within `reach`:
// what `ray_closest` would meet, found at its first hit.
fn ray_open(origin: vec3<f32>, direction: vec3<f32>, reach: f32) -> bool {
    return !ray_trace(RAY_FLAG_TERMINATE_ON_FIRST_HIT, RAY_MASK_PATH, origin, direction, reach).hit;
}

// Whether no solid part, nothing with a cut-out, stands along `direction`.
// Forced opaque: a part with a product caster stage is solid here, though its
// triangles reach a ray as candidates.
fn ray_past_leaves(origin: vec3<f32>, direction: vec3<f32>) -> bool {
    let flags = RAY_FLAG_TERMINATE_ON_FIRST_HIT | RAY_FLAG_FORCE_OPAQUE;
    return !ray_trace(flags, RAY_MASK_SOLID, origin, direction, RAY_FAR).hit;
}

#endif

// How far a fragment may be from the mask's surface and still be it:
// at the camera, and growing with distance (`ray_mask.wgsl` reads its
// depth at the pixel's centre, a fragment may lie elsewhere in the pixel).
const MASK_MATCH: f32 = 0.05;
const MASK_MATCH_PER_METRE: f32 = 0.02;

// How much of the sun reaches the world pass's fragment at `position`. A
// blended part is not in the mask, and shallow water lies within a match of
// the bed under it, so it always traces its own ray (RAY_TRACE). An opaque
// fragment takes the mask's ray where it is the mask's surface or behind it
// (drawn over later, or at an edge the mask's surface covers); in front of
// it, a neighbouring pixel's where one holds its surface (the mask reads a
// pixel's centre, a cut leaf's edge covers samples beside it), or else its
// own pixel's.
fn ray_sun_shadow(position: vec3<f32>, normal: vec3<f32>, toward: vec3<f32>, away: f32) -> f32 {
#ifdef RAY_TRACE
    return ray_sun_visibility(ray_pixel, position, normal, toward, ray_lift(away));
#else
    let tolerance = MASK_MATCH + MASK_MATCH_PER_METRE * away;
    let stored = textureLoad(ray_mask, ray_pixel, 0).x;
    if away > abs(stored) - tolerance {
        return select(1.0, 0.0, stored < 0.0);
    }
    for (var at = 0u; at < 9u; at++) {
        let beside = vec2<i32>(ray_pixel) + vec2<i32>(i32(at % 3u) - 1, i32(at / 3u) - 1);
        let near = textureLoad(ray_mask, beside, 0).x;
        if abs(abs(near) - away) < tolerance {
            return select(1.0, 0.0, near < 0.0);
        }
    }
    return select(1.0, 0.0, stored < 0.0);
#endif
}
