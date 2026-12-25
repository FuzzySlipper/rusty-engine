// Particles on the graphics card (render-wgpu `particles/`): their steps
// (`cs_step`), and per view which of them it draws (`cs_list`), its draws
// (`cs_draws`) and their rows (`cs_rows`), which the billboard and cube
// pipelines of `effects.wgsl` read as instances. Between the list and the
// draws the keys are compacted and sorted by the kernels of `splats.wgsl`.
//
// Particles live in a pool of places in blocks of `BLOCK`. A segment is a
// run of blocks one emitter spawns into, round and round. A place is alive
// while it carries its segment's serial and its age is under its lifetime,
// so blocks another emitter let go need no clearing. A particle keeps the
// description (`rows`) it was born with.

#import rusty::depth::depth_empty

struct Particle {
    position: vec3<f32>,
    age: f32,
    velocity: vec3<f32>,
    lifetime: f32,
    // Where the previous frame drew it.
    previous: vec3<f32>,
    // Its segment's serial.
    owner: u32,
    // Where it was born, which its collision volumes stand around.
    origin: vec3<f32>,
    // Its description's first vector in `rows`.
    row: u32,
    // Its own random number.
    seed: u32,
    // How often it bounced (`IMPACTS`); `ASLEEP` once it has come to rest,
    // its velocity then the way up from what it lies on; and in the upper
    // half how large it is beside its description (`root_of`).
    state: u32,
    // The wind of the place it was born at, along x and z, in `MOST_WIND`.
    wind: u32,
    // How far it has turned, in radians.
    turned: f32,
};

const IMPACTS: u32 = 0x7fffu;
const ASLEEP: u32 = 0x8000u;
const ROOTS: f32 = 4096.0;
// Metres per second.
const MOST_WIND: f32 = 64.0;

fn asleep(particle: Particle) -> bool {
    return (particle.state & ASLEEP) != 0u;
}

// The root of how large it is beside its description. Everything about it
// goes as in the same thing larger: its lengths by the scale, its speeds and
// its times by the root.
fn root_of(particle: Particle) -> f32 {
    return f32(particle.state >> 16u) / ROOTS;
}

fn scale_of(particle: Particle) -> f32 {
    let root = root_of(particle);
    return root * root;
}

const BLOCK: u32 = 64u;

// The words a step or a view's list is told by, and the descriptions.
@group(0) @binding(2) var<storage, read> tables: array<u32>;
@group(0) @binding(3) var<storage, read> rows: array<vec4<f32>>;

// --- Descriptions ------------------------------------------------------------
//
// A description is `ROW` vectors, then its size keys (age, size), its colour
// keys (age, then the colour) and its collision volumes (normal and offset,
// or the two corners; w of the second 1 for a box).

const ROW: u32 = 12u;

const CUBE: u32 = 1u;
const WORLD_SIZE: u32 = 2u;
const ADDITIVE: u32 = 4u;
const COLLIDES: u32 = 8u;
const KILLED: u32 = 16u;
const FACES_VELOCITY: u32 = 32u;
const FACES_WORLD: u32 = 64u;
const TURNED: u32 = 128u;
const BALL: u32 = 256u;
const BACKDROP: u32 = 512u;
const MEETS_WORLD: u32 = 1024u;
const ANY_FRAME: u32 = 2048u;

// --- Steps -------------------------------------------------------------------


struct Step {
    // x: seconds; y: 1 when a frame drew since the last step, so where each
    // particle is now is where that frame drew it; z: the seconds the steps
    // after it take.
    time: vec4<f32>,
    // x: the step's first word in `tables`; its blocks' pairs (block,
    // segment) start there.
    first: vec4<u32>,
    // xyz: what the world's origin moved every place by before it, but for
    // the backdrop's.
    shift: vec4<f32>,
};

@group(0) @binding(0) var<uniform> step: Step;
@group(0) @binding(1) var<storage, read_write> pool: array<Particle>;

fn number(at: u32) -> f32 {
    return bitcast<f32>(tables[at]);
}

fn vector(at: u32) -> vec3<f32> {
    return vec3<f32>(number(at), number(at + 1u), number(at + 2u));
}

// The air of the steps one frame takes.
struct Air {
    // xy: the wind's direction over the ground (world x, z); z: its strength;
    // w: its gustiness (`Frame.wind`).
    wind: vec4<f32>,
    // x: presentation time at the end of the last step; y: the stirrers.
    time: vec4<f32>,
    // Each a body in the air: xyz: its middle, w: its radius; xyz: its
    // velocity, w: how strongly it drags the air along; x: how fast it blows
    // the air away from its middle.
    stirrers: array<vec4<f32>, 96>,
};

@group(0) @binding(17) var<uniform> air: Air;

// The wind's speed at a strength of 1, in metres per second.
const WIND_SPEED: f32 = 3.0;

// What stirs the air at `position`: a body takes it along and pushes it
// aside, out to twice its radius.
fn stirred(position: vec3<f32>) -> vec3<f32> {
    var flow = vec3<f32>(0.0);
    for (var index = 0u; index < u32(air.time.y); index += 1u) {
        let body = air.stirrers[index * 3u];
        let going = air.stirrers[index * 3u + 1u];
        let away = position - body.xyz;
        let far = length(away);
        let blast = air.stirrers[index * 3u + 2u].x;
        let near = 1.0 - smoothstep(1.0, 2.0, far / max(body.w, 1e-3));
        if near > 0.0 {
            let aside = away / max(far, 1e-4);
            flow += near * (going.w * (going.xyz + 0.6 * length(going.xyz) * aside) + blast * aside);
        }
    }
    return flow;
}

