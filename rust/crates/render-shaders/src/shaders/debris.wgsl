// Debris on the graphics card (render-wgpu `debris/`): voxels that broke off,
// flying on as the cubes they were. `cs_step` moves each and writes its row,
// with which the world's own pipelines draw it as any part of cubes
// (`rusty::cubes`).
//
// What it bounces off are the voxels themselves: bricks of which cells are
// solid, of the scene and of the voxel bodies near it, whether a view sees
// them or not. What is no voxel it meets as the last frame's depths have it
// (`rusty::surroundings`).

#import rusty::surroundings::{Hit, sweep_scene}
#import rusty::types::Part

struct Piece {
    // Where its middle is.
    place: vec3<f32>,
    // Under 0 for one that is yet to be born, by so much.
    age: f32,
    velocity: vec3<f32>,
    // How long it is there; 0 for a place that holds none.
    seconds: f32,
    // A unit quaternion.
    turn: vec4<f32>,
    // Radians per second, about the world's axes.
    spin: vec3<f32>,
    // Half as wide as it is.
    half: f32,
    // Where its low corner is on its pictures, in their cells.
    tile: vec3<f32>,
    // Its place in `batches`.
    batch: u32,
    // The way up from what it lies on.
    up: vec3<f32>,
    state: u32,
};

// It is one of a voxel's half cubes.
const HALF: u32 = 1u;
// It lies still.
const ASLEEP: u32 = 2u;
// On what is no voxel, so nothing says when that goes.
const ON_SEEN: u32 = 4u;
// A frame may have drawn it.
const DRAWN: u32 = 8u;

// The cubes of one look that were thrown together.
struct Batch {
    // Its materials' colour and glow, as a part's row has them.
    color: vec4<f32>,
    emission: vec4<f32>,
    // xyz: what pulls it down; w: how much of its speed a bounce leaves.
    gravity: vec4<f32>,
    // x: how much what it touches holds it back.
    friction: vec4<f32>,
    // x: where the cube's faces are (`rusty::cubes`).
    faces: vec4<u32>,
};

// Bricks of cells, `BRICK` along each edge.
struct Grid {
    // The grid's axes in the world, each over its cells' width; w: where the
    // world's origin is along it, in cells.
    axes: array<vec4<f32>, 3>,
    // The cells its bricks are within.
    low: vec4<f32>,
    // w: its cells' width.
    high: vec4<f32>,
};

struct Step {
    // x: seconds; y: 1 when a frame drew since the last step; z: 1 when some
    // go early, those in `going`.
    time: vec4<f32>,
    // xyz: what the world's origin moved every place by before it.
    shift: vec4<f32>,
    // x: the pieces' places in use; y: the grids; z: the places in `bricks`,
    // less one.
    counts: vec4<u32>,
};

@group(0) @binding(0) var<uniform> step: Step;
@group(0) @binding(1) var<storage, read_write> pieces: array<Piece>;
@group(0) @binding(2) var<storage, read> batches: array<Batch>;
@group(0) @binding(3) var<storage, read> grids: array<Grid>;
// Each brick's place in its grid, then `KNOWN` with the grid, what it is and
// where its cells are.
@group(0) @binding(4) var<storage, read> bricks: array<vec4<u32>>;
@group(0) @binding(5) var<storage, read> cells: array<u32>;
@group(0) @binding(6) var<storage, read_write> parts: array<Part>;
@group(0) @binding(7) var<storage, read_write> previous: array<mat4x4<f32>>;
// A bit for each piece's place.
@group(0) @binding(8) var<uniform> going: array<vec4<u32>, 128>;

const BRICK: i32 = 16;
const BRICK_WORDS: u32 = 128u;
const KNOWN: u32 = 0x80000000u;
const GRID_AT: u32 = 24u;
const SOLID_WHOLE: u32 = 0x00800000u;
const CELLS_AT: u32 = 0x007fffffu;
// How many places on from its own a brick may be (render-wgpu
// `debris/ground.rs`).
const PROBES: u32 = 16u;

