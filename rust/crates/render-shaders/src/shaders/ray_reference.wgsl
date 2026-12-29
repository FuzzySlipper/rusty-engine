// The offline reference (render-wgpu `ray_reference.rs`): the light a frozen
// view's surfaces send the camera, by independent paths, to judge the live
// lighting against. Nothing is reused between pixels or samples, nothing is
// filtered or clamped, and no path ends early but by a fair chance, so the
// mean of its samples nears one answer and their spread says how near.
//
// Each sample draws the view again, jittered within the pixel
// (`world.wgsl` `fs_reference`), and traces one path from what shows there.
// At every surface the path samples the lights (one light row by what each
// would give there, one point of the emissive triangles by their power, one
// direction of the sky by its radiance) and one direction by the surface's
// own lobes, the emissive parts and the sky weighed between the two ways of
// finding them (the power heuristic).
//
// Beyond the first surface a path meets the ray scene, as the live paths do
// (`rusty::ray_hit`), with what that leaves out. `REFERENCE_*` counts say
// where the first surface is not in it.

#import rusty::clouds::cloud_light
#import rusty::depth::depth_empty
#import rusty::lighting::{brdf_ggx, distance_attenuation}
#import rusty::random::random_unit
#import rusty::ray::{ray_clear, ray_closest, ray_closest_part, ray_drawn_at, ray_open, ray_parts, ray_sun_transmittance, RayHit, PART_BARE, PART_MASKED, PART_PAGE}
#import rusty::ray_hit::{bent_down, part_corner, resolve_over, SurfaceHit, REFLECTANCE}
#import rusty::ray_sea::{ray_sea, ray_sea_surface}
#import rusty::types::{REFERENCE_SURFACE, REFERENCE_THROUGH}
#import rusty::view::{frame, lights, sky_sampler, sky_specular, world_equivalent}

struct ReferenceParams {
    // The jittered view's clip space to the world.
    inverse_view_proj: mat4x4<f32>,
    // xyz: the camera; w: the tangent of the sun's angular radius.
    camera: vec4<f32>,
    // The view's size; z: the sample's index; w: the seed.
    view: vec4<u32>,
    // x: the surfaces a path may leave; y: the emissive triangles in
    // `area_lights`; z: the texels along a side of a face of `environment`,
    // 0 without a sky's light; w: which lobes reflect (`LOBE_*`).
    path: vec4<u32>,
    // x: one over the emissive triangles' whole power.
    power: vec4<f32>,
    // The ambient rows' radiance, and the hemisphere rows' above and below,
    // which a ray that leaves the scene meets.
    ambient: vec4<f32>,
    hemisphere_sky: vec4<f32>,
    hemisphere_ground: vec4<f32>,
};

// An emissive triangle, picked by its power through an alias table. Before
// `list_area_lights` places it, the three rows of its part's transform, and
// in `emission` the part's id and the triangle's index within it.
struct AreaLight {
    // xyz: a corner; w: the share of its table entry it keeps.
    corner: vec4<f32>,
    // xyz: an edge from it; w: whose the rest of the entry is (bits).
    edge_a: vec4<f32>,
    // xyz: the other edge; w: 1 on a cut-out material, which is left to the
    // surfaces' own rays.
    edge_b: vec4<f32>,
    // rgb: its radiance; w: the chance of a point on it, per square metre.
    emission: vec4<f32>,
};

// A texel of the sky's light, by the same kind of table. As
// `list_environment` writes it, its radiance.
struct SkyTexel {
    // x: the share it keeps; y: whose the rest is (bits); z: its chance.
    entry: vec4<f32>,
};

// Layer 0 the opaque view, layer 1 the nearest blended surface chosen
// (`world.wgsl` `ReferenceOut`).
@group(1) @binding(0) var surface_depth: texture_depth_2d_array;
@group(1) @binding(1) var surface_base: texture_2d_array<f32>;
@group(1) @binding(2) var surface_emission: texture_2d_array<f32>;
@group(1) @binding(3) var surface_normal: texture_2d_array<f32>;
@group(1) @binding(4) var<uniform> params: ReferenceParams;
// `PARTS` a pixel: each a sum of radiance, and in w a count.
@group(1) @binding(5) var<storage, read_write> sums: array<vec4<f32>>;
@group(1) @binding(6) var<storage, read_write> area_lights: array<AreaLight>;
@group(1) @binding(7) var<storage, read_write> environment: array<SkyTexel>;

