// Adapted from Bevy's bevy_solari (https://github.com/bevyengine/bevy, MIT OR
// Apache-2.0), commit 84e2d2cc5: `world_cache_query`,
// `world_cache_compact`, `world_cache_update`, `initial_path`, `no_restir` and
// `resolve_dlss_rr_textures` in `realtime/`, `sampling` and `brdf` in `scene/`.
//
// Ray-traced global illumination (render-wgpu `ray_gi.rs`): the light a world
// view's opaque surfaces receive from everything but what the forward pass
// lit them with directly. Each frame points are picked of what glows
// (`ray_glow.wgsl`), which paths aim at beside the light rows, the world cache
// (a hash grid of irradiance and its mean direction over the surfaces the
// paths reach) decays, compacts and updates, and each pixel of a checkerboard
// traces one path from the view's depth and guides, ending in the cache where
// a wide lobe allows it. A pixel's first lobe is chosen from its guides and its
// light kept apart: `ray_gi_composite.wgsl` scales the diffuse by the diffuse
// albedo and the specular by the specular albedo.
//
// A path also writes what Ray Reconstruction reads: on a smooth surface the
// motion of what it reflects, and on a mirror the surface the mirror chain
// ends on, in place of the mirror (primary surface replacement). The
// composite keeps the world's own guides, and `resolve_guides` merges depth
// and motion once the world's blended parts have drawn.
//
// The ambient and hemisphere rows are what a ray meets when it leaves the
// scene, and a leaf does not stop them: a ray that hits a masked part still
// meets them if nothing solid stands beyond it (`rows_past_leaves`). They stand
// for light a canopy scatters down, which its few layers of dark leaves
// would not carry as a path; a cave keeps them out, plants and all.

#import rusty::lighting::{any_fog, brdf_ggx, environment_brdf, fog_share_of}
#import rusty::motion::{previous_pixel_from, previous_pixel_toward}
#import rusty::depth::depth_empty
#import rusty::ray::{folded_direction, ray_clear, ray_closest, ray_drawn_at, ray_lift, ray_past_leaves, ray_parts, ray_sun_transmittance, unfolded_direction, RayHit}
#import rusty::ray_hit::{luminance, resolve_hit, straight_reflectance, HitMaterial, SurfaceHit, REFLECTANCE}
#import rusty::ray_lights::{glow_contribution, glow_sample, orthonormalize, paths_find, rand_f, rand_range_u, rand_vec2f, row_contribution, CloudShade, LightContribution, CLOUDS_UNASKED, GLOW_TILES, LIGHT_DIRECTION, LIGHT_GLOW}
#import rusty::view::{frame, sky_specular, sky_sampler}

const PI: f32 = 3.14159265;
const PI_2: f32 = 6.28318531;

struct GiParams {
    // Places from the camera, by the view's clip space.
    inverse_view_proj: mat4x4<f32>,
    view_proj: mat4x4<f32>,
    // xyz: the camera; w unused.
    camera: vec4<f32>,
    // The viewport's origin and size, pixels.
    viewport: vec4<u32>,
    // x: the frame's random seed; y: the light rows a path samples; z: 1 to
    // start the cache's history again; w: the sources among what glows.
    state: vec4<u32>,
    // The ambient rows' radiance, and the hemisphere rows' above and below,
    // which a ray that leaves the scene meets.
    ambient: vec4<f32>,
    hemisphere_sky: vec4<f32>,
    hemisphere_ground: vec4<f32>,
};

// What reaches a surface: its irradiance, and `toward`, the mean direction it
// comes from weighted by its luminance, as long as that luminance if it all
// comes from one side and shorter the wider it is spread.
struct Arriving {
    light: vec3<f32>,
    toward: vec3<f32>,
    // Whether the cache had any for the place yet.
    known: bool,
};

// `Arriving` as it is read and passed on: its direction over its luminance,
// and over 127 the samples it is the mean of, in snorm8.
struct Light {
    light: vec3<f32>,
    toward: u32,
};

// Where a cell takes its light, and `folded_direction` of the normal there.
struct Place {
    position: vec3<f32>,
    normal: u32,
};

// A cell's place, and `Arriving.toward`, which its light's own copy is too
// coarse to be blended in.
struct Cell {
    place: Place,
    toward: vec3<f32>,
};

// `ray_gi.rs` CACHE_BYTES counts these.
struct WorldCache {
    checksums: array<atomic<u32>, WORLD_CACHE_SIZE>,
    // The frames a cell has left above LIFE_SHIFT, and below it the highest
    // claim to its place since it last moved, 0 for none.
    life: array<atomic<u32>, WORLD_CACHE_SIZE>,
    lights: array<Light, WORLD_CACHE_SIZE>,
    cells: array<Cell, WORLD_CACHE_SIZE>,
    luminance_deltas: array<f32, WORLD_CACHE_SIZE>,
    active_cells_new_light: array<Light, WORLD_CACHE_SIZE>,
    a: array<u32, WORLD_CACHE_SIZE>,
    b: array<u32, 1024>,
    active_cell_indices: array<u32, WORLD_CACHE_SIZE>,
    active_cells_count: u32,
    // Where the rays ended that had the highest claim to their cell when they
    // came, each claim's own: first the paths', then those of the cells' rays.
    claimed: array<Place, PATH_CLAIMS + CELL_CLAIMS>,
};

@group(1) @binding(0) var depth: texture_depth_2d;
@group(1) @binding(1) var diffuse_guide: texture_2d<f32>;
@group(1) @binding(2) var specular_guide: texture_2d<f32>;
@group(1) @binding(3) var normal_guide: texture_2d<f32>;
@group(1) @binding(4) var irradiance_out: texture_storage_2d<rgba16float, write>;
@group(1) @binding(5) var specular_out: texture_storage_2d<rgba16float, write>;
// x, y: the motion of what the pixel reflects; z: the depth a mirror's
// replacing surface stands at; w: `GUIDE_*`.
@group(1) @binding(6) var guide_record_out: texture_storage_2d<rgba32float, write>;
@group(1) @binding(7) var<uniform> params: GiParams;
// What Ray Reconstruction reads for the world's guides.
@group(1) @binding(8) var diffuse_out: texture_storage_2d<rgba8unorm, write>;
@group(1) @binding(9) var specular_guide_out: texture_storage_2d<rgba8unorm, write>;
@group(1) @binding(10) var normal_out: texture_storage_2d<rgba16float, write>;
@group(1) @binding(11) var<storage, read> previous_models: array<mat4x4<f32>>;
@group(2) @binding(0) var<storage, read_write> world_cache: WorldCache;
// What glows is at 1 and 2 (`rusty::ray_lights`).
// The light rows a path samples: all but the ambient and hemisphere ones.
@group(2) @binding(3) var<storage, read> sampled_rows: array<u32>;
@group(3) @binding(0) var<storage, read_write> active_cells_dispatch: vec3<u32>;
// `resolve_guides`, which binds nothing else.
@group(3) @binding(1) var resolve_depth: texture_depth_2d;
@group(3) @binding(2) var resolve_motion: texture_2d<f32>;
@group(3) @binding(3) var resolve_record: texture_2d<f32>;
@group(3) @binding(4) var resolve_normal: texture_2d<f32>;
@group(3) @binding(5) var motion_out: texture_storage_2d<rgba16float, write>;
@group(3) @binding(6) var depth_out: texture_storage_2d<r32float, write>;
@group(3) @binding(7) var specular_motion_out: texture_storage_2d<rgba16float, write>;
@group(3) @binding(8) var<uniform> resolve_params: GiParams;

const WORLD_CACHE_SIZE: u32 = 1048576u;
const PATH_CLAIMS: u32 = 1048576u;
const CELL_CLAIMS: u32 = 262144u;

const RAY_T_MAX: f32 = 100000.0;
// The lobe width of the smoothest surface the world pass draws
// (`world.wgsl` holds roughness to 0.0525): what counts as a mirror.
const MIRROR_ROUGHNESS_THRESHOLD: f32 = 0.0028;
const MAX_BOUNCES: u32 = 3u;
const PRIMARY_DI_SAMPLES: u32 = 8u;
const SECONDARY_DI_SAMPLES: u32 = 4u;
// The least chance a path has to start on a primary surface's specular lobe.
// What it finds counts by one over that: at a matt green's own share of an
// eighth, a bright place met there stands out as a white pixel.
const LEAST_SPECULAR_SHARE: f32 = 0.25;
const CACHE_TERMINATION_MIN_SOLID_ANGLE: f32 = PI;
// A metal smoother than this throws a patch of light that one mean direction
// in the cache would blur: a path walks on from the first it meets.
const SHINY_ROUGHNESS: f32 = 0.3;

