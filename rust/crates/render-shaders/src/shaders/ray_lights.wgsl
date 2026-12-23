#define_import_path rusty::ray_lights

// The lights a ray may be sent to, listed by render-wgpu (`ray_gi.rs`
// `write_sources`): the light rows, and the parts that glow. Global
// illumination's paths (`ray_gi.wgsl`) sample them all; the traced direct
// light (`ray_direct.wgsl`) sees to the rows itself and samples the parts.

#import rusty::lighting::distance_attenuation
#import rusty::ray::{ray_indices, ray_params, ray_parts}
#import rusty::ray_hit::pooled_vec3
#import rusty::view::lights
#import rusty::volume::{unpack_cell, volume_grid, VolumeHit}
#import rusty::volume_material::volume_surface

const PI_2: f32 = 6.28318531;

// What a light sample is (`LightSample.place`).
const LIGHT_DIRECTION: u32 = 0u;
const LIGHT_POINT: u32 = 1u;
const LIGHT_SPOT: u32 = 2u;
const LIGHT_TRIANGLE: u32 = 3u;
// A voxel cell's face, which gives light one way.
const LIGHT_CELL_FACE: u32 = 4u;

// A light to sample.
struct LightSource {
    // x: the light row's index, or an emissive part's id; y: the part's
    // triangles, 0 for a light row; w: 1 for a voxel volume, whose y counts
    // its glowing faces and z is their first in the pass's list of them.
    kind: vec4<u32>,
    // An emissive part's world transform, by rows: a volume's from its cells.
    row_x: vec4<f32>,
    row_y: vec4<f32>,
    row_z: vec4<f32>,
};

// A point on (or direction to) a light, chosen apart from any shading point.
struct LightSample {
    // xyz: the point, or the direction toward it; w: `LIGHT_*`.
    place: vec4<f32>,
    // rgb: what it gives, as its kind counts it; a: one over the chance of
    // this sample (in area measure for a triangle).
    radiance: vec4<f32>,
    // xyz: a triangle's normal or a spot's axis; w: a point's range.
    axis: vec4<f32>,
    // x, y: a spot's cosines; z: a point's decay exponent.
    falloff: vec4<f32>,
};

