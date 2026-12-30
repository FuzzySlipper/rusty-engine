// GPU visibility (`render-wgpu/src/culling.rs`): one thread per candidate
// part of a view's opaque draw list tests the part's world bounds against
// the view frustum and marks whether it may be visible (`shown`); then one
// thread per batch writes its visible candidates, in the list's order, to
// its run of visible instances and their count to its indirect draw
// arguments, so parts draw in the order the CPU list draws them. The
// batches, their meshes and materials still come from the retained frame;
// only which parts draw moves here.
//
// With occlusion (`cs_cull_occluded`), a part inside the frustum must also
// not lie wholly behind the view's farthest-depth pyramid (render-wgpu
// `occlusion.rs`). That depth is drawn first, at this frame's camera, from
// the parts the last cull found visible (`cs_occluders`), so a part the
// test drops is hidden behind geometry this frame draws.

#ifndef CULL_OCCLUDERS
#import rusty::hiz_test::hiz_occluded
#endif

struct CullParams {
    // Inward-pointing frustum planes for wgpu clip space.
    planes: array<vec4<f32>, 6>,
    // x: candidate instances, y: batches, z: 1 to select every candidate
    // inside the frustum as an occluder (no cull has marked any yet),
    // w: multi-instance batches listed in `compact_batches`.
    counts: vec4<u32>,
    // The camera's view and projection, for the occlusion test.
    view_proj: mat4x4<f32>,
    // x, y: the view's region in the pyramid's level-0 texels; z: its
    // levels (0: no occlusion test).
    occlusion: vec4<u32>,
};

// A part's world bounds: min (xyz) and max (xyz); w unused. Empty bounds
// have min > max.
struct Bounds {
    min: vec4<f32>,
    max: vec4<f32>,
};

// `wgpu::util::DrawIndexedIndirectArgs`.
// Only `cs_occluders` (`CULL_OCCLUDERS`) appends into multi-instance draws
// concurrently; `cs_cull`, `cs_cull_occluded` and `cs_compact` each have a
// single writer per batch and use plain non-atomic `u32`.
struct DrawArgs {
    index_count: u32,
#ifdef CULL_OCCLUDERS
    instance_count: atomic<u32>,
#else
    instance_count: u32,
#endif
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
};

@group(0) @binding(0) var<uniform> params: CullParams;
@group(0) @binding(1) var<storage, read> bounds: array<Bounds>;
// Candidate part ids, in batch order.
@group(0) @binding(2) var<storage, read> candidates: array<u32>;
// Each candidate's batch; bit 31 set when its material may not occlude (it
// may discard, or it draws lines), bit 30 set when its batch has one instance
// so `cs_cull` / `cs_cull_occluded` writes its visible slot and count
// directly without `cs_compact`.
@group(0) @binding(3) var<storage, read> candidate_batches: array<u32>;
// Each batch's arguments; `first_instance` is the batch's visible run.
@group(0) @binding(4) var<storage, read_write> draws: array<DrawArgs>;
// Visible part ids, one run per batch at its `first_instance`.
@group(0) @binding(5) var<storage, read_write> visible: array<u32>;
// 0: visible instances, 1: inside the frustum but occluded, 2: occluders
// selected, 3: unused; 4 + 2 * workgroup: per-workgroup (visible, occluded)
// written non-atomically by `cs_cull` / `cs_cull_occluded` and summed into
// words 0..2 by `cs_sum_stats`.
#ifdef CULL_OCCLUDERS
@group(0) @binding(6) var<storage, read_write> stats: array<atomic<u32>, 4>;
#else
@group(0) @binding(6) var<storage, read_write> stats: array<u32>;
#endif
// Per part slot: SEEN when the last cull of its layer found it visible, which
// the cull writes and the batches' compaction then reads, and DRAWN when this
// frame's occluder depth draws it (`volume_world.wgsl` `vs_faces`).
@group(0) @binding(7) var<storage, read_write> shown: array<u32>;
#ifndef CULL_OCCLUDERS
// Multi-instance batch indices (`batch.instances > 1`) compacted by
// `cs_compact`. Bound in group 1 so every pipeline stays within WebGPU's
// 8-storage-buffer-per-stage limit.
@group(1) @binding(1) var<storage, read> compact_batches: array<u32>;
#endif