const PI: f32 = 3.14159265358979;
const FAR: f32 = 100000.0;

// The parts of a pixel's light. What the first surface gives off, with in w
// the samples that met a surface.
const PART_EMISSION: u32 = 0u;
// The light rows straight on the first surface; w: samples whose surface the
// ray scene lacks.
const PART_ROWS: u32 = 1u;
// Emissive parts, the sky and the ambient rows straight on it; w: samples
// with something of the ray scene in front of their surface.
const PART_AREA: u32 = 2u;
// Everything after a second surface; w: samples dropped as not a number.
const PART_INDIRECT: u32 = 3u;
const PARTS: u32 = 4u;

const LOBE_DIFFUSE: u32 = 1u;
const LOBE_SPECULAR: u32 = 2u;

// The smoothest surface the world pass draws.
const LEAST_ROUGHNESS: f32 = 0.0525;
// Surfaces a path leaves before chance may end it.
const CERTAIN_SURFACES: u32 = 4u;

fn luminance(color: vec3<f32>) -> f32 {
    return dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn largest(v: vec3<f32>) -> f32 {
    return max(v.x, max(v.y, v.z));
}

// The random numbers of one path: four at a time.
struct Random {
    pixel: u32,
    sample: u32,
    drawn: u32,
};

fn draw(random: ptr<function, Random>) -> vec4<f32> {
    let counters = vec4<u32>((*random).pixel, (*random).sample, (*random).drawn, params.view.w);
    (*random).drawn += 1u;
    return random_unit(counters);
}

// Two axes across a unit vector (Duff et al. 2017).
fn axes(z: vec3<f32>) -> mat3x3<f32> {
    let s = select(-1.0, 1.0, z.z >= 0.0);
    let a = -1.0 / (s + z.z);
    let b = z.x * z.y * a;
    return mat3x3<f32>(
        vec3<f32>(1.0 + s * z.x * z.x * a, s * b, -s * z.x),
        vec3<f32>(b, s + z.y * z.y * a, -z.y),
        z,
    );
}

fn power_heuristic(a: f32, b: f32) -> f32 {
    // Of their ratio: a density squared may leave the range of a float.
    if a <= 0.0 {
        return 0.0;
    }
    let ratio = b / a;
    return 1.0 / (1.0 + ratio * ratio);
}

// A surface a path stands on.
struct Vertex {
    position: vec3<f32>,
    // The plane it lies in and the normal it is shaded with, both facing the
    // way the path came.
    plane: vec3<f32>,
    normal: vec3<f32>,
    // Toward where the path came from.
    view: vec3<f32>,
    base: vec3<f32>,
    metalness: f32,
    roughness: f32,
    // The share of light it mirrors straight on where it is no metal.
    reflectance: f32,
    // How far a ray starts off it, metres.
    offset: f32,
};

// Past this much of the clearest channel's extinction, there and back,
// nothing of the bed or a hull comes out of the water.
const UNSEEN: f32 = 5.0;

// `resolve_hit`, but a ray that meets the sea bends as it goes on in it.
fn resolve_bent(hit: RayHit, origin: vec3<f32>, direction: vec3<f32>) -> SurfaceHit {
    if !hit.in_sea {
        return resolve_over(hit, origin, direction, hit, origin, direction);
    }
    let position = origin + direction * hit.t;
    let toward = bent_down(direction, ray_sea_surface(position, direction));
    let absorption = ray_sea.absorption.rgb;
    let least = max(min(absorption.r, min(absorption.g, absorption.b)), 1e-3);
    let below = ray_closest_part(position, toward, UNSEEN / (least * (1.0 - toward.y)));
    return resolve_over(hit, origin, direction, below, position, toward);
}

// The share of a length that 24 bits leave uncertain, a few roundings on, and
// the least a ray starts off a surface, in metres.
const UNCERTAIN: f32 = 1e-6;
const LEAST_START: f32 = 2e-5;
// The least it starts off the sea, which is met as closely as its map says.
const SEA_START: f32 = 5e-3;

// How far off the surface a ray hit, `along` it and at `position`, the next
// ray starts: past what 24 bits leave uncertain of its coordinates, of the
// way to it, and of its place in its part and between its triangle's corners.
fn ray_start(hit: RayHit, position: vec3<f32>, along: f32) -> f32 {
    if hit.in_sea {
        return SEA_START + UNCERTAIN * max(largest(abs(position)), along);
    }
    var reach = largest(abs(hit.object_to_world[3] - position));
    let part = ray_parts[hit.part];
    if !hit.in_volume && (part.slots.w & (PART_PAGE | PART_BARE)) == 0u {
        for (var corner = 0u; corner < 3u; corner++) {
            let placed = hit.object_to_world * vec4<f32>(part_corner(hit.part, part, hit.primitive, corner), 1.0);
            reach = max(reach, largest(abs(placed - position)));
        }
    }
    return LEAST_START + UNCERTAIN * max(reach, max(largest(abs(position)), along));
}

fn origin_of(at: Vertex) -> vec3<f32> {
    return at.position + at.plane * at.offset;
}

// `normal` turned the least that `view` does not graze or leave its side.
fn facing_normal(normal: vec3<f32>, view: vec3<f32>) -> vec3<f32> {
    let facing = dot(normal, view);
    if facing >= 1e-3 {
        return normal;
    }
    return normalize(normal + view * (1e-3 - facing));
}

// The material's reflection from `toward` to the path, per unit of light on
// the surface: the standard shader's (`rusty::lighting` `standard_radiance`).
fn reflectance(at: Vertex, toward: vec3<f32>) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    if (params.path.w & LOBE_DIFFUSE) != 0u {
        sum += at.base * (1.0 - at.metalness) / PI;
    }
    if (params.path.w & LOBE_SPECULAR) != 0u {
        let f0 = mix(vec3<f32>(at.reflectance), at.base, at.metalness);
        sum += brdf_ggx(toward, at.view, at.normal, at.roughness, f0);
    }
    return sum;
}

