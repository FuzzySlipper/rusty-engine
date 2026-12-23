// Garments solved on the GPU (`garments.rs`; #12207, an experiment): the
// loose vertices of skinned primitives, after `skin.wgsl` has posed them,
// moved by implicit Euler steps that a learned optimizer (NeDO) descends.
// Every garment of every character shares each dispatch.
//
// The energies, the contact's load and friction curves, the initial guess
// and the network's features are NeDO's (https://github.com/zhojyu/nedo,
// Apache License 2.0; see `network.rs`), written here per vertex: each vertex
// reads the triangles and hinges around it, and only the cloth's contact
// with itself is scattered.
//
// `enable f16;` and `alias h` come first, and the network's functions after,
// from `garments.rs`.

struct Step {
    // Seconds; the frame's share done at the substep's end and at its start;
    // whether the last iteration's direction is still to be applied.
    dt: f32,
    end: f32,
    start: f32,
    apply: u32,
    // Which candidate section to read; which gradient section to write;
    // vertices in all; flags (1: a floor, 2: body meshes, 4: self-contact).
    candidate: u32,
    gradient: u32,
    vertices: u32,
    flags: u32,
    gravity: f32,
    damping: f32,
    contact_radius: f32,
    contact_stiffness: f32,
    friction: f32,
    // Metres a step of slip takes to reach full friction.
    slip: f32,
    most_log_scale: f32,
    floor: f32,
    // Where the tables start in `rest`: vertices, triangle and hinge
    // starts, neighbour starts; workgroups' garments, garments, drawn
    // vertices' and body triangles' tables.
    vertices_at: u32,
    corners_at: u32,
    hinges_at: u32,
    neighbors_at: u32,
    groups_at: u32,
    garments_at: u32,
    bodies_at: u32,
    // Garments in all, first the kernel's own when it takes one at a time.
    garment: u32,
    // Sections of `state` after the vertices': partial sums, garments' step
    // scales, body vertices at the frame's start and end.
    partials_at: u32,
    scales_at: u32,
    body_before: u32,
    body_after: u32,
    cloth_radius: f32,
    cloth_stiffness: f32,
    query: f32,
    garments: u32,
};

@group(0) @binding(0) var<uniform> step: Step;
@group(0) @binding(1) var<storage, read> rest: array<u32>;
@group(0) @binding(2) var<storage, read> weights: array<mat4x4<h>>;
@group(0) @binding(3) var<storage, read> biases: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> state: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read_write> hidden: array<vec4<h>>;
@group(0) @binding(6) var<storage, read> frame: array<vec4<f32>>;
@group(0) @binding(7) var<storage, read_write> grid: array<atomic<u32>>;
// The arena buffer the garment's, or the body's, posed vertices are in.
@group(1) @binding(0) var<storage, read_write> drawn: array<f32>;

const WORKGROUP: u32 = 64u;
const VERTEX_FLOATS: u32 = 12u;
const TINY: f32 = 1e-30;

// Sections of `state`, a row per vertex each.
const POSITION: u32 = 0u;
const VELOCITY: u32 = 1u;
const VELOCITY_BEFORE: u32 = 2u;
const INERTIAL: u32 = 3u;
const CANDIDATE: u32 = 4u; // and 5
const GRADIENT: u32 = 6u; // and 7
const DIRECTION: u32 = 8u;
const UPDATE: u32 = 9u;
const TARGET_BEFORE: u32 = 10u;
const TARGET: u32 = 11u;
// The nearest body triangle (its number plus one).
const BODY_CONTACT: u32 = 12u;
// The nearest triangles of the cloth itself: three vertices each and the
// side it is on.
const CLOTH_CONTACT: u32 = 13u; // to 16
const CLOTH_CONTACTS: u32 = 4u;

// A garment's words in `rest` (`garments.rs` `GARMENT_WORDS`).
struct Garment {
    first: u32,
    count: u32,
    free: u32,
    drawn_at: u32,
    drawn_count: u32,
    samples_at: u32,
    colliders: u32,
    first_collider: u32,
};

fn garment_of(index: u32) -> Garment {
    let at = step.garments_at + index * 8u;
    return Garment(rest[at], rest[at + 1u], rest[at + 2u], rest[at + 3u],
        rest[at + 4u], rest[at + 5u], rest[at + 6u], rest[at + 7u]);
}

// A garment's rows in `frame`: its instance's matrix and its inverse, three
// rows each, then the first drawn float, whether it starts again.
const FRAME_ROWS: u32 = 7u;

// Where a garment's or a body's drawn vertices start, from its row: whole
// thousands and the rest, as a float holds either exactly.
fn first_float(at: u32) -> u32 {
    return u32(frame[at].x) * 1000u + u32(frame[at].z);
}

fn row(section: u32, vertex: u32) -> u32 {
    return section * step.vertices + vertex;
}

// A vertex's words: its mass, how far it is held to the pose, its place at
// rest. A triangle around a vertex: its other corners, the rest shape's
// inverse (3), area, two stiffnesses, and the vertex. A hinge: its other
// three vertices, whether the vertex is on its edge, stiffness, rest angle.
// The starts of a vertex's come before them, counted in words from there.
const VERTEX: u32 = 5u;
const CORNER: u32 = 9u;
const HINGE: u32 = 6u;