// Eddies `metres` wide at presentation time `time`, about 1 metre a second:
// three sizes of whirls that nothing piles up in or runs out of, each turned
// its own way so no axis shows.
fn eddies(position: vec3<f32>, metres: f32, time: f32) -> vec3<f32> {
    let one = mat3x3<f32>(0.36, 0.48, -0.8, -0.8, 0.6, 0.0, 0.48, 0.64, 0.6);
    let two = one * one;
    let scale = 3.14159 / metres;
    let whirl = array<vec3<f32>, 3>(
        position * scale + vec3<f32>(0.0, 1.7, 3.1) + time * 0.4,
        (one * position) * (scale * 2.13) + vec3<f32>(2.0, 0.3, 5.2) - time * 0.9,
        (two * position) * (scale * 4.37) + vec3<f32>(4.1, 2.9, 0.7) + time * 1.7,
    );
    var flows: array<vec3<f32>, 3>;
    for (var size = 0u; size < 3u; size += 1u) {
        let at = whirl[size];
        flows[size] = sin(at.zxy) + cos(at.yzx);
    }
    // Each turned back; together as fast as one of them.
    return 0.8 * (flows[0] + 0.6 * (flows[1] * one) + 0.35 * (flows[2] * two));
}

// How the air moves about `particle`, `left` seconds before the last step's
// end.
fn air_at(particle: Particle, left: f32) -> vec3<f32> {
    let position = particle.position;
    let row = particle.row;
    let share = rows[row + 9u].w;
    let root = root_of(particle);
    let eddy = rows[row + 10u].xy * vec2<f32>(root, root * root);
    let time = air.time.x - left;
    let own_wind = share * MOST_WIND * unpack2x16snorm(particle.wind);
    var flow = vec3<f32>(own_wind.x, 0.0, own_wind.y);
    if share != 0.0 && air.wind.z != 0.0 {
        // In the gusts of `wind_lean` (view.wgsl).
        let place = dot(position.xz, vec2<f32>(0.37, 0.61));
        let gust = 0.5 + 0.5 * sin(time * GUST_RATE + place) * sin(time * GUST_RATE_2 + place * 1.7);
        let speed = share * WIND_SPEED * air.wind.z * mix(1.0, gust, air.wind.w);
        flow += speed * vec3<f32>(air.wind.x, 0.0, air.wind.y);
    }
    if eddy.x > 0.0 {
        flow += eddy.x * eddies(position, eddy.y, time * eddy.x / eddy.y);
    }
    if (bitcast<u32>(rows[row + 2u].w) & BACKDROP) == 0u {
        flow += stirred(position);
    }
    return flow;
}

// view.wgsl's.
const GUST_RATE: f32 = 0.9;
const GUST_RATE_2: f32 = 2.3;

// PCG: the same seed and particle give the same draws.
fn scrambled(value: u32) -> u32 {
    let state = value * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

var<private> random_state: u32;

fn random() -> f32 {
    random_state = scrambled(random_state);
    return f32(random_state >> 8u) / 16777216.0;
}

// The particle's own draw number `nth`, 0 to 1, the same all its life.
fn own(seed: u32, nth: u32) -> f32 {
    return f32(scrambled(seed + nth * 7919u) >> 8u) / 16777216.0;
}

struct Hit {
    // The share of the way to it; over 1 for none.
    time: f32,
    normal: vec3<f32>,
};

fn sweep_plane(begin: vec3<f32>, to: vec3<f32>, radius: f32, plane: vec4<f32>) -> Hit {
    let first = dot(plane.xyz, begin) - plane.w - radius;
    let last = dot(plane.xyz, to) - plane.w - radius;
    if first < 0.0 {
        return Hit(0.0, plane.xyz);
    }
    if last >= 0.0 || first == last {
        return Hit(2.0, plane.xyz);
    }
    return Hit(first / (first - last), plane.xyz);
}

fn sweep_box(begin: vec3<f32>, to: vec3<f32>, low: vec3<f32>, high: vec3<f32>) -> Hit {
    if all(begin >= low) && all(begin <= high) {
        // Out through the nearest face.
        var nearest = Hit(0.0, vec3<f32>(0.0, 1.0, 0.0));
        var best = 1e30;
        for (var axis = 0u; axis < 3u; axis += 1u) {
            var normal = vec3<f32>(0.0);
            normal[axis] = 1.0;
            if begin[axis] - low[axis] < best {
                best = begin[axis] - low[axis];
                nearest.normal = -normal;
            }
            if high[axis] - begin[axis] < best {
                best = high[axis] - begin[axis];
                nearest.normal = normal;
            }
        }
        return nearest;
    }
    var enter = 0.0;
    var leave = 1.0;
    var normal = vec3<f32>(0.0);
    for (var axis = 0u; axis < 3u; axis += 1u) {
        let along = to[axis] - begin[axis];
        if abs(along) < 1e-9 {
            if begin[axis] < low[axis] || begin[axis] > high[axis] {
                return Hit(2.0, normal);
            }
            continue;
        }
        let one = (low[axis] - begin[axis]) / along;
        let other = (high[axis] - begin[axis]) / along;
        if min(one, other) > enter {
            enter = min(one, other);
            normal = vec3<f32>(0.0);
            normal[axis] = -sign(along);
        }
        leave = min(leave, max(one, other));
        if enter > leave {
            return Hit(2.0, normal);
        }
    }
    return Hit(enter, normal);
}

// --- What the scene draws ----------------------------------------------------
//
// Particles meet the scene as the last frame's depths have it: the view's
// own, kept at half its size (`cs_seen`), and where that does not see, the
// shadow maps that look down from the sky and from the sun.

struct Surface {
    view_proj: mat4x4<f32>,
    inverse: mat4x4<f32>,
    // xy: its first texel; z: 1 for the view's own; w: its shadow page.
    first: vec4<f32>,
    // xy: its texels.
    size: vec4<f32>,
};

struct Surfaces {
    // x: how many views there are; y: how many sheets of water.
    count: vec4<u32>,
    // The heights the sea's surface is between, where one is shown.
    sea: vec4<f32>,
    views: array<Surface, 6>,
    // Each sheet's low x and z and high x and z, then its height.
    sheets: array<vec4<f32>, 32>,
};

@group(0) @binding(18) var<uniform> surfaces: Surfaces;
@group(0) @binding(19) var seen: texture_2d<f32>;
@group(0) @binding(20) var shadow_pages: texture_depth_2d_array;

fn surface_depth(view: u32, texel: vec2<i32>) -> f32 {
    let size = vec2<i32>(ceil(surfaces.views[view].size.xy));
    let first = surfaces.views[view].first;
    let at = clamp(texel, vec2<i32>(0), size - 1) + vec2<i32>(first.xy);
    if first.z > 0.5 {
        return textureLoad(seen, at, 0).x;
    }
    return textureLoad(shadow_pages, at, i32(first.w), 0);
}

// The place drawn at `texel`; far off where nothing is.
fn surface_place(view: u32, texel: vec2<i32>) -> vec3<f32> {
    // The view's own is of the first of the four pixels a texel stands for.
    let within = select(0.5, 0.25, surfaces.views[view].first.z > 0.5);
    let share = (vec2<f32>(texel) + within) / surfaces.views[view].size.xy;
    let place = surfaces.views[view].inverse
        * vec4<f32>(share.x * 2.0 - 1.0, 1.0 - share.y * 2.0, max(surface_depth(view, texel), 1e-7), 1.0);
    return place.xyz / place.w;
}

struct Under {
    // Whether the view looks at the place at all.
    seen: bool,
    // The surface there, by a place on it and the way up from it.
    surface: vec3<f32>,
    normal: vec3<f32>,
    // How far behind it the place is; before it, under 0.
    by: f32,
};

fn under(view: u32, place: vec3<f32>) -> Under {
    var out: Under;
    let clip = surfaces.views[view].view_proj * vec4<f32>(place, 1.0);
    let ndc = clip.xyz / clip.w;
    if clip.w <= 0.0 || any(abs(ndc) > vec3<f32>(1.0)) || ndc.z < 0.0 {
        return out;
    }
    out.seen = true;
    let texel = vec2<i32>(vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5) * surfaces.views[view].size.xy);
    let depth = surface_depth(view, texel);
    if depth_empty(depth) {
        out.by = -1e6;
        return out;
    }
    out.surface = surface_place(view, texel);
    // By the neighbour each way that lies nearer: the other may be of a thing
    // before or behind.
    let across = nearer_step(view, texel, vec2<i32>(1, 0), out.surface);
    let down = nearer_step(view, texel, vec2<i32>(0, 1), out.surface);
    let normal = cross(down, across);
    let long = length(normal);
    out.normal = select(vec3<f32>(0.0, 1.0, 0.0), normal / long, long > 0.0);
    out.by = dot(out.surface - place, out.normal);
    return out;
}