// The chance a path takes the specular lobe to leave a surface.
fn specular_share(at: Vertex) -> f32 {
    if params.path.w == LOBE_DIFFUSE {
        return 0.0;
    }
    if params.path.w == LOBE_SPECULAR {
        return 1.0;
    }
    let f0 = luminance(mix(vec3<f32>(at.reflectance), at.base, at.metalness));
    let graze = 1.0 - clamp(dot(at.normal, at.view), 0.0, 1.0);
    let specular = f0 + (1.0 - f0) * graze * graze * graze * graze * graze;
    let diffuse = luminance(at.base) * (1.0 - at.metalness);
    if diffuse <= 0.0 {
        return 1.0;
    }
    return clamp(specular / (specular + diffuse), 0.1, 0.9);
}

// The chance per solid angle that `leave` picks `toward`.
fn leaving_chance(at: Vertex, toward: vec3<f32>, share: f32) -> f32 {
    let facing = dot(at.normal, toward);
    if facing <= 0.0 {
        return 0.0;
    }
    var chance = (1.0 - share) * facing / PI;
    if share > 0.0 {
        // The visible normals' density (Heitz 2018) of the half vector, over
        // its Jacobian. The distribution as `brdf_ggx` computes it, so the
        // two cancel where it is sharpest.
        let alpha = at.roughness * at.roughness;
        let a2 = alpha * alpha;
        let half_vector = normalize(toward + at.view);
        let n_dot_h = clamp(dot(at.normal, half_vector), 0.0, 1.0);
        let n_dot_v = clamp(dot(at.normal, at.view), 0.0, 1.0);
        let denominator = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
        let distribution = a2 / (PI * denominator * denominator);
        chance += share * distribution / (2.0 * (n_dot_v + sqrt(a2 + (1.0 - a2) * n_dot_v * n_dot_v)));
    }
    return chance;
}