fn held(vertex: u32) -> f32 {
    return bitcast<f32>(rest[step.vertices_at + vertex * VERTEX + 1u]);
}

fn rest_place(vertex: u32) -> vec3<f32> {
    let at = step.vertices_at + vertex * VERTEX + 2u;
    return bitcast<vec3<f32>>(vec3<u32>(rest[at], rest[at + 1u], rest[at + 2u]));
}

fn place(at: u32, p: vec3<f32>) -> vec3<f32> {
    let v = vec4<f32>(p, 1.0);
    return vec3<f32>(dot(frame[at], v), dot(frame[at + 1u], v), dot(frame[at + 2u], v));
}

fn turn(at: u32, p: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(frame[at].xyz, p), dot(frame[at + 1u].xyz, p), dot(frame[at + 2u].xyz, p));
}

// ---- Into and out of the drawn vertices ----

// The posed vertices, which the loose ones are pulled from and the held ones
// follow: this frame's targets, the last frame's before them.
@compute @workgroup_size(64)
fn cs_pull(@builtin(global_invocation_id) id: vec3<u32>) {
    let garment = garment_of(step.garment);
    if id.x >= garment.count {
        return;
    }
    let vertex = garment.first + id.x;
    let at = step.garment * FRAME_ROWS;
    let source = first_float(at + 6u) + rest[garment.samples_at + id.x] * VERTEX_FLOATS;
    let now = place(at, vec3<f32>(drawn[source], drawn[source + 1u], drawn[source + 2u]));
    let again = frame[at + 6u].y > 0.0;
    let before = select(state[row(TARGET, vertex)].xyz, now, again);
    state[row(TARGET_BEFORE, vertex)] = vec4<f32>(before, 0.0);
    state[row(TARGET, vertex)] = vec4<f32>(now, 0.0);
    if again {
        state[row(POSITION, vertex)] = vec4<f32>(now, 0.0);
        state[row(VELOCITY, vertex)] = vec4<f32>(0.0);
        state[row(VELOCITY_BEFORE, vertex)] = vec4<f32>(0.0);
        state[row(GRADIENT, vertex)] = vec4<f32>(0.0);
        state[row(GRADIENT + 1u, vertex)] = vec4<f32>(0.0);
        state[row(UPDATE, vertex)] = vec4<f32>(0.0);
        state[row(DIRECTION, vertex)] = vec4<f32>(0.0);
        if id.x == 0u {
            state[step.scales_at + step.garment] = vec4<f32>(vec3<f32>(log(1e-4)), 0.0);
        }
    }
}

// The solved positions and their smooth normals over the drawn vertices.
@compute @workgroup_size(64)
fn cs_push(@builtin(global_invocation_id) id: vec3<u32>) {
    let garment = garment_of(step.garment);
    if id.x >= garment.drawn_count {
        return;
    }
    let sample = rest[garment.drawn_at + id.x];
    if sample == 0u {
        return;
    }
    let vertex = garment.first + sample - 1u;
    var normal = vec3<f32>(0.0);
    let p = state[row(POSITION, vertex)].xyz;
    for (var at = rest[step.corners_at + vertex]; at < rest[step.corners_at + vertex + 1u]; at += CORNER) {
        let corner = step.corners_at + at;
        normal += cross(
            state[row(POSITION, rest[corner])].xyz - p,
            state[row(POSITION, rest[corner + 1u])].xyz - p,
        );
    }
    let at = step.garment * FRAME_ROWS;
    let onto = first_float(at + 6u) + id.x * VERTEX_FLOATS;
    let local = place(at + 3u, p);
    drawn[onto] = local.x;
    drawn[onto + 1u] = local.y;
    drawn[onto + 2u] = local.z;
    let turned = turn(at + 3u, normal);
    let size = length(turned);
    if size > 0.0 {
        drawn[onto + 3u] = turned.x / size;
        drawn[onto + 4u] = turned.y / size;
        drawn[onto + 5u] = turned.z / size;
    }
}

// ---- A substep ----

fn moved(vertex: u32, scale: vec3<f32>) -> vec3<f32> {
    let candidate = state[row(CANDIDATE + step.candidate, vertex)].xyz;
    return candidate + scale * state[row(DIRECTION, vertex)].xyz;
}

fn scale_of(index: u32) -> vec3<f32> {
    if step.apply == 0u {
        return vec3<f32>(0.0);
    }
    return exp(state[step.scales_at + index].xyz);
}

// Ends the last substep, unless this starts the frame's first: where the
// iterations left each vertex is where it is.
fn settle(vertex: u32, index: u32) {
    if step.apply == 0u {
        return;
    }
    let update = scale_of(index) * state[row(DIRECTION, vertex)].xyz;
    let now = state[row(CANDIDATE + step.candidate, vertex)].xyz + update;
    let before = state[row(POSITION, vertex)].xyz;
    state[row(UPDATE, vertex)] = vec4<f32>(update, 0.0);
    state[row(VELOCITY_BEFORE, vertex)] = state[row(VELOCITY, vertex)];
    state[row(VELOCITY, vertex)] = vec4<f32>((now - before) / step.dt, 0.0);
    state[row(POSITION, vertex)] = vec4<f32>(now, 0.0);
}