fn nearer_step(view: u32, texel: vec2<i32>, step: vec2<i32>, surface: vec3<f32>) -> vec3<f32> {
    let one = surface_place(view, texel + step) - surface;
    let other = surface - surface_place(view, texel - step);
    let last = vec2<i32>(ceil(surfaces.views[view].size.xy)) - 1;
    let ahead = all(texel + step <= last);
    let behind = all(texel - step >= vec2<i32>(0));
    return select(other, one, ahead && (!behind || dot(one, one) < dot(other, other)));
}

// Where the way from `begin` to `to` first meets what the scene draws. The
// first view that sees both ends answers.
fn sweep_scene(begin: vec3<f32>, to: vec3<f32>, radius: f32) -> Hit {
    let way = distance(begin, to);
    // The sea may have risen over one since, or shown it edge-on.
    let slack = select(0.05, 0.4, begin.y > surfaces.sea.x && begin.y < surfaces.sea.y);
    for (var view = 0u; view < surfaces.count.x; view += 1u) {
        let last = under(view, to);
        if !last.seen {
            continue;
        }
        let first = under(view, begin);
        if !first.seen || first.by > slack {
            continue;
        }
        if last.by <= 0.0 {
            return Hit(2.0, vec3<f32>(0.0));
        }
        // One that was behind the plane of what now hides it went past its
        // side, where this view does not see.
        let before = last.by - dot(begin - to, last.normal);
        if before > slack {
            continue;
        }
        let time = clamp(before / min(before - last.by, -1e-6), 0.0, 1.0);
        return Hit(max(time - radius / max(way, 1e-4), 0.0), last.normal);
    }
    return Hit(2.0, vec3<f32>(0.0));
}

// Where the way first comes down on one of the scene's flat waters.
fn sweep_waters(begin: vec3<f32>, to: vec3<f32>, radius: f32) -> Hit {
    var nearest = Hit(2.0, vec3<f32>(0.0));
    for (var index = 0u; index < surfaces.count.y; index += 1u) {
        let box = surfaces.sheets[index * 2u];
        let height = surfaces.sheets[index * 2u + 1u].x + radius;
        if begin.y < height - 0.05 || to.y >= height || to.y >= begin.y {
            continue;
        }
        let time = clamp((begin.y - height) / (begin.y - to.y), 0.0, 1.0);
        let at = mix(begin.xz, to.xz, time);
        if all(at >= box.xy) && all(at <= box.zw) && time < nearest.time {
            nearest = Hit(time, vec3<f32>(0.0, 1.0, 0.0));
        }
    }
    return nearest;
}

// The height of the sea's surface where the eye sees it at `place`, or
// `place`'s own.
fn sea_height(place: vec3<f32>) -> f32 {
    let at = under(0u, place);
    let sees = surfaces.views[0].first.z > 0.5 && at.seen && at.normal.y > 0.5;
    return select(place.y, at.surface.y, sees && abs(at.surface.y - place.y) < 0.3);
}

