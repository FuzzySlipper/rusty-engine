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
// part, which the mask does not hold, traces its own ray (OWN_SUN_RAY).

#import rusty::surface::voxel_uv
#ifdef RAY_DIRECT
#import rusty::view::frame
#endif
#ifdef RAY_TRACE
#import rusty::types::wind_lean_at
#import rusty::cubes_ray::ray_cube_hit
#import rusty::ray_sea::ray_sea_distance
#import rusty::terrain_ray::{terrain_alpha, terrain_block_hit, terrain_uv}
#import rusty::volume::{volume_grid, volume_trace, volume_sight, volume_next, volume_normal, volume_row, PixelRays, VolumeHit, NO_AXIS, NO_SLOT}
#import rusty::volume_material::{volume_see, volume_material, material_row, material_glass, face_of, face_material, face_maps, face_base, SEES_OPAQUE, SEES_CASTERS, SEES_SOLID, SEES_TOWARD, MATERIAL_TINTED_SHADOW, MATERIAL_TWO_SIDED}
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
    // no place in the pools, `PART_WHOLE` when its vertices' alpha is not
    // coverage, `PART_CUBES` when a mesh of cubes, which has no place in the
    // pools either: x is the first of its faces (`rusty::cubes_ray`), and
    // `PART_BARE` alone when the pools had no room for it: a ray knows of it
    // only what this row says.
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
    // x, y: how likely light sampling aims at a point of it, 0 where it does
    // not (`rusty::ray_hit` `aimed_at`); z: 1 for a part drawn in scatter
    // copies, which has no one previous place.
    source: vec4<f32>,
    // Of a part that bows in the wind (`RAY_MASK_BOWED`): its bend, its bow
    // and its top, of its mesh's metres.
    sway: vec4<f32>,
    // A volume's `slots` are its grid (`rusty::volume` `volume_grid`), and
    // its `tile` its texture space's first cell and, in w, its cells' size.
    // It fills nothing else in.
};

struct RayParams {
    // x: the tangent of the cone the rays lean within (0: aimed at the
    // sun's centre); y: the frame's noise index; z: the normal offset at
    // the camera, metres; w: how much it grows a metre away.
    shape: vec4<f32>,
    // The wind (`Frame.wind`).
    wind: vec4<f32>,
    // x: the presentation time; y: how far from where it is drawn the scene
    // may have a surface that bows, metres (0: none does); z: > 0 when any
    // instance in the TLAS casts a tinted sun shadow (`RAY_MASK_TINTED_SHADOW`).
    sway: vec4<f32>,
};

@group(4) @binding(0) var ray_scene: acceleration_structure;
@group(4) @binding(1) var<storage, read> ray_parts: array<RayPart>;
@group(4) @binding(2) var<storage, read> ray_vertices: array<f32>;
@group(4) @binding(3) var<storage, read> ray_indices: array<u32>;
// Where a scene's meshes take more than one buffer holds, the next ones: a
// place past the end of one is that much into the next. `ray_vertex_vec3` and
// the like step through them.
@group(4) @binding(24) var<storage, read> ray_vertices_1: array<f32>;
@group(4) @binding(25) var<storage, read> ray_vertices_2: array<f32>;
@group(4) @binding(26) var<storage, read> ray_indices_1: array<u32>;
@group(4) @binding(4) var ray_textures: binding_array<texture_2d<f32>, 256>;
// Each texture's own sampler, as its material binds it.
@group(4) @binding(5) var ray_samplers: binding_array<sampler, 256>;
@group(4) @binding(6) var<storage, read> ray_params: RayParams;
// Per pixel, coloured sun transmittance (rgb) and the distance from the
// camera to the opaque surface the mask pass traced from (a).
@group(4) @binding(7) var ray_mask: texture_2d<f32>;
// A 64×64 tile of two-channel blue noise, 8 bits a channel.
@group(4) @binding(8) var<storage, read> ray_blue_noise: array<u32>;
#ifdef RAY_DIRECT
// Per pixel, the direct light traced to its opaque surface (`DirectLights`);
// after the voxel volumes' store.
@group(4) @binding(19) var ray_direct: texture_2d<u32>;
// And the light of a part that glows (`glow_words`); one texel of none where
// no part does, or global illumination brings it.
@group(4) @binding(20) var ray_glow: texture_2d<u32>;
// Per-slot tinted sun transmittance for all 5 selected direct lights
// (`direct_tint_words`); one texel while no tinted-shadow caster exists.
@group(4) @binding(34) var ray_direct_tint: texture_2d<u32>;
#endif