@compute @workgroup_size(64)
fn cs_settle(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    settle(id.x, rest[step.groups_at + group.x]);
}

@compute @workgroup_size(64)
fn cs_predict(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    let vertex = id.x;
    settle(vertex, rest[step.groups_at + group.x]);
    let target_now = mix(state[row(TARGET_BEFORE, vertex)].xyz, state[row(TARGET, vertex)].xyz, step.end);
    if held(vertex) >= 1.0 {
        state[row(INERTIAL, vertex)] = vec4<f32>(target_now, 0.0);
        state[row(CANDIDATE, vertex)] = vec4<f32>(target_now, 0.0);
        return;
    }
    let velocity = state[row(VELOCITY, vertex)].xyz;
    let inertial = state[row(POSITION, vertex)].xyz + step.dt * exp(-step.damping * step.dt) * velocity;
    state[row(INERTIAL, vertex)] = vec4<f32>(inertial, 0.0);
    // As much of gravity's fall as the last step fell.
    let fall = step.gravity * step.dt * step.dt;
    let fell = clamp((state[row(VELOCITY_BEFORE, vertex)].y - velocity.y) * step.dt, 0.0, fall);
    state[row(CANDIDATE, vertex)] = vec4<f32>(inertial - vec3<f32>(0.0, fell, 0.0), 0.0);
}

// ---- The gradient ----

fn contact_load(depth: f32, radius: f32, stiffness: f32) -> f32 {
    let most = 2.0 * radius;
    if depth <= most {
        return stiffness * (depth / radius) * depth;
    }
    let over = min((depth - most) / most, 20.0);
    return 4.0 * stiffness * radius + 4.0 * stiffness * most * tanh(over);
}

// The gradient of a contact `gap` away along `normal`, slipped by `slip`
// since the substep began.
fn contact(gap: f32, normal: vec3<f32>, slip: vec3<f32>, radius: f32, stiffness: f32) -> vec3<f32> {
    let depth = radius - gap;
    if depth <= 0.0 {
        return vec3<f32>(0.0);
    }
    let load = contact_load(depth, radius, stiffness);
    let along = slip - dot(slip, normal) * normal;
    let far = length(along);
    var gradient = -load * normal;
    if far > 1e-12 {
        let share = min(far / step.slip, 1.0);
        gradient += (step.friction * load * share * (2.0 - share) / far) * along;
    }
    return gradient;
}

fn stretch(p: vec3<f32>, corner: u32, scale: vec3<f32>) -> vec3<f32> {
    let a = moved(rest[corner], scale) - p;
    let b = moved(rest[corner + 1u], scale) - p;
    let d0 = bitcast<f32>(rest[corner + 2u]);
    let d1 = bitcast<f32>(rest[corner + 3u]);
    let d3 = bitcast<f32>(rest[corner + 4u]);
    let area = bitcast<f32>(rest[corner + 5u]);
    let mu = bitcast<f32>(rest[corner + 6u]);
    let bulk = bitcast<f32>(rest[corner + 7u]);
    // The rest shape's inverse is triangular: its first edge is the x axis.
    let f0 = a * d0;
    let f1 = a * d1 + b * d3;
    let normal = cross(f0, f1);
    let det = max(dot(normal, normal), 1e-20);
    let ratio = sqrt(det);
    let slope = (bulk * (ratio - 1.0) - mu) / (2.0 * ratio);
    let p0 = area * (mu * f0 + 2.0 * slope * cross(f1, normal));
    let p1 = area * (mu * f1 + 2.0 * slope * cross(normal, f0));
    return -(p0 * d0 + p1 * d1) - p1 * d3;
}

fn unit_change(n: vec3<f32>, size: f32, g: vec3<f32>) -> vec3<f32> {
    return (g - n * dot(n, g)) / size;
}

// A hinge's four vertices are two faces' far corners, then their shared
// edge; written for the vertex as the first corner or the edge's first end.
fn bend(p: vec3<f32>, hinge: u32, scale: vec3<f32>) -> vec3<f32> {
    let q0 = moved(rest[hinge], scale);
    let q1 = moved(rest[hinge + 1u], scale);
    let q2 = moved(rest[hinge + 2u], scale);
    let on_edge = rest[hinge + 3u] == 1u;
    let x0 = select(p, q0, on_edge);
    let x1 = select(q0, q1, on_edge);
    let x2 = select(q1, p, on_edge);
    let x3 = q2;
    let a = x2 - x0;
    let b = x3 - x0;
    let c = x3 - x1;
    let d = x2 - x1;
    let first = cross(a, b);
    let second = cross(c, d);
    let edge = x3 - x2;
    let al = length(first);
    let bl = length(second);
    let el = length(edge);
    if al < 1e-9 || bl < 1e-9 || el < 1e-6 {
        return vec3<f32>(0.0);
    }
    let n1 = first / al;
    let n2 = second / bl;
    let tangent = edge / el;
    let turned = cross(n1, n2);
    let cosine = dot(n1, n2);
    let sine = dot(tangent, turned);
    var angle = atan2(sine, cosine) - bitcast<f32>(rest[hinge + 5u]);
    angle -= 6.2831853 * round(angle * 0.15915494);
    let load = bitcast<f32>(rest[hinge + 4u]) * angle / max(cosine * cosine + sine * sine, 1e-20);
    let dc = -sine * load;
    let ds = cosine * load;
    let g1 = unit_change(n1, al, dc * n2 + ds * cross(n2, tangent));
    if !on_edge {
        return -cross(b, g1) - cross(g1, a);
    }
    let g2 = unit_change(n2, bl, dc * n1 + ds * cross(tangent, n1));
    let ge = unit_change(tangent, el, ds * turned);
    return cross(b, g1) + cross(g2, c) - ge;
}

