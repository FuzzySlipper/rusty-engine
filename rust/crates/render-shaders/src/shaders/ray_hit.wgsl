#define_import_path rusty::ray_hit

// The surface a ray against the ray scene reached (`rusty::ray`), as the
// paths of global illumination (`ray_gi.wgsl`) and of the offline reference
// (`ray_reference.wgsl`) read it: the part's rows and pooled vertices
// (render-wgpu `ray_shadows.rs` `pooled_rows`), which hold less than the
// world pass draws, a cube's face, a heightfield tile's page, a voxel volume's
// cell or the sea (`rusty::ray_sea`).

#import rusty::cubes_ray::{ray_cube_corner, ray_cube_hit}
#import rusty::ray::{ray_corners, ray_parts, ray_samplers, ray_textures, ray_vertex_uv_alpha, ray_vertex_vec3, ray_voxel_uv, RayHit, RayPart, NO_TEXTURE, PART_BARE, PART_CUBES, PART_MASKED, PART_PAGE}
#import rusty::ray_sea::{ray_sea, ray_sea_surface, SeaSurface}
#import rusty::terrain_ray::{terrain_point, terrain_uv}
#import rusty::volume::{volume_grid, NO_AXIS}
#import rusty::volume_material::volume_surface

// The floats of a pooled vertex's normal and colour (`pipelines.rs`).
const NORMAL_FLOAT: u32 = 3u;
const UV_FLOAT: u32 = 6u;
const COLOR_FLOAT: u32 = 8u;

// A surface a ray reached, as far as light is concerned.
struct HitMaterial {
    base_color: vec3<f32>,
    metallic: f32,
    // Perceptual, and its square (the lobe's width).
    roughness: f32,
    alpha: f32,
    // The share of light it mirrors straight on where it is no metal.
    reflectance: f32,
};

const REFLECTANCE: f32 = 0.04;

fn straight_reflectance(material: HitMaterial) -> vec3<f32> {
    return mix(vec3<f32>(material.reflectance), material.base_color, material.metallic);
}

struct SurfaceHit {
    position: vec3<f32>,
    normal: vec3<f32>,
    geometric_normal: vec3<f32>,
    emission: vec3<f32>,
    material: HitMaterial,
    masked: bool,
    // `aimed_at` there, 0 where its light is left to the rays that reach it: a
    // page's, and a part's drawn in scatter copies.
    aimed: f32,
    // Whether it is the sea.
    sea: bool,
};

