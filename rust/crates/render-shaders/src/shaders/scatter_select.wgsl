// Per-copy selection of scatter runs (render-wgpu `scatter_select.rs`). A row
// is a run as one view takes it: the camera's, or a shadow map's. One thread
// per copy of every row decides whether the copy draws there and at which
// level of detail or as which caster (`cs_select`); then its place in the
// indirect draws of that level's parts is counted out in the rows' and draws'
// order (`cs_scan_rows`, `cs_place`) and the copy written there (`cs_write`).
// Every draw so holds its copies in a fixed order, run by run and copy by
// copy, and two copies meeting a sample at one depth resolve the same way
// every frame. A copy draws while it is within its patch's fade, past its near
// cut and kept by its patch's thinning (which scales it up so its ground stays
// as covered), at the level its distance from the camera or its size in the
// view reaches; within a level's band it draws at both levels, sharing the
// samples between them (`rusty::view::fade_mask`). The camera's rows also
// need the copy inside the frustum and, with occluders, not wholly behind the
// view's opaque depth. A shadow map's need it inside the map's view and
// within its light's reach (the sun's maps also take one further off whose
// own shadow falls back within it), and take it whole and once: as its run's
// casters say, by how many of the map's texels it covers, or without any at
// its nearer-weighted level (an impostor's at the last mesh level).

#import rusty::types::{Part, unpack_copy, kept_share, level_arrival, shown_share}
#import rusty::hiz_test::hiz_occluded

struct Params {
    // Inward-pointing frustum planes for wgpu clip space.
    planes: array<vec4<f32>, 6>,
    // The camera, in the world.
    eye: vec4<f32>,
    // x: chunks, y: workgroups a dispatch row holds, z: draws' arguments,
    // w: rows.
    counts: vec4<u32>,
    // The camera's view and projection, for the occlusion test.
    view_proj: mat4x4<f32>,
    // x, y: the view's region in the pyramid's level-0 texels; z: its
    // levels (0: no occlusion test).
    occlusion: vec4<u32>,
    // Where `scratch`'s regions start: x: the chunks' offsets, y: the rows'
    // totals, z: the rows' parts' bases.
    scratch: vec4<u32>,
    // x, y: `rusty::types::shown_share`'s measure.
    measure: vec4<f32>,
};

// A shadow map that takes copies.
struct ShadowMap {
    // Its view's inward-pointing planes.
    planes: array<vec4<f32>, 6>,
    // Where its light reaches from, and how far.
    reach: vec4<f32>,
    // Of a map of the sun's, xyz: its light's way, w: how many times a copy's
    // reach its shadow falls along it; and what the map serves: a sphere, below
    // 0 across for another light's, on the inner side of a plane.
    falls: vec4<f32>,
    onto: vec4<f32>,
    until: vec4<f32>,
    // x: how many of its texels a metre covers: over its distance from
    // `reach` when y is 1, everywhere when 0; z: its count in `stats`; w: how
    // far from the camera a cascade serves.
    texels: vec4<f32>,
};

struct Run {
    // x: first copy row, y: copies, z: the part whose row holds the model
    // and fade, w: levels.
    copies: vec4<u32>,
    // Where each level starts (`rusty::types::level_arrival`); level 0 at 0.
    starts: vec4<f32>,
    // x: crossfade band, y: largest scale-up, z: a copy's reach from its
    // origin at scale 1, w: thinning points.
    shape: vec4<f32>,
    thin_distance: vec4<f32>,
    thin_share: vec4<f32>,
    // Each level's first part among its camera row's, and how many it has.
    level_first: vec4<u32>,
    level_count: vec4<u32>,
    // x: what it casts as, 1: its levels, more: one more than its casters;
    // y: its last level that is a mesh.
    flags: vec4<u32>,
    // `level_first` and `level_count` of what it casts as, its casters or its
    // levels, among a shadow map's row's.
    caster_first: vec4<u32>,
    caster_count: vec4<u32>,
    // y to w: the most shadow texels a copy covers as each caster after the
    // first; x: the size bands' share.
    caster_texels: vec4<f32>,
};