// The fragment's pixel, which the world pass's fragment stage sets.
var<private> ray_pixel: vec2<u32>;

// The instance mask bits of what casts shadows and what is opaque
// (`ray_scene::MASK_SHADOW`, `MASK_GI`), and what a path stops at
// (`MASK_PATH`).
const RAY_MASK_SHADOW: u32 = 1u;
const RAY_MASK_OPAQUE: u32 = 2u;
const RAY_MASK_PATH: u32 = 4u;
const RAY_MASK_SOLID: u32 = 8u;
// And of what bows in the wind (`MASK_BOWED`), and what casts a coloured sun
// shadow through tinted blended glass (`MASK_TINTED_SHADOW`).
const RAY_MASK_BOWED: u32 = 16u;
const RAY_MASK_TINTED_SHADOW: u32 = 32u;
const NO_TEXTURE: u32 = 0xffffffffu;
const PART_MASKED: u32 = 1u;
const PART_VOXEL: u32 = 2u;
const PART_PAGE: u32 = 4u;
const PART_WHOLE: u32 = 8u;
const PART_CUBES: u32 = 16u;
const PART_BARE: u32 = 32u;
const PART_DOUBLE_SIDED: u32 = 64u;
const PART_TINTED_SHADOW: u32 = 128u;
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

// Three floats of the pooled `vertex`, from its `float`th on. No vertex lies
// across two buffers.
fn ray_vertex_vec3(vertex: u32, float: u32) -> vec3<f32> {
    var at = vertex * VERTEX_FLOATS + float;
    var size = arrayLength(&ray_vertices);
    if at < size {
        return vec3<f32>(ray_vertices[at], ray_vertices[at + 1u], ray_vertices[at + 2u]);
    }
    at -= size;
    size = arrayLength(&ray_vertices_1);
    if at < size {
        return vec3<f32>(ray_vertices_1[at], ray_vertices_1[at + 1u], ray_vertices_1[at + 2u]);
    }
    at -= size;
    return vec3<f32>(ray_vertices_2[at], ray_vertices_2[at + 1u], ray_vertices_2[at + 2u]);
}

// The pooled `vertex`'s uv, and its colour's alpha.
fn ray_vertex_uv_alpha(vertex: u32) -> vec3<f32> {
    var at = vertex * VERTEX_FLOATS;
    var size = arrayLength(&ray_vertices);
    if at < size {
        return vec3<f32>(ray_vertices[at + UV_FLOAT], ray_vertices[at + UV_FLOAT + 1u], ray_vertices[at + ALPHA_FLOAT]);
    }
    at -= size;
    size = arrayLength(&ray_vertices_1);
    if at < size {
        return vec3<f32>(ray_vertices_1[at + UV_FLOAT], ray_vertices_1[at + UV_FLOAT + 1u], ray_vertices_1[at + ALPHA_FLOAT]);
    }
    at -= size;
    return vec3<f32>(ray_vertices_2[at + UV_FLOAT], ray_vertices_2[at + UV_FLOAT + 1u], ray_vertices_2[at + ALPHA_FLOAT]);
}

