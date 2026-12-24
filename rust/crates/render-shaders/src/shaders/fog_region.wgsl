// Fog regions (render-wgpu `fog_regions.rs`): one step of every region's
// cells. A cell holds a flow (world metres per second, xyz) and a density
// factor (w), and rests at the region's current and 1, or at what its field
// holds there. Each step a cell takes how far from rest the flow brought its
// mist from upstream (semi-Lagrangian: the previous cells sampled where its
// centre was a step ago, at rest beyond the region), settles toward rest, and
// is dragged by the stirrers near it toward the flow round a moving sphere (a
// dipole: forward ahead and behind, backward at its sides), so the mist parts
// ahead and swirls in behind. Inside a stirrer the mist is emptied by its
// clear and its flow is the one at rest: the body is not mist, so the hole it
// leaves stays where it was made and fills back in as the cells settle, a
// wake trailing the body. `volumetric_fog.wgsl` reads the cells.

struct Params {
    // x: the region rows, y: the stirrers, z: the cells of every region.
    counts: vec4<u32>,
    // x: seconds this step.
    step: vec4<f32>,
};

struct Region {
    // xyz: centre; w: turn about the vertical, radians.
    center: vec4<f32>,
    // xyz: half extents; w: settle seconds.
    half_settle: vec4<f32>,
    // xyz: the current, metres per second; w: without a field below 0, else
    // the share of the way its rest state goes to its field this step.
    current: vec4<f32>,
    // xyz: cells along each axis; w: its first cell.
    cells: vec4<u32>,
};