fn luminance(color: vec3<f32>) -> f32 {
    return dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// How likely light sampling aims at a point of `part` that gives off
// `emission`, per square metre, among all that glows (render-wgpu
// `ray_glow.rs` `Aimed`).
fn aimed_at(part: RayPart, emission: vec3<f32>) -> f32 {
    return part.source.x + part.source.y * luminance(emission);
}

// What a ray hit of a part whose triangles it cannot read: facing it.
fn resolve_bare(part: RayPart, hit: RayHit, origin: vec3<f32>, direction: vec3<f32>) -> SurfaceHit {
    let roughness = part.surface.w;
    return SurfaceHit(
        origin + direction * hit.t,
        -direction,
        -direction,
        part.emission.rgb,
        HitMaterial(part.surface.rgb, part.emission.w, roughness, roughness * roughness, REFLECTANCE),
        false,
        0.0,
        false,
    );
}

// Where a corner of `triangle` of `part`, which is `id`, is in its own space.
fn part_corner(id: u32, part: RayPart, triangle: u32, corner: u32) -> vec3<f32> {
    if (part.slots.w & PART_CUBES) != 0u {
        return ray_cube_corner(id, part.slots.x, triangle, corner);
    }
    return ray_vertex_vec3(ray_corners(part, triangle)[corner], 0u);
}

// The surface of a triangle a ray met.
struct TriangleHit {
    // In the world, and the vertices' own between them, in the part's space.
    geometric: vec3<f32>,
    normal: vec3<f32>,
    color: vec3<f32>,
    uv: vec2<f32>,
};

fn cube_triangle(hit: RayHit, part: RayPart, from_world: mat3x3<f32>) -> TriangleHit {
    let met = ray_cube_hit(hit.part, part.slots.x, hit.primitive, hit.barycentrics);
    return TriangleHit(normalize(met.normal * from_world), met.normal, vec3<f32>(1.0), met.tile);
}

fn pooled_triangle(hit: RayHit, part: RayPart) -> TriangleHit {
    let corners = ray_corners(part, hit.primitive);
    let a = corners.x;
    let b = corners.y;
    let c = corners.z;
    let weights = vec3<f32>(1.0 - hit.barycentrics.x - hit.barycentrics.y, hit.barycentrics);
    let to_world = mat3x3<f32>(hit.object_to_world[0], hit.object_to_world[1], hit.object_to_world[2]);
    let pa = ray_vertex_vec3(a, 0u);
    let edges = cross(to_world * (ray_vertex_vec3(b, 0u) - pa), to_world * (ray_vertex_vec3(c, 0u) - pa));
    let normal = weights.x * ray_vertex_vec3(a, NORMAL_FLOAT)
        + weights.y * ray_vertex_vec3(b, NORMAL_FLOAT)
        + weights.z * ray_vertex_vec3(c, NORMAL_FLOAT);
    let color = weights.x * ray_vertex_vec3(a, COLOR_FLOAT)
        + weights.y * ray_vertex_vec3(b, COLOR_FLOAT)
        + weights.z * ray_vertex_vec3(c, COLOR_FLOAT);
    var uv = vec2<f32>(0.0);
    if part.slots.z != NO_TEXTURE {
        uv = weights.x * ray_vertex_uv_alpha(a).xy + weights.y * ray_vertex_uv_alpha(b).xy + weights.z * ray_vertex_uv_alpha(c).xy;
    }
    return TriangleHit(edges / max(length(edges), 1e-12), normal, color, uv);
}

// The same of a heightfield page.
fn resolve_page_hit(hit: RayHit, origin: vec3<f32>, direction: vec3<f32>) -> SurfaceHit {
    let part = ray_parts[hit.part];
    let position = origin + direction * hit.t;
    let local = hit.world_to_object * vec4<f32>(position, 1.0);
    let point = terrain_point(hit.part, hit.primitive, local);
    let from_world = mat3x3<f32>(hit.world_to_object[0], hit.world_to_object[1], hit.world_to_object[2]);
    var geometric = normalize(point.geometric * from_world);
    geometric = select(geometric, -geometric, dot(geometric, direction) > 0.0);
    var normal = normalize(point.normal * from_world);
    normal = select(normal, -normal, dot(normal, direction) > 0.0);
    var base = part.surface.rgb * point.color;
    if part.slots.z != NO_TEXTURE {
        let at = ray_voxel_uv(part, terrain_uv(hit.part, local));
        base *= textureSampleLevel(ray_textures[part.slots.z], ray_samplers[part.slots.z], at, 0.0).rgb;
    }
    let roughness = part.surface.w;
    return SurfaceHit(
        position,
        normal,
        geometric,
        part.emission.rgb,
        HitMaterial(base, part.emission.w, roughness, roughness * roughness, REFLECTANCE),
        (part.slots.w & PART_MASKED) != 0u,
        0.0,
        false,
    );
}

// What a ray hit of a voxel volume: the cell's face and its material's maps,
// as the volume draws them.
fn resolve_volume(hit: RayHit, origin: vec3<f32>, direction: vec3<f32>) -> SurfaceHit {
    let part = ray_parts[hit.part];
    let grid = volume_grid(part.slots);
    // Whichever way the ray leaves the cell it started in.
    let axis = select(hit.volume.axis, 1u, hit.volume.axis == NO_AXIS);
    var face = vec3<f32>(0.0);
    face[axis] = select(hit.volume.side, 1.0, hit.volume.axis == NO_AXIS);
    let still = vec3<f32>(0.0);
    let drawn = volume_surface(grid, hit.volume, face, still, still, part.tile.xyz);
    let found = drawn.surface;
    // Toward the ray, as a mesh's.
    let toward = select(face, -face, hit.volume.back);
    // Its instance's space is the box around its cells, one along each edge.
    let edges = vec3<f32>(grid.high - grid.low);
    let from_world = mat3x3<f32>(hit.world_to_object[0], hit.world_to_object[1], hit.world_to_object[2]);
    return SurfaceHit(
        origin + direction * hit.t,
        normalize((found.normal * edges) * from_world),
        normalize((toward * edges) * from_world),
        found.emission,
        HitMaterial(found.base.rgb, found.metalness, found.roughness, found.roughness * found.roughness, REFLECTANCE),
        drawn.masked,
        aimed_at(part, found.emission),
        false,
    );
}

// The part a ray from `origin` along `direction` hit, facing it. Its albedo is
// the base texture at the mesh's uv, or the material's mean past the slots.
fn resolve_part(hit: RayHit, origin: vec3<f32>, direction: vec3<f32>) -> SurfaceHit {
    if hit.in_volume {
        return resolve_volume(hit, origin, direction);
    }
    let part = ray_parts[hit.part];
    if (part.slots.w & PART_PAGE) != 0u {
        return resolve_page_hit(hit, origin, direction);
    }
    if (part.slots.w & PART_BARE) != 0u {
        return resolve_bare(part, hit, origin, direction);
    }
    let from_world = mat3x3<f32>(hit.world_to_object[0], hit.world_to_object[1], hit.world_to_object[2]);
    var found: TriangleHit;
    if (part.slots.w & PART_CUBES) != 0u {
        found = cube_triangle(hit, part, from_world);
    } else {
        found = pooled_triangle(hit, part);
    }
    let geometric = select(found.geometric, -found.geometric, dot(found.geometric, direction) > 0.0);
    var normal = normalize(found.normal * from_world);
    normal = select(normal, -normal, dot(normal, direction) > 0.0);
    var base = part.surface.rgb * found.color;
    if part.slots.z != NO_TEXTURE {
        let at = ray_voxel_uv(part, found.uv);
        base *= textureSampleLevel(ray_textures[part.slots.z], ray_samplers[part.slots.z], at, 0.0).rgb;
    }
    let roughness = part.surface.w;
    return SurfaceHit(
        origin + direction * hit.t,
        normal,
        geometric,
        part.emission.rgb,
        HitMaterial(base, part.emission.w, roughness, roughness * roughness, REFLECTANCE),
        (part.slots.w & PART_MASKED) != 0u,
        aimed_at(part, part.emission.rgb),
        false,
    );
}

// Broken water between the threads of its lace, and the share of the light
// they send back (`ocean_surface.wgsl` `foam_lace`, from far off).
const FOAM_WHOLE: f32 = 0.895;
const FOAM_THICK: f32 = 0.85;
const WATER_REFLECTANCE: f32 = 0.02;

// Which way a ray goes on in the water below `sea`.
fn bent_down(direction: vec3<f32>, sea: SeaSurface) -> vec3<f32> {
    return refract(direction, sea.normal, 1.0 / 1.333);
}

// What a ray from `origin` along `direction` hit, facing it. Under the sea it
// sees what stands straight on: a second trace in the paths' loop cost half
// as much again, in scenes without a sea too.
fn resolve_hit(hit: RayHit, origin: vec3<f32>, direction: vec3<f32>) -> SurfaceHit {
    var below = hit;
    if hit.in_sea {
        below.hit = hit.under >= 0.0;
        below.t = hit.under;
    }
    return resolve_over(hit, origin, direction, below, origin, direction);
}

// The same, where a ray from `start` along `toward` met `below` under the
// sea; `below` is the hit itself where that is a part. The sea is a smooth
// surface over what the water sends back: its own colour, and the bed's or a
// hull's below it, both as if the same light fell on them as on the surface.
fn resolve_over(hit: RayHit, origin: vec3<f32>, direction: vec3<f32>, below: RayHit, start: vec3<f32>, toward: vec3<f32>) -> SurfaceHit {
    var part: SurfaceHit;
    if below.hit {
        part = resolve_part(below, start, toward);
    }
    if !hit.in_sea {
        return part;
    }
    let position = origin + direction * hit.t;
    let sea = ray_sea_surface(position, direction);
    let past = 1.0 - max(dot(sea.normal, -direction), 0.0);
    let mirrored = WATER_REFLECTANCE + (1.0 - WATER_REFLECTANCE) * past * past * past * past * past;
    let foam = FOAM_WHOLE * sea.foam;
    let white = FOAM_THICK * vec3<f32>(ray_sea.water.w, ray_sea.absorption.w, ray_sea.foam.x);
    let roughness = mix(sea.roughness, 1.0, foam);
    var water = ray_sea.water.rgb;
    if below.hit {
        let absorption = ray_sea.absorption.rgb;
        let depth = max(position.y - part.position.y, 0.0);
        let through = depth / max(-bent_down(direction, sea).y, 0.1);
        let kept = exp(-absorption * (through + depth));
        water = water * (1.0 - exp(-1.6 * absorption * through))
            + kept * part.material.base_color * (1.0 - part.material.metallic);
    }
    return SurfaceHit(
        position,
        sea.normal,
        vec3<f32>(0.0, 1.0, 0.0),
        vec3<f32>(0.0),
        HitMaterial(
            foam * white + (1.0 - foam) * (1.0 - mirrored) * water,
            0.0,
            roughness,
            roughness * roughness,
            WATER_REFLECTANCE * (1.0 - foam),
        ),
        false,
        0.0,
        true,
    );
}