// What a pixel's guide record holds.
const GUIDE_NONE: f32 = 0.0;
const GUIDE_SPECULAR_MOTION: f32 = 1.0;
const GUIDE_REPLACED: f32 = 2.0;
// A surface is replaced outright only when nearly all its reflectance leaves
// through the delta lobe.
const FULL_REPLACEMENT_FRACTION: f32 = 0.9;
// How far a reflector's virtual image may shift between neighbouring pixels,
// as a share of the virtual distance, before it counts as too curved.
const MAX_VIRTUAL_DEPTH_JITTER: f32 = 0.002;
// What a flat surface's normals measure between neighbours in half floats.
const NORMAL_QUANTIZATION_FLOOR: f32 = 0.002;
// The lobe width below which a surface's reflection has motion of its own.
const SPECULAR_MOTION_ALPHA: f32 = 0.0625;

// Frames a cell lives for without being queried, and the attempts to find a
// cell past a hash collision.
const WORLD_CACHE_CELL_LIFETIME: u32 = 10u;
const LIFE_SHIFT: u32 = 28u;
// A claim's draw stands above which of the frame's claims it is.
const DRAW_SHIFT: u32 = 20u;
const WORLD_CACHE_MAX_SEARCH_STEPS: u32 = 3u;
const WORLD_CACHE_EMPTY_CELL: u32 = 0u;
const WORLD_CACHE_MAX_TEMPORAL_SAMPLES: f32 = 32.0;
const WORLD_CACHE_DIRECT_LIGHT_SAMPLES: u32 = 32u;
const WORLD_CACHE_MAX_GI_RAY_DISTANCE: f32 = 50.0;
const WORLD_CACHE_CELL_UPDATES_SOFT_TARGET: f32 = 40000.0;
const WORLD_CACHE_BASE_CELL_SIZE: f32 = 0.15;
const WORLD_CACHE_LOD_SCALE: f32 = 15.0;

// About the normal's own axes: the shorter way, a point of the unit sphere added
// to the normal, is no direction where the point cancels the normal.
fn sample_cosine_hemisphere(normal: vec3<f32>, rng: ptr<function, u32>) -> vec3<f32> {
    let random = rand_vec2f(rng);
    let radius = sqrt(random.x);
    let phi = PI_2 * random.y;
    return orthonormalize(normal) * vec3<f32>(radius * cos(phi), radius * sin(phi), sqrt(1.0 - random.x));
}

fn power_heuristic(f: f32, g: f32) -> f32 {
    let f2 = f * f;
    if f2 == 0.0 {
        return 0.0;
    }
    return 1.0 / (1.0 + g * g / f2);
}

// How near a point or spot light nothing hides it: what shows it stands there.
const LAMP_SIZE: f32 = 0.02;

// Coloured visibility of `place` (a point, or a direction when
// `LIGHT_DIRECTION`) from `origin`.
fn trace_visibility(origin: vec3<f32>, place: vec4<f32>) -> vec3<f32> {
    if u32(place.w) == LIGHT_DIRECTION {
        return ray_sun_transmittance(origin, place.xyz, RAY_T_MAX);
    }
    let ray = place.xyz - origin;
    let away = length(ray);
    let direction = ray / max(away, 1e-6);
    // Short of the light: an emissive part must not hide itself. A part's far
    // side shines away from here and is lit like any other, so the ray
    // stops only just short, and a thin lamp's near side still hides it.
    let reach = select(away - LAMP_SIZE, 0.999 * away - 0.001, u32(place.w) == LIGHT_GLOW);
    if reach <= 0.0 {
        return vec3<f32>(0.0);
    }
    return vec3<f32>(select(0.0, 1.0, ray_clear(origin, direction, reach)));
}

// What the ambient and hemisphere rows give a ray along `direction`.
fn rows_radiance(direction: vec3<f32>) -> vec3<f32> {
    return params.ambient.rgb
        + mix(params.hemisphere_ground.rgb, params.hemisphere_sky.rgb, 0.5 * direction.y + 0.5);
}

// What the rows give a ray from `origin` that a leaf stopped.
fn rows_past_leaves(origin: vec3<f32>, direction: vec3<f32>) -> vec3<f32> {
    let rows = rows_radiance(direction);
    if all(rows == vec3<f32>(0.0)) || !ray_past_leaves(origin, direction) {
        return vec3<f32>(0.0);
    }
    return rows;
}

// What a ray that leaves the scene meets: the sky at its sharpest. Its rougher
// levels are a lobe's mean already, the ground's side of the horizon in it,
// and the rays' own mean would take that dark in a second time.
fn sky_radiance(direction: vec3<f32>) -> vec3<f32> {
    var radiance = rows_radiance(direction);
    if frame.sky_light.x > 0.0 {
        radiance += frame.sky_light.x * textureSampleLevel(sky_specular, sky_sampler, direction, 0.0).rgb;
    }
    return radiance;
}

fn get_cell_size(world_position: vec3<f32>, rng: ptr<function, u32>) -> f32 {
    let camera_distance = distance(params.camera.xyz, world_position) / WORLD_CACHE_LOD_SCALE;
    let lod_f = log2(1.0 + camera_distance);
    let lod_fract = fract(lod_f);
    let lod = floor(lod_f) + select(0.0, 1.0, rand_f(rng) < lod_fract * lod_fract * lod_fract);
    return WORLD_CACHE_BASE_CELL_SIZE * exp2(lod);
}