// One the air holds to less than this falls lightly enough to float, metres
// per second; a heavier one goes under.
const FLOATS: f32 = 4.0;
// How the water holds one that floats against the wind, per second.
const WATER_HOLDS: f32 = 25.0;

fn floats(row: u32) -> bool {
    let drag = rows[row + 9u].z;
    return length(rows[row].xyz) < FLOATS * drag;
}

struct Region {
    // The view's first texel and its size in its target.
    first: vec2<u32>,
    size: vec2<u32>,
};

@group(0) @binding(21) var<uniform> region: Region;
@group(0) @binding(22) var drawn_depth: texture_depth_2d;
@group(0) @binding(23) var drawn_depth_multisampled: texture_depth_multisampled_2d;
@group(0) @binding(24) var seen_to: texture_storage_2d<r32float, write>;

// The first of the four pixels a texel stands for.
@compute @workgroup_size(8, 8)
fn cs_seen(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = min(id.xy * 2u, region.size - 1u) + region.first;
    textureStore(seen_to, id.xy, vec4<f32>(textureLoad(drawn_depth, at, 0), 0.0, 0.0, 0.0));
}

@compute @workgroup_size(8, 8)
fn cs_seen_multisampled(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = min(id.xy * 2u, region.size - 1u) + region.first;
    textureStore(seen_to, id.xy, vec4<f32>(textureLoad(drawn_depth_multisampled, at, 0), 0.0, 0.0, 0.0));
}

// The particle moved `seconds` on among its description's volumes, and what
// the scene draws.
fn collided(start: Particle, seconds: f32) -> Particle {
    var particle = start;
    let bounce = rows[particle.row + 5u];
    let limits = bitcast<vec4<u32>>(rows[particle.row + 6u]);
    let flags = bitcast<u32>(rows[particle.row + 2u].w);
    let kills = (flags & KILLED) != 0u;
    let radius = bounce.x * scale_of(particle);
    var left = seconds;
    for (var turn = 0u; turn < 4u && left > 1e-6; turn += 1u) {
        let begin = particle.position - particle.origin;
        let to = begin + particle.velocity * left;
        var nearest = Hit(2.0, vec3<f32>(0.0));
        // Against the scene once: it is not there to a hair.
        var steep = false;
        var sheet = false;
        var sea = false;
        if turn == 0u && (flags & MEETS_WORLD) != 0u {
            let ahead = particle.position + particle.velocity * left;
            nearest = sweep_scene(particle.position, ahead, radius);
            // What meets a wall does not rest on it.
            steep = nearest.normal.y < 0.5;
            let height = mix(particle.position.y, ahead.y, nearest.time);
            sea = !steep && nearest.time <= 1.0 && height > surfaces.sea.x && height < surfaces.sea.y;
            let water = sweep_waters(particle.position, ahead, radius);
            if water.time < nearest.time {
                nearest = water;
                steep = false;
                sheet = true;
                sea = false;
            }
        }
        for (var index = 0u; index < limits.z; index += 1u) {
            let low = rows[limits.y + index * 2u];
            let high = rows[limits.y + index * 2u + 1u];
            var hit: Hit;
            if high.w > 0.5 {
                hit = sweep_box(begin, to, low.xyz - radius, high.xyz + radius);
            } else {
                hit = sweep_plane(begin, to, radius, low);
            }
            if hit.time < nearest.time {
                nearest = hit;
                steep = false;
                sheet = false;
                sea = false;
            }
        }
        if nearest.time > 1.0 {
            break;
        }
        particle.position += particle.velocity * (nearest.time * left) + nearest.normal * 1e-4;
        left *= 1.0 - nearest.time;
        if sheet || sea {
            if kills || !floats(particle.row) {
                particle.age = particle.lifetime;
                return particle;
            }
            particle.velocity = vec3<f32>(particle.velocity.x, 0.0, particle.velocity.z) * exp(-WATER_HOLDS * seconds);
            particle.position += particle.velocity * left;
            if sea {
                particle.position.y = sea_height(particle.position) + radius;
            }
            return particle;
        }
        let into = dot(particle.velocity, nearest.normal);
        if into < 0.0 {
            let part = nearest.normal * into;
            particle.velocity = (particle.velocity - part) * (1.0 - bounce.z) - part * bounce.y;
        }
        particle.state += u32((particle.state & IMPACTS) < IMPACTS);
        let enough = (particle.state & IMPACTS) >= limits.x;
        if enough && kills {
            particle.age = particle.lifetime;
            return particle;
        }
        if !steep && (enough || length(particle.velocity) <= bounce.w) {
            particle.velocity = nearest.normal;
            particle.state |= ASLEEP;
            return particle;
        }
    }
    particle.position += particle.velocity * left;
    return particle;
}

// How fast one lying about lets air pass before it is swept up, in metres
// per second.
const SWEPT_UP: f32 = 1.5;

fn moved(start: Particle, seconds: f32) -> Particle {
    var particle = start;
    particle.age += seconds;
    if particle.age >= particle.lifetime || seconds <= 0.0 {
        return particle;
    }
    let root = root_of(particle);
    let drag = rows[particle.row + 9u].z / root;
    if asleep(particle) {
        if drag <= 0.0 {
            return particle;
        }
        let flow = stirred(particle.position);
        if dot(flow, flow) < SWEPT_UP * SWEPT_UP {
            return particle;
        }
        particle.state &= ~(ASLEEP | IMPACTS);
        particle.position += particle.velocity * 0.01;
        particle.velocity = vec3<f32>(0.0, 0.5 * length(flow), 0.0);
    }
    let pull = rows[particle.row].xyz;
    if drag > 0.0 {
        // Toward where the air holds it against what pulls it.
        let steady = air_at(particle, step.time.z) + pull / drag;
        particle.velocity = steady + (particle.velocity - steady) * exp(-drag * seconds);
    } else {
        particle.velocity += pull * seconds;
    }
    let spins = rows[particle.row + 11u].xy;
    if any(spins != vec2<f32>(0.0)) {
        particle.turned += mix(spins.x, spins.y, own(particle.seed, 1u)) * seconds / root;
    }
    if (bitcast<u32>(rows[particle.row + 2u].w) & COLLIDES) != 0u {
        return collided(particle, seconds);
    }
    particle.position += particle.velocity * seconds;
    return particle;
}