// `wgpu::util::DrawIndexedIndirectArgs`; `first_instance` is the draw's
// entries in `entries`, two words an instance.
struct DrawArgs {
    index_count: u32,
    instance_count: atomic<u32>,
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
};

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> parts: array<Part>;
@group(0) @binding(2) var<storage, read> copies: array<vec4<u32>>;
@group(0) @binding(3) var<storage, read> runs: array<Run>;
// For each 64 copies of a row: x: its run, y: 0 for the camera, else one more
// than its map in `maps`, z: the first of them in the run, w: the row's first
// part in `row_parts`.
@group(0) @binding(4) var<storage, read> chunks: array<vec4<u32>>;
// A part of a row: its id and its draw's arguments.
@group(0) @binding(5) var<storage, read> row_parts: array<vec2<u32>>;
@group(0) @binding(6) var<storage, read_write> draws: array<DrawArgs>;
// The instance buffer (`rusty::view::instances`).
@group(0) @binding(7) var<storage, read_write> entries: array<u32>;
// Of the camera's rows, 0: copies tested, 1: draws, 2: thinned out, 3: outside
// the frustum, 4..6: draws at levels 1 to 3, 7: inside the frustum but
// occluded; then each shadow map's draws.
@group(0) @binding(8) var<storage, read_write> stats: array<atomic<u32>>;
// Binding 9 is the view's farthest-depth pyramid (`rusty::hiz_test`).
// The pass's working words: each copy's decision, 64 a chunk (from 0); each
// chunk's copies in each list (`Params::scratch.x`), then where they start in
// their row's; each row's copies in each list (y); each row's part's first
// entry in its draw (z). A row's list is what it draws at a level, or as a
// caster.
@group(0) @binding(10) var<storage, read_write> scratch: array<u32>;
// For each draw's arguments, where its parts start in what follows
// (and the next where they end); then, for each, in the order they draw,
// its row's total in its list and its first entry, as indices into the
// `scratch` regions.
@group(0) @binding(11) var<storage, read> draw_parts: array<u32>;
// Each row's first chunk and how many it has.
@group(0) @binding(12) var<storage, read> rows: array<vec2<u32>>;
@group(0) @binding(13) var<storage, read> maps: array<ShadowMap>;

// Two halves: each step of `sum_lanes` reads one and writes the other.
var<workgroup> lane_counts: array<u32, 128>;
// A row's chunks' counts, two halves as `lane_counts` (`cs_scan_rows`).
var<workgroup> row_lanes: array<vec2<u32>, 128>;
// A chunk's copies in each list, a byte each (`cs_select`).
var<workgroup> chunk_lists: atomic<u32>;
var<workgroup> part_bases: array<u32, 64>;

// The lists a row has.
const LISTS: u32 = 4u;
// `stats` before the shadow maps' counts.
const MAP_STATS: u32 = 8u;
// The largest scale-up an entry carries (`rusty::view::SELECTED_MAX_SCALE`).
const MAX_SCALE: f32 = 4.0;
// How far below its share a copy's rank fades it in.
const THIN_SOFTNESS: f32 = 0.04;
// A copy's decision: its scale-up (bits 0 to 11), its weight at its level
// (12 to 18) and at the next (19 to 25), its level or caster (26, 27). 0: it
// does not draw in the row.
const OUTGOING: u32 = 12u;
const INCOMING: u32 = 19u;
const LEVEL: u32 = 26u;
const WHOLE: u32 = 127u;

fn visible(center: vec3<f32>, radius: f32) -> bool {
    for (var index = 0; index < 6; index++) {
        let plane = params.planes[index];
        if dot(plane.xyz, center) + plane.w < -radius {
            return false;
        }
    }
    return true;
}

// A copy `radius` about `center` whose bounding box lies wholly behind the
// view's occluders (`rusty::hiz_test`).
fn occluded(center: vec3<f32>, radius: f32) -> bool {
    return hiz_occluded(params.view_proj, params.occlusion, center - radius, center + radius);
}

// The lists a decision enters, a byte each.
fn lists(decision: u32) -> u32 {
    var entered = 0u;
    let level = (decision >> LEVEL) & 3u;
    if ((decision >> OUTGOING) & 127u) != 0u {
        entered |= 1u << (8u * level);
    }
    if ((decision >> INCOMING) & 127u) != 0u {
        entered |= 1u << (8u * (level + 1u));
    }
    return entered;
}