fn pcg_hash(input: u32) -> u32 {
    let state = input * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

fn iqint_hash(input: u32) -> u32 {
    let n = (input << 13u) ^ input;
    return n * (n * n * 15731u + 789221u) + 1376312589u;
}

fn compute_key(position: vec3<u32>, normal: vec3<u32>) -> u32 {
    var key = pcg_hash(position.x);
    key = pcg_hash(key + position.y);
    key = pcg_hash(key + position.z);
    key = pcg_hash(key + normal.x);
    key = pcg_hash(key + normal.y);
    key = pcg_hash(key + normal.z);
    return key & (WORLD_CACHE_SIZE - 1u);
}

fn compute_checksum(position: vec3<u32>, normal: vec3<u32>) -> u32 {
    var key = iqint_hash(position.x);
    key = iqint_hash(key + position.y);
    key = iqint_hash(key + position.z);
    key = iqint_hash(key + normal.x);
    key = iqint_hash(key + normal.y);
    key = iqint_hash(key + normal.z);
    // 0 is an empty cell.
    return max(key, 1u);
}

fn packed(light: vec3<f32>, toward: vec3<f32>, samples: f32) -> Light {
    return Light(light, pack4x8snorm(vec4<f32>(toward / max(luminance(light), 1e-6), samples / 127.0)));
}

fn samples_of(held: Light) -> f32 {
    return unpack4x8snorm(held.toward).w * 127.0;
}

fn arriving(held: Light) -> Arriving {
    return Arriving(held.light, unpack4x8snorm(held.toward).xyz * luminance(held.light), held.toward != 0u);
}

// The claim of a frame's ray `at` to the place of the cell it ends in, by how
// much of the cell's light it carries on: one of them says where the cell takes
// its next light, whichever draws the highest, each as likely as it carries
// much. Over the frames the cell holds what they bring back.
fn claim_of(at: u32, carried: f32, rng: ptr<function, u32>) -> u32 {
    let drawn = carried / -log(clamp(rand_f(rng), 1e-7, 0.9999999));
    // A float's bits have its order: eighths of a doubling, from 2^-12 on. Of
    // two that draw alike the lowest bits of `at` choose, not where it is in
    // the picture.
    let draw = clamp(i32(bitcast<u32>(drawn) >> DRAW_SHIFT) - ((127 - 12) << 3u), 1, 255);
    return (u32(draw) << DRAW_SHIFT) | (reverseBits(at) >> (32u - DRAW_SHIFT));
}

// That of a path traced for a pixel, 0 for none: a pair of pixels makes one,
// and in a view of more pairs than there are claims they take turns.
fn path_claim(pixel: vec2<u32>, carried: f32, rng: ptr<function, u32>) -> u32 {
    let wide = (params.viewport.z + 1u) / 2u;
    let pair = pixel.y * wide + pixel.x / 2u;
    let turns = (wide * params.viewport.w + PATH_CLAIMS - 1u) / PATH_CLAIMS;
    let turn = params.state.x >> 1u;
    if ((pixel.x ^ pixel.y ^ turn) & 1u) != 0u || pair % turns != turn % turns || carried <= 0.0 {
        return 0u;
    }
    return claim_of(pair / turns, carried, rng);
}

// Which of `claimed` the highest claim to a cell is of, by the frames it gave
// the cell to live: no cell's ray gives as many as a path.
fn claimed_at(claim: u32, frames: u32) -> u32 {
    return (reverseBits(claim) >> (32u - DRAW_SHIFT)) + select(PATH_CLAIMS, 0u, frames == WORLD_CACHE_CELL_LIFETIME);
}

// The light the cache holds around a surface, its cell kept alive for
// `cell_lifetime` frames; a cell not there yet starts here, not known yet.
// `claim`: the asking ray's, 0 for none. Many may end in a cell at once, so
// only the cell itself moves, at the start of the next frame.
fn query_world_cache(
    world_position_in: vec3<f32>,
    world_normal: vec3<f32>,
    cell_lifetime: u32,
    claim: u32,
    rng: ptr<function, u32>,
) -> Arriving {
    let none = Arriving(vec3<f32>(0.0), vec3<f32>(0.0), false);
    var world_position = world_position_in;
    var cell_size = get_cell_size(world_position, rng);
    // Blurs the cache, so it does not read as a grid.
    let basis = orthonormalize(world_normal);
    let offset = (rand_vec2f(rng) * 2.0 - 1.0) * cell_size * 0.5;
    world_position += offset.x * basis[0] + offset.y * basis[1];
    cell_size = get_cell_size(world_position, rng);

    let position = bitcast<vec3<u32>>(vec3<i32>(floor(world_position / cell_size + 0.0001)));
    let normal = bitcast<vec3<u32>>(vec3<i32>(floor(world_normal + 0.0001)));
    var key = compute_key(position, normal);
    let checksum = compute_checksum(position, normal);
    let life = (cell_lifetime << LIFE_SHIFT) | claim;
    let place = Place(world_position_in, pack2x16snorm(folded_direction(world_normal)));
    for (var step = 0u; step < WORLD_CACHE_MAX_SEARCH_STEPS; step++) {
        let cas = atomicCompareExchangeWeak(&world_cache.checksums[key], WORLD_CACHE_EMPTY_CELL, checksum);
        if cas.exchanged || cas.old_value == checksum {
            if atomicMax(&world_cache.life[key], life) < life && claim != 0u {
                world_cache.claimed[claimed_at(claim, cell_lifetime)] = place;
            }
            if cas.exchanged {
                world_cache.cells[key].place = place;
                return none;
            }
            return arriving(world_cache.lights[key]);
        }
        key = (key + 1u) & (WORLD_CACHE_SIZE - 1u);
    }
    return none;
}

var<workgroup> w1: array<u32, 1024>;
var<workgroup> w2: array<u32, 1024>;

@compute @workgroup_size(1024, 1, 1)
fn decay_world_cache(@builtin(global_invocation_id) id: vec3<u32>) {
    let life = atomicLoad(&world_cache.life[id.x]);
    if life > 0u {
        let frames = life >> LIFE_SHIFT;
        let claim = life & ((1u << LIFE_SHIFT) - 1u);
        if claim != 0u {
            world_cache.cells[id.x].place = world_cache.claimed[claimed_at(claim, frames)];
        }
        atomicStore(&world_cache.life[id.x], (frames - 1u) << LIFE_SHIFT);
        if frames == 1u {
            atomicStore(&world_cache.checksums[id.x], WORLD_CACHE_EMPTY_CELL);
            world_cache.lights[id.x] = Light(vec3<f32>(0.0), 0u);
            world_cache.cells[id.x].toward = vec3<f32>(0.0);
            world_cache.luminance_deltas[id.x] = 0.0;
        }
    }
}

// An exclusive scan of the cells' liveness within each block of 1024.
@compute @workgroup_size(1024, 1, 1)
fn compact_world_cache_single_block(
    @builtin(global_invocation_id) cell_id: vec3<u32>,
    @builtin(local_invocation_index) t: u32,
) {
    if t == 0u { w1[0u] = 0u; } else { w1[t] = u32(atomicLoad(&world_cache.life[cell_id.x - 1u]) != 0u); }
    workgroupBarrier();
    if t < 1u { w2[t] = w1[t]; } else { w2[t] = w1[t] + w1[t - 1u]; }
    workgroupBarrier();
    if t < 2u { w1[t] = w2[t]; } else { w1[t] = w2[t] + w2[t - 2u]; }
    workgroupBarrier();
    if t < 4u { w2[t] = w1[t]; } else { w2[t] = w1[t] + w1[t - 4u]; }
    workgroupBarrier();
    if t < 8u { w1[t] = w2[t]; } else { w1[t] = w2[t] + w2[t - 8u]; }
    workgroupBarrier();
    if t < 16u { w2[t] = w1[t]; } else { w2[t] = w1[t] + w1[t - 16u]; }
    workgroupBarrier();
    if t < 32u { w1[t] = w2[t]; } else { w1[t] = w2[t] + w2[t - 32u]; }
    workgroupBarrier();
    if t < 64u { w2[t] = w1[t]; } else { w2[t] = w1[t] + w1[t - 64u]; }
    workgroupBarrier();
    if t < 128u { w1[t] = w2[t]; } else { w1[t] = w2[t] + w2[t - 128u]; }
    workgroupBarrier();
    if t < 256u { w2[t] = w1[t]; } else { w2[t] = w1[t] + w1[t - 256u]; }
    workgroupBarrier();
    if t < 512u { world_cache.a[cell_id.x] = w2[t]; } else { world_cache.a[cell_id.x] = w2[t] + w2[t - 512u]; }
}

// The same scan over the blocks' totals.
@compute @workgroup_size(1024, 1, 1)
fn compact_world_cache_blocks(@builtin(local_invocation_index) t: u32) {
    if t == 0u {
        w1[0u] = 0u;
    } else {
        w1[t] = world_cache.a[t * 1024u - 1u] + u32(atomicLoad(&world_cache.life[t * 1024u - 1u]) != 0u);
    }
    workgroupBarrier();
    if t < 1u { w2[t] = w1[t]; } else { w2[t] = w1[t] + w1[t - 1u]; }
    workgroupBarrier();
    if t < 2u { w1[t] = w2[t]; } else { w1[t] = w2[t] + w2[t - 2u]; }
    workgroupBarrier();
    if t < 4u { w2[t] = w1[t]; } else { w2[t] = w1[t] + w1[t - 4u]; }
    workgroupBarrier();
    if t < 8u { w1[t] = w2[t]; } else { w1[t] = w2[t] + w2[t - 8u]; }
    workgroupBarrier();
    if t < 16u { w2[t] = w1[t]; } else { w2[t] = w1[t] + w1[t - 16u]; }
    workgroupBarrier();
    if t < 32u { w1[t] = w2[t]; } else { w1[t] = w2[t] + w2[t - 32u]; }
    workgroupBarrier();
    if t < 64u { w2[t] = w1[t]; } else { w2[t] = w1[t] + w1[t - 64u]; }
    workgroupBarrier();
    if t < 128u { w1[t] = w2[t]; } else { w1[t] = w2[t] + w2[t - 128u]; }
    workgroupBarrier();
    if t < 256u { w2[t] = w1[t]; } else { w2[t] = w1[t] + w1[t - 256u]; }
    workgroupBarrier();
    if t < 512u { world_cache.b[t] = w2[t]; } else { world_cache.b[t] = w2[t] + w2[t - 512u]; }
}

@compute @workgroup_size(1024, 1, 1)
fn compact_world_cache_write_active_cells(
    @builtin(global_invocation_id) cell_id: vec3<u32>,
    @builtin(workgroup_id) workgroup_id: vec3<u32>,
    @builtin(local_invocation_index) thread_index: u32,
) {
    let compacted_index = world_cache.a[cell_id.x] + world_cache.b[workgroup_id.x];
    let cell_active = atomicLoad(&world_cache.life[cell_id.x]) != 0u;
    if cell_active {
        world_cache.active_cell_indices[compacted_index] = cell_id.x;
    }
    if thread_index == 1023u && workgroup_id.x == 1023u {
        let active_cell_count = compacted_index + u32(cell_active);
        world_cache.active_cells_count = active_cell_count;
        active_cells_dispatch = vec3<u32>((active_cell_count + 63u) / 64u, 1u, 1u);
    }
}

fn cell_skipped(rng: ptr<function, u32>) -> bool {
    return rand_f(rng) >= WORLD_CACHE_CELL_UPDATES_SOFT_TARGET / f32(world_cache.active_cells_count);
}

@compute @workgroup_size(64, 1, 1)
fn sample_di(@builtin(workgroup_id) workgroup_id: vec3<u32>, @builtin(global_invocation_id) active_cell_id: vec3<u32>) {
    if active_cell_id.x >= world_cache.active_cells_count {
        return;
    }
    let cell_index = world_cache.active_cell_indices[active_cell_id.x];
    let place = world_cache.cells[cell_index].place;
    let position = place.position;
    let normal = unfolded_direction(unpack2x16snorm(place.normal));
    var rng = cell_index + params.state.x;
    if cell_skipped(&rng) {
        return;
    }
    let sampled = sample_random_light_ris(position, normal, workgroup_id.xy, &rng);
    world_cache.active_cells_new_light[active_cell_id.x] = packed(sampled.light, sampled.toward, 1.0);
}

@compute @workgroup_size(64, 1, 1)
fn sample_gi(@builtin(workgroup_id) workgroup_id: vec3<u32>, @builtin(global_invocation_id) active_cell_id: vec3<u32>) {
    if active_cell_id.x >= world_cache.active_cells_count {
        return;
    }
    let cell_index = world_cache.active_cell_indices[active_cell_id.x];
    let place = world_cache.cells[cell_index].place;
    let position = place.position;
    let normal = unfolded_direction(unpack2x16snorm(place.normal));
    var rng = cell_index + params.state.x;
    if cell_skipped(&rng) {
        return;
    }
    let first = sample_cosine_hemisphere(normal, &rng);
    var direction = first;
    var origin = position + normal * ray_lift(distance(params.camera.xyz, position));
    var carried = vec3<f32>(PI);
    var light = vec3<f32>(0.0);
    // The sea mirrors nearly all it sends on, which no cell of its own holds:
    // the ray goes on from it once.
    for (var surface = 0u; surface < 2u; surface++) {
        let ray = ray_closest(origin, direction, WORLD_CACHE_MAX_GI_RAY_DISTANCE);
        if !ray.hit {
            // Cut short at the ray's reach: past it a surface may have stood.
            light += carried * sky_radiance(direction);
            break;
        }
        let hit = resolve_hit(ray, origin, direction);
        if hit.masked {
            light += carried * rows_past_leaves(origin, direction);
        }
        if !hit.sea || surface > 0u {
            let life = atomicLoad(&world_cache.life[cell_index]) >> LIFE_SHIFT;
            var claim = 0u;
            if active_cell_id.x < CELL_CLAIMS {
                claim = claim_of(active_cell_id.x, 1.0, &rng);
            }
            var arrives = query_world_cache(hit.position, hit.geometric_normal, life, claim, &rng);
            if !arrives.known {
                arrives = sample_random_light_ris(hit.position, hit.geometric_normal, workgroup_id.xy, &rng);
            }
            light += carried * reflected(hit, -direction, arrives) / PI;
            break;
        }
        origin = hit.position + hit.geometric_normal * ray_lift(distance(params.camera.xyz, hit.position));
        light += carried
            * nee_radiance(hit.position, origin, hit.normal, -direction, hit.material, SECONDARY_DI_SAMPLES, VERTEX_WHOLE, workgroup_id.xy, 1u, &rng);
        let next = evaluate_and_sample_brdf(-direction, hit.normal, hit.material, &rng);
        if next.pdf == 0.0 {
            break;
        }
        carried *= next.throughput;
        direction = next.wi;
    }
    let lit = arriving(world_cache.active_cells_new_light[active_cell_id.x]);
    world_cache.active_cells_new_light[active_cell_id.x] =
        packed(lit.light + light, lit.toward + first * luminance(light), 1.0);
}

@compute @workgroup_size(64, 1, 1)
fn blend_new_samples(@builtin(global_invocation_id) active_cell_id: vec3<u32>) {
    if active_cell_id.x >= world_cache.active_cells_count {
        return;
    }
    let cell_index = world_cache.active_cell_indices[active_cell_id.x];
    var rng = cell_index + params.state.x;
    if cell_skipped(&rng) {
        return;
    }
    let reset = params.state.z != 0u;
    let held = world_cache.lights[cell_index];
    let arrived = arriving(world_cache.active_cells_new_light[active_cell_id.x]);
    let luminance_delta = world_cache.luminance_deltas[cell_index];
    let sample_count = min(samples_of(held) + 1.0, WORLD_CACHE_MAX_TEMPORAL_SAMPLES);
    let alpha = abs(luminance_delta) / max(luminance(held.light), 0.001);
    let max_sample_count = mix(WORLD_CACHE_MAX_TEMPORAL_SAMPLES, 1.0, pow(saturate(alpha), 1.0 / 8.0));
    let blend_amount = select(1.0 / min(sample_count, max_sample_count), 1.0, reset);
    let blended = mix(held.light, arrived.light, blend_amount);
    let moved = luminance(blended) - luminance(held.light);
    let toward = mix(world_cache.cells[cell_index].toward, arrived.toward, blend_amount);
    world_cache.cells[cell_index].toward = toward;
    world_cache.lights[cell_index] = packed(blended, toward, sample_count);
    world_cache.luminance_deltas[cell_index] = select(mix(luminance_delta, moved, 1.0 / 8.0), 0.0, reset);
}

// A tile for a workgroup: its threads share what they read.
fn glow_tile(workgroup_id: vec2<u32>, bounce: u32) -> u32 {
    var workgroup_rng = (workgroup_id.x * 5782582u) + workgroup_id.y + bounce;
    return rand_range_u(GLOW_TILES, &workgroup_rng);
}

// The light rows a vertex aims at: a primary surface leaves them to the
// forward pass.
fn aimed_rows(lobes: u32) -> u32 {
    return select(0u, params.state.y, lobes == VERTEX_WHOLE);
}

// The share of a vertex's aim that goes to what glows: each of its sources
// takes as much as a light row.
fn glow_share(lobes: u32) -> f32 {
    return f32(params.state.w) / f32(max(aimed_rows(lobes) + params.state.w, 1u));
}

// The `draw`th of `count` lights a vertex at `origin` chooses among, spread
// evenly over them all. `shade` is kept from one draw to the next.
fn draw_light(
    tile: u32,
    draw: u32,
    count: u32,
    lobes: u32,
    origin: vec3<f32>,
    shade: ptr<function, CloudShade>,
    rng: ptr<function, u32>,
) -> LightContribution {
    let rows = aimed_rows(lobes);
    let lights = f32(rows + params.state.w);
    let aim = (f32(draw) + rand_f(rng)) / f32(count) * lights;
    if aim < f32(rows) || params.state.w == 0u {
        var light = row_contribution(sampled_rows[min(u32(aim), rows - 1u)], origin, shade, rng);
        light.inverse_pdf = lights;
        return light;
    }
    var light = glow_contribution(glow_sample(tile, (aim - f32(rows)) / f32(params.state.w)), origin);
    let share = glow_share(lobes);
    light.inverse_pdf /= share;
    light.inverse_solid_angle_pdf /= share;
    return light;
}

// One light chosen for a surface of all that reach it.
fn sample_random_light_ris(
    world_position: vec3<f32>,
    world_normal: vec3<f32>,
    workgroup_id: vec2<u32>,
    rng: ptr<function, u32>,
) -> Arriving {
    if params.state.y + params.state.w == 0u {
        return Arriving(vec3<f32>(0.0), vec3<f32>(0.0), true);
    }
    let tile = glow_tile(workgroup_id, 0u);
    var weight_sum = 0.0;
    var selected_radiance = vec3<f32>(0.0);
    var selected_target = 0.0;
    var selected_place = vec4<f32>(0.0);
    var selected_wi = vec3<f32>(0.0);
    var shade = CLOUDS_UNASKED;
    let mis_weight = 1.0 / f32(WORLD_CACHE_DIRECT_LIGHT_SAMPLES);
    for (var i = 0u; i < WORLD_CACHE_DIRECT_LIGHT_SAMPLES; i++) {
        let light = draw_light(tile, i, WORLD_CACHE_DIRECT_LIGHT_SAMPLES, VERTEX_WHOLE, world_position, &shade, rng);
        let contribution = light.radiance * saturate(dot(light.wi, world_normal));
        let target_function = luminance(contribution) * light.counts;
        let resampling_weight = mis_weight * target_function * light.inverse_pdf;
        weight_sum += resampling_weight;
        if rand_f(rng) * weight_sum < resampling_weight {
            selected_radiance = contribution;
            selected_target = target_function;
            selected_place = light.place;
            selected_wi = light.wi;
        }
    }
    if selected_target <= 0.0 {
        return Arriving(vec3<f32>(0.0), vec3<f32>(0.0), true);
    }
    let origin = world_position + world_normal * ray_lift(distance(params.camera.xyz, world_position));
    let light = selected_radiance * (weight_sum / selected_target) * trace_visibility(origin, selected_place);
    return Arriving(light, selected_wi * luminance(light), true);
}

struct LobeReflectances {
    specular: vec3<f32>,
    diffuse: vec3<f32>,
};

fn lobe_reflectances(material: HitMaterial, n_dot_v: f32) -> LobeReflectances {
    let f0 = straight_reflectance(material);
    return LobeReflectances(
        environment_brdf(f0, material.roughness, n_dot_v),
        (1.0 - material.metallic) * material.base_color,
    );
}

// The length of evenly spread light's mean direction, which is the normal.
const EVEN_MEAN: f32 = 2.0 / 3.0;
// The least roughness a hit's gloss is given the cache's directed light at:
// the light comes from around its mean direction, not from one point there.
const DIRECTED_ROUGHNESS: f32 = 0.5;

// PI times the light a surface sends toward `wo` of what the cache holds
// there. Its gloss sees part of the light from one direction and the rest
// evenly spread, as much of each as makes the mean the cache holds: light from
// overhead leaves little gloss at the grazing angles where even light leaves
// most.
fn reflected(hit: SurfaceHit, wo: vec3<f32>, arriving: Arriving) -> vec3<f32> {
    let rho = lobe_reflectances(hit.material, max(dot(hit.normal, wo), 0.0001));
    // toward = share * direction + (1 - share) * EVEN_MEAN * normal, solved
    // for the share at which the direction has length 1.
    let past_even = arriving.toward / max(luminance(arriving.light), 1e-6) - EVEN_MEAN * hit.geometric_normal;
    let along = EVEN_MEAN * dot(past_even, hit.geometric_normal);
    let rest = 1.0 - EVEN_MEAN * EVEN_MEAN;
    let share = saturate((along + sqrt(along * along + rest * dot(past_even, past_even))) / rest);
    var gloss = rho.specular;
    if share > 1e-3 {
        let direction = normalize(past_even / share + EVEN_MEAN * hit.geometric_normal);
        let f0 = straight_reflectance(hit.material);
        // As much of it in all as the surface sends on at its own roughness.
        let roughness = max(hit.material.roughness, DIRECTED_ROUGHNESS);
        let whole = rho.specular
            / max(environment_brdf(f0, roughness, max(dot(hit.normal, wo), 0.0001)), vec3<f32>(1e-3));
        let directed = PI * whole * brdf_ggx(direction, wo, hit.normal, roughness, f0);
        gloss = mix(gloss, directed * f32(dot(direction, hit.normal) > 0.0), share);
    }
    return arriving.light * (gloss + rho.diffuse);
}

fn specular_lobe_probability(specular: f32, diffuse: f32, roughness: f32) -> f32 {
    let energy_probability = specular / max(specular + diffuse, 0.0001);
    // Smooth dielectric reflections get more samples, not to be undersampled.
    return max(energy_probability, mix(0.5, energy_probability, roughness));
}

// Bounded VNDF sampling for Smith-GGX reflections
// (https://gpuopen.com/download/Bounded_VNDF_Sampling_for_Smith-GGX_Reflections.pdf).
// The result is invalid where z <= 0.
fn sample_ggx_vndf(wi_tangent: vec3<f32>, alpha: f32, rng: ptr<function, u32>) -> vec3<f32> {
    if alpha <= MIRROR_ROUGHNESS_THRESHOLD {
        return vec3<f32>(-wi_tangent.xy, wi_tangent.z);
    }
    let i = wi_tangent;
    let random = rand_vec2f(rng);
    let i_std = normalize(vec3<f32>(i.xy * alpha, i.z));
    let phi = PI_2 * random.x;
    let s = 1.0 + length(i.xy);
    let a2 = alpha * alpha;
    let s2 = s * s;
    let k = (1.0 - a2) * s2 / (s2 + a2 * i.z * i.z);
    let b = select(i_std.z, k * i_std.z, i.z > 0.0);
    let z = fma(1.0 - random.y, 1.0 + b, -b);
    let sin_theta = sqrt(saturate(1.0 - z * z));
    let o_std = vec3<f32>(sin_theta * cos(phi), sin_theta * sin(phi), z);
    let m_std = i_std + o_std;
    let m = normalize(vec3<f32>(m_std.xy * alpha, m_std.z));
    return 2.0 * dot(i, m) * m - i;
}

fn d_ggx(alpha: f32, n_dot_h: f32) -> f32 {
    let a2 = alpha * alpha;
    let denominator = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    return a2 / (PI * denominator * denominator);
}

fn infinity() -> f32 {
    return bitcast<f32>(0x7F800000u);
}

fn ggx_vndf_pdf(wi_tangent: vec3<f32>, wo_tangent: vec3<f32>, alpha: f32) -> f32 {
    if alpha <= MIRROR_ROUGHNESS_THRESHOLD {
        let mirror = vec3<f32>(-wi_tangent.xy, wi_tangent.z);
        return select(0.0, infinity(), distance(mirror, wo_tangent) < 0.0001);
    }
    let i = wi_tangent;
    let m = normalize(i + wo_tangent);
    let ndf = d_ggx(alpha, saturate(m.z));
    let ai = alpha * i.xy;
    let len2 = dot(ai, ai);
    let t = sqrt(len2 + i.z * i.z);
    if i.z >= 0.0 {
        let s = 1.0 + length(i.xy);
        let a2 = alpha * alpha;
        let s2 = s * s;
        let k = (1.0 - a2) * s2 / (s2 + a2 * i.z * i.z);
        return ndf / (2.0 * (k * i.z + t));
    }
    return ndf * (t - i.z) / max(2.0 * len2, 1e-12);
}

struct BrdfSample {
    wi: vec3<f32>,
    throughput: vec3<f32>,
    pdf: f32,
    diffuse: bool,
};

// The surface's response from `wi` toward `wo`, the cosine included.
fn evaluate_brdf(wo: vec3<f32>, wi: vec3<f32>, normal: vec3<f32>, material: HitMaterial) -> vec3<f32> {
    let n_dot_l = dot(normal, wi);
    let n_dot_v = dot(normal, wo);
    if n_dot_l < 0.0001 || n_dot_v < 0.0001 {
        return vec3<f32>(0.0);
    }
    let diffuse = (1.0 - material.metallic) * material.base_color / PI;
    if material.alpha <= MIRROR_ROUGHNESS_THRESHOLD {
        return diffuse * n_dot_l;
    }
    let f0 = straight_reflectance(material);
    return (diffuse + brdf_ggx(wi, wo, normal, material.roughness, f0)) * n_dot_l;
}

fn brdf_pdf(wo: vec3<f32>, wi: vec3<f32>, normal: vec3<f32>, material: HitMaterial) -> f32 {
    let rho = lobe_reflectances(material, max(dot(normal, wo), 0.0001));
    let specular_weight = specular_lobe_probability(luminance(rho.specular), luminance(rho.diffuse), material.roughness);
    let basis = orthonormalize(normal);
    let wo_tangent = wo * basis;
    let wi_tangent = wi * basis;
    return (1.0 - specular_weight) * wi_tangent.z / PI
        + specular_weight * ggx_vndf_pdf(wo_tangent, wi_tangent, material.alpha);
}

fn evaluate_and_sample_brdf(
    wo: vec3<f32>,
    normal: vec3<f32>,
    material: HitMaterial,
    rng: ptr<function, u32>,
) -> BrdfSample {
    let n_dot_v = dot(normal, wo);
    if n_dot_v < 0.0001 {
        return BrdfSample(vec3<f32>(0.0), vec3<f32>(0.0), 0.0, false);
    }
    let rho = lobe_reflectances(material, n_dot_v);
    let specular_weight = specular_lobe_probability(luminance(rho.specular), luminance(rho.diffuse), material.roughness);
    let diffuse_weight = 1.0 - specular_weight;
    let basis = orthonormalize(normal);
    let wo_tangent = wo * basis;
    var wi: vec3<f32>;
    var wi_tangent: vec3<f32>;
    let diffuse_selected = rand_f(rng) < diffuse_weight;
    if diffuse_selected {
        wi = sample_cosine_hemisphere(normal, rng);
        wi_tangent = wi * basis;
    } else {
        wi_tangent = sample_ggx_vndf(wo_tangent, material.alpha, rng);
        if !(wi_tangent.z > 0.0) {
            return BrdfSample(vec3<f32>(0.0), vec3<f32>(0.0), 0.0, false);
        }
        wi = basis * wi_tangent;
        // A mirror's lobe is a delta function.
        if material.alpha <= MIRROR_ROUGHNESS_THRESHOLD {
            return BrdfSample(wi, rho.specular / specular_weight, infinity(), false);
        }
    }
    let pdf = diffuse_weight * wi_tangent.z / PI
        + specular_weight * ggx_vndf_pdf(wo_tangent, wi_tangent, material.alpha);
    return BrdfSample(wi, evaluate_brdf(wo, wi, normal, material) / max(pdf, 1e-12), pdf, diffuse_selected);
}

// The chance of NEE on a surface, for lights rays can also hit: bright where
// it is diffuse, none on a metal mirror, which NEE cannot sample.
fn nee_probability(material: HitMaterial) -> f32 {
    if material.alpha <= MIRROR_ROUGHNESS_THRESHOLD && material.metallic > 0.9999 {
        return 0.0;
    }
    return mix(1.0, material.roughness, material.metallic);
}

struct DiSample {
    unbiased_contribution_weight: f32,
    place: vec4<f32>,
    wi: vec3<f32>,
    brdf_radiance: vec3<f32>,
    inverse_solid_angle_pdf: f32,
    brdf_rays_can_hit: bool,
};

// What a path has of its surface at a vertex.
const VERTEX_WHOLE: u32 = 0u;
// The lobes of a primary surface, each apart, its albedo left to the
// composite. The forward pass has lit it with every light row, so only what
// rays can also hit counts.
const VERTEX_DIFFUSE: u32 = 1u;
const VERTEX_SPECULAR: u32 = 2u;

// Choose a light by what it brings of a few.
fn sample_light_ris(
    position: vec3<f32>,
    normal: vec3<f32>,
    wo: vec3<f32>,
    material: HitMaterial,
    di_samples: u32,
    lobes: u32,
    workgroup_id: vec2<u32>,
    bounce: u32,
    rng: ptr<function, u32>,
) -> DiSample {
    var selected = DiSample(0.0, vec4<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0), 0.0, false);
    if aimed_rows(lobes) + params.state.w == 0u {
        return selected;
    }
    let tile = glow_tile(workgroup_id, bounce);
    var weight_sum = 0.0;
    var selected_target = 0.0;
    var shade = CLOUDS_UNASKED;
    let mis_weight = 1.0 / f32(di_samples);
    for (var i = 0u; i < di_samples; i++) {
        let light = draw_light(tile, i, di_samples, lobes, position, &shade, rng);
        var brdf: vec3<f32>;
        if lobes == VERTEX_DIFFUSE {
            brdf = vec3<f32>(saturate(dot(normal, light.wi)) / PI);
        } else {
            brdf = evaluate_brdf(wo, light.wi, normal, material);
        }
        let brdf_radiance = brdf * light.radiance;
        let target_function = luminance(brdf_radiance) * light.counts;
        let resampling_weight = mis_weight * target_function * light.inverse_pdf;
        weight_sum += resampling_weight;
        if rand_f(rng) * weight_sum < resampling_weight {
            selected_target = target_function;
            selected = DiSample(0.0, light.place, light.wi, brdf_radiance, light.inverse_solid_angle_pdf, paths_find(light));
        }
    }
    if selected_target > 0.0 {
        selected.unbiased_contribution_weight = weight_sum / selected_target;
    }
    return selected;
}