fn against_colliders(p: vec3<f32>, before: vec3<f32>, garment: Garment) -> vec3<f32> {
    var gradient = vec3<f32>(0.0);
    let reach = step.contact_radius;
    for (var at = garment.first_collider; at < garment.first_collider + garment.colliders * 4u; at += 4u) {
        // Each end and its radius, at the frame's start and at its end.
        let a = mix(frame[at], frame[at + 2u], step.end);
        let b = mix(frame[at + 1u], frame[at + 3u], step.end);
        let axis = b.xyz - a.xyz;
        let t = clamp(dot(p - a.xyz, axis) / max(dot(axis, axis), 1e-12), 0.0, 1.0);
        let c = mix(a, b, t);
        let away = p - c.xyz;
        let far = length(away);
        if far >= c.w + reach || far < 1e-7 {
            continue;
        }
        let was = mix(mix(frame[at], frame[at + 2u], step.start), mix(frame[at + 1u], frame[at + 3u], step.start), t);
        gradient += contact(far - c.w, away / far, (p - before) - (c.xyz - was.xyz), reach, step.contact_stiffness);
    }
    if (step.flags & 1u) != 0u {
        gradient += contact(p.y - step.floor, vec3<f32>(0.0, 1.0, 0.0), p - before, reach, step.contact_stiffness);
    }
    return gradient;
}

fn body_at(vertex: u32, share: f32) -> vec3<f32> {
    return mix(state[step.body_before + vertex].xyz, state[step.body_after + vertex].xyz, share);
}

// Against the posed body's triangle nearest at the frame's start.
fn against_body(p: vec3<f32>, before: vec3<f32>, vertex: u32) -> vec3<f32> {
    let near = state[row(BODY_CONTACT, vertex)];
    let triangle = u32(near.x);
    if triangle == 0u {
        return vec3<f32>(0.0);
    }
    let at = step.bodies_at + (triangle - 1u) * 3u;
    let a = body_at(rest[at], step.end);
    let b = body_at(rest[at + 1u], step.end);
    let c = body_at(rest[at + 2u], step.end);
    let normal = cross(b - a, c - a);
    let size = length(normal);
    if size < 1e-12 {
        return vec3<f32>(0.0);
    }
    // Where on it the vertex is nearest now; past its edge it holds nothing
    // but what went in beside it.
    let on = nearest(p, a, b, c);
    let q = on.x * a + on.y * b + on.z * c;
    let gap = dot(p - q, normal) / size;
    if length(p - q - (gap / size) * normal) > step.contact_radius + max(-2.0 * gap, 0.0) {
        return vec3<f32>(0.0);
    }
    let was = on.x * body_at(rest[at], step.start) + on.y * body_at(rest[at + 1u], step.start)
        + on.z * body_at(rest[at + 2u], step.start);
    return contact(gap, normal / size, (p - before) - (q - was),
        step.contact_radius, step.contact_stiffness);
}

// What a vertex's own contacts and those on triangles around it add to its
// gradient, summed after the two grids: whole parts of this many to a newton.
const PUSHES: u32 = 2u * CELLS * SLOTS;
const PUSH_PARTS: f32 = 1e6;

fn push(vertex: u32, gradient: vec3<f32>) {
    let parts = vec3<i32>(clamp(gradient, vec3<f32>(-500.0), vec3<f32>(500.0)) * PUSH_PARTS);
    let at = PUSHES + vertex * 3u;
    atomicAdd(&grid[at], bitcast<u32>(parts.x));
    atomicAdd(&grid[at + 1u], bitcast<u32>(parts.y));
    atomicAdd(&grid[at + 2u], bitcast<u32>(parts.z));
}

fn pushed(vertex: u32) -> vec3<f32> {
    let at = PUSHES + vertex * 3u;
    return vec3<f32>(
        f32(bitcast<i32>(atomicExchange(&grid[at], 0u))),
        f32(bitcast<i32>(atomicExchange(&grid[at + 1u], 0u))),
        f32(bitcast<i32>(atomicExchange(&grid[at + 2u], 0u))),
    ) / PUSH_PARTS;
}

