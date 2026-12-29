// Powder smoke's cells (render-wgpu `powder.rs`): `cs_fill` adds the clouds
// up in the boxes round the eye, `cs_light` finds the light in each cell that
// has smoke or has it beside it: the sun, sky and lamps through the scene's
// shadows and through the smoke. `cs_noise` makes the noise the view's march
// breaks the smoke up by (`powder_view.wgsl`).

#import rusty::types::PI
#import rusty::view::{frame, lights}
#import rusty::lighting::{ambient_reaching, light_reaching, probe_light, sky_reaching}
#ifdef RAY_TRACE
#import rusty::lighting::traced_sun
#import rusty::types::RAY_SUN
#import rusty::ray::{ray_sun_transmittance, RAY_FAR}
#endif
#import rusty::powder::{powder, LEVELS, CELLS, BRICK, BRICKS, BOX_BRICKS, smooth_sampler, smoke_at, smoke_toward, texel}

struct Cloud {
    // xyz: its middle; w: its thickness there, per metre.
    at: vec4<f32>,
    // The inverse of its covariance: xx, yy, zz; w: the ground under it.
    square: vec4<f32>,
    // xy, xz, yz; w: the thickness its billows are told by.
    cross: vec4<f32>,
};

// For every brick of every box where its clouds' places start and their
// number, then those places, then the clouds as twelve words each (`Cloud`).
@group(1) @binding(2) var<storage, read> bricks: array<u32>;
@group(1) @binding(3) var cells_out: texture_storage_3d<rgba16float, write>;
@group(1) @binding(4) var cells_before: texture_3d<f32>;
@group(1) @binding(7) var light_out: texture_storage_3d<rgba16float, write>;

fn four(at: u32) -> vec4<f32> {
    return bitcast<vec4<f32>>(vec4<u32>(bricks[at], bricks[at + 1u], bricks[at + 2u], bricks[at + 3u]));
}

fn brick_of(id: vec3<u32>) -> u32 {
    let level = id.z / CELLS.z;
    let at = vec3<u32>(id.xy, id.z % CELLS.z) / BRICK;
    return level * BOX_BRICKS + at.x + BRICKS.x * (at.y + BRICKS.y * at.z);
}

fn cell_middle(id: vec3<u32>) -> vec3<f32> {
    let corner = powder.levels[id.z / CELLS.z].corner;
    return corner.xyz + (vec3<f32>(vec2<f32>(id.xy), f32(id.z % CELLS.z)) + 0.5) * corner.w;
}

fn cloud_at(cloud: Cloud, p: vec3<f32>) -> f32 {
    let off = p - cloud.at.xyz;
    let far = dot(cloud.square.xyz * off, off)
        + 2.0 * (cloud.cross.x * off.x * off.y + cloud.cross.y * off.x * off.z + cloud.cross.z * off.y * off.z);
    // Ends at three and a half deviations.
    return cloud.at.w * max(exp(-0.5 * far) - 0.0022, 0.0);
}

// How far what goes through the smoke has cleared it, from 0 to 1: kept from
// the frame before, where the wind took it from, and filling again.
fn parted(p: vec3<f32>, level: u32) -> f32 {
    var share = 0.0;
    if powder.now.z > 0.5 && powder.levels[level].before.w > 0.0 {
        let before = powder.levels[level].before;
        let at = (p - powder.wind.xyz * powder.now.y - before.xyz) / before.w;
        if all(at > vec3<f32>(0.0)) && all(at < vec3<f32>(CELLS)) {
            share = textureSampleLevel(cells_before, smooth_sampler, texel(level, at), 0.0).w;
        }
    }
    share *= exp(-powder.now.y / 2.2);
    for (var index = 0u; index < u32(powder.now.x); index += 1u) {
        let ball = powder.stirrers[2u * index];
        let going = powder.stirrers[2u * index + 1u];
        // All it went through since.
        let way = going.xyz * powder.now.y;
        let long = dot(way, way);
        let from_start = p - (ball.xyz - way);
        let along = select(0.0, clamp(dot(from_start, way) / long, 0.0, 1.0), long > 0.0);
        let off = distance(from_start, way * along) / ball.w;
        share = max(share, going.w * smoothstep(1.25, 0.55, off));
    }
    return share;
}

@compute @workgroup_size(4, 4, 4)
fn cs_fill(@builtin(global_invocation_id) id: vec3<u32>) {
    let brick = 2u * brick_of(id);
    let count = bricks[brick + 1u];
    if count == 0u {
        textureStore(cells_out, id, vec4<f32>(0.0));
        return;
    }
    let p = cell_middle(id);
    var thick = 0.0;
    var told = 0.0;
    for (var index = 0u; index < count; index += 1u) {
        let place = bricks[bricks[brick] + index];
        let cloud = Cloud(four(place), four(place + 4u), four(place + 8u));
        // What would be under the ground lies on it.
        let own = cloud_at(cloud, p) + cloud_at(cloud, vec3<f32>(p.x, 2.0 * cloud.square.w - p.y, p.z));
        thick += own;
        told += own * cloud.cross.w;
    }
    let gone = parted(p, id.z / CELLS.z);
    textureStore(cells_out, id, vec4<f32>(thick * (1.0 - gone), told / max(thick, 1e-6), 0.0, gone));
}