// A light's share by NEE at a vertex, weighted against a BRDF ray finding it.
// The light falls on `position`; only the ray that looks for it starts off
// the surface, at `origin`.
fn nee_radiance(
    position: vec3<f32>,
    origin: vec3<f32>,
    normal: vec3<f32>,
    wo: vec3<f32>,
    material: HitMaterial,
    di_samples: u32,
    lobes: u32,
    workgroup_id: vec2<u32>,
    bounce: u32,
    rng: ptr<function, u32>,
) -> vec3<f32> {
    let p_nee = nee_probability(material);
    if p_nee == 0.0 {
        return vec3<f32>(0.0);
    }
    let di = sample_light_ris(position, normal, wo, material, di_samples, lobes, workgroup_id, bounce, rng);
    if luminance(di.brdf_radiance) <= 0.0 {
        return vec3<f32>(0.0);
    }
    // Only lights rays can also find may be skipped: NEE is the sole way to
    // a light row such as the sun.
    let p_keep = select(1.0, p_nee, di.brdf_rays_can_hit);
    if rand_f(rng) >= p_keep {
        return vec3<f32>(0.0);
    }
    let weight = di.unbiased_contribution_weight * trace_visibility(origin, di.place);
    if all(weight <= vec3<f32>(0.0)) {
        return vec3<f32>(0.0);
    }
    var mis = 1.0;
    if di.brdf_rays_can_hit && di.inverse_solid_angle_pdf > 0.0 {
        let p_strategy = f32(di_samples) * p_nee / di.inverse_solid_angle_pdf;
        var p_brdf = saturate(dot(normal, di.wi)) / PI;
        if lobes != VERTEX_DIFFUSE {
            p_brdf = brdf_pdf(wo, di.wi, normal, material);
        }
        mis = power_heuristic(p_strategy, p_brdf);
    }
    var radiance = di.brdf_radiance;
    if any_fog() && lobes == VERTEX_SPECULAR && u32(di.place.w) != LIGHT_DIRECTION {
        // It is mirrored, so it stands in the fog as what a ray finds does.
        let own = radiance / max(evaluate_brdf(wo, di.wi, normal, material), vec3<f32>(1e-6));
        radiance *= fog_share_of(position, di.wi, distance(position, di.place.xyz), own).leaves;
    }
    return radiance * weight * mis / p_keep;
}