// The brick last asked for: cells side by side are of one.
var<private> last_brick: vec4<i32>;
var<private> last_found: u32;

fn brick_at(grid: u32, brick: vec3<i32>) -> u32 {
    let asked = vec4<i32>(brick, i32(grid + 1u));
    if all(asked == last_brick) {
        return last_found;
    }
    last_brick = asked;
    last_found = 0u;
    let mask = step.counts.z;
    let at = vec3<u32>(brick);
    var place = (at.x * 73856093u) ^ (at.y * 19349663u) ^ (at.z * 83492791u) ^ (grid * 2654435769u);
    place ^= place >> 15u;
    for (var probe = 0u; probe < PROBES; probe += 1u) {
        let entry = bricks[(place + probe) & mask];
        if (entry.w & KNOWN) == 0u {
            break;
        }
        if all(entry.xyz == at) && ((entry.w & ~KNOWN) >> GRID_AT) == grid {
            last_found = entry.w;
            break;
        }
    }
    return last_found;
}

fn solid(grid: u32, cell: vec3<i32>) -> bool {
    let found = brick_at(grid, cell >> vec3<u32>(4u));
    if (found & SOLID_WHOLE) != 0u {
        return true;
    }
    let held = found & CELLS_AT;
    if held == 0u {
        return false;
    }
    let within = vec3<u32>(cell & vec3<i32>(BRICK - 1));
    let bit = within.x + 16u * (within.y + 16u * within.z);
    return ((cells[(held - 1u) * BRICK_WORDS + (bit >> 5u)] >> (bit & 31u)) & 1u) != 0u;
}

fn to_cells(grid: u32, place: vec3<f32>) -> vec3<f32> {
    let axes = grids[grid].axes;
    let at = vec4<f32>(place, 1.0);
    return vec3<f32>(dot(axes[0], at), dot(axes[1], at), dot(axes[2], at));
}

fn way_to_cells(grid: u32, way: vec3<f32>) -> vec3<f32> {
    let axes = grids[grid].axes;
    return vec3<f32>(dot(axes[0].xyz, way), dot(axes[1].xyz, way), dot(axes[2].xyz, way));
}

// A way over the ground in cells, as metres in the world.
fn way_from_cells(grid: u32, way: vec3<f32>) -> vec3<f32> {
    let axes = grids[grid].axes;
    let width = grids[grid].high.w;
    return (axes[0].xyz * way.x + axes[1].xyz * way.y + axes[2].xyz * way.z) * width * width;
}

fn near(grid: u32, at: vec3<f32>, reach: f32) -> bool {
    return all(at + reach >= grids[grid].low.xyz) && all(at - reach <= grids[grid].high.xyz);
}

fn solid_at(place: vec3<f32>) -> bool {
    for (var grid = 0u; grid < step.counts.y; grid += 1u) {
        let at = to_cells(grid, place);
        if near(grid, at, 0.0) && solid(grid, vec3<i32>(floor(at))) {
            return true;
        }
    }
    return false;
}

// Whether a voxel is under the cube that lies on a side: under its middle, or
// a corner.
fn held_up(piece: Piece) -> bool {
    let probe = clamp(piece.half * 0.25, 0.002, 0.01);
    let under = piece.place - piece.up * (piece.half + probe);
    if solid_at(under) {
        return true;
    }
    let x = turned(piece.turn, vec3<f32>(piece.half * 1.1, 0.0, 0.0));
    let y = turned(piece.turn, vec3<f32>(0.0, piece.half * 1.1, 0.0));
    let z = turned(piece.turn, vec3<f32>(0.0, 0.0, piece.half * 1.1));
    // The two of its axes that lie level.
    let upright = abs(vec3<f32>(dot(x, piece.up), dot(y, piece.up), dot(z, piece.up)));
    let level_x = upright.x < max(upright.y, upright.z);
    let one = select(y, x, level_x);
    let other = select(z, select(z, y, upright.y < upright.z), level_x);
    return solid_at(under + one + other) || solid_at(under + one - other)
        || solid_at(under - one + other) || solid_at(under - one - other);
}