fn byte_of(counts: u32, list: u32) -> u32 {
    return (counts >> (8u * list)) & 255u;
}

// The workgroup's inclusive sum of `value` over lanes 0 to `lane`: four
// counts of at most 64, a byte each.
fn sum_lanes(lane: u32, value: u32) -> u32 {
    lane_counts[lane] = value;
    workgroupBarrier();
    var read = 0u;
    for (var step = 1u; step < 64u; step <<= 1u) {
        var sum = lane_counts[read + lane];
        if lane >= step {
            sum += lane_counts[read + lane - step];
        }
        read = 64u - read;
        lane_counts[read + lane] = sum;
        workgroupBarrier();
    }
    return lane_counts[read + lane];
}

// Whether a copy's shadow comes back to what a map of the sun's serves.
fn falls_in(map: u32, center: vec3<f32>, radius: f32) -> bool {
    let falls = maps[map].falls;
    let onto = maps[map].onto;
    let until = maps[map].until;
    let far = falls.w * radius;
    let offset = center - onto.xyz;
    let along = clamp(-dot(offset, falls.xyz), 0.0, far);
    let within = dot(until.xyz, center) + until.w + max(dot(until.xyz, falls.xyz), 0.0) * far;
    return length(offset + along * falls.xyz) - radius <= onto.w && within >= -radius;
}

// Whether a shadow map takes a copy `radius` about `center`: its light
// reaches it, and it may show in the map.
fn shades(map: u32, center: vec3<f32>, radius: f32) -> bool {
    let reach = maps[map].reach;
    if distance(center, reach.xyz) - radius > reach.w && !falls_in(map, center, radius) {
        return false;
    }
    for (var index = 0; index < 6; index++) {
        let plane = maps[map].planes[index];
        if dot(plane.xyz, center) + plane.w < -radius {
            return false;
        }
    }
    return true;
}

// Whether, where and how the copy `lane` of a chunk draws
// in its row (its decision).
fn decide(chunk: vec4<u32>, lane: u32) -> u32 {
    let run = runs[chunk.x];
    let index = chunk.z + lane;
    if index >= run.copies.y {
        return 0u;
    }
    let camera = chunk.y == 0u;
    let row_index = run.copies.x + index;
    let row = parts[run.copies.z];
    let scattered = unpack_copy(copies[row_index], row.instance, run.copies.z);
    let origin = (row.model * vec4<f32>(scattered.place.xyz, 1.0)).xyz;
    let distance = distance(origin, params.eye.xyz);
    if camera {
        atomicAdd(&stats[0], 1u);
    }
    // Beyond the patch's fade or within its near cut, nothing draws.
    if (row.fade.y > 0.0 && distance >= row.fade.y) || (row.fade.w > 0.0 && distance < row.fade.z) {
        return 0u;
    }
    // Thinning: a kept copy grows so the ground stays as covered.
    var scale = 1.0;
    var kept = 1.0;
    let points = u32(run.shape.w);
    if points > 0u {
        let share = kept_share(run.thin_distance, run.thin_share, points, distance);
        let rank = scattered.detail.x;
        if rank >= share {
            if camera {
                atomicAdd(&stats[2], 1u);
            }
            return 0u;
        }
        kept = clamp((share - rank) / THIN_SOFTNESS, 0.0, 1.0);
        scale = min(inverseSqrt(share), min(run.shape.y, MAX_SCALE));
    }
    let scale_bits = u32(round((scale - 1.0) / (MAX_SCALE - 1.0) * 4095.0));
    // The level its distance reaches, and the next one's share within that
    // level's band.
    let levels = run.copies.w;
    let reach = run.shape.z * scattered.place.w * length(row.model[0].xyz);
    let shown = shown_share(reach, params.measure.xy, distance);
    var level = 0u;
    var incoming = 0.0;
    for (var l = 1u; l < levels; l++) {
        let arrival = level_arrival(run.starts[l], run.shape.x, run.caster_texels.x, distance, shown);
        if arrival >= 1.0 {
            level = l;
            incoming = 0.0;
        } else if l == level + 1u {
            incoming = arrival;
        }
    }
    let radius = reach * scale;
    if !camera {
        let map = chunk.y - 1u;
        if !shades(map, origin, radius) {
            return 0u;
        }
        // An impostor level casts at the last mesh level.
        var caster = min(select(level, level + 1u, incoming >= 0.5), run.flags.y);
        if run.flags.x > 1u {
            let texels = maps[map].texels;
            var away = 1.0;
            if texels.y > 0.0 {
                away = max(length(origin - maps[map].reach.xyz), 1e-3);
            } else if texels.w > 0.0 {
                // Past what a cascade serves, a copy only reaches in with
                // its shadow: as many texels as where it stands has.
                away = max((distance - radius) / texels.w, 1.0);
            }
            caster = 0u;
            for (var c = 1u; c < run.flags.x - 1u; c++) {
                if texels.x * radius / away <= run.caster_texels[c] {
                    caster = c;
                }
            }
        }
        atomicAdd(&stats[MAP_STATS + u32(maps[map].texels.z)], 1u);
        return scale_bits | (WHOLE << OUTGOING) | (caster << LEVEL);
    }
    if !visible(origin, radius) {
        atomicAdd(&stats[3], 1u);
        return 0u;
    }
    if occluded(origin, radius) {
        atomicAdd(&stats[7], 1u);
        return 0u;
    }
    var decision = 0u;
    let outgoing = u32(round((1.0 - incoming) * kept * 127.0));
    if outgoing > 0u {
        decision |= outgoing << OUTGOING;
        atomicAdd(&stats[1], 1u);
        if level > 0u {
            atomicAdd(&stats[3u + level], 1u);
        }
    }
    let coming = u32(round(incoming * kept * 127.0));
    if coming > 0u {
        decision |= coming << INCOMING;
        atomicAdd(&stats[1], 1u);
        atomicAdd(&stats[4u + level], 1u);
    }
    if decision == 0u {
        return 0u;
    }
    return decision | scale_bits | (level << LEVEL);
}