// A primary surface's walk along its mirror chain, by bounce.
struct PsrState {
    finished: bool,
    // The surface gives way to what it reflects, or only says how that moves.
    replace_fully: bool,
    // The chain's reflections, as a rotor and the parity of their count.
    mirror_rotor: vec4<f32>,
    mirror_parity_odd: bool,
    // The distance from the primary surface through every mirror.
    reflection_length: f32,
    // What the reflected surface's colour is scaled by on its way back.
    throughput: vec3<f32>,
};

// What the guides say of a pixel once its path has walked.
struct PsrGuides {
    kind: f32,
    motion: vec2<f32>,
    depth: f32,
    diffuse: vec3<f32>,
    specular: vec3<f32>,
    normal_roughness: vec4<f32>,
};

fn mirror_chain_rotor(plane_normal: vec3<f32>, parity_odd: bool) -> vec4<f32> {
    if parity_odd {
        return vec4<f32>(plane_normal.y, -plane_normal.x, 0.0, plane_normal.z);
    }
    return vec4<f32>(-plane_normal.y, plane_normal.x, 0.0, plane_normal.z);
}

fn quaternion_multiply(a: vec4<f32>, b: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(a.w * b.xyz + b.w * a.xyz + cross(a.xyz, b.xyz), a.w * b.w - dot(a.xyz, b.xyz));
}