fn turned(turn: vec4<f32>, way: vec3<f32>) -> vec3<f32> {
    let across = 2.0 * cross(turn.xyz, way);
    return way + turn.w * across + cross(turn.xyz, across);
}

// `second` after `first`.
fn after(second: vec4<f32>, first: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(
        second.w * first.xyz + first.w * second.xyz + cross(second.xyz, first.xyz),
        second.w * first.w - dot(second.xyz, first.xyz),
    );
}

// Turned by `by` radians about its own way.
fn turn_by(turn: vec4<f32>, by: vec3<f32>) -> vec4<f32> {
    let angle = length(by);
    if angle < 1e-6 {
        return turn;
    }
    return normalize(after(vec4<f32>(by / angle * sin(angle * 0.5), cos(angle * 0.5)), turn));
}

// How far a cube reaches along each of the grid's axes, in cells.
fn reach_of(grid: u32, piece: Piece, half: f32) -> vec3<f32> {
    let x = way_to_cells(grid, turned(piece.turn, vec3<f32>(half, 0.0, 0.0)));
    let y = way_to_cells(grid, turned(piece.turn, vec3<f32>(0.0, half, 0.0)));
    let z = way_to_cells(grid, turned(piece.turn, vec3<f32>(0.0, 0.0, half)));
    return abs(x) + abs(y) + abs(z);
}

// The most cells one asks about along a side: a cube of far larger ones than
// the grid's asks about some of them.
const ACROSS: i32 = 4;

// Whether a side of the box about `at` that reaches `reach` lies against a
// solid cell of `layer` across `axis`.
fn against(grid: u32, at: vec3<f32>, reach: vec3<f32>, axis: u32, layer: i32) -> bool {
    let first = (axis + 1u) % 3u;
    let second = (axis + 2u) % 3u;
    // A little within its edges, so that it slides along what it lies on.
    let low = at - reach * 0.9;
    let high = at + reach * 0.9;
    let u_count = clamp(i32(floor(high[first])) - i32(floor(low[first])) + 1, 1, ACROSS);
    let v_count = clamp(i32(floor(high[second])) - i32(floor(low[second])) + 1, 1, ACROSS);
    var cell: vec3<i32>;
    cell[axis] = layer;
    for (var u = 0; u < u_count; u += 1) {
        cell[first] = i32(floor(mix(low[first], high[first], f32(u) / f32(max(u_count - 1, 1)))));
        for (var v = 0; v < v_count; v += 1) {
            cell[second] = i32(floor(mix(low[second], high[second], f32(v) / f32(max(v_count - 1, 1)))));
            if solid(grid, cell) {
                return true;
            }
        }
    }
    return false;
}

// Slower than this into what it meets, metres per second, it does not bounce.
const BOUNCES: f32 = 0.35;

// `piece` touches what lies the other way from `normal`.
fn touch(piece: ptr<function, Piece>, normal: vec3<f32>, half: f32) {
    let into = -dot((*piece).velocity, normal);
    if into <= 0.0 {
        return;
    }
    let batch = (*piece).batch;
    let along = (*piece).velocity + normal * into;
    let bounce = select(0.0, batches[batch].gravity.w, into > BOUNCES);
    let speed = length(along);
    let held = batches[batch].friction.x * into * (1.0 + bounce);
    let slid = along * max(1.0 - held / max(speed, 1e-4), 0.0);
    (*piece).velocity = slid + normal * into * bounce;
    // It takes up the turn of what rolls so.
    let rolls = cross(normal, slid) / max(half, 1e-4);
    let long = length(rolls);
    let most = rolls * min(1.0, MOST_SPIN / max(long, 1e-4));
    (*piece).spin = mix((*piece).spin, most, clamp(0.15 + into * 0.25, 0.0, 0.8));
}

const MOST_SPIN: f32 = 40.0;

