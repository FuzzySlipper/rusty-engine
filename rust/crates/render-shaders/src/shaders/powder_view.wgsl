// Powder smoke as a view sees it (render-wgpu `powder.rs`): `fs_march` walks
// each ray of a picture half the view's size through the boxes of cells, as
// far as the world drawn there; `fs_gather` joins that with the frames
// before; `fs_over` draws it over the world, each pixel from those of the
// reduced picture whose world lies as far as its own, or by a walk of its own
// where there are none: in a gap or on a barrel a pixel wide.

#import rusty::types::PI
#import rusty::view::{frame, lights}
#import rusty::lighting::{light_reaching, sky_reaching, probe_light}
#ifdef RAY_TRACE
#import rusty::lighting::traced_sun
#import rusty::types::RAY_SUN
#import rusty::ray::{ray_sun_transmittance, ray_lift, RAY_FAR}
#endif
#import rusty::depth::depth_empty
#import rusty::sample_turns::turn_of
#import rusty::fog_reach::fogged_premultiplied_at
#ifdef FOG_APART
#import rusty::distance_fog::{apart, hidden_along}
#import rusty::eye_water::in_eye_water
#endif
#import rusty::powder::{powder, LEVELS, CELLS, BRICK, BRICKS, BOX_BRICKS, box_of, box_place, cells, smoke_toward, smooth_sampler, texel}
#ifdef MOTION
#import rusty::motion::{previous_pixel, marked_motion_output}
#endif

@group(1) @binding(2) var<storage, read> bricks: array<u32>;
@group(1) @binding(9) var light: texture_3d<f32>;
@group(1) @binding(10) var noise: texture_3d<f32>;
@group(1) @binding(11) var tiling_sampler: sampler;
// The reduced pictures: the smoke's light and how much it hides; how far it
// stands, and how far the world.
@group(1) @binding(12) var picture: texture_2d<f32>;
@group(1) @binding(13) var distances: texture_2d<f32>;
@group(1) @binding(14) var before: texture_2d<f32>;

@group(2) @binding(30) var scene_depth: texture_depth_2d;
@group(2) @binding(31) var scene_depth_multisampled: texture_depth_multisampled_2d;

@vertex
fn vs_whole(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return whole(index);
}

fn whole(index: u32) -> vec4<f32> {
    return vec4<f32>(vec2<f32>(vec2<u32>((index << 1u) & 2u, index & 2u)) * 2.0 - 1.0, 0.0, 1.0);
}

struct Turned {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) turn: u32,
};

// The whole view, `turn` times over (`rusty::sample_turns`).
@vertex
fn vs_turned(@builtin(vertex_index) index: u32, @builtin(instance_index) turn: u32) -> Turned {
    return Turned(whole(index), turn);
}

struct Marched {
    @location(0) color: vec4<f32>,
    // x: how far the smoke stands; y: how far the world does.
    @location(1) far: vec2<f32>,
};

const NOWHERE: f32 = 60000.0;

fn world_at(share: vec2<f32>, depth: f32) -> vec3<f32> {
    let place = frame.inv_view_proj * vec4<f32>(share.x * 2.0 - 1.0, 1.0 - share.y * 2.0, max(depth, 1e-7), 1.0);
    return place.xyz / place.w;
}

// The pixel of the world's depth for a place in the view.
fn world_pixel(share: vec2<f32>) -> vec2<i32> {
    let last = powder.viewport.zw - 1.0;
    return vec2<i32>(min(floor(share * powder.viewport.zw), last) + powder.viewport.xy);
}

fn world_far(share: vec2<f32>, depth: f32) -> f32 {
    if depth_empty(depth) {
        return NOWHERE;
    }
    return distance(world_at(share, depth), frame.camera.xyz);
}

// A share for each pixel, unlike those beside it.
fn grain(pixel: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(floor(pixel), vec2<f32>(0.06711056, 0.00583715))));
}

fn forward(cos_angle: f32, g: f32) -> f32 {
    let square = g * g;
    return (1.0 - square) / (4.0 * PI * pow(max(1.0 + square - 2.0 * g * cos_angle, 1e-4), 1.5));
}