// Each loose vertex against the cloth's nearest triangles, on the side it
// was on; a triangle's corners take the push back between them. Before
// `cs_gradient`, at the same places.
@compute @workgroup_size(64)
fn cs_cloth_push(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    let vertex = id.x;
    if held(vertex) >= 1.0 {
        return;
    }
    let scale = scale_of(rest[step.groups_at + group.x]);
    against_cloth(moved(vertex, scale), state[row(POSITION, vertex)].xyz, vertex, scale);
}

fn against_cloth(p: vec3<f32>, before: vec3<f32>, vertex: u32, scale: vec3<f32>) {
    var sum = vec3<f32>(0.0);
    for (var slot = 0u; slot < CLOTH_CONTACTS; slot += 1u) {
        let near = state[row(CLOTH_CONTACT + slot, vertex)];
        if near.w == 0.0 {
            break;
        }
        let ids = vec3<u32>(near.xyz);
        let a = moved(ids.x, scale);
        let b = moved(ids.y, scale);
        let c = moved(ids.z, scale);
        let across = cross(b - a, c - a);
        let size = length(across);
        if size < 1e-12 {
            continue;
        }
        let normal = across / size * near.w;
        let on = nearest(p, a, b, c);
        // Off the triangle's edge, another triangle holds it.
        let q = on.x * a + on.y * b + on.z * c;
        let away = p - q;
        let gap = dot(away, normal);
        if length(away - gap * normal) > step.cloth_radius {
            continue;
        }
        let was = on.x * state[row(POSITION, ids.x)].xyz + on.y * state[row(POSITION, ids.y)].xyz
            + on.z * state[row(POSITION, ids.z)].xyz;
        let gradient = contact(gap, normal, (p - before) - (q - was), step.cloth_radius, step.cloth_stiffness);
        if dot(gradient, gradient) > 0.0 {
            sum += gradient;
            push(ids.x, -on.x * gradient);
            push(ids.y, -on.y * gradient);
            push(ids.z, -on.z * gradient);
        }
    }
    push(vertex, sum);
}

var<workgroup> squares: array<f32, 64>;

// Applies the last iteration's direction, then the energy's gradient there;
// and the workgroup's share of its square, for the garment's mean.
@compute @workgroup_size(64)
fn cs_gradient(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) {
    let vertex = id.x;
    let index = rest[step.groups_at + group.x];
    let scale = scale_of(index);
    let p = moved(vertex, scale);
    state[row(CANDIDATE + (step.candidate ^ 1u), vertex)] = vec4<f32>(p, 0.0);
    if step.apply != 0u {
        state[row(UPDATE, vertex)] = vec4<f32>(scale * state[row(DIRECTION, vertex)].xyz, 0.0);
    }
    var gradient = vec3<f32>(0.0);
    let hold = held(vertex);
    if hold < 1.0 {
        let mass = bitcast<f32>(rest[step.vertices_at + vertex * VERTEX]);
        let before = state[row(POSITION, vertex)].xyz;
        gradient = (mass / (step.dt * step.dt)) * (p - state[row(INERTIAL, vertex)].xyz);
        gradient.y += mass * step.gravity;
        if hold > 0.0 {
            // Partly held: drawn to the pose, more the more it is held.
            let to = mix(state[row(TARGET_BEFORE, vertex)].xyz, state[row(TARGET, vertex)].xyz, step.end);
            gradient += (hold * mass / (step.dt * step.dt)) * (p - to);
        }
        for (var at = rest[step.corners_at + vertex]; at < rest[step.corners_at + vertex + 1u]; at += CORNER) {
            gradient += stretch(p, step.corners_at + at, scale);
        }
        for (var at = rest[step.hinges_at + vertex]; at < rest[step.hinges_at + vertex + 1u]; at += HINGE) {
            gradient += bend(p, step.hinges_at + at, scale);
        }
        gradient += against_colliders(p, before, garment_of(index));
        if (step.flags & 2u) != 0u {
            gradient += against_body(p, before, vertex);
        }
        if (step.flags & 4u) != 0u {
            gradient += pushed(vertex);
        }
    }
    state[row(GRADIENT + step.gradient, vertex)] = vec4<f32>(gradient, 0.0);
    squares[lane] = dot(gradient, gradient);
    workgroupBarrier();
    if lane == 0u {
        var total = 0.0;
        for (var at = 0u; at < 64u; at += 1u) {
            total += squares[at];
        }
        state[step.partials_at + group.x] = vec4<f32>(total, 0.0, 0.0, 0.0);
    }
}

// ---- The network ----

fn silu(x: vec4<f32>) -> vec4<f32> {
    return x / (1.0 + exp(-x));
}

fn gelu(x: vec4<f32>) -> vec4<f32> {
    let y = abs(x) * 0.70710678;
    let t = 1.0 / (1.0 + 0.3275911 * y);
    let tail = ((((1.061405429 * t - 1.453152027) * t + 1.421413741) * t - 0.284496736) * t + 0.254829592)
        * t * exp(-y * y);
    return x * select(1.0 - 0.5 * tail, 0.5 * tail, x < vec4<f32>(0.0));
}

fn soft_clip(x: vec3<f32>) -> vec3<f32> {
    return 10.0 * tanh(clamp(x, vec3<f32>(-200.0), vec3<f32>(200.0)) * 0.1);
}

var<workgroup> size: f32;