// One workgroup per chunk: each copy's decision, and the chunk's copies in
// each list.
@compute @workgroup_size(64)
fn cs_select(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) {
    let chunk_index = group.x + group.y * params.counts.y;
    if chunk_index >= params.counts.x {
        return;
    }
    let chunk = chunks[chunk_index];
    let decision = decide(chunk, lane);
    scratch[chunk_index * 64u + lane] = decision;
    // The chunk's counts need no order: each lane adds its lists.
    let entered = lists(decision);
    if entered != 0u {
        atomicAdd(&chunk_lists, entered);
    }
    workgroupBarrier();
    if lane < LISTS {
        scratch[params.scratch.x + chunk_index * LISTS + lane] = byte_of(atomicLoad(&chunk_lists), lane);
    }
}

// The workgroup's inclusive sum of `value` over lanes 0 to `lane`: four
// counts of at most 4096 (64 chunks of 64 copies), two to a word.
fn sum_chunks(lane: u32, value: vec2<u32>) -> vec2<u32> {
    row_lanes[lane] = value;
    workgroupBarrier();
    var read = 0u;
    for (var step = 1u; step < 64u; step <<= 1u) {
        var sum = row_lanes[read + lane];
        if lane >= step {
            sum += row_lanes[read + lane - step];
        }
        read = 64u - read;
        row_lanes[read + lane] = sum;
        workgroupBarrier();
    }
    return row_lanes[read + lane];
}

fn half_of(counts: vec2<u32>, list: u32) -> u32 {
    return (counts[list >> 1u] >> (16u * (list & 1u))) & 0xffffu;
}