// A spawn is `SPAWN` words: its description, the first of its places in the
// segment, how many, its first particle's number, the emitter's seed; when
// in the step the first is born and the seconds between them; where the
// anchor stood at the step's start and stands at its end. Then, for an
// emitter with a list of places, the list's first vector in `rows` and how
// many places it has, 0 for none, and whether they are as large as their
// place says; the anchor is then how far from a place.
const SPAWN: u32 = 16u;

// Which of a list's `count` places the `nth` born is at: each has two vectors
// (`particles/places.rs`), and the w of the first is the share of all births
// at it or before. By steps of the golden ratio, any run of births is spread
// over the places as their weights say.
fn place_of(first: u32, count: u32, nth: u32) -> u32 {
    let pick = f32((nth * 2654435769u) >> 8u) / 16777216.0;
    var low = 0u;
    var high = count - 1u;
    while low < high {
        let middle = (low + high) / 2u;
        if pick < rows[first + middle * 2u].w {
            high = middle;
        } else {
            low = middle + 1u;
        }
    }
    return first + low * 2u;
}

fn born(spawn: u32, index: u32, serial: u32) -> Particle {
    var particle: Particle;
    let number_of = tables[spawn + 3u] + index;
    random_state = scrambled(tables[spawn + 4u] ^ scrambled(number_of));
    let row = tables[spawn];
    let lifetimes = vec2<f32>(rows[row].w, rows[row + 1u].w);
    let at = min(number(spawn + 5u) + number(spawn + 6u) * f32(index), step.time.x);
    let share = select(1.0, at / step.time.x, step.time.x > 0.0);
    particle.row = row;
    particle.owner = serial;
    particle.lifetime = mix(lifetimes.x, lifetimes.y, random());
    let across = vec3<f32>(random(), random(), random());
    particle.velocity = mix(rows[row + 1u].xyz, rows[row + 2u].xyz, across);
    particle.seed = random_state;
    let begin = vector(spawn + 7u);
    let to = vector(spawn + 10u);
    particle.origin = mix(begin, to, share);
    var scale = 1.0;
    let places = tables[spawn + 14u];
    if places > 0u {
        let place = place_of(tables[spawn + 13u], places, number_of + scrambled(tables[spawn + 4u]));
        let about = rows[place + 1u];
        if tables[spawn + 15u] != 0u {
            scale = about.y;
        }
        let side = about.x * (vec2<f32>(random(), random()) * 2.0 - 1.0);
        particle.origin = particle.origin * scale + rows[place].xyz + vec3<f32>(side.x, 0.0, side.y);
        particle.wind = pack2x16snorm(about.zw / MOST_WIND);
    }
    let root = sqrt(scale);
    particle.state = u32(clamp(round(root * ROOTS), 1.0, 65535.0)) << 16u;
    particle.lifetime *= root;
    let flags = bitcast<u32>(rows[row + 2u].w);
    let extents = rows[row + 7u];
    if any(extents.xyz > vec3<f32>(0.0)) {
        var within = vec3<f32>(random(), random(), random()) * 2.0 - 1.0;
        if (flags & BALL) != 0u {
            let up = random() * 2.0 - 1.0;
            let turn = random() * 6.2831853;
            let out = pow(random(), 1.0 / 3.0);
            within = out * vec3<f32>(vec2<f32>(cos(turn), sin(turn)) * sqrt(1.0 - up * up), up).xzy;
        }
        particle.origin += within * extents.xyz * scale;
    }
    let cone = rows[row + 8u];
    let speeds = rows[row + 9u].xy;
    if any(speeds != vec2<f32>(0.0)) {
        let along = mix(1.0, cone.w, random());
        let turn = random() * 6.2831853;
        let side = normalize(cross(cone.xyz, select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(cone.y) > 0.9)));
        let out = cos(turn) * side + sin(turn) * cross(cone.xyz, side);
        particle.velocity += mix(speeds.x, speeds.y, random())
            * (cone.xyz * along + out * sqrt(max(1.0 - along * along, 0.0)));
    }
    particle.velocity *= root;
    if step.time.x > 0.0 {
        particle.velocity += extents.w * (to - begin) / step.time.x;
    }
    if (flags & TURNED) != 0u {
        particle.turned = random() * 6.2831853;
    }
    particle.position = particle.origin;
    particle.previous = particle.origin;
    return moved(particle, step.time.x - at);
}

@compute @workgroup_size(64)
fn cs_step(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) local: u32,
) {
    let entry = step.first.x + group.x * 2u;
    let block = tables[entry];
    // A segment is its serial, its first block, its places, and its first
    // spawn and their number this step.
    let segment = tables[entry + 1u];
    let serial = tables[segment];
    let index = block * BLOCK + local;
    var particle = pool[index];
    var alive = particle.owner == serial && particle.age < particle.lifetime;
    if alive {
        if (bitcast<u32>(rows[particle.row + 2u].w) & BACKDROP) == 0u {
            particle.position += step.shift.xyz;
            particle.previous += step.shift.xyz;
            particle.origin += step.shift.xyz;
        }
        if step.time.y > 0.5 {
            particle.previous = particle.position;
        }
        particle = moved(particle, step.time.x);
        pool[index] = particle;
        alive = particle.age < particle.lifetime;
    }
    if alive {
        return;
    }
    let places = tables[segment + 2u];
    let place = (block - tables[segment + 1u]) * BLOCK + local;
    let spawns = tables[segment + 4u];
    for (var each = 0u; each < spawns; each += 1u) {
        let spawn = tables[segment + 3u] + each * SPAWN;
        let nth = (place + places - tables[spawn + 1u]) % places;
        if nth < tables[spawn + 2u] {
            pool[index] = born(spawn, nth, serial);
            return;
        }
    }
}