// The share of light that comes through `taken` of a smoke that hardly
// swallows any: what is turned away from its line goes on by others.
fn through_white(taken: f32) -> f32 {
    return 0.62 * exp(-0.45 * taken) + 0.38 * exp(-0.1 * taken);
}

const SKY_WAYS: array<vec3<f32>, 4> = array(
    vec3<f32>(0.0, 1.0, 0.0),
    vec3<f32>(0.82, 0.57, 0.0),
    vec3<f32>(-0.41, 0.57, 0.71),
    vec3<f32>(-0.41, 0.57, -0.71),
);

// rgb: the light from everywhere the cell scatters, over the scattering; w:
// the sun's share that comes straight to it.
@compute @workgroup_size(4, 4, 4)
fn cs_light(@builtin(global_invocation_id) id: vec3<u32>) {
    let level = id.z / CELLS.z;
    let p = cell_middle(id);
    let near = powder.levels[level].corner.w;
    // Smoke here or beside: what the view's march may take light from.
    var beside = smoke_at(p, level);
    for (var side = 0u; side < 8u; side += 1u) {
        let off = vec3<f32>(vec3<u32>(side & 1u, (side >> 1u) & 1u, side >> 2u)) * 2.0 - 1.0;
        beside += smoke_at(p + 0.75 * off * near, level);
    }
    if beside <= 1e-5 {
        textureStore(light_out, id, vec4<f32>(0.0));
        return;
    }
    let probe = probe_light(p, vec3<f32>(0.0), vec3<f32>(0.0), false);
    var sky = 0.0;
    var buried = 0.0;
    for (var way = 0u; way < 4u; way += 1u) {
        let over = smoke_toward(p, SKY_WAYS[way], 1e4, level, 5u);
        sky += 0.25 * through_white(over);
        buried += 0.25 * (1.0 - exp(-0.5 * over));
    }
    // In thick white smoke light is turned about many times before it is
    // out: there is more of it than what came in.
    let gathers = 1.0 + 2.3 * buried;
    var round = sky_reaching(probe);
    var everywhere = vec3<f32>(0.0);
    var straight = 0.0;
    for (var index = frame.counts.y; index < frame.counts.y + frame.counts.x; index += 1u) {
        let light = lights[index];
        let kind = u32(light.color_kind.w);
        if kind < 2u {
            round += ambient_reaching(light, p, probe);
            continue;
        }
#ifdef RAY_TRACE
        if u32(light.extra.w) == RAY_SUN {
            traced_sun = ray_sun_transmittance(p, -normalize(light.direction_decay.xyz), RAY_FAR);
        }
#endif
        var toward: vec3<f32>;
        let reaching = light_reaching(light, p, &toward);
        let bright = max(reaching.r, max(reaching.g, reaching.b));
        if bright <= 1e-4 {
            continue;
        }
        if kind == 2u {
            let taken = smoke_toward(p, toward, 1e4, level, 9u);
            everywhere += reaching * through_white(taken) / (4.0 * PI) * gathers;
            straight = max(straight, bright / max(light.color_kind.r, max(light.color_kind.g, light.color_kind.b)) * exp(-taken));
            continue;
        }
        let far = distance(light.position_range.xyz, p);
        everywhere += reaching * through_white(smoke_toward(p, toward, far, level, 6u)) / (4.0 * PI) * gathers;
    }
    everywhere += (round * sky + probe.diffuse * probe.coverage * (0.4 + 0.6 * sky)) / PI;
    textureStore(light_out, id, vec4<f32>(everywhere, straight));
}

@group(1) @binding(8) var noise_out: texture_storage_3d<rgba16float, write>;

const NOISE_SIDE: u32 = 64u;

fn draw(cell: vec3<i32>, period: i32) -> vec3<f32> {
    let at = vec3<u32>((cell % period + period) % period);
    var seed = at * vec3<u32>(1597334677u, 3812015801u, 2798796415u);
    let mixed = seed.x ^ seed.y ^ seed.z;
    seed = vec3<u32>(mixed) * vec3<u32>(1597334677u, 3812015801u, 2798796415u);
    seed ^= seed >> vec3<u32>(15u);
    seed *= 2246822519u;
    return vec3<f32>(seed ^ (seed >> vec3<u32>(13u))) / 4294967295.0;
}

// How near the nearest of scattered points is: round lumps.
fn lumps(p: vec3<f32>, period: i32) -> f32 {
    let at = p * f32(period);
    let cell = vec3<i32>(floor(at));
    var least = 1.0;
    for (var index = 0; index < 27; index += 1) {
        let side = vec3<i32>(index % 3, (index / 3) % 3, index / 9) - 1;
        let point = vec3<f32>(cell + side) + draw(cell + side, period);
        least = min(least, distance(point, at));
    }
    return 1.0 - least;
}

// Lumps on lumps, over a tile, in 0..1 with every value about as common.
@compute @workgroup_size(4, 4, 4)
fn cs_noise(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = (vec3<f32>(id) + 0.5) / f32(NOISE_SIDE);
    let sum = 0.64 * lumps(p, 4) + 0.25 * lumps(p, 9) + 0.11 * lumps(p, 19);
    // Its spread, measured.
    textureStore(noise_out, id, vec4<f32>(smoothstep(0.26, 0.74, sum), 0.0, 0.0, 0.0));
}