// A direction to leave a surface by, from three random numbers.
fn leave(at: Vertex, share: f32, u: vec3<f32>) -> vec3<f32> {
    let basis = axes(at.normal);
    if u.z >= share {
        let radius = sqrt(u.x);
        let angle = 2.0 * PI * u.y;
        return basis * vec3<f32>(radius * cos(angle), radius * sin(angle), sqrt(max(1.0 - u.x, 0.0)));
    }
    // A visible normal (Dupuy and Benyoub 2023): a point of the spherical
    // cap the stretched view sees, then the reflection about it.
    let alpha = at.roughness * at.roughness;
    let view = vec3<f32>(dot(basis[0], at.view), dot(basis[1], at.view), dot(basis[2], at.view));
    let stretched = normalize(vec3<f32>(view.xy * alpha, view.z));
    let angle = 2.0 * PI * u.x;
    let z = (1.0 - u.y) * (1.0 + stretched.z) - stretched.z;
    let across = sqrt(clamp(1.0 - z * z, 0.0, 1.0));
    let cap = vec3<f32>(across * cos(angle), across * sin(angle), z) + stretched;
    let half_vector = normalize(vec3<f32>(cap.xy * alpha, cap.z));
    return basis * (2.0 * dot(view, half_vector) * half_vector - view);
}

// What the ambient and hemisphere rows give a ray that leaves the scene.
fn rows_radiance(direction: vec3<f32>) -> vec3<f32> {
    return params.ambient.rgb
        + mix(params.hemisphere_ground.rgb, params.hemisphere_sky.rgb, 0.5 * direction.y + 0.5);
}

// What the sky's light gives it: its sharpest level.
fn sky_radiance(direction: vec3<f32>) -> vec3<f32> {
    return frame.sky_light.x * textureSampleLevel(sky_specular, sky_sampler, direction, 0.0).rgb;
}

// The sky's directions as the faces of a cube, each axis' face spanned by
// the next two axes: `place` in [-1, 1]².
fn sky_direction(face: u32, place: vec2<f32>) -> vec3<f32> {
    let axis = face / 2u;
    var direction = vec3<f32>(0.0);
    direction[axis] = select(-1.0, 1.0, (face & 1u) == 0u);
    direction[(axis + 1u) % 3u] = place.x;
    direction[(axis + 2u) % 3u] = place.y;
    return direction;
}

// The chance per solid angle that the sky's table picks a direction in
// `texel` at `place` of its face.
fn sky_chance(texel: u32, place: vec2<f32>) -> f32 {
    let side = f32(params.path.z);
    let spread = 1.0 + dot(place, place);
    return environment[texel].entry.z * 0.25 * side * side * spread * sqrt(spread);
}

fn sky_direction_chance(direction: vec3<f32>) -> f32 {
    if params.path.z == 0u {
        return 0.0;
    }
    let size = abs(direction);
    var axis = 0u;
    if size.y > size.x && size.y >= size.z {
        axis = 1u;
    } else if size.z > size.x {
        axis = 2u;
    }
    let place = vec2<f32>(direction[(axis + 1u) % 3u], direction[(axis + 2u) % 3u]) / size[axis];
    let face = 2u * axis + select(1u, 0u, direction[axis] > 0.0);
    let side = params.path.z;
    let texel = min(vec2<u32>(max(0.5 * place + 0.5, vec2<f32>(0.0)) * f32(side)), vec2<u32>(side - 1u));
    return sky_chance((face * side + texel.y) * side + texel.x, place);
}

// What one light row gives a point: the light falling square on a surface
// there, before anything hides it, and where it comes from.
struct RowLight {
    light: vec3<f32>,
    toward: vec3<f32>,
    // How far away it is; `FAR` for a directional light.
    distance: f32,
    is_sun: bool,
};