// The way on from the piece's place to `to` as the grid's cells leave it, and
// whether it came to lie on one.
fn meet_grid(grid: u32, piece: ptr<function, Piece>, to: vec3<f32>, half: f32, grown: f32) -> vec3<f32> {
    let start = to_cells(grid, (*piece).place);
    let goal = to_cells(grid, to);
    let whole = reach_of(grid, *piece, half);
    // What breaks out of a hole its own size turns before it is out: it is
    // taken for no larger than it was there at first.
    let straight = vec3<f32>(half / grids[grid].high.w);
    let reach = mix(min(whole, straight), whole, grown);
    let far = max(max(reach.x, reach.y), reach.z) + length(goal - start);
    if !near(grid, start, far) || solid(grid, vec3<i32>(floor(start))) {
        return to;
    }
    let way = goal - start;
    let size = abs(way);
    // The longest way first.
    var order = vec3<u32>(0u, 1u, 2u);
    if size.y > size.x {
        order = vec3<u32>(1u, 0u, 2u);
    }
    if size.z > size[order.x] {
        order = vec3<u32>(2u, order.x, order.y);
    } else if size.z > size[order.y] {
        order = vec3<u32>(order.x, 2u, order.y);
    }
    var at = start;
    var met = false;
    for (var turn = 0u; turn < 3u; turn += 1u) {
        let axis = order[turn];
        let by = way[axis];
        if by == 0.0 {
            continue;
        }
        let ahead = sign(by);
        let from_side = at[axis] + ahead * reach[axis];
        let to_side = from_side + by;
        let start_layer = i32(floor(from_side));
        let end_layer = i32(floor(to_side));
        let dir = select(-1, 1, by > 0.0);
        let span = min(abs(end_layer - start_layer), 16);
        let max_start_into = select(min(0.75 * reach[axis], 0.25), 0.75 * reach[axis], span == 0);
        var hit_wall = 0.0;
        var hit_found = false;
        for (var step_i = 0; step_i <= span; step_i += 1) {
            let layer = start_layer + dir * step_i;
            let wall = f32(select(layer + 1, layer, by > 0.0));
            let into_at_start = (from_side - wall) * ahead;
            let limit = select(0.75 * reach[axis], max_start_into, step_i == 0);
            if into_at_start <= limit && against(grid, at, reach, axis, layer) {
                hit_wall = wall;
                hit_found = true;
                break;
            }
        }
        if hit_found {
            at[axis] = hit_wall - ahead * (reach[axis] + 0.002);
            met = true;
            var normal = vec3<f32>(0.0);
            normal[axis] = -ahead / grids[grid].high.w;
            let out = way_from_cells(grid, normal);
            touch(piece, out, half);
            if dot(out, up_of((*piece).batch)) > 0.7 {
                (*piece).up = out;
                grounded = true;
            }
        } else {
            at[axis] += by;
        }
    }
    if !met {
        return to;
    }
    return (*piece).place + way_from_cells(grid, at - start);
}

// Whether the piece in hand lies on something, in the step in hand.
var<private> grounded: bool;
var<private> on_seen: bool;

fn up_of(batch: u32) -> vec3<f32> {
    let pull = batches[batch].gravity.xyz;
    let strong = length(pull);
    return select(vec3<f32>(0.0, 1.0, 0.0), -pull / max(strong, 1e-6), strong > 1e-6);
}

// The way on past what the scene draws that is no voxel.
fn meet_seen(piece: ptr<function, Piece>, to: vec3<f32>, half: f32) -> vec3<f32> {
    let hit = sweep_scene((*piece).place, to, half);
    if hit.time > 1.0 {
        return to;
    }
    let at = mix((*piece).place, to, hit.time);
    // The voxels themselves are known better than by a depth.
    let near_probe = clamp(half * 0.25, 0.002, 0.01);
    let far_probe = clamp(half * 0.8, 0.008, 0.04);
    if solid_at(at - hit.normal * (half + near_probe)) || solid_at(at - hit.normal * (half + far_probe)) {
        return to;
    }
    touch(piece, hit.normal, half);
    if dot(hit.normal, up_of((*piece).batch)) > 0.7 {
        (*piece).up = hit.normal;
        grounded = true;
        on_seen = true;
    }
    return at + hit.normal * 1e-4;
}