fn lumps_of(p: vec3<f32>, wide: f32) -> f32 {
    return textureSampleLevel(noise, tiling_sampler, p / wide, 0.0).x;
}

// A pixel this wide, metres, shows the finest lumps.
const FINEST_PIXEL: f32 = 0.055;

// The noise at `p`, of lumps no finer than a pixel `far` metres off shows:
// each scale stays where it is in the air, and fades into the next.
fn billows(p: vec3<f32>, far: f32) -> f32 {
    let pixel = far * frame.time.y;
    let scale = max(log2(max(pixel, 1e-4) / FINEST_PIXEL) / 1.5, 0.0);
    let whole = floor(scale);
    let wide = 4.6 * exp2(1.5 * whole);
    let coarse = 0.7 * lumps_of(p, wide * 2.83) + 0.3 * lumps_of(p.yzx + 0.37 * wide, wide * 0.83);
    let share = scale - whole;
    if share <= 0.001 {
        return coarse;
    }
    let next = 0.7 * lumps_of(p, wide * 8.0) + 0.3 * lumps_of(p.yzx + 0.37 * wide * 2.83, wide * 2.35);
    return mix(coarse, next, share);
}

// `thick` as the billows leave it, the same on the whole: thick smoke is
// lumped, so that it bulges and has folds, and thin smoke is torn, all of it
// in some places and none in others.
fn broken(thick: f32, told: f32, lump: f32) -> f32 {
    let strength = powder.drifted.w;
    let swell = 4.0 * strength;
    let lumped = thick * exp(swell * (2.0 * lump - 1.0)) * swell / max(sinh(swell), 1e-3);
    let covers = thick / (thick + strength * told);
    let soft = 0.22 + 0.5 * covers;
    let kept = smoothstep(1.0 - covers - 0.5 * soft, 1.0 - covers + 0.5 * soft, lump);
    return select(thick, lumped * kept, strength > 0.01);
}

// Over how many cells at its sides a box gives way to the next.
const EDGE: f32 = 3.0;

struct Found {
    // LEVELS outside them all.
    level: u32,
    // How much of what is here the box has, the next one the rest.
    share: f32,
};

fn found(p: vec3<f32>) -> Found {
    let level = box_of(p, 0u, 1.0);
    if level >= LEVELS {
        return Found(level, 0.0);
    }
    let at = box_place(level, p);
    let inside = min(at, vec3<f32>(CELLS) - at);
    return Found(level, saturate((min(inside.x, min(inside.y, inside.z)) - 1.0) / EDGE));
}

fn of_boxes(from_cells: texture_3d<f32>, here: Found, p: vec3<f32>) -> vec4<f32> {
    let fine = textureSampleLevel(from_cells, smooth_sampler, texel(here.level, box_place(here.level, p)), 0.0);
    if here.share >= 1.0 {
        return fine;
    }
    if here.level + 1u >= LEVELS {
        return fine * here.share;
    }
    let next = here.level + 1u;
    return mix(textureSampleLevel(from_cells, smooth_sampler, texel(next, box_place(next, p)), 0.0), fine, here.share);
}

// How far off along `way`, past `at`, the nearest box begins.
fn next_box(way: vec3<f32>, at: f32) -> f32 {
    let over = 1.0 / select(way, vec3<f32>(1e-6), abs(way) < vec3<f32>(1e-6));
    var nearest = NOWHERE;
    for (var level = 0u; level < LEVELS; level += 1u) {
        let corner = powder.levels[level].corner;
        let low = corner.xyz + 1.01 * corner.w - frame.camera.xyz;
        let high = low + (vec3<f32>(CELLS) - 2.02) * corner.w;
        let first = min(low * over, high * over);
        let last = max(low * over, high * over);
        let enters = max(first.x, max(first.y, first.z));
        if enters > at && enters < min(last.x, min(last.y, last.z)) {
            nearest = min(nearest, enters);
        }
    }
    return nearest;
}

