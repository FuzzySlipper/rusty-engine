// The noise the volumetric clouds are cut from, made once, and the volume of
// each storm, made when it is first placed (render-wgpu `clouds/noise.rs`,
// `clouds/storms.rs`).

struct NoiseParams {
    // xyz: the texture's cells; w: the storm's place in the atlas.
    size: vec4<u32>,
    // A storm: x its seed, y its radius over its height, z how much its anvil
    // spreads, w how many towers it has.
    storm: vec4<f32>,
    // xy: the wind in its own frame.
    wind: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: NoiseParams;
@group(0) @binding(1) var target_noise: texture_storage_3d<rgba8unorm, write>;
@group(0) @binding(2) var source_noise: texture_3d<f32>;

fn hash3(cell: vec3<i32>, seed: u32) -> vec3<f32> {
    var v = vec3<u32>(bitcast<u32>(cell.x), bitcast<u32>(cell.y), bitcast<u32>(cell.z) ^ (seed * 747796405u));
    v = v * 1664525u + 1013904223u;
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v ^= v >> vec3<u32>(16u);
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    return vec3<f32>(v >> vec3<u32>(8u)) / 16777216.0;
}

fn wrapped(cell: vec3<i32>, period: i32) -> vec3<i32> {
    return ((cell % period) + period) % period;
}

// Gradient noise repeating after `period` cells, about -1 to 1.
fn perlin(p: vec3<f32>, period: i32, seed: u32) -> f32 {
    let cell = vec3<i32>(floor(p));
    let f = fract(p);
    let w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    var corners: array<f32, 8>;
    for (var at = 0; at < 8; at++) {
        let corner = vec3<i32>(at & 1, (at >> 1) & 1, at >> 2);
        let turn = hash3(wrapped(cell + corner, period), seed) * 2.0 - 1.0;
        corners[at] = dot(turn / max(length(turn), 1e-3), f - vec3<f32>(corner));
    }
    let low = mix(mix(corners[0], corners[1], w.x), mix(corners[2], corners[3], w.x), w.y);
    let high = mix(mix(corners[4], corners[5], w.x), mix(corners[6], corners[7], w.x), w.y);
    return mix(low, high, w.z);
}

// Round cells, 1 at a cell's heart: billows.
fn worley(p: vec3<f32>, period: i32, seed: u32) -> f32 {
    let cell = vec3<i32>(floor(p));
    let f = fract(p);
    var nearest = 4.0;
    for (var x = -1; x <= 1; x++) {
        for (var y = -1; y <= 1; y++) {
            for (var z = -1; z <= 1; z++) {
                let offset = vec3<i32>(x, y, z);
                let to = vec3<f32>(offset) + hash3(wrapped(cell + offset, period), seed) - f;
                nearest = min(nearest, dot(to, to));
            }
        }
    }
    return 1.0 - min(sqrt(nearest), 1.0);
}

fn billows(p: vec3<f32>, period: i32, seed: u32) -> f32 {
    return worley(p * f32(period), period, seed) * 0.625
        + worley(p * f32(period * 2), period * 2, seed + 1u) * 0.25
        + worley(p * f32(period * 4), period * 4, seed + 2u) * 0.125;
}

fn heaps(p: vec3<f32>, period: i32, octaves: i32, seed: u32) -> f32 {
    var sum = 0.0;
    var weight = 0.9;
    var size = period;
    for (var octave = 0; octave < octaves; octave++) {
        sum += perlin(p * f32(size), size, seed + u32(octave)) * weight;
        weight *= 0.55;
        size *= 2;
    }
    return sum + 0.5;
}

// Noise of mean `mean` and spread `spread` spread evenly over 0 to 1.
fn evened(value: f32, mean: f32, spread: f32) -> f32 {
    return 1.0 / (1.0 + exp(-1.7 * (value - mean) / spread));
}

// x: the clouds' bodies, billows joined by smooth noise, evened so a share
// s of it lies above 1 - s; y: smaller billows, evened; z: smooth noise alone.
@compute @workgroup_size(4, 4, 4)
fn cs_shape(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = (vec3<f32>(id) + 0.5) / vec3<f32>(params.size.xyz);
    let smooth_noise = heaps(p, 5, 4, 11u);
    let round = billows(p, 5, 31u);
    let joined = round + (1.0 - round) * clamp(smooth_noise, 0.0, 1.0);
    let small = billows(p, 11, 51u);
    let body = (joined + (1.0 - small)) / (2.0 - small);
    textureStore(target_noise, id, vec4<f32>(
        evened(body, 0.828, 0.084),
        evened(small, 0.48, 0.118),
        clamp(smooth_noise, 0.0, 1.0),
        1.0,
    ));
}

// x: fine billows; y: torn wisps.
@compute @workgroup_size(4, 4, 4)
fn cs_detail(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = (vec3<f32>(id) + 0.5) / vec3<f32>(params.size.xyz);
    let round = billows(p, 5, 71u);
    let bend = vec3<f32>(heaps(p, 4, 2, 81u), heaps(p.yzx, 4, 2, 91u), heaps(p.zxy, 4, 2, 101u)) - 0.5;
    let torn = 1.0 - abs(2.0 * heaps(p + bend * 0.09, 6, 3, 111u) - 1.0);
    textureStore(target_noise, id, vec4<f32>(evened(round, 0.48, 0.118), clamp(torn, 0.0, 1.0), 0.0, 1.0));
}

@compute @workgroup_size(4, 4, 4)
fn cs_smaller(@builtin(global_invocation_id) id: vec3<u32>) {
    var sum = vec4<f32>(0.0);
    for (var at = 0u; at < 8u; at++) {
        sum += textureLoad(source_noise, id * 2u + vec3<u32>(at & 1u, (at >> 1u) & 1u, at >> 2u), 0);
    }
    textureStore(target_noise, id, sum / 8.0);
}

// A union that rounds the crease between two bodies over `soft`.
fn joined(a: f32, b: f32, soft: f32) -> f32 {
    let h = clamp(0.5 + 0.5 * (b - a) / soft, 0.0, 1.0);
    return mix(b, a, h) - soft * h * (1.0 - h);
}

fn ellipsoid(p: vec3<f32>, half: vec3<f32>) -> f32 {
    let k = length(p / half);
    return (k - 1.0) * min(half.x, min(half.y, half.z));
}

const TAU: f32 = 6.2831853;

// One storm: a ragged shelf, towers heaped up out of it about a tallest one,
// and an anvil that spreads from its top down the wind, thin and hanging over
// open air. Lengths are in storm heights: y runs 0 to 1 from base to top.
@compute @workgroup_size(4, 4, 4)
fn cs_storm(@builtin(global_invocation_id) id: vec3<u32>) {
    let cells = vec3<f32>(params.size.xyz);
    let unit = (vec3<f32>(id) + 0.5) / cells;
    let wide = params.storm.y;
    let seed = u32(params.storm.x);
    var p = vec3<f32>((unit.x * 2.0 - 1.0) * wide * 1.3, unit.y * 1.06, (unit.z * 2.0 - 1.0) * wide * 1.3);
    let wind = params.wind.xy;
    // Bend everything a little, so nothing in it is a ball.
    let q = p / 1.9 + hash3(vec3<i32>(7, 3, 1), seed) * 17.0;
    let bend = vec3<f32>(perlin(q * 3.0, 64, seed), perlin(q * 3.0 + 9.0, 64, seed + 5u), perlin(q * 3.0 + 21.0, 64, seed + 9u));
    let bent = p + bend * vec3<f32>(0.13, 0.07, 0.13);

    // The shelf under it all, its foot flat, longer against the wind.
    var body = ellipsoid(bent - vec3<f32>(-wind.x * wide * 0.12, 0.085, -wind.y * wide * 0.12), vec3<f32>(wide * 0.84, 0.13, wide * 0.80));
    let across = vec2<f32>(-wind.y, wind.x);
    let towers = i32(params.storm.w);
    for (var tower = 0; tower < towers; tower++) {
        let dice = hash3(vec3<i32>(tower, 17, 5), seed);
        let more = hash3(vec3<i32>(tower, 41, 11), seed);
        // The first stands tallest, a little down the wind; the others step
        // down from it, away from it and up the wind, with gaps between.
        let rank = f32(tower) / f32(max(towers - 1, 1));
        let main_tower = tower == 0;
        var place = wind * (0.16 - 0.80 * rank * (0.6 + 0.8 * dice.x)) + across * (dice.y * 2.0 - 1.0) * (0.25 + 0.5 * sqrt(rank));
        place = select(place * wide * 0.92, wind * 0.10 * wide, main_tower);
        let tall = select(mix(0.86, 0.22, pow(rank, 1.1)) * (0.78 + 0.5 * more.x), 0.94, main_tower);
        let thick = select(mix(0.22, 0.12, rank) * (0.8 + 0.5 * more.y), 0.26, main_tower) * clamp(0.6 + 0.5 * wide, 0.7, 1.6);
        for (var puff = 0; puff < 6; puff++) {
            let part = (f32(puff) + 0.6) / 6.0;
            let toss = hash3(vec3<i32>(tower, puff, 77), seed) - 0.5;
            let up = (tall - thick * 0.75) * part;
            let lean = wind * up * up * 0.26;
            let centre = vec3<f32>(
                place.x + lean.x + toss.x * thick * 1.1,
                up,
                place.y + lean.y + toss.z * thick * 1.1,
            );
            // Broad at its foot, a waist, and a swelling head.
            let girth = thick * mix(1.15, 0.92, sin(part * 2.4)) * (1.0 + toss.y * 0.55);
            body = joined(body, length((bent - centre) * vec3<f32>(1.0, 0.9, 1.0)) - girth, 0.035);
        }
    }

    // The anvil: a lens that leans down the wind, thinner the farther out,
    // over an overshooting dome.
    let spread = params.storm.z;
    let leaning = p.xz - wind * wide * 0.42 * spread;
    let down = dot(leaning, wind) / max(wide, 0.1);
    let reach = length(vec2<f32>(down * mix(1.35, 0.74, smoothstep(-0.2, 0.2, down)), dot(leaning, vec2<f32>(-wind.y, wind.x)) / wide));
    let ragged = perlin(vec3<f32>(p.x, 0.3, p.z) * 1.7 + f32(seed % 97u), 64, seed + 3u) * 0.20
        + perlin(vec3<f32>(p.x, 0.9, p.z) * 5.0, 64, seed + 4u) * 0.07;
    let sheet = clamp(1.0 - reach / (0.86 * spread + 0.06 + ragged), 0.0, 1.0);
    let ceiling = 0.955 + bend.y * 0.015;
    let half = 0.008 + 0.075 * sheet;
    var anvil = abs(p.y - (ceiling - half)) - half;
    anvil = max(anvil, (0.04 - sheet) * 0.6);
    // Rounded pouches under it.
    let pouch = 0.022 * (worley(vec3<f32>(p.x, 0.5, p.z) * 5.5, 64, seed + 13u) - 0.4) * smoothstep(0.0, 0.4, sheet);
    anvil -= select(0.0, pouch, p.y < ceiling - half);
    let heap = body;
    if spread > 0.0 {
        body = joined(body, anvil, 0.07);
    }
    // Flat underneath, open above the top, and nothing at the volume's sides.
    body = max(body, 0.028 + bend.x * 0.012 - p.y);
    let side = 1.0 - max(abs(unit.x * 2.0 - 1.0), abs(unit.z * 2.0 - 1.0));
    let inside = clamp(0.5 - body / 0.22, 0.0, 1.0) * smoothstep(0.0, 0.06, side) * smoothstep(1.0, 0.985, unit.y);
    // Ice and rags out on the anvil, heaps in the towers.
    let billowy = clamp(1.0 - smoothstep(0.02, 0.16, heap) * smoothstep(0.62, 0.8, p.y), 0.0, 1.0);
    let core = smoothstep(0.75, 0.2, length(p.xz + bend.xz * 0.2) / wide);
    let corner = vec3<u32>((params.size.w % 8u) * params.size.x, 0u, (params.size.w / 8u) * params.size.z);
    textureStore(target_noise, corner + id, vec4<f32>(inside, billowy, core, 1.0));
}
