#define_import_path rusty::ray_lights

// The lights a ray may be sent to: the light rows, and what glows, which
// render-wgpu lists (`ray_glow.rs`). Global illumination's paths
// (`ray_gi.wgsl`) sample both; the traced direct light (`ray_direct.wgsl`)
// sees to the rows itself. Points of what glows are picked ahead of either
// (`ray_glow.wgsl`), into tiles both read.

#import rusty::clouds::cloud_light
#import rusty::lighting::distance_attenuation
#import rusty::ray::{glow_light, glow_toward, ray_params}
#import rusty::view::{lights, world_equivalent}

const PI_2: f32 = 6.28318531;

// What a light's place is (`LightContribution.place`).
const LIGHT_DIRECTION: u32 = 0u;
const LIGHT_POINT: u32 = 1u;
const LIGHT_GLOW: u32 = 2u;

// Something that glows: a mesh, or a voxel volume's faces of one material.
struct GlowSource {
    // x: the part; y: its triangles or faces; z: the first word of theirs in
    // `glow_pieces`; w: 1 for a volume.
    kind: vec4<u32>,
    // x: where its share of the aim starts, from 0 to 1; y: that share; z:
    // where a triangle faces as its corners turn, 1 out of a closed mesh and
    // -1 into it, 0 where both its sides may be seen; w: 1 for a mesh with no
    // gap to see its inside through.
    share: vec4<f32>,
    // The box its part is in.
    low: vec4<f32>,
    high: vec4<f32>,
    // Its world transform, by rows: a volume's from its cells.
    row_x: vec4<f32>,
    row_y: vec4<f32>,
    row_z: vec4<f32>,
};

@group(2) @binding(1) var<storage, read> glow_tiles: array<GlowSample>;
@group(2) @binding(2) var<storage, read> glow_sources: array<GlowSource>;

// What the far side of a closed part counts from outside where a gap may show
// it: mostly it hides behind the near one.
const FAR_SIDE: f32 = 0.05;

// A point of what glows, as a tile keeps it (`ray_glow.wgsl`).
struct GlowSample {
    place: vec3<f32>,
    // Over its chance of being picked, in area.
    inverse_pdf: f32,
    // The way its face faces, out of a part that closes on itself, and the
    // radiance it leaves with (`rusty::ray` `glow_words`).
    faces: u32,
    radiance: u32,
    // `GLOW_*`.
    kind: u32,
    // How likely a path that finds the point takes it to be aimed at, per
    // square metre (`rusty::ray_hit` `aimed_at`).
    aimed: f32,
};

// What of a point's far side shows. A voxel's face: none.
const GLOW_FACE: u32 = 0u;
// Both sides alike.
const GLOW_SHEET: u32 = 1u;
// A closed part's, by its source's place from here on: all of it from in the
// part's box, next to none or none from outside.
const GLOW_CLOSED: u32 = 2u;

const GLOW_TILES: u32 = 128u;
const GLOW_TILE_SAMPLES: u32 = 1024u;

// Where the `sample`th of a tile's samples is kept: those a pixel reads, evenly
// far apart in the tile, lie side by side.
fn glow_place(tile: u32, sample: u32) -> u32 {
    return tile * GLOW_TILE_SAMPLES + ((sample & 31u) << 5u) + (sample >> 5u);
}

// The sample of `tile` that `aim`, in [0, 1), picks: a tile's are spread evenly
// over all that glows, in the order it is listed.
fn glow_sample(tile: u32, aim: f32) -> GlowSample {
    return glow_tiles[glow_place(tile, min(u32(aim * f32(GLOW_TILE_SAMPLES)), GLOW_TILE_SAMPLES - 1u))];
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

// A light seen from a place.
struct LightContribution {
    // xyz: the point it is at, or the direction toward it; w: `LIGHT_*`.
    place: vec4<f32>,
    wi: vec3<f32>,
    // What it gives a surface there that faces it, over its chance of being
    // picked by `inverse_pdf`: one light row, or in area a point of what glows.
    radiance: vec3<f32>,
    inverse_pdf: f32,
    // In solid angle, for a light a path may find by itself, 0 for others: what
    // such a path takes the chance of the point to be.
    inverse_solid_angle_pdf: f32,
    // What it counts beside others for its place on its own part, 1 where
    // nothing is known against it.
    counts: f32,
};

// What clouds let through of the last directional row drawn for a place. A
// place draws its rows in their order, so each is asked for once.
struct CloudShade {
    row: u32,
    light: f32,
};

// Of no row yet.
const CLOUDS_UNASKED: CloudShade = CloudShade(0xffffffffu, 1.0);

// A light row seen from `origin`: its colour is the irradiance it gives, as
// `rusty::lighting::add_light` counts it. The sun is a point of its disc, and
// clouds shade it: `shade` is `origin`'s.
fn row_contribution(
    row: u32,
    origin: vec3<f32>,
    shade: ptr<function, CloudShade>,
    rng: ptr<function, u32>,
) -> LightContribution {
    let light = lights[row];
    let kind = u32(light.color_kind.w);
    if kind == 2u {
        let toward = -normalize(light.direction_decay.xyz);
        let basis = orthonormalize(toward);
        let random = rand_vec2f(rng);
        let radius = ray_params.shape.x * sqrt(random.x);
        let angle = PI_2 * random.y;
        let direction = normalize(toward + (basis[0] * cos(angle) + basis[1] * sin(angle)) * radius);
        if (*shade).row != row {
            *shade = CloudShade(row, cloud_light(world_equivalent(origin), toward));
        }
        let color = light.color_kind.rgb * (*shade).light;
        return LightContribution(vec4<f32>(direction, f32(LIGHT_DIRECTION)), direction, color, 1.0, 0.0, 1.0);
    }
    let ray = light.position_range.xyz - origin;
    let away = length(ray);
    let wi = ray / max(away, 1e-6);
    var attenuation = distance_attenuation(away, light.position_range.w, light.direction_decay.w);
    if kind == 4u {
        attenuation *= smoothstep(light.extra.x, light.extra.y, dot(-wi, normalize(light.direction_decay.xyz)));
    }
    let place = vec4<f32>(light.position_range.xyz, f32(LIGHT_POINT));
    return LightContribution(place, wi, light.color_kind.rgb * attenuation, 1.0, 0.0, 1.0);
}

// A point of what glows seen from `origin`.
fn glow_contribution(sample: GlowSample, origin: vec3<f32>) -> LightContribution {
    let ray = sample.place - origin;
    let squared = max(dot(ray, ray), 1e-6);
    let wi = ray / sqrt(squared);
    // How much of it faces away from there.
    let away = dot(wi, glow_toward(sample.faces));
    var counts = 1.0;
    if away > 0.0 && sample.kind == GLOW_FACE {
        counts = 0.0;
    } else if away > 0.0 && sample.kind >= GLOW_CLOSED {
        // None where the part has no gap: the ray there stops a little short,
        // and past an edge would not tell.
        let source = glow_sources[sample.kind - GLOW_CLOSED];
        if any(origin < source.low.xyz) || any(origin > source.high.xyz) {
            counts = select(FAR_SIDE, 0.0, source.share.w != 0.0);
        }
    }
    let cosine = abs(away);
    return LightContribution(
        vec4<f32>(sample.place, f32(LIGHT_GLOW)),
        wi,
        glow_light(sample.radiance) * cosine / squared,
        sample.inverse_pdf,
        cosine / (squared * sample.aimed),
        counts,
    );
}

// Whether paths find a light by themselves.
fn paths_find(light: LightContribution) -> bool {
    return u32(light.place.w) == LIGHT_GLOW;
}