// The pooled vertices of a part's `triangle`; no triangle's indices lie
// across two buffers.
fn ray_corners(part: RayPart, triangle: u32) -> vec3<u32> {
    var at = part.slots.x + triangle * 3u;
    let size = arrayLength(&ray_indices);
    if at < size {
        return part.slots.y + vec3<u32>(ray_indices[at], ray_indices[at + 1u], ray_indices[at + 2u]);
    }
    at -= size;
    return part.slots.y + vec3<u32>(ray_indices_1[at], ray_indices_1[at + 1u], ray_indices_1[at + 2u]);
}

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
    if (part.slots.w & PART_CUBES) != 0u {
        let met = ray_cube_hit(candidate.instance_custom_data, part.slots.x, candidate.primitive_index, candidate.barycentrics);
        return ray_covered(part, met.tile, met.light);
    }
    let corners = ray_corners(part, candidate.primitive_index);
    let b = candidate.barycentrics;
    let weights = vec3<f32>(1.0 - b.x - b.y, b.x, b.y);
    var met = vec3<f32>(0.0);
    for (var corner = 0u; corner < 3u; corner++) {
        met += weights[corner] * ray_vertex_uv_alpha(corners[corner]);
    }
    return ray_covered(part, met.xy, met.z);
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
    // Where only shadows and occlusion are traced, solid ground has no row, and
    // its place may lie past the last one's.
    let masked = id < arrayLength(&ray_parts) && (ray_parts[id].slots.w & PART_MASKED) != 0u;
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
// is one that is seen through. One that stops at faces `toward` it alone
// leaves the cells it starts in.
fn ray_volume(
    candidate: RayIntersection,
    sees: u32,
    toward: bool,
    origin: vec3<f32>,
    direction: vec3<f32>,
) -> VolumeHit {
    let part = ray_parts[candidate.instance_custom_data];
    let grid = volume_grid(part.slots);
    let low = vec3<f32>(grid.low);
    let size = vec3<f32>(grid.high) - low;
    let at = candidate.world_to_object * vec4<f32>(origin, 1.0);
    let along = candidate.world_to_object * vec4<f32>(direction, 0.0);
    let point = low + at * size;
    if grid.see_through {
        let casters = select(SEES_CASTERS, SEES_TOWARD, toward);
        let stops = select(select(SEES_OPAQUE, casters, sees == RAY_MASK_SHADOW), SEES_SOLID,
            sees == RAY_MASK_SOLID);
        let rays = PixelRays(point, point, point, vec4<f32>(-along * size, 0.0));
        return volume_see(grid, rays, part.tile.xyz, 0.0, toward, stops);
    }
    return volume_trace(grid, point, along * size, 0.0, toward);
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
    // It is the sea, which is no part. The rest is of the part the ray would
    // have met without it, this far on; negative for none.
    in_sea: bool,
    under: f32,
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
            let met = ray_volume(candidate, sees, false, origin, direction);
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
        false,
        -1.0,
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

// A ray's start off a surface `away` metres from the camera.
fn ray_lift(away: f32) -> f32 {
    return ray_params.shape.z + ray_params.shape.w * away;
}

// Transmittance of a candidate hit on a tinted-shadow glass triangle.
fn ray_mesh_tint(candidate: RayIntersection) -> vec3<f32> {
    let part = ray_parts[candidate.instance_custom_data];
    if (part.slots.w & PART_TINTED_SHADOW) == 0u {
        return vec3<f32>(1.0);
    }
    // Ray runs toward the sun: for a single-sided mesh, count faces pointing
    // toward the sun (`!candidate.front_face`) so a closed glass box tints
    // once (matching shadow-map back-face culling), while a double-sided thin
    // pane counts whichever face meets the ray.
    if candidate.front_face && (part.slots.w & PART_DOUBLE_SIDED) == 0u {
        return vec3<f32>(1.0);
    }
    var tint = part.surface.rgb;
    if part.slots.z != NO_TEXTURE && (part.slots.w & PART_BARE) == 0u {
        var uv = vec2<f32>(0.0);
        if (part.slots.w & PART_CUBES) != 0u {
            let met = ray_cube_hit(candidate.instance_custom_data, part.slots.x, candidate.primitive_index, candidate.barycentrics);
            uv = met.tile;
        } else {
            let corners = ray_corners(part, candidate.primitive_index);
            let b = candidate.barycentrics;
            let weights = vec3<f32>(1.0 - b.x - b.y, b.x, b.y);
            for (var corner = 0u; corner < 3u; corner++) {
                uv += weights[corner] * ray_vertex_uv_alpha(corners[corner]).xy;
            }
        }
        let at = ray_voxel_uv(part, uv);
        let tex = textureSampleLevel(ray_textures[part.slots.z], ray_samplers[part.slots.z], at, 0.0);
        tint = mix(vec3<f32>(1.0), tint * tex.rgb, tex.a);
    }
    return tint;
}

// Product of transmittances of all tinted-shadow glass faces a sun ray meets
// inside a voxel volume's box.
fn ray_volume_tint(
    candidate: RayIntersection,
    origin: vec3<f32>,
    direction: vec3<f32>,
    reach: f32,
) -> vec3<f32> {
    let part = ray_parts[candidate.instance_custom_data];
    let grid = volume_grid(part.slots);
    if !grid.see_through {
        return vec3<f32>(1.0);
    }
    let low = vec3<f32>(grid.low);
    let size = vec3<f32>(grid.high) - low;
    let at = candidate.world_to_object * vec4<f32>(origin, 1.0);
    let along = candidate.world_to_object * vec4<f32>(direction, 0.0);
    let point = low + at * size;
    let step = along * size;
    var sight = volume_sight(grid, point, step, 0.0, true);
    var transmittance = vec3<f32>(1.0);
    loop {
        let hit = volume_next(grid, point, step, &sight);
        if !hit.found || hit.axis == NO_AXIS || hit.time >= reach {
            break;
        }
        let palette = volume_row(grid.palette + hit.entry);
        let normal = volume_normal(hit);
        let index = face_material(palette, face_of(normal));
        let flags = volume_row(material_row(index)).w;
        if (flags & MATERIAL_TINTED_SHADOW) == 0u {
            continue;
        }
        // Ray runs toward the sun: count the sun-facing exit face (`hit.back`),
        // or both faces when the material is two-sided.
        if !hit.back && (flags & MATERIAL_TWO_SIDED) == 0u {
            continue;
        }
        var tint = material_glass(index).rgb;
        let material = volume_material(index);
        if material.maps.x != NO_SLOT {
            let maps = face_maps(material, palette.w, hit.point, normal, vec3<f32>(0.0), vec3<f32>(0.0),
                grid.tile, part.tile.xyz);
            let tex = face_base(material, index, maps).color;
            tint = mix(vec3<f32>(1.0), tint * tex.rgb, tex.a);
        }
        transmittance *= tint;
        if all(transmittance <= vec3<f32>(1e-4)) {
            return vec3<f32>(0.0);
        }
    }
    return transmittance;
}

// Coloured share of the sun (0 to 1 per channel) reaching `origin` along
// `direction` within `reach`: opaque casters block it outright, then tinted
// glass casters multiply what remains.
fn ray_sun_transmittance(origin: vec3<f32>, direction: vec3<f32>, reach: f32) -> vec3<f32> {
    if ray_trace(RAY_FLAG_TERMINATE_ON_FIRST_HIT, RAY_MASK_SHADOW, origin, direction, reach).hit {
        return vec3<f32>(0.0);
    }
#ifdef TINTED_RAYS
    if ray_params.sway.z <= 0.0 {
        return vec3<f32>(1.0);
    }
    var transmittance = vec3<f32>(1.0);
    var query: ray_query;
    rayQueryInitialize(&query, ray_scene, RayDesc(RAY_FLAG_FORCE_NO_OPAQUE, RAY_MASK_TINTED_SHADOW,
        0.0, reach, origin, direction));
    while rayQueryProceed(&query) {
        let candidate = rayQueryGetCandidateIntersection(&query);
        if candidate.kind != RAY_QUERY_INTERSECTION_AABB {
            transmittance *= ray_mesh_tint(candidate);
        } else if candidate.sbt_record_offset == RAY_VOLUME {
            transmittance *= ray_volume_tint(candidate, origin, direction, reach);
        }
        if all(transmittance <= vec3<f32>(1e-4)) {
            return vec3<f32>(0.0);
        }
    }
    return transmittance;
#else
    return vec3<f32>(1.0);
#endif
}

// Coloured share of the sun reaching `position` (normal `normal`, at `pixel`)
// along `toward`, by a ray that starts `lift` metres off it and `along` itself.
fn ray_sun_visibility(pixel: vec2<u32>, position: vec3<f32>, normal: vec3<f32>, toward: vec3<f32>, lift: f32, along: f32) -> vec3<f32> {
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
    let origin = position + normal * lift + direction * along;
    return ray_sun_transmittance(origin, direction, RAY_FAR);
}

// A surface that bows is looked for this far upwind of where it is drawn too,
// metres: a foot under its part's origin leans the other way.
const SWAY_BEFORE: f32 = 0.1;
// How far from its place a surface may be found and be the one looked for,
// metres and as a share of how far it was moved: leaves flutter as well.
const SWAY_MATCH: f32 = 0.05;
const SWAY_MATCH_SHARE: f32 = 0.25;
// Found this near, no other is looked for.
const SWAY_FOUND: f32 = 0.01;

// How far downwind of where it is drawn the scene has the point at `position`
// of what bows there: an instance leans straight to where the bow has its top
// (`ray_scene.rs`), and the vertex stage bows it (`rusty::wind`).
fn sway_gap(candidate: RayIntersection, downwind: vec3<f32>, position: vec3<f32>) -> f32 {
    let sway = ray_parts[candidate.instance_custom_data].sway;
    let origin = candidate.object_to_world[3];
    let lean = wind_lean_at(ray_params.wind, origin, ray_params.sway.x) * sway.x;
    let straight = sway.z / (sway.z + sway.y);
    let leaning = candidate.object_to_world[1];
    let bow = sway.y * length(leaning - downwind * lean * straight * leaning.y);
    let height = position.y - origin.y;
    let up = max(height, 0.0);
    return lean * (straight * height - up * up / (up + bow));
}

// Where the scene has the surface drawn at `position`: there, unless it is of
// a part that bows in the wind. A ray that started where such a one is drawn
// would start inside it. The wind moves it along one line, on which the
// scene's surface and how far it was moved must agree.
fn ray_drawn_at(position: vec3<f32>) -> vec3<f32> {
    let reach = ray_params.sway.y;
    if reach <= 0.0 {
        return position;
    }
    let downwind = vec3<f32>(ray_params.wind.x, 0.0, ray_params.wind.y);
    var moved = 0.0;
    var nearest = 1.0;
    var query: ray_query;
    rayQueryInitialize(&query, ray_scene, RayDesc(RAY_FLAG_FORCE_NO_OPAQUE, RAY_MASK_BOWED,
        0.0, SWAY_BEFORE + reach, position - downwind * SWAY_BEFORE, downwind));
    while rayQueryProceed(&query) {
        let candidate = rayQueryGetCandidateIntersection(&query);
        if candidate.kind == RAY_QUERY_INTERSECTION_AABB {
            continue;
        }
        let gap = sway_gap(candidate, downwind, position);
        let off = abs(candidate.t - SWAY_BEFORE - gap);
        let unlike = off / (SWAY_MATCH + SWAY_MATCH_SHARE * abs(gap));
        if unlike < nearest {
            nearest = unlike;
            moved = gap;
        }
        if off < SWAY_FOUND {
            break;
        }
    }
    return position + downwind * moved;
}

// How far along `direction` from `origin` the nearest opaque surface lies,
// `reach` when none is nearer.
fn ray_distance(origin: vec3<f32>, direction: vec3<f32>, reach: f32) -> f32 {
    let nearest = ray_trace(RAY_FLAG_NONE, RAY_MASK_OPAQUE, origin, direction, reach);
    return select(reach, nearest.t, nearest.hit);
}

// The nearest part a path stops at along `direction`, within `reach`.
fn ray_closest_part(origin: vec3<f32>, direction: vec3<f32>, reach: f32) -> RayHit {
    return ray_trace(RAY_FLAG_NONE, RAY_MASK_PATH, origin, direction, reach);
}

// The nearest surface a path stops at: such a part, or the sea.
fn ray_closest(origin: vec3<f32>, direction: vec3<f32>, reach: f32) -> RayHit {
    var met = ray_closest_part(origin, direction, reach);
    let sea = ray_sea_distance(origin, direction, select(reach, met.t, met.hit));
    if sea >= 0.0 {
        met.under = select(-1.0, met.t, met.hit);
        met.hit = true;
        met.t = sea;
        met.in_sea = true;
    }
    return met;
}

// Whether nothing that casts shadows stands along `direction` within
// `reach`.
fn ray_clear(origin: vec3<f32>, direction: vec3<f32>, reach: f32) -> bool {
    return !ray_trace(RAY_FLAG_TERMINATE_ON_FIRST_HIT, RAY_MASK_SHADOW, origin, direction, reach).hit;
}

// Nearer a lamp than this what stands hides it by its faces toward it alone,
// and nearer than its skin not at all, as in a shadow map's near view
// (render-wgpu `shadows.rs` SHADOW_NEAR, NEAR_VIEW_NEAR): the shell of a
// lantern does not shut in the lamp that stands in it.
const LAMP_NEAR: f32 = 0.5;
const LAMP_SKIN: f32 = 0.01;

// Whether nothing that casts shadows hides a point or spot light at `lamp`
// from `origin`.
fn ray_lamp_clear(origin: vec3<f32>, lamp: vec3<f32>) -> bool {
    let distance = length(lamp - origin);
    let reach = distance - LAMP_SKIN;
    if reach <= 0.0 {
        return true;
    }
    let direction = (lamp - origin) / distance;
    let near = distance - LAMP_NEAR;
    // It is shown every triangle it meets, for one near the lamp to be judged
    // by its side; it meets few, as the first that hides the lamp ends it.
    var query: ray_query;
    rayQueryInitialize(&query, ray_scene, RayDesc(RAY_FLAG_FORCE_NO_OPAQUE, RAY_MASK_SHADOW, 0.0, reach, origin, direction));
    while rayQueryProceed(&query) {
        let candidate = rayQueryGetCandidateIntersection(&query);
        if candidate.kind != RAY_QUERY_INTERSECTION_AABB {
            // Its outside, a ray's front, faces the surface and not the lamp.
            let past = candidate.front_face && candidate.t > near;
            if !past && ray_hit_opaque(candidate) {
                return false;
            }
        } else if candidate.sbt_record_offset == RAY_VOLUME {
            let met = ray_volume(candidate, RAY_MASK_SHADOW, false, origin, direction);
            if met.found && met.time < near {
                return false;
            }
            // From the lamp, to see out of the cells it is in.
            let start = lamp - direction * LAMP_SKIN;
            let out = ray_volume(candidate, RAY_MASK_SHADOW, true, start, -direction);
            if out.found && out.time < min(distance, LAMP_NEAR) - LAMP_SKIN {
                return false;
            }
        } else if ray_page_hit(candidate, origin, direction, reach) >= 0.0 {
            return false;
        }
    }
    return true;
}

// Whether nothing a path stops at stands along `direction` within `reach`:
// what `ray_closest` would meet, found at its first hit.
fn ray_open(origin: vec3<f32>, direction: vec3<f32>, reach: f32) -> bool {
    return !ray_trace(RAY_FLAG_TERMINATE_ON_FIRST_HIT, RAY_MASK_PATH, origin, direction, reach).hit
        && ray_sea_distance(origin, direction, reach) < 0.0;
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

// Whether a fragment `away` metres from the camera, no farther than
// `tolerance` in front of the surface a pass traced from, `stored` metres
// away, takes what it traced: it is that surface or behind it (drawn over
// later, or at an edge the surface covers).
fn mask_holds(stored: f32, away: f32) -> bool {
    return away > stored - (MASK_MATCH + MASK_MATCH_PER_METRE * away);
}

// The pixel beside the fragment's own, `at` of 9.
fn mask_beside(at: u32) -> vec2<i32> {
    return vec2<i32>(ray_pixel) + vec2<i32>(i32(at % 3u) - 1, i32(at / 3u) - 1);
}

// How much of the sun reaches the world pass's fragment at `position`. A
// blended part is not in the mask, and shallow water lies within a match of
// the bed under it, so it always traces its own ray (OWN_SUN_RAY). An opaque
// fragment takes the mask's ray where it is the mask's surface or behind it;
// in front of it, a neighbouring pixel's where one holds its surface (the
// mask reads a pixel's centre, a cut leaf's edge covers samples beside it),
// or else its own pixel's.
fn ray_sun_shadow(position: vec3<f32>, normal: vec3<f32>, toward: vec3<f32>, away: f32) -> vec3<f32> {
#ifdef OWN_SUN_RAY
    return ray_sun_visibility(ray_pixel, position, normal, toward, ray_lift(away), 0.0);
#else
    let stored = textureLoad(ray_mask, ray_pixel, 0);
    if !mask_holds(stored.a, away) {
        let last = vec2<i32>(textureDimensions(ray_mask)) - 1;
        for (var at = 0u; at < 9u; at++) {
            let near = textureLoad(ray_mask, clamp(mask_beside(at), vec2<i32>(0), last), 0);
            if abs(near.a - away) < MASK_MATCH + MASK_MATCH_PER_METRE * away {
                return near.rgb;
            }
        }
    }
    return stored.rgb;
#endif
}

// The brightest lights at a surface, each of which takes a ray of its own
// (`ray_direct.wgsl`); one more, drawn from the rest, stands for them.
const DIRECT_EXACT: u32 = 4u;

// The lights that reach an opaque pixel's surface, as `ray_direct.wgsl`
// traced them: each the light's place among the pass's rows, plus one, or 0
// for none. The one drawn brings `share` times its own light, standing for
// others. Then what the parts that glow bring, as one light that stands for
// them all: the way toward it, and its colour as a light row's counts, and
// per-slot tinted sun transmittances (`sun_tints`, slots 0..3 exact, 4 drawn).
struct DirectLights {
    rows: vec4<u32>,
    drawn: u32,
    share: f32,
    glow: vec3<f32>,
    glow_toward: vec3<f32>,
    sun_tints: array<vec3<f32>, 5>,
};

const DIRECT_TINTS_WHITE: vec4<u32> = vec4<u32>(0xffffffffu, 0xffffffffu, 0xffffffffu, 0x00ffffffu);

fn pack_rgb8(color: vec3<f32>) -> u32 {
    let c = vec3<u32>(round(clamp(color, vec3<f32>(0.0), vec3<f32>(1.0)) * 255.0));
    return c.r | (c.g << 8u) | (c.b << 16u);
}

fn unpack_rgb8(word: u32) -> vec3<f32> {
    return vec3<f32>(
        f32(word & 0xffu),
        f32((word >> 8u) & 0xffu),
        f32((word >> 16u) & 0xffu),
    ) / 255.0;
}

// Pack five RGB transmittances in [0, 1] at 8 bits per channel into one
// `rgba32uint` texel: slots 0..3 in the low 24 bits of x..w, and slot 4's
// r, g, b in the high 8 bits of x, y, z.
fn direct_tint_words(tints: array<vec3<f32>, 5>) -> vec4<u32> {
    let s4 = vec3<u32>(round(clamp(tints[4], vec3<f32>(0.0), vec3<f32>(1.0)) * 255.0));
    return vec4<u32>(
        pack_rgb8(tints[0]) | (s4.r << 24u),
        pack_rgb8(tints[1]) | (s4.g << 24u),
        pack_rgb8(tints[2]) | (s4.b << 24u),
        pack_rgb8(tints[3]),
    );
}

fn unpack_direct_tints(words: vec4<u32>) -> array<vec3<f32>, 5> {
    return array<vec3<f32>, 5>(
        unpack_rgb8(words.x),
        unpack_rgb8(words.y),
        unpack_rgb8(words.z),
        unpack_rgb8(words.w),
        vec3<f32>(f32(words.x >> 24u), f32(words.y >> 24u), f32(words.z >> 24u)) / 255.0,
    );
}

// A direction folded onto an octahedron and that onto a square, -1 to 1 an
// axis.
fn folded_direction(toward: vec3<f32>) -> vec2<f32> {
    let folded = toward.xy / (abs(toward.x) + abs(toward.y) + abs(toward.z));
    let under = (1.0 - abs(folded.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), folded >= vec2<f32>(0.0));
    return select(under, folded, toward.z >= 0.0);
}

fn unfolded_direction(folded: vec2<f32>) -> vec3<f32> {
    var toward = vec3<f32>(folded, 1.0 - abs(folded.x) - abs(folded.y));
    let under = max(-toward.z, 0.0);
    toward.x += select(under, -under, folded.x >= 0.0);
    toward.y += select(under, -under, folded.y >= 0.0);
    return normalize(toward);
}

// A number above zero in 16 bits, from 1/256 to 16 million, within 0.02 % of
// itself.
fn wide_word(number: f32) -> u32 {
    return u32(clamp((log2(max(number, 1e-6)) + 8.0) * 2048.0, 0.0, 65535.0) + 0.5);
}

fn wide_number(word: u32) -> f32 {
    return exp2(f32(word) / 2048.0 - 8.0);
}

// As a pixel holds them, with its surface's distance from the camera and the
// way it faces, 8 bits an axis.
fn direct_words(rows: vec4<u32>, drawn: u32, share: f32, away: f32, normal: vec3<f32>) -> vec4<u32> {
    let faces = vec2<u32>(round(folded_direction(normal) * 127.0 + 127.0));
    return vec4<u32>(
        rows.x | (rows.y << 16u),
        rows.z | (rows.w << 16u),
        drawn | (wide_word(away) << 16u),
        wide_word(share) | (faces.x << 16u) | (faces.y << 24u),
    );
}

fn direct_normal(words: vec4<u32>) -> vec3<f32> {
    let faces = vec2<u32>(words.w >> 16u, words.w >> 24u) & vec2<u32>(255u);
    return unfolded_direction((vec2<f32>(faces) - 127.0) / 127.0);
}

// A light and the way toward it, 16 bits an axis, and the colour, 9 bits a
// channel under one exponent. No light is all zero.
fn glow_words(toward: vec3<f32>, light: vec3<f32>) -> vec2<u32> {
    let color = light_word(light);
    return select(vec2<u32>(pack2x16snorm(folded_direction(toward)), color), vec2<u32>(0u), color == 0u);
}

// A colour, 9 bits a channel under one exponent; 0 where there is no light.
fn light_word(light: vec3<f32>) -> u32 {
    let bright = min(max(light.r, max(light.g, light.b)), 65408.0);
    if !(bright > 6e-8) {
        return 0u;
    }
    // The least power of two past the brightest channel, off by one where it
    // rounds up to it.
    var power = clamp(i32(floor(log2(bright))) + 1, -15, 16);
    power += i32(round(ldexp(bright, 9 - power)) >= 512.0);
    let parts = vec3<u32>(clamp(round(ldexp(light, vec3<i32>(9 - power))), vec3<f32>(0.0), vec3<f32>(511.0)));
    return parts.r | (parts.g << 9u) | (parts.b << 18u) | (u32(power + 15) << 27u);
}

fn glow_toward(word: u32) -> vec3<f32> {
    return unfolded_direction(unpack2x16snorm(word));
}

fn glow_light(word: u32) -> vec3<f32> {
    let parts = vec3<f32>(vec3<u32>(word, word >> 9u, word >> 18u) & vec3<u32>(511u));
    return ldexp(parts, vec3<i32>(i32(word >> 27u) - 24));
}

// What a pixel of the sea mirrors that a ray is still to look for
// (`ocean_mirror.wgsl`), in four halves of a word: the way it mirrors, 12 bits
// an axis, how much of the pixel's colour that is, 8 bits of its root, and
// the light it was given instead.
struct Mirrored {
    toward: vec3<f32>,
    share: f32,
    instead: vec3<f32>,
};

fn mirrored_words(mirrored: Mirrored) -> vec4<u32> {
    let share = u32(round(sqrt(clamp(mirrored.share, 0.0, 1.0)) * 255.0));
    let way = vec2<u32>(round(folded_direction(mirrored.toward) * 2047.0 + 2047.0));
    let first = way.x | (way.y << 12u) | (share << 24u);
    let light = light_word(mirrored.instead);
    return vec4<u32>(first & 0xffffu, first >> 16u, light & 0xffffu, light >> 16u);
}

fn mirrored_of(words: vec4<u32>) -> Mirrored {
    let first = words.x | (words.y << 16u);
    let way = vec2<f32>(vec2<u32>(first, first >> 12u) & vec2<u32>(0xfffu));
    let root = f32(first >> 24u) / 255.0;
    return Mirrored(unfolded_direction((way - 2047.0) / 2047.0), root * root, glow_light(words.z | (words.w << 16u)));
}

#ifdef RAY_DIRECT
// How much nearer the way a fragment faces another pixel's surface must be
// than its own pixel's, as the cosine between them, to be taken for it: a
// normal map turns them all alike.
const DIRECT_TURNED: f32 = 0.1;

// How unlike the surface a pixel's lights were traced from is to a fragment
// `away` metres from the camera that faces along `normal`: past a match by
// its distance first. With one sample a pixel shows one surface.
fn direct_unlike(words: vec4<u32>, away: f32, normal: vec3<f32>) -> f32 {
    let off = abs(wide_number(words.z >> 16u) - away) / (MASK_MATCH + MASK_MATCH_PER_METRE * away);
    let turned = select(0.0, 1.0 - dot(direct_normal(words), normal), frame.counts.z > 1u);
    return max(off - 1.0, 0.0) * 4.0 + turned;
}

// Those of the opaque fragment `away` metres from the camera that faces along
// `normal`: its own pixel's, or where another surface was traced from there
// (several samples a pixel show more than one, and at an edge one may face a
// light the other turns from), those of the one beside it most like its own.
fn ray_direct_lights(away: f32, normal: vec3<f32>) -> DirectLights {
    var words = textureLoad(ray_direct, ray_pixel, 0);
    var pixel = vec2<i32>(ray_pixel);
    var unlike = direct_unlike(words, away, normal) - DIRECT_TURNED;
    if unlike > 0.0 {
        for (var at = 0u; at < 9u; at++) {
            let near = textureLoad(ray_direct, mask_beside(at), 0);
            let near_unlike = direct_unlike(near, away, normal);
            if near_unlike < unlike {
                words = near;
                pixel = mask_beside(at);
                unlike = near_unlike;
            }
        }
    }
    var lights: DirectLights;
    lights.rows = vec4<u32>(words.x & 0xffffu, words.x >> 16u, words.y & 0xffffu, words.y >> 16u);
    lights.drawn = words.z & 0xffffu;
    lights.share = wide_number(words.w & 0xffffu);
    lights.sun_tints = array<vec3<f32>, 5>(
        vec3<f32>(1.0),
        vec3<f32>(1.0),
        vec3<f32>(1.0),
        vec3<f32>(1.0),
        vec3<f32>(1.0),
    );
    if ray_params.sway.z > 0.0 {
        let size = vec2<i32>(textureDimensions(ray_direct_tint));
        if size.x > 1 {
            lights.sun_tints = unpack_direct_tints(textureLoad(ray_direct_tint, clamp(pixel, vec2<i32>(0), size - 1), 0));
        }
    }
#ifndef RAY_GI
    let glow = textureLoad(ray_glow, pixel, 0).xy;
    lights.glow_toward = glow_toward(glow.x);
    lights.glow = glow_light(glow.y);
#endif
    return lights;
}
#endif