// How fast it still goes, and turns, when it settles on a side; and lies down.
const SETTLES: f32 = 0.7;
const SETTLES_TURNING: f32 = 9.0;
const SLEEPS: f32 = 0.09;

// Lay the cube on the side of it that is nearest down.
fn settle(piece: ptr<function, Piece>, seconds: f32) {
    let up = (*piece).up;
    var side = vec3<f32>(0.0);
    var best = 0.0;
    for (var axis = 0u; axis < 3u; axis += 1u) {
        var way = vec3<f32>(0.0);
        way[axis] = 1.0;
        let out = turned((*piece).turn, way);
        let share = dot(out, up);
        if abs(share) > best {
            best = abs(share);
            side = out * sign(share);
        }
    }
    let about = cross(side, up);
    let off = length(about);
    let angle = atan2(off, dot(side, up));
    let share = 1.0 - exp(-14.0 * seconds);
    (*piece).spin *= exp(-10.0 * seconds);
    if angle > 0.02 {
        (*piece).turn = turn_by((*piece).turn, about / off * angle * share);
        return;
    }
    if length((*piece).velocity) < SLEEPS {
        if off > 1e-6 {
            (*piece).turn = turn_by((*piece).turn, about / off * angle);
        }
        // One that hangs over an edge stays awake: it may yet fall.
        if on_seen || held_up(*piece) {
            (*piece).state |= ASLEEP | select(0u, ON_SEEN, on_seen);
            (*piece).velocity = vec3<f32>(0.0);
            (*piece).spin = vec3<f32>(0.0);
        }
    }
}

// How long one is taken to need to get out of its hole.
const LEAVES: f32 = 0.12;
// From when the drawn scene is met: it still shows the voxels that went.
const MEETS_SEEN: f32 = 0.08;
// Steps of a frame's time, and how far one goes in each, in cells.
const LONGEST: f32 = 1.0 / 90.0;
const FARTHEST: f32 = 0.6;
const MOST_STEPS: f32 = 32.0;

fn moved(start: Piece, seconds: f32) -> Piece {
    var piece = start;
    let pull = batches[piece.batch].gravity.xyz;
    if (piece.state & ASLEEP) != 0u {
        if (piece.state & ON_SEEN) != 0u || held_up(piece) {
            return piece;
        }
        piece.state &= ~(ASLEEP | ON_SEEN);
    }
    let way = length(piece.velocity) * seconds + 0.5 * length(pull) * seconds * seconds;
    let count = clamp(max(ceil(seconds / LONGEST), ceil(way / (FARTHEST * 2.0 * piece.half))), 1.0, MOST_STEPS);
    let part = seconds / count;
    var age = piece.age;
    for (var index = 0.0; index < count; index += 1.0) {
        age += part;
        grounded = false;
        on_seen = false;
        piece.velocity += pull * part;
        piece.turn = turn_by(piece.turn, piece.spin * part);
        var to = piece.place + piece.velocity * part;
        let grown = smoothstep(0.0, LEAVES, age);
        for (var grid = 0u; grid < step.counts.y; grid += 1u) {
            to = meet_grid(grid, &piece, to, piece.half, grown);
        }
        if age > MEETS_SEEN {
            to = meet_seen(&piece, to, piece.half);
        }
        piece.place = to;
        if grounded {
            // A cube does not roll far.
            piece.velocity *= exp(-2.5 * part);
            if length(piece.velocity) < SETTLES && length(piece.spin) < SETTLES_TURNING {
                settle(&piece, part);
                if (piece.state & ASLEEP) != 0u {
                    break;
                }
            }
        }
    }
    return piece;
}