// --- A view's list -----------------------------------------------------------

struct List {
    view_proj: mat4x4<f32>,
    // xyz: the eye; w: no wave of the sea looked down on stands higher.
    eye: vec4<f32>,
    // xyz: the way the view looks; w: 1 to list only what may lie under
    // that sea.
    forward: vec4<f32>,
    // xy: a screen-sized unit's half extents in clip units; zw: the
    // projection's scales, a metre's.
    unit: vec4<f32>,
    // x: the least size drawn on the screen, in units; y: 1 when nothing
    // moved since the last frame drawn; zw: the view's size in pixels.
    sizes: vec4<f32>,
    // x: blocks listed; y: where the descriptions' buckets start in
    // `tables`; z: where the buckets do; w: the buckets.
    counts: vec4<u32>,
};

// `tables` holds the listed blocks, each its block and its segment's serial;
// by description, its bucket or `INVALID`; and the buckets, each `BUCKET`
// words: its first row, its vertices (or indices), and which of its look's
// particles it has (`FINE`, `BROAD`).
@group(0) @binding(4) var<storage, read> particles: array<Particle>;
@group(0) @binding(5) var<uniform> list: List;

const INVALID: u32 = 0xffffffffu;
// The key of a place not listed, which the compaction leaves out
// (`splat_common.wgsl` `CULLED`): no listed particle's nearness is it.
const HIDDEN: u32 = 0xffffu;
const BUCKET: u32 = 3u;
// The third word of a bucket: nothing; the soft billboards of a look that
// are drawn over the view; or, in the bucket after it, the broad ones, drawn
// into a picture half the view's size (`effects.wgsl` `fs_broad_over`).
const FINE: u32 = 1u;
const BROAD: u32 = 2u;
// Pixels a billboard is across to be a broad one: magnified, its picture has
// nothing finer to show.
const BROAD_PIXELS: f32 = 128.0;
// The views' worth of pixels a view's fine and its broad billboards take at
// most. Past it fewer are drawn, each hiding as much more.
const FINE_LAYERS: f32 = 24.0;
const BROAD_LAYERS: f32 = 64.0;
// What the tally counts of a view's worth.
const LAYER: f32 = 2048.0;
// The bits of a key under its bucket: how near the eye it is.
const DEPTH_BITS: u32 = 16u;

// How much longer than it is wide one is that streaks the way it flies.
fn streak_of(particle: Particle) -> f32 {
    let stretch = rows[particle.row + 10u].z;
    if stretch == 0.0 || asleep(particle)
        || (bitcast<u32>(rows[particle.row + 2u].w) & FACES_VELOCITY) == 0u {
        return 0.0;
    }
    return stretch * root_of(particle) * length(particle.velocity);
}

struct Shown {
    size: f32,
    // Half extents in clip units, and 1 when they are a world size's.
    half_x: f32,
    half_y: f32,
    world: f32,
};

// The two keys `age` lies between and how far along, the last key past the
// end. Keys are `stride` vectors, their age in x.
struct Between {
    left: u32,
    right: u32,
    share: f32,
};

fn between(first: u32, count: u32, stride: u32, age: f32) -> Between {
    for (var key = 0u; key + 1u < count; key += 1u) {
        let left = first + key * stride;
        let end = rows[left + stride].x;
        if age <= end {
            let start = rows[left].x;
            let share = select((age - start) / (end - start), 0.0, end == start);
            return Between(left, left + stride, clamp(share, 0.0, 1.0));
        }
    }
    let last = first + (count - 1u) * stride;
    return Between(last, last, 0.0);
}

// Each end weighted, so finite keys of any size blend to a finite value.
fn size_at(row: u32, age: f32) -> f32 {
    let keys = bitcast<vec4<u32>>(rows[row + 4u]);
    if keys.y == 0u {
        return 1.0;
    }
    let at = between(keys.x, keys.y, 1u, age);
    return rows[at.left].y * (1.0 - at.share) + rows[at.right].y * at.share;
}

fn color_at(row: u32, age: f32) -> vec4<f32> {
    let keys = bitcast<vec4<u32>>(rows[row + 4u]);
    if keys.w == 0u {
        return vec4<f32>(1.0);
    }
    let at = between(keys.z, keys.w, 2u, age);
    return rows[at.left + 1u] * (1.0 - at.share) + rows[at.right + 1u] * at.share;
}

fn shown(particle: Particle, age: f32) -> Shown {
    let row = particle.row;
    let flags = bitcast<u32>(rows[row + 2u].w);
    let size = max(size_at(row, age), 0.0) * (1.0 - rows[row + 10u].w * own(particle.seed, 2u)) * scale_of(particle);
    if (flags & (CUBE | WORLD_SIZE)) != 0u {
        return Shown(size, 0.5 * size * list.unit.z, 0.5 * size * list.unit.w, 1.0);
    }
    let units = max(size, list.sizes.x);
    return Shown(size, units * list.unit.x, units * list.unit.y, 0.0);
}


@group(0) @binding(6) var<storage, read_write> keys: array<u32>;
@group(0) @binding(7) var<storage, read_write> places: array<u32>;
@group(0) @binding(8) var<storage, read_write> tally: array<atomic<u32>>;