fn apply_mirror_chain(psr: PsrState, v: vec3<f32>) -> vec3<f32> {
    var reflected = v;
    if psr.mirror_parity_odd {
        reflected.z = -reflected.z;
    }
    let t = 2.0 * cross(psr.mirror_rotor.xyz, reflected);
    return reflected + psr.mirror_rotor.w * t + cross(psr.mirror_rotor.xyz, t);
}

fn is_delta_mirror(material: HitMaterial) -> bool {
    if material.alpha > MIRROR_ROUGHNESS_THRESHOLD {
        return false;
    }
    let rho = lobe_reflectances(material, 1.0);
    let specular = luminance(rho.specular);
    return specular / max(specular + luminance(rho.diffuse), 0.0001) >= FULL_REPLACEMENT_FRACTION;
}

// The angle the normal turns through over a pixel, from the world's guide.
fn reflector_curvature(pixel: vec2<u32>, normal: vec3<f32>) -> f32 {
    let last = params.viewport.xy + params.viewport.zw - vec2<u32>(1u);
    let right = textureLoad(normal_guide, min(pixel + vec2<u32>(1u, 0u), last), 0).xyz;
    let down = textureLoad(normal_guide, min(pixel + vec2<u32>(0u, 1u), last), 0).xyz;
    let least = min(abs(dot(normal, normalize(right))), abs(dot(normal, normalize(down))));
    return max(0.0, sqrt(max(0.0, 2.0 * (1.0 - least))) - NORMAL_QUANTIZATION_FLOOR);
}

// How far the point `previous` has moved on screen to the pixel showing it
// now, as `rusty::motion::motion_at` measures it.
fn pixel_motion(pixel: vec2<u32>, previous: vec4<f32>) -> vec2<f32> {
    if previous.w <= 1e-6 {
        return vec2<f32>(0.0);
    }
    return vec2<f32>(pixel) + 0.5 - previous.xy / previous.w;
}

// Where a path's hit stood in the previous frame. A scatter copy and the sea
// stand still.
fn previous_hit_position(ray: RayHit, position: vec3<f32>) -> vec3<f32> {
    if ray.in_sea || ray_parts[ray.part].source.z != 0.0 {
        return position;
    }
    var local = ray.world_to_object * vec4<f32>(position, 1.0);
    if ray.in_volume {
        // Its instance's space is not its model's (`resolve_volume`).
        local = ray.volume.point * ray_parts[ray.part].tile.w;
    }
    return (previous_models[ray.part] * vec4<f32>(local, 1.0)).xyz;
}