// As the forward pass has it (`rusty::lighting` `add_light`), but that a
// directional light comes from a disc of the sun's size.
fn row_light(index: u32, position: vec3<f32>, u: vec2<f32>) -> RowLight {
    let light = lights[index];
    let kind = u32(light.color_kind.w);
    let color = light.color_kind.rgb;
    if kind == 2u {
        let basis = axes(-normalize(light.direction_decay.xyz));
        let radius = params.camera.w * sqrt(u.x);
        let angle = 2.0 * PI * u.y;
        let toward = normalize(basis[2] + (basis[0] * cos(angle) + basis[1] * sin(angle)) * radius);
        return RowLight(color * cloud_light(world_equivalent(position), toward), toward, FAR, true);
    }
    if kind != 3u && kind != 4u {
        // Ambient and hemisphere rows are what a ray meets leaving the scene.
        return RowLight(vec3<f32>(0.0), vec3<f32>(0.0, 1.0, 0.0), 0.0, false);
    }
    let to_light = light.position_range.xyz - position;
    let distance = length(to_light);
    let toward = to_light / max(distance, 1e-6);
    var share = distance_attenuation(distance, light.position_range.w, light.direction_decay.w);
    if kind == 4u {
        share *= smoothstep(light.extra.x, light.extra.y, dot(-toward, normalize(light.direction_decay.xyz)));
    }
    return RowLight(color * share, toward, distance, false);
}

// The light rows' light a surface sends on: one row, by what each would send
// were nothing in its way.
fn from_rows(at: Vertex, random: ptr<function, Random>) -> vec3<f32> {
    var total = 0.0;
    var chosen = vec3<f32>(0.0);
    var chosen_weight = 0.0;
    var toward = vec3<f32>(0.0);
    var distance = 0.0;
    var is_sun = false;
    for (var slot = 0u; slot < frame.counts.x; slot++) {
        let u = draw(random);
        let row = row_light(frame.counts.y + slot, at.position, u.xy);
        let facing = dot(at.normal, row.toward);
        if facing <= 0.0 || dot(at.plane, row.toward) <= 0.0 || all(row.light <= vec3<f32>(0.0)) {
            continue;
        }
        let sent = reflectance(at, row.toward) * row.light * facing;
        let weight = luminance(sent);
        if weight <= 0.0 {
            continue;
        }
        total += weight;
        if u.z * total < weight {
            chosen = sent;
            chosen_weight = weight;
            toward = row.toward;
            distance = row.distance;
            is_sun = row.is_sun;
        }
    }
    if total <= 0.0 {
        return vec3<f32>(0.0);
    }
    if is_sun {
        let trans = ray_sun_transmittance(origin_of(at), toward, distance);
        if all(trans <= vec3<f32>(0.0)) {
            return vec3<f32>(0.0);
        }
        return chosen * trans * (total / chosen_weight);
    }
    if !ray_clear(origin_of(at), toward, distance) {
        return vec3<f32>(0.0);
    }
    return chosen * (total / chosen_weight);
}

// The emissive triangles' light a surface sends on, by one point of them.
fn from_triangles(at: Vertex, share: f32, random: ptr<function, Random>) -> vec3<f32> {
    if params.path.y == 0u {
        return vec3<f32>(0.0);
    }
    let u = draw(random);
    var index = min(u32(u.x * f32(params.path.y)), params.path.y - 1u);
    if u.y >= area_lights[index].corner.w {
        index = bitcast<u32>(area_lights[index].edge_a.w);
    }
    let light = area_lights[index];
    // Uniform over the triangle.
    let root = sqrt(u.z);
    let point = light.corner.xyz + light.edge_a.xyz * (root * (1.0 - u.w)) + light.edge_b.xyz * (root * u.w);
    let origin = origin_of(at);
    let ray = point - origin;
    let distance_squared = dot(ray, ray);
    let distance = sqrt(distance_squared);
    if distance <= 0.0 {
        return vec3<f32>(0.0);
    }
    let toward = ray / distance;
    let facing = dot(at.normal, toward);
    // It gives off light both ways, as the ray scene has it.
    let across = abs(dot(normalize(cross(light.edge_a.xyz, light.edge_b.xyz)), toward));
    if facing <= 0.0 || dot(at.plane, toward) <= 0.0 || across <= 1e-6 {
        return vec3<f32>(0.0);
    }
    let chance = light.emission.w * distance_squared / across;
    // Short of the light, which must not hide itself.
    if chance <= 0.0 || !ray_open(origin, toward, distance * (1.0 - 1e-4) - 2.0 * at.offset) {
        return vec3<f32>(0.0);
    }
    let weight = power_heuristic(chance, leaving_chance(at, toward, share));
    return reflectance(at, toward) * light.emission.rgb * (facing * weight / chance);
}