@compute @workgroup_size(64)
fn cs_list(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) local: u32,
) {
    let key = group.x * BLOCK + local;
    let index = tables[group.x * 2u] * BLOCK + local;
    keys[key] = HIDDEN;
    let particle = particles[index];
    if particle.owner != tables[group.x * 2u + 1u] || particle.age >= particle.lifetime {
        return;
    }
    let row = particle.row;
    let bucket = tables[list.counts.y + bitcast<u32>(rows[row + 3u].w)];
    if bucket == INVALID {
        return;
    }
    let cube = (bitcast<u32>(rows[row + 2u].w) & CUBE) != 0u;
    var shape = shown(particle, particle.age / particle.lifetime);
    if list.forward.w > 0.5 {
        // One sized on the screen counts by its middle.
        let reach = select(0.5 * shape.size * shape.world, shape.size, cube);
        if particle.position.y - reach >= list.eye.w {
            return;
        }
    }
    let across = vec2<f32>(shape.half_x, shape.half_y) * list.sizes.zw;
    // A streak reaches as far past its middle every way.
    let streak = streak_of(particle);
    shape.half_x += 0.5 * streak * list.unit.z * shape.world;
    shape.half_y += 0.5 * streak * list.unit.w * shape.world;
    let clip = list.view_proj * vec4<f32>(particle.position, 1.0);
    // A cube reaches its half diagonal, before and behind its middle too.
    let wide = select(1.0, 2.0, cube);
    let half = vec2<f32>(shape.half_x, shape.half_y) * wide
        * select(clip.w, 1.0, shape.world > 0.5);
    let reach = select(0.0, shape.size, cube);
    if clip.w + reach <= 0.0
        || any(abs(clip.xy) - abs(half) > vec2<f32>(clip.w + reach * 2.0) * 1.01)
        || (!cube && (clip.z < 0.0 || clip.z > clip.w)) {
        return;
    }
    // Far first, 2 cm apart at 100 m.
    let depth = max(dot(particle.position - list.eye.xyz, list.forward.xyz), 0.0);
    let near = 1.0 - clamp(log2(depth * 20.0 + 1.0) / 24.0, 0.0, 1.0);
    var into = bucket;
    if tables[list.counts.z + bucket * BUCKET + 2u] == FINE {
        let pixels = min(across.x, across.y) / select(1.0, max(clip.w, 1e-3), shape.world > 0.5);
        let broad = u32(pixels >= BROAD_PIXELS);
        into += broad;
        let low = max(clip.xy - half, vec2<f32>(-clip.w));
        let high = min(clip.xy + half, vec2<f32>(clip.w));
        let seen = max(high - low, vec2<f32>(0.0)) / (2.0 * max(clip.w, 1e-3));
        // Rounded up as often as it is over, so that small ones count.
        let area = u32(min(seen.x * seen.y, 1.0) * LAYER + own(particle.seed, 9u));
        atomicAdd(&tally[list.counts.w + broad], area);
    }
    keys[key] = (into << DEPTH_BITS) | u32(near * 65534.0);
    places[key] = index;
    atomicAdd(&tally[into], 1u);
}


@group(0) @binding(9) var<storage, read_write> bucket_counts: array<u32>;
// By bucket the words of its draw, `ARGS` apart: vertices or indices,
// instances, three zeros.
@group(0) @binding(10) var<storage, read_write> args: array<u32>;
@group(0) @binding(11) var<storage, read_write> dispatch: array<u32, 3>;

const ARGS: u32 = 5u;

// Each bucket's count into its draw, and in its place the first sorted key
// the bucket has. After them the draw of the broad ones' picture over the
// view, when there are any, and in place of the two areas the share of the
// fine and of the broad ones that is drawn.
@compute @workgroup_size(1)
fn cs_draws() {
    var first = 0u;
    var broad = 0u;
    for (var bucket = 0u; bucket < list.counts.w; bucket += 1u) {
        let count = bucket_counts[bucket];
        let vertices = tables[list.counts.z + bucket * BUCKET + 1u];
        args[bucket * ARGS] = vertices;
        args[bucket * ARGS + 1u] = count;
        args[bucket * ARGS + 2u] = 0u;
        args[bucket * ARGS + 3u] = 0u;
        args[bucket * ARGS + 4u] = 0u;
        bucket_counts[bucket] = first;
        first += count;
        if tables[list.counts.z + bucket * BUCKET + 2u] == BROAD {
            broad += count;
        }
    }
    let over = list.counts.w * ARGS;
    args[over] = 3u;
    args[over + 1u] = min(broad, 1u);
    args[over + 2u] = 0u;
    args[over + 3u] = 0u;
    args[over + 4u] = 0u;
    let most = vec2<f32>(FINE_LAYERS, BROAD_LAYERS) * LAYER;
    for (var kind = 0u; kind < 2u; kind += 1u) {
        let area = f32(bucket_counts[list.counts.w + kind]);
        bucket_counts[list.counts.w + kind] = bitcast<u32>(min(most[kind] / max(area, 1.0), 1.0));
    }
    dispatch[0] = (first + 63u) / 64u;
    dispatch[1] = 1u;
    dispatch[2] = 1u;
}


struct Sizes {
    count: u32,
    blocks: u32,
};

@group(0) @binding(12) var<storage, read> sorted_keys: array<u32>;
@group(0) @binding(13) var<storage, read> sorted_places: array<u32>;
@group(0) @binding(14) var<storage, read> bucket_firsts: array<u32>;
@group(0) @binding(15) var<storage, read_write> instances: array<vec4<f32>>;
@group(0) @binding(16) var<storage, read> sizes: Sizes;

// Vectors of one row (`effects.wgsl` `ParticleIn`, `CubeParticleIn`).
const INSTANCE: u32 = 6u;

// A turn by `angle` about the unit `axis`, of `v`.
fn turned_about(v: vec3<f32>, axis: vec3<f32>, angle: f32) -> vec3<f32> {
    return v * cos(angle) + cross(axis, v) * sin(angle) + axis * dot(axis, v) * (1.0 - cos(angle));
}