@compute @workgroup_size(64)
fn cs_encode(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) {
    let vertex = id.x;
    let index = rest[step.groups_at + group.x];
    let garment = garment_of(index);
    // Each lane its share of the garment's groups: loads one after another
    // take longer than the network.
    let groups = (garment.count + 63u) / 64u;
    var share = 0.0;
    for (var at = lane; at < groups; at += 64u) {
        share += state[step.partials_at + garment.first / 64u + at].x;
    }
    squares[lane] = share;
    workgroupBarrier();
    if lane == 0u {
        var total = 0.0;
        for (var at = 0u; at < min(groups, 64u); at += 1u) {
            total += squares[at];
        }
        size = max(sqrt(total / f32(3u * garment.free)), TINY);
    }
    let typical = workgroupUniformLoad(&size);
    if vertex >= garment.first + garment.count {
        return;
    }
    let scale = max(exp(state[step.scales_at + index].xyz), vec3<f32>(TINY));
    let now = soft_clip(state[row(GRADIENT + step.gradient, vertex)].xyz / typical);
    let last = soft_clip(state[row(GRADIENT + (step.gradient ^ 1u), vertex)].xyz / typical);
    let update = soft_clip(state[row(UPDATE, vertex)].xyz / scale);
    encode_vertex(
        vertex,
        vec4<h>(vec4<f32>(now, last.x)),
        vec4<h>(vec4<f32>(last.yz, update.xy)),
        vec4<h>(vec4<f32>(update.z, 0.0, 0.0, 0.0)),
    );
}

// A group's normalized channels, to be summed.
var<workgroup> pool_alone: array<array<vec4<h>, 24>, 64>;

@compute @workgroup_size(64)
fn cs_update(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) {
    let vertex = id.x;
    let index = rest[step.groups_at + vertex / 64u];
    let garment = garment_of(index);
    let counted = select(0.0, 1.0, vertex < garment.first + garment.count);
    let first = step.neighbors_at + rest[step.neighbors_at + vertex];
    let end = step.neighbors_at + rest[step.neighbors_at + vertex + 1u];
    let direction = update_vertex_alone(vertex, first, end, lane, counted);
    let free = counted > 0.0 && held(vertex) < 1.0;
    state[row(DIRECTION, vertex)] = vec4<f32>(select(vec3<f32>(0.0), direction, free), 0.0);
    workgroupBarrier();
    if lane < 24u {
        var total = vec4<f32>(0.0);
        for (var at = 0u; at < 64u; at += 1u) {
            total += vec4<f32>(pool_alone[at][lane]);
        }
        state[step.partials_at + step.vertices / 64u + group.x * 24u + lane] = total;
    }
}

// Rows of channels the lanes of each of a group's vertices leave for each
// other, and the vertices' normalized channels to be summed.
var<workgroup> rows_a: array<array<vec4<f32>, 24>, 8>;
var<workgroup> rows_b: array<array<vec4<f32>, 24>, 8>;
var<workgroup> inner: array<array<vec4<h>, 96>, 8>;
var<workgroup> pool: array<array<vec4<f32>, 24>, 8>;

// As `cs_update`, a vertex to `PARTS` lanes.
@compute @workgroup_size(8 * PARTS)
fn cs_update_shared(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) {
    let seat = lane / PARTS;
    let part = lane % PARTS;
    let vertex = group.x * 8u + seat;
    let index = rest[step.groups_at + vertex / 64u];
    let garment = garment_of(index);
    let counted = select(0.0, 1.0, vertex < garment.first + garment.count);
    let first = step.neighbors_at + rest[step.neighbors_at + vertex];
    let end = step.neighbors_at + rest[step.neighbors_at + vertex + 1u];
    let direction = update_vertex(vertex, seat, part, first, end, counted);
    if part == 0u {
        let free = counted > 0.0 && held(vertex) < 1.0;
        state[row(DIRECTION, vertex)] = vec4<f32>(select(vec3<f32>(0.0), direction, free), 0.0);
    }
    if lane < 24u {
        let total = pool[0][lane] + pool[1][lane] + pool[2][lane] + pool[3][lane]
            + pool[4][lane] + pool[5][lane] + pool[6][lane] + pool[7][lane];
        state[step.partials_at + step.vertices / 64u + group.x * 24u + lane] = total;
    }
}

var<workgroup> parts: array<array<vec4<f32>, 24>, 8>;
var<workgroup> channels: array<vec4<f32>, 24>;
var<workgroup> scaled: array<vec4<f32>, 24>;