fn luminance(color: vec3<f32>) -> f32 {
    return dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn rand_u(state: ptr<function, u32>) -> u32 {
    *state = *state * 747796405u + 2891336453u;
    let word = ((*state >> ((*state >> 28u) + 4u)) ^ *state) * 277803737u;
    return (word >> 22u) ^ word;
}

// In [0, 1), of 24 bits: all 32 round up to 1, which picks a lobe of no weight
// and divides by it.
fn rand_f(state: ptr<function, u32>) -> f32 {
    return f32(rand_u(state) >> 8u) / 16777216.0;
}

fn rand_vec2f(state: ptr<function, u32>) -> vec2<f32> {
    let x = rand_f(state);
    return vec2<f32>(x, rand_f(state));
}

fn rand_range_u(n: u32, state: ptr<function, u32>) -> u32 {
    return rand_u(state) % n;
}

// A basis around `z`: tangent, bitangent, `z`.
fn orthonormalize(z: vec3<f32>) -> mat3x3<f32> {
    let sign = select(-1.0, 1.0, z.z >= 0.0);
    let a = -1.0 / (sign + z.z);
    let b = z.x * z.y * a;
    return mat3x3<f32>(
        vec3<f32>(1.0 + sign * z.x * z.x * a, sign * b, -sign * z.x),
        vec3<f32>(b, sign + z.y * z.y * a, -z.y),
        z,
    );
}

// One sample of a light row or an emissive mesh, its chance of being picked
// left to the caller. Light rows follow `rusty::lighting::add_light`.
fn sample_source(source: LightSource, rng: ptr<function, u32>) -> LightSample {
    if source.kind.y > 0u {
        let triangle = rand_range_u(source.kind.y, rng);
        return sample_triangle(source, triangle, rand_vec2f(rng));
    }
    let light = lights[source.kind.x];
    let kind = u32(light.color_kind.w);
    let color = vec4<f32>(light.color_kind.rgb, 1.0);
    if kind == 2u {
        let toward = -normalize(light.direction_decay.xyz);
        let basis = orthonormalize(toward);
        let random = rand_vec2f(rng);
        let radius = ray_params.shape.x * sqrt(random.x);
        let angle = PI_2 * random.y;
        let direction = normalize(toward + (basis[0] * cos(angle) + basis[1] * sin(angle)) * radius);
        return LightSample(vec4<f32>(direction, f32(LIGHT_DIRECTION)), color, vec4<f32>(0.0), vec4<f32>(0.0));
    }
    let spot = select(LIGHT_POINT, LIGHT_SPOT, kind == 4u);
    return LightSample(
        vec4<f32>(light.position_range.xyz, f32(spot)),
        color,
        vec4<f32>(normalize(light.direction_decay.xyz), light.position_range.w),
        vec4<f32>(light.extra.x, light.extra.y, light.direction_decay.w, 0.0),
    );
}

// The point of an emissive part's `triangle` that two numbers in [0, 1) pick,
// uniform over it, as one of any of its triangles.
fn sample_triangle(source: LightSource, triangle: u32, numbers: vec2<f32>) -> LightSample {
    let part = ray_parts[source.kind.x];
    let first = part.slots.x + triangle * 3u;
    var corners: array<vec3<f32>, 3>;
    for (var corner = 0u; corner < 3u; corner++) {
        let local = vec4<f32>(pooled_vec3(part.slots.y + ray_indices[first + corner], 0u), 1.0);
        corners[corner] = vec3<f32>(dot(source.row_x, local), dot(source.row_y, local), dot(source.row_z, local));
    }
    var random = numbers;
    if random.x + random.y > 1.0 {
        random = 1.0 - random;
    }
    let along = corners[1] - corners[0];
    let across = corners[2] - corners[0];
    let edges = cross(along, across);
    let area = length(edges);
    return LightSample(
        vec4<f32>(corners[0] + along * random.x + across * random.y, f32(LIGHT_TRIANGLE)),
        vec4<f32>(part.emission.rgb, f32(source.kind.y) * 0.5 * area),
        vec4<f32>(edges / max(area, 1e-12), 0.0),
        vec4<f32>(0.0),
    );
}

// The point of a voxel volume's glowing face that two numbers in [0, 1) pick,
// as one of any of its faces, with the light a ray that meets it there finds
// (`resolve_volume`). `listed` is the face, from the pass's list of them
// (render-wgpu `volumes.rs` `GlowingFace`).
fn sample_cell_face(source: LightSource, listed: vec2<u32>, numbers: vec2<f32>) -> LightSample {
    let part = ray_parts[source.kind.x];
    let axis = (listed.y & 7u) >> 1u;
    let up = (listed.y & 1u) == 0u;
    let u = (axis + 1u) % 3u;
    let v = (axis + 2u) % 3u;
    let cell = unpack_cell(listed.x);
    var point = vec3<f32>(cell);
    point[axis] += select(0.0, 1.0, up);
    point[u] += numbers.x;
    point[v] += numbers.y;
    let side = select(-1.0, 1.0, up);
    var normal = vec3<f32>(0.0);
    normal[axis] = side;
    let still = vec3<f32>(0.0);
    let hit = VolumeHit(true, cell, axis, side, 0.0, point, listed.y >> 3u, false, false);
    let emission = volume_surface(volume_grid(part.slots), hit, normal, still, still, part.tile.xyz).surface.emission;
    let place = vec4<f32>(point, 1.0);
    let edge_u = vec3<f32>(source.row_x[u], source.row_y[u], source.row_z[u]);
    let edge_v = vec3<f32>(source.row_x[v], source.row_y[v], source.row_z[v]);
    let out = vec3<f32>(source.row_x[axis], source.row_y[axis], source.row_z[axis]) * side;
    let edges = cross(edge_u, edge_v);
    let area = length(edges);
    return LightSample(
        vec4<f32>(dot(source.row_x, place), dot(source.row_y, place), dot(source.row_z, place), f32(LIGHT_CELL_FACE)),
        vec4<f32>(emission, f32(source.kind.y) * area),
        vec4<f32>(edges * (sign(dot(edges, out)) / max(area, 1e-12)), 0.0),
        vec4<f32>(0.0),
    );
}

struct LightContribution {
    radiance: vec3<f32>,
    inverse_pdf: f32,
    // In solid angle, for rays that can also hit the light.
    inverse_solid_angle_pdf: f32,
    wi: vec3<f32>,
    brdf_rays_can_hit: bool,
};

// What `sample` gives a surface at `origin`. A light row's colour is the
// irradiance it gives, as the forward pass counts it; a triangle's the
// radiance it leaves with.
fn light_contribution(sample: LightSample, origin: vec3<f32>) -> LightContribution {
    let kind = u32(sample.place.w);
    let inverse_pdf = sample.radiance.a;
    if kind == LIGHT_DIRECTION {
        return LightContribution(sample.radiance.rgb, inverse_pdf, 0.0, sample.place.xyz, false);
    }
    let ray = sample.place.xyz - origin;
    let away = length(ray);
    let wi = ray / max(away, 1e-6);
    if kind == LIGHT_TRIANGLE || kind == LIGHT_CELL_FACE {
        let away_from = dot(wi, sample.axis.xyz);
        let cos_light = select(abs(away_from), max(-away_from, 0.0), kind == LIGHT_CELL_FACE);
        let squared = max(away * away, 1e-6);
        return LightContribution(
            sample.radiance.rgb * cos_light / squared,
            inverse_pdf,
            inverse_pdf * cos_light / squared,
            wi,
            true,
        );
    }
    var attenuation = distance_attenuation(away, sample.axis.w, sample.falloff.z);
    if kind == LIGHT_SPOT {
        attenuation *= smoothstep(sample.falloff.x, sample.falloff.y, dot(-wi, sample.axis.xyz));
    }
    return LightContribution(sample.radiance.rgb * attenuation, inverse_pdf, 0.0, wi, false);
}

fn empty_light() -> LightSample {
    return LightSample(vec4<f32>(0.0, 1.0, 0.0, f32(LIGHT_DIRECTION)), vec4<f32>(0.0), vec4<f32>(0.0), vec4<f32>(0.0));
}