// Over what share of the drawn ones they fade out.
const THINNING: f32 = 0.2;

// `color` of a particle when a `share` of them all is drawn: none past it, by
// its own number, and those that are left hide or add as much as all would.
fn thinned(color: vec4<f32>, share: f32, number: f32, additive: bool) -> vec4<f32> {
    if share >= 1.0 {
        return color;
    }
    let stays = clamp((share * (1.0 + THINNING) - number) / (share * THINNING), 0.0, 1.0);
    // Half of those that fade count.
    let stands_for = 1.0 / (share * (1.0 + 0.5 * THINNING));
    if additive {
        let alpha = color.a * stands_for;
        return vec4<f32>(color.rgb * max(alpha, 1.0), min(alpha, 1.0) * stays);
    }
    return vec4<f32>(color.rgb, (1.0 - pow(1.0 - clamp(color.a, 0.0, 0.999), stands_for)) * stays);
}

@compute @workgroup_size(64)
fn cs_rows(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= sizes.count {
        return;
    }
    let bucket = sorted_keys[id.x] >> DEPTH_BITS;
    let particle = particles[sorted_places[id.x]];
    let row = particle.row;
    let flags = bitcast<u32>(rows[row + 2u].w);
    let looks = rows[row + 3u];
    let age = particle.age / particle.lifetime;
    let shape = shown(particle, age);
    let at = (tables[list.counts.z + bucket * BUCKET] + id.x - bucket_firsts[bucket]) * INSTANCE;
    let previous = select(particle.previous, particle.position, list.sizes.y > 0.5);
    let frames = max(looks.z, 1.0);
    let root = root_of(particle);
    let played = floor(particle.age * looks.y / root) % frames;
    let frame = select(played, floor(own(particle.seed, 8u) * frames), (flags & ANY_FRAME) != 0u);
    let additive = select(0.0, 1.0, (flags & ADDITIVE) != 0u);
    // The way across and up a flat one, half its size long.
    var across = normalize(vec3<f32>(list.view_proj[0].x, list.view_proj[1].x, list.view_proj[2].x));
    var up = normalize(vec3<f32>(list.view_proj[0].y, list.view_proj[1].y, list.view_proj[2].y));
    let cube = (flags & CUBE) != 0u;
    var longer = 0.0;
    if (flags & FACES_VELOCITY) != 0u && !asleep(particle) {
        let sight = normalize(particle.position - list.eye.xyz);
        let seen = particle.velocity - sight * dot(particle.velocity, sight);
        if dot(seen, seen) > 1e-6 {
            up = normalize(seen);
            across = normalize(cross(up, sight));
            longer = streak_of(particle) * length(seen) / max(length(particle.velocity), 1e-6);
        }
    } else if cube || (flags & FACES_WORLD) != 0u {
        // Any way round, or as it lies.
        let yaw = select(0.0, own(particle.seed, 3u) * 6.2831853, (flags & TURNED) != 0u);
        across = vec3<f32>(cos(yaw), 0.0, sin(yaw));
        up = select(vec3<f32>(sin(yaw), 0.0, -cos(yaw)), vec3<f32>(0.0, 1.0, 0.0), cube);
        if !asleep(particle) && particle.turned != 0.0 {
            let axis = normalize(vec3<f32>(
                own(particle.seed, 4u) - 0.5,
                0.3 * (own(particle.seed, 5u) - 0.5),
                own(particle.seed, 6u) - 0.5,
            ) + vec3<f32>(1e-3));
            across = turned_about(across, axis, particle.turned);
            up = turned_about(up, axis, particle.turned);
        } else if asleep(particle) && !cube {
            // Flat on what it lies on.
            let normal = normalize(particle.velocity);
            across = normalize(across - normal * dot(across, normal) + vec3<f32>(1e-5));
            up = cross(normal, across);
        }
    } else if particle.turned != 0.0 {
        let level = across;
        across = cos(particle.turned) * level + sin(particle.turned) * up;
        up = cos(particle.turned) * up - sin(particle.turned) * level;
    }
    let shade = 1.0 - rows[row + 11u].z * own(particle.seed, 7u);
    var color = color_at(row, age);
    let kind = tables[list.counts.z + bucket * BUCKET + 2u];
    if kind != 0u {
        color = thinned(color, bitcast<f32>(bucket_firsts[list.counts.w + kind - 1u]), own(particle.seed, 10u), additive > 0.5);
    }
    if shape.world < 0.5 {
        // Clip units, by which way it is turned on the screen.
        let turn = select(particle.turned, 0.0, (flags & (FACES_VELOCITY | FACES_WORLD)) != 0u);
        across = vec3<f32>(cos(turn) * shape.half_x, sin(turn) * shape.half_y, 0.0);
        up = vec3<f32>(-sin(turn) * shape.half_x, cos(turn) * shape.half_y, 0.0);
    } else {
        across *= 0.5 * shape.size;
        up *= 0.5 * (shape.size + longer);
    }
    if kind != 0u && color.a <= 0.0 {
        // Of no size, so that it takes no pixel.
        across = vec3<f32>(0.0);
        up = vec3<f32>(0.0);
    }
    // A thing in the world lies just off what it lies on.
    let lifted = select(vec3<f32>(0.0), particle.velocity * 0.01, asleep(particle) && !cube);
    instances[at] = vec4<f32>(particle.position + lifted, shape.world);
    instances[at + 1u] = vec4<f32>(color.rgb * shade, color.a);
    instances[at + 2u] = vec4<f32>(across, frame);
    instances[at + 3u] = vec4<f32>(up, frames);
    instances[at + 4u] = vec4<f32>(looks.x * root * root, additive, 0.0, 0.0);
    instances[at + 5u] = vec4<f32>(previous + lifted, 0.0);
}
