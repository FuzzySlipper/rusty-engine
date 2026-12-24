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
    impacts: u32,
    sleeping: u32,
    unused: u32,
};

const BLOCK: u32 = 64u;

// The words a step or a view's list is told by, and the descriptions.
@group(0) @binding(2) var<storage, read> tables: array<u32>;
@group(0) @binding(3) var<storage, read> rows: array<vec4<f32>>;

// --- Descriptions ------------------------------------------------------------
//
// A description is `ROW` vectors, then its size keys (age, size), its colour
// keys (age, then the colour) and its collision volumes (normal and offset,
// or the two corners; w of the second 1 for a box).

const ROW: u32 = 7u;

const CUBE: u32 = 1u;
const WORLD_SIZE: u32 = 2u;
const ADDITIVE: u32 = 4u;
const COLLIDES: u32 = 8u;
const KILLED: u32 = 16u;

// --- Steps -------------------------------------------------------------------


struct Step {
    // x: seconds; y: 1 when a frame drew since the last step, so where each
    // particle is now is where that frame drew it.
    time: vec4<f32>,
    // x: the step's first word in `tables`; its blocks' pairs (block,
    // segment) start there.
    first: vec4<u32>,
};

@group(0) @binding(0) var<uniform> step: Step;
@group(0) @binding(1) var<storage, read_write> pool: array<Particle>;

fn number(at: u32) -> f32 {
    return bitcast<f32>(tables[at]);
}

fn vector(at: u32) -> vec3<f32> {
    return vec3<f32>(number(at), number(at + 1u), number(at + 2u));
}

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

// The particle moved `seconds` on among its description's volumes.
fn collided(start: Particle, seconds: f32) -> Particle {
    var particle = start;
    let bounce = rows[particle.row + 5u];
    let limits = bitcast<vec4<u32>>(rows[particle.row + 6u]);
    let kills = (bitcast<u32>(rows[particle.row + 2u].w) & KILLED) != 0u;
    let radius = bounce.x;
    var left = seconds;
    for (var turn = 0u; turn < 4u && left > 1e-6; turn += 1u) {
        let begin = particle.position - particle.origin;
        let to = begin + particle.velocity * left;
        var nearest = Hit(2.0, vec3<f32>(0.0));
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
            }
        }
        if nearest.time > 1.0 {
            break;
        }
        particle.position += particle.velocity * (nearest.time * left) + nearest.normal * 1e-4;
        left *= 1.0 - nearest.time;
        let into = dot(particle.velocity, nearest.normal);
        if into < 0.0 {
            let part = nearest.normal * into;
            particle.velocity = (particle.velocity - part) * (1.0 - bounce.z) - part * bounce.y;
        }
        particle.impacts += 1u;
        if particle.impacts >= limits.x && kills {
            particle.age = particle.lifetime;
            return particle;
        }
        if particle.impacts >= limits.x || length(particle.velocity) <= bounce.w {
            particle.velocity = vec3<f32>(0.0);
            particle.sleeping = 1u;
            return particle;
        }
    }
    particle.position += particle.velocity * left;
    return particle;
}

fn moved(start: Particle, seconds: f32) -> Particle {
    var particle = start;
    particle.age += seconds;
    if particle.age >= particle.lifetime || particle.sleeping == 1u || seconds <= 0.0 {
        return particle;
    }
    particle.velocity += rows[particle.row].xyz * seconds;
    if (bitcast<u32>(rows[particle.row + 2u].w) & COLLIDES) != 0u {
        return collided(particle, seconds);
    }
    particle.position += particle.velocity * seconds;
    return particle;
}

// A spawn is `SPAWN` words: its description, the first of its places in the
// segment, how many, its first particle's number, the emitter's seed; when
// in the step the first is born and the seconds between them; where the
// anchor stood at the step's start and stands at its end.
const SPAWN: u32 = 13u;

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
    particle.origin = mix(vector(spawn + 7u), vector(spawn + 10u), share);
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
    // moved since the last frame drawn.
    sizes: vec4<f32>,
    // x: blocks listed; y: where the descriptions' buckets start in
    // `tables`; z: where the buckets do; w: the buckets.
    counts: vec4<u32>,
};

// `tables` holds the listed blocks, each its block and its segment's serial;
// by description, its bucket or `INVALID`; and the buckets, each `BUCKET`
// words: its first row, its vertices (or indices).
@group(0) @binding(4) var<storage, read> particles: array<Particle>;
@group(0) @binding(5) var<uniform> list: List;

const INVALID: u32 = 0xffffffffu;
// The key of a place not listed, which the compaction leaves out
// (`splat_common.wgsl` `CULLED`): no listed particle's nearness is it.
const HIDDEN: u32 = 0xffffu;
const BUCKET: u32 = 2u;
// The bits of a key under its bucket: how near the eye it is.
const DEPTH_BITS: u32 = 16u;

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

fn shown(row: u32, age: f32) -> Shown {
    let flags = bitcast<u32>(rows[row + 2u].w);
    let size = max(size_at(row, age), 0.0);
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
    let shape = shown(row, particle.age / particle.lifetime);
    if list.forward.w > 0.5 {
        // One sized on the screen counts by its middle.
        let reach = select(0.5 * shape.size * shape.world, shape.size, cube);
        if particle.position.y - reach >= list.eye.w {
            return;
        }
    }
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
    keys[key] = (bucket << DEPTH_BITS) | u32(near * 65534.0);
    places[key] = index;
    atomicAdd(&tally[bucket], 1u);
}


@group(0) @binding(9) var<storage, read_write> bucket_counts: array<u32>;
// By bucket the words of its draw, `ARGS` apart: vertices or indices,
// instances, three zeros.
@group(0) @binding(10) var<storage, read_write> args: array<u32>;
@group(0) @binding(11) var<storage, read_write> dispatch: array<u32, 3>;

const ARGS: u32 = 5u;

// Each bucket's count into its draw, and in its place the first sorted key
// the bucket has.
@compute @workgroup_size(1)
fn cs_draws() {
    var first = 0u;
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

// Vectors of one row (`effects.wgsl` `ParticleIn`; a cube's first, second
// and last are its own).
const INSTANCE: u32 = 5u;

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
    let shape = shown(row, age);
    let at = (tables[list.counts.z + bucket * BUCKET] + id.x - bucket_firsts[bucket]) * INSTANCE;
    let previous = select(particle.previous, particle.position, list.sizes.y > 0.5);
    let frames = max(looks.z, 1.0);
    let frame = floor(particle.age * looks.y) % frames;
    let additive = select(0.0, 1.0, (flags & ADDITIVE) != 0u);
    instances[at] = vec4<f32>(
        particle.position,
        select(shape.half_x, shape.size, (flags & CUBE) != 0u),
    );
    instances[at + 1u] = color_at(row, age);
    instances[at + 2u] = vec4<f32>(shape.half_y, frame, frames, shape.world);
    instances[at + 3u] = vec4<f32>(looks.x, additive, 0.0, 0.0);
    instances[at + 4u] = vec4<f32>(previous, 0.0);
}