struct Stirrer {
    // xyz: position; w: radius.
    position: vec4<f32>,
    // xyz: velocity; w: push.
    velocity: vec4<f32>,
    // x: clear.
    extra: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> regions: array<Region>;
@group(0) @binding(2) var<storage, read> stirrers: array<Stirrer>;
@group(0) @binding(3) var<storage, read> previous: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> cells: array<vec4<f32>>;
// The rest state of the regions with a field as the last step left it, which
// `cs_ease` moves on once every cell is through with it, and their fields.
@group(0) @binding(5) var<storage, read_write> rest: array<vec4<f32>>;
@group(0) @binding(6) var<storage, read> fields: array<vec4<f32>>;

// How fast a stirrer drags the flow toward its own, per second at full
// push, and empties the mist inside it at full clear.
const STIR_RATE: f32 = 8.0;
const CLEAR_RATE: f32 = 30.0;
// A stirrer reaches this many radii out.
const REACH: f32 = 3.0;

// Turns `v` by `yaw` about the vertical (region to world), or back with
// `-yaw`.
fn turn(v: vec3<f32>, yaw: f32) -> vec3<f32> {
    let c = cos(yaw);
    let s = sin(yaw);
    return vec3<f32>(c * v.x + s * v.z, v.y, -s * v.x + c * v.z);
}

// Eight cells of a region and the share of each axis from low to high.
struct Among {
    low: vec3<u32>,
    high: vec3<u32>,
    f: vec3<f32>,
};

// The cells of `region` about `local` (region space, metres), its outer ones
// for a place beyond their centres.
fn among(region: Region, local: vec3<f32>) -> Among {
    let n = vec3<f32>(region.cells.xyz);
    let half = region.half_settle.xyz;
    let g = clamp((local + half) / (2.0 * half) * n - 0.5, vec3<f32>(0.0), n - 1.0);
    let low = vec3<u32>(floor(g));
    return Among(low, min(low + 1u, region.cells.xyz - 1u), g - floor(g));
}

fn index_of(region: Region, x: u32, y: u32, z: u32) -> u32 {
    return region.cells.w + x + region.cells.x * (y + region.cells.y * z);
}

fn blend(
    c000: vec4<f32>, c100: vec4<f32>, c010: vec4<f32>, c110: vec4<f32>,
    c001: vec4<f32>, c101: vec4<f32>, c011: vec4<f32>, c111: vec4<f32>,
    f: vec3<f32>,
) -> vec4<f32> {
    return mix(
        mix(mix(c000, c100, f.x), mix(c010, c110, f.x), f.y),
        mix(mix(c001, c101, f.x), mix(c011, c111, f.x), f.y),
        f.z,
    );
}

fn previous_among(region: Region, a: Among) -> vec4<f32> {
    return blend(
        previous[index_of(region, a.low.x, a.low.y, a.low.z)],
        previous[index_of(region, a.high.x, a.low.y, a.low.z)],
        previous[index_of(region, a.low.x, a.high.y, a.low.z)],
        previous[index_of(region, a.high.x, a.high.y, a.low.z)],
        previous[index_of(region, a.low.x, a.low.y, a.high.z)],
        previous[index_of(region, a.high.x, a.low.y, a.high.z)],
        previous[index_of(region, a.low.x, a.high.y, a.high.z)],
        previous[index_of(region, a.high.x, a.high.y, a.high.z)],
        a.f,
    );
}

fn rest_among(region: Region, a: Among) -> vec4<f32> {
    return blend(
        rest[index_of(region, a.low.x, a.low.y, a.low.z)],
        rest[index_of(region, a.high.x, a.low.y, a.low.z)],
        rest[index_of(region, a.low.x, a.high.y, a.low.z)],
        rest[index_of(region, a.high.x, a.high.y, a.low.z)],
        rest[index_of(region, a.low.x, a.low.y, a.high.z)],
        rest[index_of(region, a.high.x, a.low.y, a.high.z)],
        rest[index_of(region, a.low.x, a.high.y, a.high.z)],
        rest[index_of(region, a.high.x, a.high.y, a.high.z)],
        a.f,
    );
}

// The row of the region cell `index` is in.
fn row_of(index: u32) -> u32 {
    var row = 0u;
    for (var r = 1u; r < params.counts.x; r = r + 1u) {
        if regions[r].cells.w <= index {
            row = r;
        }
    }
    return row;
}

@compute @workgroup_size(64, 1, 1)
fn cs_stir(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = id.x;
    if index >= params.counts.z {
        return;
    }
    let region = regions[row_of(index)];
    let n = region.cells.xyz;
    let local_index = index - region.cells.w;
    let cell = vec3<u32>(local_index % n.x, (local_index / n.x) % n.y, local_index / (n.x * n.y));
    if cell.z >= n.z {
        return;
    }
    let half = region.half_settle.xyz;
    let yaw = region.center.w;
    let local = (vec3<f32>(cell) + 0.5) / vec3<f32>(n) * 2.0 * half - half;
    let world = region.center.xyz + turn(local, yaw);
    let dt = params.step.x;
    let field = region.current.w >= 0.0;

    // What the cell rests at, before this step and after it.
    var rested = vec4<f32>(region.current.xyz, 1.0);
    var resting = rested;
    if field {
        rested = rest[index];
        resting = mix(rested, fields[index], region.current.w);
    }
    // How far from rest the mist is that the flow brings here.
    let here = previous[index];
    let came_from = local - turn(here.xyz, -yaw) * dt;
    var stray = vec4<f32>(0.0);
    if all(abs(came_from) <= half) {
        let upstream = among(region, came_from);
        stray = previous_among(region, upstream);
        if field {
            stray -= rest_among(region, upstream);
        } else {
            stray -= rested;
        }
    }
    if field {
        // A field already has what its own flow carries. The rest of the flow
        // carries the mist it holds from where that is thicker or thinner.
        let beside = local - turn(here.xyz - rested.xyz, -yaw) * dt;
        stray.w += rest_among(region, among(region, beside)).w - rested.w;
    }
    let kept = exp(-dt / max(region.half_settle.w, 1e-3));
    let current = resting.xyz;
    var flow = current + stray.xyz * kept;
    var density = resting.w + stray.w * kept;

    for (var s = 0u; s < params.counts.y; s = s + 1u) {
        let stirrer = stirrers[s];
        let radius = stirrer.position.w;
        let offset = world - stirrer.position.xyz;
        let distance = length(offset);
        if distance >= REACH * radius {
            continue;
        }
        let body = stirrer.velocity.xyz;
        // The flow round a sphere moving at `body` relative to the current,
        // in the current's frame; the current alone inside it.
        var drag = current;
        if distance >= radius {
            let toward = offset / distance;
            let r = radius / distance;
            let moving = body - current;
            drag = current + 0.5 * r * r * r * (3.0 * dot(moving, toward) * toward - moving);
        }
        let reach = 1.0 - smoothstep((REACH - 1.0) * radius, REACH * radius, distance);
        let weight = clamp(stirrer.velocity.w * reach * dt * STIR_RATE, 0.0, 1.0);
        flow = mix(flow, drag, weight);
        let blown = current + offset / max(distance, 1e-3) * stirrer.extra.y * reach;
        flow = mix(flow, blown, select(0.0, clamp(reach * dt * STIR_RATE, 0.0, 1.0), stirrer.extra.y > 0.0));
        let inside = 1.0 - smoothstep(0.75 * radius, radius, distance);
        density = density * (1.0 - clamp(stirrer.extra.x * inside * dt * CLEAR_RATE, 0.0, 1.0));
    }
    cells[index] = vec4<f32>(flow, max(density, 0.0));
}

// After `cs_stir`: the rest state of the regions with a field goes the same
// way toward it as the cells were given.
@compute @workgroup_size(64, 1, 1)
fn cs_ease(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = id.x;
    if index >= params.counts.z {
        return;
    }
    let share = regions[row_of(index)].current.w;
    if share > 0.0 {
        rest[index] = mix(rest[index], fields[index], share);
    }
}
