#define_import_path rusty::ray_hit

// The surface a ray against the ray scene reached (`rusty::ray`), as the
// paths of global illumination (`ray_gi.wgsl`) and of the offline reference
// (`ray_reference.wgsl`) read it: the part's rows and pooled vertices
// (render-wgpu `ray_shadows.rs` `pooled_rows`), which hold less than the
// world pass draws, a heightfield tile's page or a voxel volume's cell.

#import rusty::ray::{ray_indices, ray_parts, ray_samplers, ray_textures, ray_vertices, ray_voxel_uv, RayHit, RayPart, NO_TEXTURE, PART_MASKED, PART_PAGE, VERTEX_FLOATS}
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
};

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

fn pooled_vec3(vertex: u32, float: u32) -> vec3<f32> {
    let at = vertex * VERTEX_FLOATS + float;
    return vec3<f32>(ray_vertices[at], ray_vertices[at + 1u], ray_vertices[at + 2u]);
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
        HitMaterial(base, part.emission.w, roughness, roughness * roughness),
        (part.slots.w & PART_MASKED) != 0u,
        0.0,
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
        HitMaterial(found.base.rgb, found.metalness, found.roughness, found.roughness * found.roughness),
        drawn.masked,
        aimed_at(part, found.emission),
    );
}

// What a ray from `origin` along `direction` hit, facing it. Its albedo is
// the base texture at the mesh's uv, or the material's mean past the slots.
fn resolve_hit(hit: RayHit, origin: vec3<f32>, direction: vec3<f32>) -> SurfaceHit {
    if hit.in_volume {
        return resolve_volume(hit, origin, direction);
    }
    let part = ray_parts[hit.part];
    if (part.slots.w & PART_PAGE) != 0u {
        return resolve_page_hit(hit, origin, direction);
    }
    let first = part.slots.x + hit.primitive * 3u;
    let a = part.slots.y + ray_indices[first];
    let b = part.slots.y + ray_indices[first + 1u];
    let c = part.slots.y + ray_indices[first + 2u];
    let weights = vec3<f32>(1.0 - hit.barycentrics.x - hit.barycentrics.y, hit.barycentrics);
    let to_world = mat3x3<f32>(hit.object_to_world[0], hit.object_to_world[1], hit.object_to_world[2]);
    let from_world = mat3x3<f32>(hit.world_to_object[0], hit.world_to_object[1], hit.world_to_object[2]);
    let pa = pooled_vec3(a, 0u);
    let edges = cross(to_world * (pooled_vec3(b, 0u) - pa), to_world * (pooled_vec3(c, 0u) - pa));
    var geometric = edges / max(length(edges), 1e-12);
    geometric = select(geometric, -geometric, dot(geometric, direction) > 0.0);
    let local_normal = weights.x * pooled_vec3(a, NORMAL_FLOAT)
        + weights.y * pooled_vec3(b, NORMAL_FLOAT)
        + weights.z * pooled_vec3(c, NORMAL_FLOAT);
    var normal = normalize(local_normal * from_world);
    normal = select(normal, -normal, dot(normal, direction) > 0.0);
    let color = weights.x * pooled_vec3(a, COLOR_FLOAT)
        + weights.y * pooled_vec3(b, COLOR_FLOAT)
        + weights.z * pooled_vec3(c, COLOR_FLOAT);
    var base = part.surface.rgb * color;
    if part.slots.z != NO_TEXTURE {
        let va = a * VERTEX_FLOATS + UV_FLOAT;
        let vb = b * VERTEX_FLOATS + UV_FLOAT;
        let vc = c * VERTEX_FLOATS + UV_FLOAT;
        let uv = weights.x * vec2<f32>(ray_vertices[va], ray_vertices[va + 1u])
            + weights.y * vec2<f32>(ray_vertices[vb], ray_vertices[vb + 1u])
            + weights.z * vec2<f32>(ray_vertices[vc], ray_vertices[vc + 1u]);
        let at = ray_voxel_uv(part, uv);
        base *= textureSampleLevel(ray_textures[part.slots.z], ray_samplers[part.slots.z], at, 0.0).rgb;
    }
    let roughness = part.surface.w;
    return SurfaceHit(
        origin + direction * hit.t,
        normal,
        geometric,
        part.emission.rgb,
        HitMaterial(base, part.emission.w, roughness, roughness * roughness),
        (part.slots.w & PART_MASKED) != 0u,
        aimed_at(part, part.emission.rgb),
    );
}