// It gets smaller over so long at its end, or a fourth of its time
// (render-presentation `DebrisThrow::goes_in`).
const GOES: f32 = 0.6;
// How much smaller than its voxel some are once out of it: the sides of those
// that lie in one another then do not lie in one plane.
const UNEVEN: f32 = 0.07;

fn random(slot: u32) -> f32 {
    var word = slot * 747796405u + 2891336453u;
    word = ((word >> ((word >> 28u) + 4u)) ^ word) * 277803737u;
    return f32(((word >> 22u) ^ word) >> 8u) / 16777216.0;
}

@compute @workgroup_size(64)
fn cs_step(@builtin(global_invocation_id) id: vec3<u32>) {
    let slot = id.x;
    if slot >= step.counts.x || pieces[slot].seconds <= 0.0 {
        return;
    }
    var piece = pieces[slot];
    piece.place += step.shift.xyz;
    if step.time.z > 0.0 && ((going[slot >> 7u][(slot >> 5u) & 3u] >> (slot & 31u)) & 1u) != 0u {
        piece.seconds = min(piece.seconds, piece.age + min(GOES, piece.seconds * 0.25));
    }
    var seconds = step.time.x;
    if piece.age < 0.0 {
        let waits = min(-piece.age, seconds);
        piece.age += waits;
        seconds -= waits;
        if piece.age > -1e-5 {
            piece.age = 0.0;
        }
    }
    if seconds > 0.0 {
        piece = moved(piece, seconds);
        piece.age += seconds;
    }
    var size = 0.0;
    if piece.age >= 0.0 && piece.age < piece.seconds {
        size = min((piece.seconds - piece.age) / min(GOES, piece.seconds * 0.25), 1.0);
        size *= 1.0 - UNEVEN * random(slot) * smoothstep(LEAVES, 2.0 * LEAVES, piece.age);
    }
    if piece.age >= piece.seconds {
        piece.seconds = 0.0;
    }

    // One that lies on something stays on it as it gets smaller.
    let lies = select(0.0, piece.half * (1.0 - size), (piece.state & ASLEEP) != 0u);
    let place = piece.place - piece.up * lies;
    let wide = 2.0 * piece.half * size;
    let x = turned(piece.turn, vec3<f32>(1.0, 0.0, 0.0));
    let y = turned(piece.turn, vec3<f32>(0.0, 1.0, 0.0));
    let z = turned(piece.turn, vec3<f32>(0.0, 0.0, 1.0));
    // The cube drawn is the grid's cell from 0 to 1.
    let model = mat4x4<f32>(
        vec4<f32>(x * wide, 0.0),
        vec4<f32>(y * wide, 0.0),
        vec4<f32>(z * wide, 0.0),
        vec4<f32>(place - (x + y + z) * wide * 0.5, 1.0),
    );
    var before = model;
    if (piece.state & DRAWN) != 0u {
        before = previous[slot];
        if step.time.y > 0.5 {
            before = parts[slot].model;
        }
        before[3] += vec4<f32>(step.shift.xyz, 0.0);
    }
    previous[slot] = before;
    if piece.age >= 0.0 {
        piece.state |= DRAWN;
    }
    pieces[slot] = piece;

    let look = batches[piece.batch];
    let half = (piece.state & HALF) != 0u;
    var row: Part;
    row.model = model;
    row.normal_x = vec4<f32>(x, piece.tile.x);
    row.normal_y = vec4<f32>(y, piece.tile.y);
    row.normal_z = vec4<f32>(z, piece.tile.z);
    row.color = look.color;
    row.emission = vec4<f32>(look.emission.xyz, select(1.0, 0.5, half));
    // Decals are laid on what stands, not on what flies by.
    row.fade = vec4<f32>(-1.0, 0.0, 0.0, 0.0);
    row.instance = vec4<f32>(0.0);
    row.palette = vec4<u32>(look.faces.x | select(1u << 25u, 0u, half), bitcast<vec3<u32>>(piece.tile));
    parts[slot] = row;
}