// The way on from `p` to where its brick of box `level` ends.
fn brick_left(p: vec3<f32>, way: vec3<f32>, level: u32) -> f32 {
    let at = box_place(level, p) / f32(BRICK);
    let side = select(ceil(at) - at, at - floor(at), way < vec3<f32>(0.0));
    let left = max(side, vec3<f32>(1e-3)) / max(abs(way), vec3<f32>(1e-5));
    return min(left.x, min(left.y, left.z)) * f32(BRICK) * powder.levels[level].corner.w;
}

fn brick_empty(p: vec3<f32>, level: u32) -> bool {
    let at = min(vec3<u32>(max(box_place(level, p), vec3<f32>(0.0))) / BRICK, BRICKS - 1u);
    return bricks[2u * (level * BOX_BRICKS + at.x + BRICKS.x * (at.y + BRICKS.y * at.z)) + 1u] == 0u;
}

fn bright(color: vec3<f32>) -> f32 {
    return dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// How much darker the world at `p` is for the smoke between it and the sun.
fn shade_on(p: vec3<f32>) -> f32 {
    var sun = 0.0;
    var lost = 0.0;
    for (var index = frame.counts.y; index < frame.counts.y + frame.counts.x; index += 1u) {
        let light = lights[index];
        if u32(light.color_kind.w) != 2u {
            continue;
        }
        let way = -normalize(light.direction_decay.xyz);
        let level = box_of(p, 0u, 0.5);
        if level >= LEVELS {
            return 0.0;
        }
        let taken = smoke_toward(p, way, 1e4, level, 9u);
        if taken < 0.01 {
            continue;
        }
#ifdef RAY_TRACE
        if u32(light.extra.w) == RAY_SUN {
            // `p` is as far as a pixel beside its own shows the world, so it
            // may lie under it by about half a pixel.
            let away = distance(p, frame.camera.xyz);
            let lift = ray_lift(away) + 4.0 * away * frame.time.y;
            traced_sun = ray_sun_transmittance(p + way * lift, way, RAY_FAR);
        }
#endif
        var toward: vec3<f32>;
        let given = bright(light_reaching(light, p, &toward)) * max(way.y, 0.05);
        sun += given;
        // What goes through is spread, and most of it still comes down.
        lost += given * (1.0 - exp(-0.5 * taken));
    }
    if lost <= 0.0 {
        return 0.0;
    }
    let sky = bright(sky_reaching(probe_light(p, vec3<f32>(0.0), vec3<f32>(0.0), false)));
    return lost / (sun + sky);
}

const STEPS: u32 = 112u;
// How much longer the steps of a pixel are that walks by itself: a few do, and
// the whole pass waits for the last.
const STRIDE: f32 = 2.0;

fn march_from(start: f32, share: vec2<f32>, until: f32, stride: f32) -> Marched {
    let way = normalize(world_at(share, 0.001) - frame.camera.xyz);
    var out: Marched;
    out.far = vec2<f32>(NOWHERE, until);
    let sun = frame.sun.xyz;
    let sunlit = frame.sun_color.rgb * frame.sun_color.w * frame.sun.w;
    let angle = dot(way, sun);
    let straight = 0.7 * forward(angle, powder.albedo.w) + 0.3 * forward(angle, -0.15);
    var clear = 1.0;
    var gathered = vec3<f32>(0.0);
    var weight = 0.0;
    var stands = 0.0;
    var at = 0.02;
    for (var step = 0u; step < STEPS && at < until && clear > 0.012; step += 1u) {
        let from_here = found(frame.camera.xyz + way * at);
        if from_here.level >= LEVELS {
            at = next_box(way, at) + 0.01;
            continue;
        }
        let cell = powder.levels[from_here.level].corner.w;
        let long = min(stride * clamp(0.55 * cell, 0.03 + 0.02 * at, 0.12 + 0.035 * at), until - at + 0.01);
        // Somewhere in the step, by the pixel and the frame.
        let off = at + long * start;
        let p = frame.camera.xyz + way * off;
        let here = found(p);
        if here.level >= LEVELS {
            at = off;
            continue;
        }
        if brick_empty(p, here.level) && (here.share >= 1.0 || here.level + 1u >= LEVELS || brick_empty(p, here.level + 1u)) {
            at = off + brick_left(p, way, here.level) + 0.02;
            continue;
        }
        at += long;
        let smoke = of_boxes(cells, here, p);
        if smoke.x <= 1e-4 {
            continue;
        }
        // The noise goes with the wind.
        let air = p - powder.drifted.xyz;
        let lump = billows(air, off);
        let thick = broken(smoke.x, smoke.y, lump);
        if thick <= 1e-4 {
            continue;
        }
        let lit = of_boxes(light, here, p);
        // How it stands to the sun, finer than the cells: a lump's far side
        // has the lump before it.
        let ahead = billows(air + sun * (0.35 + 0.012 * off), off);
        let relief = clamp(0.8 + 1.7 * (lump - ahead), 0.2, 1.5);
        let glow = lit.rgb * mix(1.0, relief, 0.55) + sunlit * lit.w * straight * relief;
        let taken = 1.0 - exp(-thick * long);
        gathered += clear * taken * glow * powder.albedo.rgb;
        weight += clear * taken;
        stands += clear * taken * off;
        clear *= 1.0 - taken;
    }
    if weight > 1e-4 {
        out.far.x = stands / weight;
    }
    if until < NOWHERE && clear > 0.02 {
        clear *= 1.0 - shade_on(frame.camera.xyz + way * until);
    }
    out.color = vec4<f32>(gathered, 1.0 - clear);
    return out;
}

// The marches of a still.
const PHASES: u32 = 8u;

fn march(position: vec4<f32>, share: vec2<f32>, until: f32) -> Marched {
    let own = grain(position.xy);
    if powder.now.w < 1.0 {
        return march_from(fract(own + powder.now.w), share, until, 1.0);
    }
    var all: Marched;
    var weight = 0.0;
    for (var phase = 0u; phase < PHASES; phase += 1u) {
        let one = march_from(fract(own + f32(phase) / f32(PHASES)), share, until, 1.0);
        all.color += one.color / f32(PHASES);
        if one.far.x < NOWHERE {
            all.far.x += one.far.x * one.color.a;
            weight += one.color.a;
        }
    }
    all.far = vec2<f32>(select(NOWHERE, all.far.x / max(weight, 1e-6), weight > 0.0), until);
    return all;
}

@fragment
fn fs_march(@builtin(position) position: vec4<f32>) -> Marched {
    let share = position.xy / powder.size.xy;
    return march(position, share, world_far(share, textureLoad(scene_depth, world_pixel(share), 0)));
}

@fragment
fn fs_march_multisampled(@builtin(position) position: vec4<f32>) -> Marched {
    let share = position.xy / powder.size.xy;
    return march(position, share, world_far(share, textureLoad(scene_depth_multisampled, world_pixel(share), 0)));
}

// Whether the world of two pixels lies equally far off, from 1 down to 0. Past
// the last of the smoke all does.
fn alike(far: f32, own: f32) -> f32 {
    let ends = powder.wind.w;
    return exp2(-24.0 * abs(min(far, ends) - min(own, ends)) / (min(own, far) + 0.5));
}

@fragment
fn fs_gather(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(position.xy);
    let now = textureLoad(picture, pixel, 0);
    let weight = powder.previous_eye.w;
    let last = vec2<i32>(powder.size.xy) - 1;
    var low = now;
    var high = now;
    let own = textureLoad(distances, pixel, 0).xy;
    var stands = own.x;
    for (var index = 0; index < 9; index += 1) {
        if index == 4 {
            continue;
        }
        let beside = clamp(pixel + vec2<i32>(index % 3, index / 3) - 1, vec2<i32>(0), last);
        let far = textureLoad(distances, beside, 0).xy;
        // What was seen before something that stood here a frame ago, or
        // stands beside it, says nothing of the smoke behind that.
        if alike(far.y, own.y) < 0.05 {
            continue;
        }
        let value = textureLoad(picture, beside, 0);
        low = min(low, value);
        high = max(high, value);
        stands = min(stands, far.x);
    }
    if weight >= 1.0 || stands >= NOWHERE {
        return now;
    }
    // Where the smoke here was a frame ago.
    let share = position.xy / powder.size.xy;
    let p = frame.camera.xyz + normalize(world_at(share, 0.001) - frame.camera.xyz) * stands
        - powder.wind.xyz * powder.now.y;
    let clip = powder.previous_view_proj * vec4<f32>(p, 1.0);
    let was = vec2<f32>(clip.x, -clip.y) / clip.w * 0.5 + 0.5;
    if clip.w <= 0.0 || any(was < vec2<f32>(0.0)) || any(was > vec2<f32>(1.0)) {
        return now;
    }
    let room = 0.3 * (high - low);
    let kept = clamp(textureSampleLevel(before, smooth_sampler, was, 0.0), low - room, high + room);
    return mix(kept, now, weight);
}

struct Over {
    @builtin(sample_mask) mask: u32,
    @location(0) color: vec4<f32>,
#ifdef MOTION
    @location(1) motion: vec4<f32>,
#endif
#ifdef FOG_APART
    // For the finish (`rusty::distance_fog` `Apart`).
    @location(2) fog_light: vec4<f32>,
    @location(3) fog_hidden: vec4<f32>,
    @location(4) fog_covers: vec4<f32>,
#endif
};

fn over(position: vec4<f32>, depth: f32, mask: u32) -> Over {
    let share = (position.xy - powder.viewport.xy) / powder.viewport.zw;
    let own = world_far(share, depth);
    let at = share * powder.size.xy - 0.5;
    let first = floor(at);
    let part = at - first;
    let last = powder.size.xy - 1.0;
    var color = vec4<f32>(0.0);
    var stands = 0.0;
    var weights = 0.0;
    var nearest = 0.0;
    for (var index = 0u; index < 4u; index += 1u) {
        let corner = vec2<f32>(f32(index & 1u), f32(index >> 1u));
        let pixel = vec2<i32>(clamp(first + corner, vec2<f32>(0.0), last));
        let far = textureLoad(distances, pixel, 0).xy;
        let near = mix(1.0 - part, part, corner);
        // As far off as this pixel's world, by its own distance.
        let like = alike(far.y, own);
        nearest = max(nearest, like);
        let weight = (near.x * near.y + 0.002) * like;
        color += textureLoad(picture, pixel, 0) * weight;
        stands += min(far.x, 8000.0) * weight;
        weights += weight;
    }
    if nearest < 0.05 {
        let walked = march_from(grain(position.xy), share, own, STRIDE);
        color = walked.color;
        stands = min(walked.far.x, 8000.0);
        weights = 1.0;
    }
    color /= weights;
    if color.a <= 0.002 {
        discard;
    }
    var out: Over;
    out.mask = mask;
    // Its shade alone lies on the world.
    let off = min(stands / weights, own);
    out.color = fogged_premultiplied_at(color, position.xy, off);
#ifdef FOG_APART
    var hidden = 0.0;
    if !in_eye_water((position.xy - frame.viewport.xy) / frame.viewport.zw) {
        hidden = hidden_along(normalize(world_at(share, 0.001) - frame.camera.xyz) * off);
    }
    let fogged_apart = apart(out.color, hidden);
    out.fog_light = fogged_apart.light;
    out.fog_hidden = fogged_apart.hidden;
    out.fog_covers = fogged_apart.covers;
#endif
#ifdef MOTION
    let way = normalize(world_at(share, 0.001) - frame.camera.xyz);
    let p = frame.camera.xyz + way * stands / weights;
    // The shade alone moves nothing.
    let covers = select(color.a, 0.0, stands >= 7000.0 * weights);
    out.motion = marked_motion_output(position, previous_pixel(p - powder.wind.xyz * powder.now.y), covers, 0.35 * covers);
#endif
    return out;
}

@fragment
fn fs_over(@builtin(position) position: vec4<f32>) -> Over {
    return over(position, textureLoad(scene_depth, vec2<i32>(position.xy), 0), 0xffffffffu);
}

@fragment
fn fs_over_multisampled(in: Turned) -> Over {
    let turn = turn_of(scene_depth_multisampled, vec2<i32>(in.position.xy), in.turn);
    if turn.mask == 0u {
        discard;
    }
    return over(in.position, turn.z, turn.mask);
}