// A garment's step scale, from its vertices' mean channels: eight lanes to a
// row of them, each its share of the groups.
@compute @workgroup_size(192)
fn cs_scale(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) index: u32,
) {
    let garment = garment_of(group.x);
    let lane = index % 24u;
    let part = index / 24u;
    let first = garment.first / POOLED;
    var share = vec4<f32>(0.0);
    for (var at = first + part; at < first + (garment.count + POOLED - 1u) / POOLED; at += 8u) {
        share += state[step.partials_at + step.vertices / 64u + at * 24u + lane];
    }
    parts[part][lane] = share;
    workgroupBarrier();
    if part == 0u {
        let total = parts[0][lane] + parts[1][lane] + parts[2][lane] + parts[3][lane]
            + parts[4][lane] + parts[5][lane] + parts[6][lane] + parts[7][lane];
        channels[lane] = total / f32(garment.count);
    }
    workgroupBarrier();
    if part == 0u {
        var out = biases[SCALE0_BIASES + lane];
        for (var lane_in = 0u; lane_in < 24u; lane_in += 1u) {
            out += vec4<f32>(weights[SCALE0_BLOCKS + lane * 24u + lane_in] * vec4<h>(channels[lane_in]));
        }
        scaled[lane] = silu(out);
    }
    workgroupBarrier();
    if index == 0u {
        var step_out = biases[SCALE2_BIASES];
        for (var lane_in = 0u; lane_in < 24u; lane_in += 1u) {
            step_out += vec4<f32>(weights[SCALE2_BLOCKS + lane_in] * vec4<h>(scaled[lane_in]));
        }
        let before = state[step.scales_at + group.x].xyz;
        let after = clamp(before + 2.0 * tanh(step_out.xyz * 0.5) - 1.0, vec3<f32>(-20.0), vec3<f32>(step.most_log_scale));
        state[step.scales_at + group.x] = vec4<f32>(after, 0.0);
    }
}

// ---- Nearest triangles ----

// The point of a triangle nearest `p`, as shares of its corners.
fn nearest(p: vec3<f32>, a: vec3<f32>, b: vec3<f32>, c: vec3<f32>) -> vec3<f32> {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = dot(ab, ap);
    let d2 = dot(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return vec3<f32>(1.0, 0.0, 0.0);
    }
    let bp = p - b;
    let d3 = dot(ab, bp);
    let d4 = dot(ac, bp);
    if d3 >= 0.0 && d4 <= d3 {
        return vec3<f32>(0.0, 1.0, 0.0);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let t = d1 / (d1 - d3);
        return vec3<f32>(1.0 - t, t, 0.0);
    }
    let cp = p - c;
    let d5 = dot(ab, cp);
    let d6 = dot(ac, cp);
    if d6 >= 0.0 && d5 <= d6 {
        return vec3<f32>(0.0, 0.0, 1.0);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let t = d2 / (d2 - d6);
        return vec3<f32>(1.0 - t, 0.0, t);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let t = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return vec3<f32>(0.0, 1.0 - t, t);
    }
    let whole = 1.0 / (va + vb + vc);
    return vec3<f32>(va * whole, vb * whole, vc * whole);
}

// Triangles by the cell their middle is in, hashed: `SLOTS` to a cell, the
// first word how many. The body's cells, then the cloth's.

fn cell_of(p: vec3<f32>) -> vec3<i32> {
    return vec3<i32>(floor(p / step.query));
}

fn slot_of(cell: vec3<i32>, salt: u32) -> u32 {
    let c = bitcast<vec3<u32>>(cell);
    return (((c.x * 73856093u) ^ (c.y * 19349663u) ^ (c.z * 83492791u) ^ (salt * 2654435761u)) % CELLS) * SLOTS;
}

@compute @workgroup_size(64)
fn cs_clear(@builtin(global_invocation_id) id: vec3<u32>) {
    // `candidate` is which grid.
    atomicStore(&grid[(step.candidate * CELLS + id.x) * SLOTS], 0u);
}

fn enter(grid_at: u32, middle: vec3<f32>, salt: u32, triangle: u32) {
    let at = grid_at + slot_of(cell_of(middle), salt);
    let slot = atomicAdd(&grid[at], 1u);
    if slot + 1u < SLOTS {
        atomicStore(&grid[at + 1u + slot], triangle);
    }
}

// A character's posed body into the world: this frame's place after the
// last one's. `garment` names the body; its words follow the garments'.
@compute @workgroup_size(64)
fn cs_body(@builtin(global_invocation_id) id: vec3<u32>) {
    // first body vertex, vertices, and its garment's frame rows
    let at = step.garments_at + step.garments * 8u + step.garment * 8u;
    if id.x >= rest[at + 1u] {
        return;
    }
    let rows = rest[at + 2u] * FRAME_ROWS;
    let source = first_float(step.garments * FRAME_ROWS + step.garment) + id.x * VERTEX_FLOATS;
    let now = vec4<f32>(place(rows, vec3<f32>(drawn[source], drawn[source + 1u], drawn[source + 2u])), 0.0);
    let vertex = rest[at] + id.x;
    state[step.body_after + vertex] = now;
    if frame[rows + 6u].y > 0.0 {
        state[step.body_before + vertex] = now;
    }
}

// Body triangles, where the frame starts; `gradient` is how many.
@compute @workgroup_size(64)
fn cs_body_cells(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= step.gradient {
        return;
    }
    let at = step.bodies_at + id.x * 3u;
    let middle = (body_at(rest[at], 0.0) + body_at(rest[at + 1u], 0.0) + body_at(rest[at + 2u], 0.0)) / 3.0;
    enter(0u, middle, 0u, id.x);
}