// The surface a mirror chain ended on, seen through it: where it seems to
// stand and how it seems to move, and, where the primary surface gives way
// to it, its guides reflected into the mirror's virtual space.
// https://developer.nvidia.com/blog/rendering-perfect-reflections-and-refractions-in-path-traced-games/#primary_surface_replacement
fn replace_primary_surface(
    pixel: vec2<u32>,
    psr: PsrState,
    ray: RayHit,
    hit: SurfaceHit,
    primary_position: vec3<f32>,
    primary_normal: vec3<f32>,
    primary_wo: vec3<f32>,
    guides: PsrGuides,
    specular_fraction: f32,
) -> PsrGuides {
    var result = guides;
    let path_length = distance(primary_position, params.camera.xyz) + psr.reflection_length;
    // Too curved to follow: the pixel keeps its own surface's motion.
    if psr.replace_fully
        && 2.0 * reflector_curvature(pixel, primary_normal) * psr.reflection_length > MAX_VIRTUAL_DEPTH_JITTER * path_length {
        return result;
    }
    let virtual_position = primary_position - primary_wo * psr.reflection_length;
    let world_motion = previous_hit_position(ray, hit.position) - hit.position;
    let virtual_previous = virtual_position + apply_mirror_chain(psr, world_motion);
    let eye = params.camera.xyz;
    result.motion = pixel_motion(pixel, previous_pixel_from(eye, virtual_previous - eye));
    result.kind = GUIDE_SPECULAR_MOTION;
    if !psr.replace_fully {
        return result;
    }
    let wo = normalize(eye - virtual_position);
    let virtual_normal = normalize(apply_mirror_chain(psr, hit.normal));
    let clip = params.view_proj * vec4<f32>(virtual_position, 1.0);
    let rho = lobe_reflectances(hit.material, max(dot(virtual_normal, wo), 0.0001));
    result.kind = GUIDE_REPLACED;
    result.depth = clip.z / clip.w;
    result.diffuse = psr.throughput * rho.diffuse + guides.diffuse;
    result.specular = mix(guides.specular, psr.throughput * rho.specular, specular_fraction);
    result.normal_roughness = vec4<f32>(virtual_normal, hit.material.roughness);
    return result;
}

struct GiPath {
    radiance: vec3<f32>,
    diffuse: bool,
    guides: PsrGuides,
};

// A surface's specular lobe alone: the metal that has it, from the scale
// (`environment_brdf`) its guide holds.
fn specular_surface(albedo: vec3<f32>, roughness: f32, n_dot_v: f32) -> HitMaterial {
    let least = environment_brdf(vec3<f32>(0.0), roughness, n_dot_v);
    let range = environment_brdf(vec3<f32>(1.0), roughness, n_dot_v) - least;
    return HitMaterial(saturate((albedo - least) / range), 1.0, roughness, roughness * roughness, REFLECTANCE);
}

// One path from a primary surface. It starts on one of the surface's lobes,
// and all it finds is that lobe's, over the albedo its guide holds, which the
// composite and Ray Reconstruction scale it by.
fn trace_path(
    position: vec3<f32>,
    surface_normal: vec3<f32>,
    // How far along the normal the first ray starts.
    lift: f32,
    wo: vec3<f32>,
    specular_share: f32,
    roughness: f32,
    specular_fraction: f32,
    guides: PsrGuides,
    pixel: vec2<u32>,
    workgroup_id: vec2<u32>,
    rng: ptr<function, u32>,
) -> GiPath {
    var result = GiPath(vec3<f32>(0.0), rand_f(rng) >= specular_share, guides);
    let alpha = roughness * roughness;
    // The chain opens with the primary surface's own reflection.
    var psr = PsrState(
        result.diffuse || alpha > SPECULAR_MOTION_ALPHA,
        alpha <= MIRROR_ROUGHNESS_THRESHOLD && specular_fraction >= FULL_REPLACEMENT_FRACTION,
        mirror_chain_rotor(surface_normal, false),
        true,
        0.0,
        vec3<f32>(1.0),
    );
    // The reflectance of the mirror the walk stands on, and whether the last
    // lobe was diffuse.
    var reflectance = guides.specular;
    var lobe_diffuse = result.diffuse;
    var origin = position + surface_normal * lift;
    var throughput = vec3<f32>(1.0 / select(specular_share, 1.0 - specular_share, result.diffuse));
    var wi: vec3<f32>;
    var pdf: f32;
    var lobe = HitMaterial(vec3<f32>(0.0), 0.0, 1.0, 1.0, REFLECTANCE);
    var facing = surface_normal;
    if !result.diffuse {
        // The lobe as it is, over the fit to its mean the composite puts back.
        lobe = specular_surface(guides.specular, roughness, max(dot(surface_normal, wo), 1e-4));
        facing = select(-surface_normal, surface_normal, dot(surface_normal, wo) >= 0.0);
        origin = position + facing * lift;
        throughput /= max(guides.specular, vec3<f32>(1e-3));
    }
    // Whether light sampling at the last vertex could have found what a ray
    // finds next.
    var nee_samples = 0u;
    var nee_lobes = VERTEX_WHOLE;
    var p_nee = 0.0;
    var past_shiny = false;
    // The forward pass drew the light rows: only emissive parts are left. The
    // specular lobe samples them too: found by its ray alone, a small light is
    // rare and as bright as it is rare, single white pixels that Ray
    // Reconstruction keeps.
    if params.state.w > 0u {
        let lobes = select(VERTEX_SPECULAR, VERTEX_DIFFUSE, result.diffuse);
        result.radiance += throughput
            * nee_radiance(position, origin, facing, wo, lobe, PRIMARY_DI_SAMPLES, lobes, workgroup_id, 0u, rng);
        nee_samples = PRIMARY_DI_SAMPLES;
        nee_lobes = lobes;
        p_nee = nee_probability(lobe);
    }
    if result.diffuse {
        wi = sample_cosine_hemisphere(surface_normal, rng);
        pdf = max(dot(surface_normal, wi), 0.0) / PI;
    } else {
        let first = evaluate_and_sample_brdf(wo, facing, lobe, rng);
        if first.pdf == 0.0 {
            return result;
        }
        throughput *= first.throughput;
        wi = first.wi;
        pdf = first.pdf;
    }
    for (var bounce = 0u; bounce < MAX_BOUNCES; bounce++) {
        let ray = ray_closest(origin, wi, RAY_T_MAX);
        if !ray.hit {
            result.radiance += throughput * sky_radiance(wi);
            // The sky stands infinitely far along the view through the chain.
            if !psr.finished && !lobe_diffuse {
                result.guides.motion = pixel_motion(pixel, previous_pixel_toward(-wo));
                result.guides.kind = GUIDE_SPECULAR_MOTION;
            }
            break;
        }
        let hit = resolve_hit(ray, origin, wi);
        if bounce == 0u && !result.diffuse {
            // What a surface mirrors stands in the fog as the view does. Light
            // that comes from all round is much the same with it and without.
            var whole = hit.emission;
            if any_fog() && !hit.sea {
                let claim = path_claim(pixel - params.viewport.xy, luminance(throughput), rng);
                let cached = query_world_cache(
                    hit.position, hit.geometric_normal, WORLD_CACHE_CELL_LIFETIME, claim, rng);
                whole += reflected(hit, -wi, cached) / PI;
            }
            let fog = fog_share_of(position, wi, ray.t, whole);
            result.radiance += throughput * fog.adds;
            throughput *= fog.leaves;
        }
        if hit.masked {
            result.radiance += throughput * rows_past_leaves(origin, wi);
        }
        if !psr.finished {
            if lobe_diffuse {
                psr.finished = true;
            } else {
                psr.throughput *= reflectance;
                psr.reflection_length += ray.t;
                if alpha <= MIRROR_ROUGHNESS_THRESHOLD && is_delta_mirror(hit.material) {
                    psr.mirror_rotor = quaternion_multiply(
                        psr.mirror_rotor,
                        mirror_chain_rotor(hit.normal, psr.mirror_parity_odd),
                    );
                    psr.mirror_parity_odd = !psr.mirror_parity_odd;
                } else {
                    psr.finished = true;
                    result.guides = replace_primary_surface(
                        pixel, psr, ray, hit, position, surface_normal, wo, result.guides, specular_fraction,
                    );
                }
            }
        }
        // An emissive surface a ray found, weighted against NEE finding it.
        if any(hit.emission > vec3<f32>(0.0)) {
            var mis = 1.0;
            if hit.aimed > 0.0 && nee_samples > 0u {
                // By the face itself, as its sampling picks a point of it:
                // a normal map turns none of its area.
                let cosine = max(dot(hit.geometric_normal, -wi), 0.0001);
                let p_light = glow_share(nee_lobes) * hit.aimed * ray.t * ray.t / cosine;
                mis = power_heuristic(pdf, p_light * p_nee * f32(nee_samples));
            }
            result.radiance += throughput * hit.emission * mis;
        }
        // Into the cache where the lobe was wide enough for its noise to be
        // worth less than its error. A short ray ends there too: among leaves
        // most are short, and walking on doubled what a path cost. Never at the
        // sea: nearly all it sends on is mirrored, one way, which the cache
        // says little of. A shiny metal gets one more ray, whose end the cache
        // answers for however narrow the lobe it was sent along.
        let wide = !hit.sea && (past_shiny || 1.0 / pdf >= CACHE_TERMINATION_MIN_SOLID_ANGLE);
        let shiny = wide && !past_shiny && hit.material.metallic > 0.5 && hit.material.roughness < SHINY_ROUGHNESS;
        past_shiny = past_shiny || shiny;
        if (wide && !shiny) || bounce == MAX_BOUNCES - 1u {
            let claim = path_claim(pixel - params.viewport.xy, luminance(throughput), rng);
            let cached = query_world_cache(
                hit.position, hit.geometric_normal, WORLD_CACHE_CELL_LIFETIME, claim, rng);
            result.radiance += throughput * reflected(hit, -wi, cached) / PI;
            break;
        }
        let away = distance(params.camera.xyz, hit.position);
        origin = hit.position + hit.geometric_normal * ray_lift(away);
        result.radiance += throughput
            * nee_radiance(hit.position, origin, hit.normal, -wi, hit.material, SECONDARY_DI_SAMPLES, VERTEX_WHOLE, workgroup_id, bounce + 1u, rng);
        let next = evaluate_and_sample_brdf(-wi, hit.normal, hit.material, rng);
        if next.pdf == 0.0 {
            break;
        }
        throughput *= next.throughput;
        wi = next.wi;
        pdf = next.pdf;
        lobe_diffuse = next.diffuse;
        reflectance = lobe_reflectances(hit.material, max(dot(hit.normal, -wi), 0.0001)).specular;
        nee_samples = SECONDARY_DI_SAMPLES;
        nee_lobes = VERTEX_WHOLE;
        p_nee = nee_probability(hit.material);
        // Russian roulette, past the first bounce's surface.
        if bounce > 0u {
            let survival = saturate(luminance(throughput));
            if rand_f(rng) >= survival {
                break;
            }
            throughput /= survival;
        }
    }
    return result;
}