// The sky's light a surface sends on, by one direction of it.
fn from_sky(at: Vertex, share: f32, random: ptr<function, Random>) -> vec3<f32> {
    let side = params.path.z;
    if side == 0u {
        return vec3<f32>(0.0);
    }
    let u = draw(random);
    let texels = 6u * side * side;
    var texel = min(u32(u.x * f32(texels)), texels - 1u);
    if u.y >= environment[texel].entry.x {
        texel = bitcast<u32>(environment[texel].entry.y);
    }
    let within = vec2<u32>(texel % side, (texel / side) % side);
    let place = (vec2<f32>(within) + u.zw) * (2.0 / f32(side)) - 1.0;
    let toward = normalize(sky_direction(texel / (side * side), place));
    let facing = dot(at.normal, toward);
    if facing <= 0.0 || dot(at.plane, toward) <= 0.0 {
        return vec3<f32>(0.0);
    }
    let chance = sky_chance(texel, place);
    if chance <= 0.0 || !ray_open(origin_of(at), toward, FAR) {
        return vec3<f32>(0.0);
    }
    let weight = power_heuristic(chance, leaving_chance(at, toward, share));
    return reflectance(at, toward) * sky_radiance(toward) * (facing * weight / chance);
}

// The surface a ray along `toward` found, `offset` off which the next starts.
fn vertex_of(found: SurfaceHit, toward: vec3<f32>, offset: f32) -> Vertex {
    var at: Vertex;
    at.position = found.position;
    at.plane = found.geometric_normal;
    at.view = -toward;
    at.normal = facing_normal(found.normal, at.view);
    at.base = found.material.base_color;
    at.metalness = found.material.metallic;
    at.roughness = max(found.material.roughness, LEAST_ROUGHNESS);
    at.reflectance = found.material.reflectance;
    at.offset = offset;
    return at;
}

// The first surface of a sample.
struct First {
    // 0: nothing, the pixel shows the background.
    met: bool,
    // An unlit surface, which reflects nothing.
    unlit: bool,
    // The share of its light the water before it keeps.
    kept: vec3<f32>,
    emission: vec3<f32>,
    // The ray scene does not hold it, or holds something before it.
    absent: bool,
    covered: bool,
    vertex: Vertex,
};