@compute @workgroup_size(64)
fn cs_body_near(@builtin(global_invocation_id) id: vec3<u32>) {
    let vertex = id.x;
    if held(vertex) >= 1.0 {
        return;
    }
    let p = state[row(POSITION, vertex)].xyz;
    // The eight cells about it: all within half a cell.
    let corner_cell = cell_of(p - 0.5 * step.query);
    var best = step.query;
    var found = vec4<f32>(0.0);
    for (var n = 0; n < 8; n += 1) {
        let cell = corner_cell + vec3<i32>(n & 1, (n >> 1u) & 1, n >> 2u);
        let at = slot_of(cell, 0u);
        let count = min(atomicLoad(&grid[at]), SLOTS - 1u);
        for (var slot = 0u; slot < count; slot += 1u) {
            let triangle = atomicLoad(&grid[at + 1u + slot]);
            let words = step.bodies_at + triangle * 3u;
            let a = body_at(rest[words], 0.0);
            let b = body_at(rest[words + 1u], 0.0);
            let c = body_at(rest[words + 2u], 0.0);
            let on = nearest(p, a, b, c);
            let far = distance(p, on.x * a + on.y * b + on.z * c);
            if far < best {
                best = far;
                found = vec4<f32>(f32(triangle + 1u), 0.0, 0.0, 0.0);
            }
        }
    }
    state[row(BODY_CONTACT, vertex)] = found;
}

// The cloth's own triangles, each entered by its first corner's vertex.
@compute @workgroup_size(64)
fn cs_cloth_cells(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    let vertex = id.x;
    let garment = garment_of(rest[step.groups_at + group.x]);
    if vertex >= garment.first + garment.count {
        return;
    }
    let p = state[row(POSITION, vertex)].xyz;
    for (var at = rest[step.corners_at + vertex]; at < rest[step.corners_at + vertex + 1u]; at += CORNER) {
        let corner = step.corners_at + at;
        if vertex < rest[corner] && vertex < rest[corner + 1u] {
            let middle = (p + state[row(POSITION, rest[corner])].xyz + state[row(POSITION, rest[corner + 1u])].xyz) / 3.0;
            enter(CELLS * SLOTS, middle, 1u, at);
        }
    }
}

@compute @workgroup_size(64)
fn cs_cloth_near(@builtin(global_invocation_id) id: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    let vertex = id.x;
    if held(vertex) >= 1.0 {
        return;
    }
    let p = state[row(POSITION, vertex)].xyz;
    let mine = rest_place(vertex);
    // The eight cells about it: all within half a cell.
    let corner_cell = cell_of(p - 0.5 * step.query);
    var far = vec4<f32>(step.query);
    var first = vec4<f32>(0.0);
    var second = vec4<f32>(0.0);
    var third = vec4<f32>(0.0);
    var fourth = vec4<f32>(0.0);
    for (var n = 0; n < 8; n += 1) {
        let cell = corner_cell + vec3<i32>(n & 1, (n >> 1u) & 1, n >> 2u);
        let at = CELLS * SLOTS + slot_of(cell, 1u);
        let count = min(atomicLoad(&grid[at]), SLOTS - 1u);
        for (var slot = 0u; slot < count; slot += 1u) {
            let corner = step.corners_at + atomicLoad(&grid[at + 1u + slot]);
            let ids = vec3<u32>(rest[corner + 8u], rest[corner], rest[corner + 1u]);
            if ids.x == vertex || ids.y == vertex || ids.z == vertex {
                continue;
            }
            let a = state[row(POSITION, ids.x)].xyz;
            let b = state[row(POSITION, ids.y)].xyz;
            let c = state[row(POSITION, ids.z)].xyz;
            let on = nearest(p, a, b, c);
            let away = p - (on.x * a + on.y * b + on.z * c);
            let gap = length(away);
            if gap >= far.w {
                continue;
            }
            // Cloth this near at rest is its own neighbourhood, not a contact.
            let same = rest[step.groups_at + ids.x / 64u] == rest[step.groups_at + group.x];
            let near_at_rest = min(distance(mine, rest_place(ids.x)),
                min(distance(mine, rest_place(ids.y)), distance(mine, rest_place(ids.z))));
            if same && near_at_rest < 4.0 * step.cloth_radius {
                continue;
            }
            let side = select(-1.0, 1.0, dot(away, cross(b - a, c - a)) >= 0.0);
            let it = vec4<f32>(vec3<f32>(ids), side);
            if gap < far.x {
                far = vec4<f32>(gap, far.xyz);
                fourth = third;
                third = second;
                second = first;
                first = it;
            } else if gap < far.y {
                far = vec4<f32>(far.x, gap, far.yz);
                fourth = third;
                third = second;
                second = it;
            } else if gap < far.z {
                far = vec4<f32>(far.xy, gap, far.z);
                fourth = third;
                third = it;
            } else {
                far.w = gap;
                fourth = it;
            }
        }
    }
    state[row(CLOTH_CONTACT, vertex)] = first;
    state[row(CLOTH_CONTACT + 1u, vertex)] = second;
    state[row(CLOTH_CONTACT + 2u, vertex)] = third;
    state[row(CLOTH_CONTACT + 3u, vertex)] = fourth;
}