// A thread takes a pair of pixels side by side and traces one of them, the two
// changing places each frame and each row, so a frame traces a checkerboard
// and the composite fills the rest. A smooth surface traces both: its
// reflection has no neighbours to borrow and its guides must hold from frame
// to frame.
@compute @workgroup_size(8, 8, 1)
fn trace_pixels(@builtin(workgroup_id) workgroup_id: vec3<u32>, @builtin(global_invocation_id) id: vec3<u32>) {
    trace_pair(id.xy, false, workgroup_id.xy);
}

// The same where something bows in the wind. An entry point of its own: the
// ray that looks for it costs time by being in the shader.
@compute @workgroup_size(8, 8, 1)
fn trace_pixels_bowed(@builtin(workgroup_id) workgroup_id: vec3<u32>, @builtin(global_invocation_id) id: vec3<u32>) {
    trace_pair(id.xy, true, workgroup_id.xy);
}

fn trace_pair(id: vec2<u32>, bowed: bool, workgroup_id: vec2<u32>) {
    // The frame's seed is twice an odd number: its second bit turns each frame.
    let traced = vec2<u32>(id.x * 2u + ((id.y + (params.state.x >> 1u)) & 1u), id.y);
    let other = vec2<u32>(traced.x ^ 1u, id.y);
    for (var turn = 0u; turn < 2u; turn++) {
        let at = select(other, traced, turn == 0u);
        if any(at >= params.viewport.zw) {
            continue;
        }
        let roughness = textureLoad(normal_guide, at + params.viewport.xy, 0).w;
        trace_pixel(at, turn == 0u || roughness * roughness <= SPECULAR_MOTION_ALPHA, bowed, workgroup_id);
    }
}

fn trace_pixel(at: vec2<u32>, traced: bool, bowed: bool, workgroup_id: vec2<u32>) {
    let pixel = at + params.viewport.xy;
    let d = textureLoad(depth, pixel, 0);
    let diffuse = textureLoad(diffuse_guide, pixel, 0).rgb;
    let specular = textureLoad(specular_guide, pixel, 0).rgb;
    let diffuse_weight = luminance(diffuse);
    let specular_weight = luminance(specular);
    var normal_roughness = textureLoad(normal_guide, pixel, 0);
    var guides = PsrGuides(GUIDE_NONE, vec2<f32>(0.0), 0.0, diffuse, specular, normal_roughness);
    // Nothing there, a surface the guides call unlit, or left to the
    // composite. Alpha 0: nothing a neighbour may borrow.
    if !traced || depth_empty(d) || diffuse_weight + specular_weight <= 0.0 {
        textureStore(irradiance_out, pixel, vec4<f32>(0.0));
        textureStore(specular_out, pixel, vec4<f32>(0.0));
        write_guides(pixel, guides);
        return;
    }
    let uv = (vec2<f32>(at) + 0.5) / vec2<f32>(params.viewport.zw);
    let clip = params.inverse_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    let place = clip.xyz / clip.w;
    var position = params.camera.xyz + place;
    if bowed {
        position = ray_drawn_at(position);
    }
    let wo = normalize(-place);
    // A Radeon 780M's compression of what is drawn (DCC) now and then loses
    // this for a few pixels of one frame: all four read zero. Such a pixel is
    // rough and faces the eye, since without a direction its light would be no
    // number.
    if all(normal_roughness == vec4<f32>(0.0)) {
        normal_roughness = vec4<f32>(wo, 1.0);
        guides.normal_roughness = normal_roughness;
    }
    // As the world shaded it, not toward the camera: grass and leaves carry
    // normals that face the sky however they are seen.
    let normal = normalize(normal_roughness.xyz);
    let lift = ray_lift(length(place));
    var rng = at.x + at.y * params.viewport.z + params.state.x;
    let share = max(
        specular_lobe_probability(specular_weight, diffuse_weight, normal_roughness.w),
        LEAST_SPECULAR_SHARE,
    );
    let fraction = specular_weight / max(specular_weight + diffuse_weight, 0.0001);
    let path = trace_path(position, normal, lift, wo, share, normal_roughness.w, fraction, guides, pixel, workgroup_id, &rng);
    let light = vec4<f32>(path.radiance, 1.0);
    let none = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    textureStore(irradiance_out, pixel, select(none, light, path.diffuse));
    textureStore(specular_out, pixel, select(light, none, path.diffuse));
    write_guides(pixel, path.guides);
}

fn write_guides(pixel: vec2<u32>, guides: PsrGuides) {
    textureStore(guide_record_out, pixel, vec4<f32>(guides.motion, guides.depth, guides.kind));
    textureStore(diffuse_out, pixel, vec4<f32>(guides.diffuse, 1.0));
    textureStore(specular_guide_out, pixel, vec4<f32>(guides.specular, 1.0));
    textureStore(normal_out, pixel, guides.normal_roughness);
}

// Ray Reconstruction's depth and motion, once the blended parts have added
// theirs: the world's, but where a path replaced the surface. A pixel whose
// lobe this frame found nothing to say keeps its reflection's last motion:
// alternating with the surface's, the denoiser would blur the reflection.
@compute @workgroup_size(8, 8, 1)
fn resolve_guides(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= resolve_params.viewport.zw) {
        return;
    }
    let pixel = id.xy + resolve_params.viewport.xy;
    let surface_motion = textureLoad(resolve_motion, pixel, 0);
    let record = textureLoad(resolve_record, pixel, 0);
    let replaced = record.w == GUIDE_REPLACED;
    let specular = vec4<f32>(record.xy, surface_motion.zw);
    textureStore(motion_out, pixel, select(surface_motion, specular, replaced));
    textureStore(depth_out, pixel, vec4<f32>(select(textureLoad(resolve_depth, pixel, 0), record.z, replaced)));
    let roughness = textureLoad(resolve_normal, pixel, 0).w;
    if record.w != GUIDE_NONE {
        textureStore(specular_motion_out, pixel, specular);
    } else if roughness * roughness > SPECULAR_MOTION_ALPHA {
        textureStore(specular_motion_out, pixel, surface_motion);
    }
}