fn first_surface(pixel: vec2<u32>) -> First {
    var first: First;
    var at = vec2<i32>(pixel);
    var layer = 0;
    first.kept = vec3<f32>(1.0);
    let blended = textureLoad(surface_base, at, 1, 0);
    if blended.a > 0.5 * (REFERENCE_SURFACE + REFERENCE_THROUGH) {
        first.kept = blended.rgb;
        at += vec2<i32>(round(textureLoad(surface_emission, at, 1, 0).xy));
    } else if blended.a > 0.5 * REFERENCE_SURFACE {
        layer = 1;
    }
    let base = textureLoad(surface_base, at, layer, 0);
    let depth = textureLoad(surface_depth, at, layer, 0);
    let ndc = (vec2<f32>(at) + 0.5) / vec2<f32>(params.view.xy) * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let empty = base.a < 0.5 * REFERENCE_SURFACE || depth_empty(depth);
    // Any depth lies along the same way.
    let clip = params.inverse_view_proj * vec4<f32>(ndc, select(depth, 0.5, empty), 1.0);
    let seen = clip.xyz / clip.w;
    let ray = seen - params.camera.xyz;
    let distance = length(ray);
    let direction = ray / max(distance, 1e-6);
    // The sea is no part the view draws: its rays find it.
    if ray_sea.eye.w > 0.0 {
        let water = ray_closest(params.camera.xyz, direction, select(distance, FAR, empty));
        if water.in_sea {
            first.met = true;
            let found = resolve_bent(water, params.camera.xyz, direction);
            first.vertex = vertex_of(found, direction, ray_start(water, found.position, water.t));
            return first;
        }
    }
    if empty {
        return first;
    }
    first.met = true;
    let emission = textureLoad(surface_emission, at, layer, 0);
    let normal = textureLoad(surface_normal, at, layer, 0);
    first.emission = emission.rgb;
    first.unlit = normal.w < 0.0;
    // The depth buffer places it only so well: the ray scene's own surface
    // about there, when it holds the part, says exactly where it is and the
    // plane it lies in.
    let slack = 2e-3 + 2e-3 * distance;
    // The shift alone first: far from the origin the camera would lose digits
    // to a sum that is taken back.
    let camera = params.camera.xyz + (ray_drawn_at(seen) - seen);
    let start = camera + direction * max(distance - slack, 0.0);
    var vertex: Vertex;
    vertex.view = -direction;
    vertex.normal = facing_normal(normalize(normal.xyz), vertex.view);
    vertex.base = base.rgb;
    vertex.metalness = emission.a;
    vertex.roughness = clamp(normal.w, LEAST_ROUGHNESS, 1.0);
    vertex.reflectance = REFLECTANCE;
    let hit = ray_closest_part(start, direction, 2.0 * slack);
    if hit.hit {
        let surface = resolve_bent(hit, start, direction);
        vertex.position = surface.position;
        vertex.plane = surface.geometric_normal;
        vertex.offset = ray_start(hit, vertex.position, 0.0);
    } else {
        vertex.position = camera + ray;
        vertex.plane = vertex.normal;
        vertex.offset = LEAST_START + UNCERTAIN * largest(abs(seen)) + 5e-4 * distance;
    }
    // Blended surfaces are not in the ray scene by design.
    first.absent = layer == 0 && !hit.hit;
    first.covered = distance > slack && !ray_open(camera, direction, distance - slack);
    first.vertex = vertex;
    return first;
}

// The light a path from `start` brings back, by its parts.
struct Gathered {
    rows: vec3<f32>,
    area: vec3<f32>,
    indirect: vec3<f32>,
};

fn trace(start: Vertex, random: ptr<function, Random>) -> Gathered {
    var gathered: Gathered;
    var at = start;
    var carried = vec3<f32>(1.0);
    for (var surface = 0u; surface < params.path.x; surface++) {
        let share = specular_share(at);
        let rows = carried * from_rows(at, random);
        let area = carried * (from_triangles(at, share, random) + from_sky(at, share, random));
        if surface == 0u {
            gathered.rows += rows;
            gathered.area += area;
        } else {
            gathered.indirect += rows + area;
        }

        let u = draw(random);
        let toward = leave(at, share, u.xyz);
        let facing = dot(at.normal, toward);
        let chance = leaving_chance(at, toward, share);
        if facing <= 0.0 || dot(at.plane, toward) <= 0.0 || chance <= 0.0 {
            break;
        }
        carried *= reflectance(at, toward) * (facing / chance);
        if surface + 1u >= CERTAIN_SURFACES {
            let survives = clamp(largest(carried), 0.05, 0.95);
            if u.w >= survives {
                break;
            }
            carried /= survives;
        }
        if all(carried <= vec3<f32>(0.0)) {
            break;
        }

        let origin = origin_of(at);
        let hit = ray_closest(origin, toward, FAR);
        var met = vec3<f32>(0.0);
        if !hit.hit {
            let weight = power_heuristic(chance, sky_direction_chance(toward));
            met = rows_radiance(toward) + sky_radiance(toward) * weight;
        } else {
            let found = resolve_bent(hit, origin, toward);
            if any(found.emission > vec3<f32>(0.0)) {
                var weight = 1.0;
                // Its lights are triangles: a volume's cells are none of them.
                if found.aimed > 0.0 && !found.masked && !hit.in_volume {
                    let across = max(abs(dot(found.geometric_normal, toward)), 1e-6);
                    let picked = luminance(found.emission) * params.power.x * hit.t * hit.t / across;
                    weight = power_heuristic(chance, picked);
                }
                met = found.emission * weight;
            }
            at = vertex_of(found, toward, ray_start(hit, found.position, hit.t));
        }
        if surface == 0u {
            gathered.area += carried * met;
        } else {
            gathered.indirect += carried * met;
        }
        if !hit.hit {
            break;
        }
    }
    return gathered;
}