// One workgroup per row: where each of its chunks' copies start in each list
// of the row, and the row's copies in each. Most rows hold one chunk.
@compute @workgroup_size(64)
fn cs_scan_rows(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) {
    let row_index = group.x + group.y * params.counts.y;
    if row_index >= params.counts.w {
        return;
    }
    let row = rows[row_index];
    let totals = params.scratch.y + row_index * LISTS;
    if row.y == 1u {
        if lane < LISTS {
            let at = params.scratch.x + row.x * LISTS + lane;
            scratch[totals + lane] = scratch[at];
            scratch[at] = 0u;
        }
        return;
    }
    var carry = array<u32, 4>();
    for (var block = 0u; block < row.y; block += 64u) {
        let chunk = block + lane;
        let at = params.scratch.x + (row.x + chunk) * LISTS;
        var own = vec2<u32>(0u);
        if chunk < row.y {
            own = vec2<u32>(
                scratch[at] | (scratch[at + 1u] << 16u),
                scratch[at + 2u] | (scratch[at + 3u] << 16u),
            );
        }
        let before = sum_chunks(lane, own) - own;
        if chunk < row.y {
            for (var list = 0u; list < LISTS; list++) {
                scratch[at + list] = carry[list] + half_of(before, list);
            }
        }
        let block_total = row_lanes[63];
        for (var list = 0u; list < LISTS; list++) {
            carry[list] += half_of(block_total, list);
        }
        workgroupBarrier();
    }
    if lane < LISTS {
        scratch[totals + lane] = carry[lane];
    }
}

// One workgroup per draw: where each of its parts' entries start, in the order
// its parts were listed, and its instances.
@compute @workgroup_size(64)
fn cs_place(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) {
    let draw = group.x + group.y * params.counts.y;
    if draw >= params.counts.z {
        return;
    }
    let listed = params.counts.z + 1u;
    let begin = draw_parts[draw];
    let end = draw_parts[draw + 1u];
    var carry = 0u;
    for (var block = begin; block < end; block += 64u) {
        let element = block + lane;
        var own = 0u;
        if element < end {
            own = scratch[params.scratch.y + draw_parts[listed + 2u * element]];
        }
        part_bases[lane] = own;
        workgroupBarrier();
        for (var step = 1u; step < 64u; step <<= 1u) {
            var sum = part_bases[lane];
            if lane >= step {
                sum += part_bases[lane - step];
            }
            workgroupBarrier();
            part_bases[lane] = sum;
            workgroupBarrier();
        }
        if element < end {
            scratch[params.scratch.z + draw_parts[listed + 2u * element + 1u]] = carry + part_bases[lane] - own;
        }
        carry += part_bases[63];
        workgroupBarrier();
    }
    if lane == 0u {
        atomicStore(&draws[draw].instance_count, carry);
    }
}

// The copy's entries in `list` of its row: one in each of the list's parts'
// draws, `within` the row's first.
fn put(run: Run, chunk: vec4<u32>, list: u32, within: u32, word: u32, scale_bits: u32) {
    let shadow = chunk.y != 0u;
    let first = chunk.w + select(run.level_first[list], run.caster_first[list], shadow);
    let count = select(run.level_count[list], run.caster_count[list], shadow);
    for (var part = first; part < first + count; part++) {
        let entry = row_parts[part];
        let at = 2u * (draws[entry.y].first_instance + scratch[params.scratch.z + part] + within);
        entries[at] = word;
        entries[at + 1u] = entry.x | (scale_bits << 20u);
    }
}

// One workgroup per chunk again: each copy's entries, after its row's copies
// before it in each list.
@compute @workgroup_size(64)
fn cs_write(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) {
    let chunk_index = group.x + group.y * params.counts.y;
    if chunk_index >= params.counts.x {
        return;
    }
    let chunk = chunks[chunk_index];
    let run = runs[chunk.x];
    let decision = scratch[chunk_index * 64u + lane];
    let entered = lists(decision);
    let before = sum_lanes(lane, entered) - entered;
    if entered == 0u {
        return;
    }
    let row_index = run.copies.x + chunk.z + lane;
    let scale_bits = decision & 4095u;
    let level = (decision >> LEVEL) & 3u;
    let starts = params.scratch.x + chunk_index * LISTS;
    let outgoing = (decision >> OUTGOING) & 127u;
    if outgoing != 0u {
        let within = scratch[starts + level] + byte_of(before, level);
        put(run, chunk, level, within, row_index | (outgoing << 24u), scale_bits);
    }
    let coming = (decision >> INCOMING) & 127u;
    if coming != 0u {
        let list = level + 1u;
        let within = scratch[starts + list] + byte_of(before, list);
        put(run, chunk, list, within, row_index | (coming << 24u) | 0x80000000u, scale_bits);
    }
}