const SEEN: u32 = 1u;
const DRAWN: u32 = 2u;

const WORKGROUP: u32 = 64u;
const NO_OCCLUDER: u32 = 0x80000000u;
const SINGLE_INSTANCE: u32 = 0x40000000u;
const BATCH_MASK: u32 = 0x3fffffffu;

fn inside(bounds: Bounds) -> bool {
    if any(bounds.min.xyz > bounds.max.xyz) {
        return false;
    }
    for (var index = 0; index < 6; index++) {
        let plane = params.planes[index];
        let farthest = select(bounds.min.xyz, bounds.max.xyz, plane.xyz >= vec3<f32>(0.0));
        if dot(plane.xyz, farthest) + plane.w < 0.0 {
            return false;
        }
    }
    return true;
}

#ifdef CULL_OCCLUDERS

// The parts the last cull found visible, inside the frustum, whose
// materials keep every sample they cover: the occluder depth draws them, in
// any order.
@compute @workgroup_size(64)
fn cs_occluders(@builtin(global_invocation_id) id: vec3<u32>) {
    let candidate = id.x;
    if candidate >= params.counts.x {
        return;
    }
    let part = candidates[candidate];
    let seen = shown[part] & SEEN;
    let word = candidate_batches[candidate];
    if (word & NO_OCCLUDER) != 0u || (params.counts.z == 0u && seen == 0u)
        || !inside(bounds[part]) {
        shown[part] = seen;
        return;
    }
    shown[part] = seen | DRAWN;
    let batch = word & BATCH_MASK;
    if (word & SINGLE_INSTANCE) != 0u {
        visible[draws[batch].first_instance] = part;
        atomicStore(&draws[batch].instance_count, 1u);
    } else {
        let slot = atomicAdd(&draws[batch].instance_count, 1u);
        visible[draws[batch].first_instance + slot] = part;
    }
    atomicAdd(&stats[2], 1u);
}

#else

// Bounds lying wholly behind the view's occluders (`rusty::hiz_test`).
fn occluded(bounds: Bounds) -> bool {
    return hiz_occluded(params.view_proj, params.occlusion, bounds.min.xyz, bounds.max.xyz);
}

var<workgroup> cull_visible: array<u32, 64>;
var<workgroup> cull_occluded: array<u32, 64>;

@compute @workgroup_size(64)
fn cs_cull(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) {
    let candidate = group.x * WORKGROUP + lane;
    var vis = 0u;
    if candidate < params.counts.x {
        let part = candidates[candidate];
        let seen = inside(bounds[part]);
        shown[part] = select(0u, SEEN, seen);
        if seen {
            let word = candidate_batches[candidate];
            if (word & SINGLE_INSTANCE) != 0u {
                let batch = word & BATCH_MASK;
                visible[draws[batch].first_instance] = part;
                draws[batch].instance_count = 1u;
            }
            vis = 1u;
        }
    }
    cull_visible[lane] = vis;
    workgroupBarrier();
    for (var stride = WORKGROUP >> 1u; stride > 0u; stride >>= 1u) {
        if lane < stride {
            cull_visible[lane] += cull_visible[lane + stride];
        }
        workgroupBarrier();
    }
    if lane == 0u {
        let base = 4u + group.x * 2u;
        stats[base] = cull_visible[0];
        stats[base + 1u] = 0u;
    }
}