// Not a number, or past any: what a device's arithmetic may give, which one
// sample in would spoil a whole mean. Counted, never hidden.
fn broken(v: vec3<f32>) -> bool {
    return !all(v <= vec3<f32>(3e38)) || !all(v >= vec3<f32>(-3e38));
}

@compute @workgroup_size(8, 8, 1)
fn trace_reference(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= params.view.xy) {
        return;
    }
    let first = first_surface(id.xy);
    if !first.met {
        return;
    }
    let slot = (id.y * params.view.x + id.x) * PARTS;
    sums[slot + PART_EMISSION] += vec4<f32>(first.kept * first.emission, 1.0);
    var gathered: Gathered;
    if !first.unlit {
        var random = Random(id.x | (id.y << 16u), params.view.z, 0u);
        gathered = trace(first.vertex, &random);
    }
    let dropped = broken(gathered.rows) || broken(gathered.area) || broken(gathered.indirect);
    if dropped {
        gathered = Gathered(vec3<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0));
    }
    sums[slot + PART_ROWS] += vec4<f32>(first.kept * gathered.rows, select(0.0, 1.0, first.absent));
    sums[slot + PART_AREA] += vec4<f32>(first.kept * gathered.area, select(0.0, 1.0, first.covered));
    sums[slot + PART_INDIRECT] += vec4<f32>(first.kept * gathered.indirect, select(0.0, 1.0, dropped));
}

// Place each emissive triangle in the world, for the host to weigh.
@compute @workgroup_size(64, 1, 1)
fn list_area_lights(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let index = id.y * groups.x * 64u + id.x;
    if index >= params.path.y {
        return;
    }
    let listed = area_lights[index];
    let owner = bitcast<u32>(listed.emission.x);
    let part = ray_parts[owner];
    let triangle = bitcast<u32>(listed.emission.y);
    var corners: array<vec3<f32>, 3>;
    for (var corner = 0u; corner < 3u; corner++) {
        let local = vec4<f32>(part_corner(owner, part, triangle, corner), 1.0);
        corners[corner] = vec3<f32>(dot(listed.corner, local), dot(listed.edge_a, local), dot(listed.edge_b, local));
    }
    area_lights[index] = AreaLight(
        vec4<f32>(corners[0], 0.0),
        vec4<f32>(corners[1] - corners[0], 0.0),
        vec4<f32>(corners[2] - corners[0], select(0.0, 1.0, (part.slots.w & PART_MASKED) != 0u)),
        vec4<f32>(part.emission.rgb, 0.0),
    );
}

// The sky's light at each texel's centre, for the host to weigh.
@compute @workgroup_size(64, 1, 1)
fn list_environment(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let texel = id.y * groups.x * 64u + id.x;
    let side = params.path.z;
    if texel >= 6u * side * side {
        return;
    }
    let within = vec2<u32>(texel % side, (texel / side) % side);
    let place = (vec2<f32>(within) + 0.5) * (2.0 / f32(side)) - 1.0;
    let radiance = sky_radiance(normalize(sky_direction(texel / (side * side), place)));
    environment[texel] = SkyTexel(vec4<f32>(radiance, 0.0));
}