@compute @workgroup_size(64)
fn cs_cull_occluded(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) {
    let candidate = group.x * WORKGROUP + lane;
    var vis = 0u;
    var occ = 0u;
    if candidate < params.counts.x {
        let part = candidates[candidate];
        let box = bounds[part];
        let drawn = shown[part] & DRAWN;
        if !inside(box) {
            shown[part] = drawn;
        } else if occluded(box) {
            shown[part] = drawn;
            occ = 1u;
        } else {
            shown[part] = drawn | SEEN;
            let word = candidate_batches[candidate];
            if (word & SINGLE_INSTANCE) != 0u {
                let batch = word & BATCH_MASK;
                visible[draws[batch].first_instance] = part;
                draws[batch].instance_count = 1u;
            }
            vis = 1u;
        }
    }
    cull_visible[lane] = vis;
    cull_occluded[lane] = occ;
    workgroupBarrier();
    for (var stride = WORKGROUP >> 1u; stride > 0u; stride >>= 1u) {
        if lane < stride {
            cull_visible[lane] += cull_visible[lane + stride];
            cull_occluded[lane] += cull_occluded[lane + stride];
        }
        workgroupBarrier();
    }
    if lane == 0u {
        let base = 4u + group.x * 2u;
        stats[base] = cull_visible[0];
        stats[base + 1u] = cull_occluded[0];
    }
}

// Sum the per-workgroup (visible, occluded) counts into `stats[0..2]`,
// leaving `stats[2]` (selected occluders) untouched.
@compute @workgroup_size(64)
fn cs_sum_stats(@builtin(local_invocation_index) lane: u32) {
    let groups = (params.counts.x + WORKGROUP - 1u) / WORKGROUP;
    var vis = 0u;
    var occ = 0u;
    for (var g = lane; g < groups; g += WORKGROUP) {
        let base = 4u + g * 2u;
        vis += stats[base];
        occ += stats[base + 1u];
    }
    cull_visible[lane] = vis;
    cull_occluded[lane] = occ;
    workgroupBarrier();
    for (var stride = WORKGROUP >> 1u; stride > 0u; stride >>= 1u) {
        if lane < stride {
            cull_visible[lane] += cull_visible[lane + stride];
            cull_occluded[lane] += cull_occluded[lane + stride];
        }
        workgroupBarrier();
    }
    if lane == 0u {
        stats[0] = cull_visible[0];
        stats[1] = cull_occluded[0];
    }
}

// One workgroup per multi-instance batch writes its visible candidates, in
// the list's order, to its run via a 64-lane prefix scan so large single-batch
// volume lists do not serialize on one thread. Single-instance batches are
// written directly by `cs_cull` / `cs_cull_occluded` and omitted here.
var<workgroup> compact_prefix: array<u32, 64>;
var<workgroup> compact_running: u32;
var<workgroup> compact_range: vec4<u32>;

@compute @workgroup_size(64)
fn cs_compact(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let compact_index = group.x + group.y * 65535u;
    if compact_index >= params.counts.w {
        return;
    }
    if lane == 0u {
        let batch = compact_batches[compact_index];
        let batches = params.counts.y;
        let base = draws[0].first_instance;
        let first = draws[batch].first_instance;
        var end = params.counts.x;
        if batch + 1u < batches {
            end = draws[batch + 1u].first_instance - base;
        }
        compact_range = vec4<u32>(first, first - base, end, batch);
        compact_running = 0u;
    }
    let range = workgroupUniformLoad(&compact_range);
    let first = range.x;
    let start = range.y;
    let end = range.z;
    let batch = range.w;
    for (var chunk = start; chunk < end; chunk += WORKGROUP) {
        let candidate = chunk + lane;
        var keep = 0u;
        var part = 0u;
        if candidate < end {
            part = candidates[candidate];
            keep = u32((shown[part] & SEEN) != 0u);
        }
        compact_prefix[lane] = keep;
        workgroupBarrier();
        for (var offset = 1u; offset < WORKGROUP; offset <<= 1u) {
            var add = 0u;
            if lane >= offset {
                add = compact_prefix[lane - offset];
            }
            workgroupBarrier();
            compact_prefix[lane] += add;
            workgroupBarrier();
        }
        let base_out = compact_running;
        if keep != 0u {
            visible[first + base_out + compact_prefix[lane] - 1u] = part;
        }
        workgroupBarrier();
        if lane == WORKGROUP - 1u {
            compact_running = base_out + compact_prefix[WORKGROUP - 1u];
        }
        workgroupBarrier();
    }
    if lane == 0u {
        draws[batch].instance_count = compact_running;
    }
}

#endif
