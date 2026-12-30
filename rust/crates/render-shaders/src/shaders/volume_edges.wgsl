// What the samples of a multisampled view see of its voxel volumes where they
// do not all see the same (render-wgpu `volume_edges.rs`), from the faces the
// view kept of its pixels (`volume_world.wgsl` `fs_faces`).
//
// `cs_gather` lists the blocks of two by two pixels with an edge: a pixel
// whose neighbours do not see the surface it does. `cs_rays` follows a ray
// through each sample of those pixels, and says which samples of each see the
// surface that the pixel's own ray does. Those the volume's box lights, as it
// does a pixel that has no edge (`rusty::volume_view` `samples_kept`). Each
// other surface that a block's samples see goes in a list, which is drawn over
// the block after that, for them alone (`rusty::volume_view` `edge_vertex`).

#import rusty::view::{frame, parts}
#import rusty::depth::{DEPTH_FAR, DEPTH_NEAR}
#import rusty::eye::projection_eye
#import rusty::volume::{NEVER, CELLS_BEFORE, volume_grid, volume_row, box_depth, screen_across, screen_point, point_across, rays_across, sample_place, volume_direction, volume_normal, kept_face, kept_part, kept_time, is_kept_of, is_one_surface, NO_AXIS, NO_PART, Across, VolumeGrid}
#import rusty::volume_material::face_drawer
#ifdef SEEN_THROUGH
#import rusty::volume::kept_hit
#import rusty::volume_material::{is_leaf, material_row, MATERIAL_FOLIAGE}
#endif
#import rusty::volume_view::{VolumeFragment, cells_to_clip, screen_place, samples_shift, kept_at, first_face, follow_ray, depth_of}

// The blocks that have an edge, by their place among the target's: how many
// there are, and before it the workgroups of `cs_rays` that go through them.
struct Gathered {
    across: u32,
    down: atomic<u32>,
    deep: u32,
    count: atomic<u32>,
    blocks: array<u32>,
};

struct Blocks {
    across: u32,
    down: u32,
    deep: u32,
    count: u32,
    blocks: array<u32>,
};

// A draw's arguments: a vertex for each corner of a block, an instance for each
// surface.
struct EdgeDraw {
    vertices: u32,
    surfaces: atomic<u32>,
    first_vertex: u32,
    first_surface: u32,
};

struct EdgeDrawRead {
    vertices: u32,
    surfaces: u32,
    first_vertex: u32,
    first_surface: u32,
};

// Indirect dispatch for `cs_scatter`, whether per-draw compaction is active,
// how many unsorted surfaces were claimed, and each draw's indirect arguments.
struct Drawn {
    scatter_x: u32,
    scatter_y: u32,
    scatter_z: u32,
    compact: u32,
    count: atomic<u32>,
    draws: array<EdgeDraw>,
};

struct DrawnRead {
    scatter_x: u32,
    scatter_y: u32,
    scatter_z: u32,
    compact: u32,
    count: u32,
    draws: array<EdgeDrawRead>,
};

struct EdgeSurface {
    // Where the block is, 16 bits each way.
    block: u32,
    // Which of the block's samples see it (`samples_shift`), then which draw's
    // it is (`face_drawer`), 16 bits each.
    covers: u32,
    // As one of them does (`kept_face`).
    face: vec2<u32>,
};

@group(3) @binding(0) var<storage, read_write> gathered: Gathered;
// Of each block, which of its samples see what their pixel's own ray does.
@group(3) @binding(1) var own_samples: texture_storage_2d<rgba32uint, write>;
@group(3) @binding(2) var<storage, read> edges: Blocks;
@group(3) @binding(3) var<storage, read_write> drawn: Drawn;
// Unsorted edge surfaces written by `cs_rays`; read directly when `!compact`,
// or scattered by `cs_scatter` into per-draw compacted runs in `surfaces`.
@group(3) @binding(4) var<storage, read_write> unsorted: array<EdgeSurface>;
// Open-addressed power-of-two table mapping `(tag, draw_index)` where `tag` is
// a volume kind number or `MATERIAL_TAG | material` and empty slots hold
// `NO_DRAW` in `.y`.
@group(3) @binding(5) var<storage, read> draw_map: array<vec2<u32>>;
// Per-unsorted-surface `(draw_index, slot_in_draw)`, or `(NO_DRAW, 0)` when
// skipped on overflow.
@group(3) @binding(6) var<storage, read_write> surface_order: array<vec2<u32>>;
// Compacted edge surfaces ordered by draw: draw `d` owns
// `[drawn.draws[d].first_surface .. + drawn.draws[d].surfaces)`.
@group(3) @binding(7) var<storage, read_write> surfaces: array<EdgeSurface>;
// Read-only view of `drawn` for `cs_scatter`, which also consumes `drawn` as
// its indirect dispatch buffer (WebGPU forbids STORAGE_READ_WRITE + INDIRECT
// on the same buffer within a dispatch).
@group(3) @binding(8) var<storage, read> drawn_read: DrawnRead;

const MATERIAL_TAG: u32 = 0x80000000u;
const NO_DRAW: u32 = 0xffffffffu;
const SCATTER_ACROSS: u32 = 64u;

// A block has four samples of each of four pixels, though a view of two uses
// two of them.
const BLOCK_SAMPLES: u32 = 16u;
const ALL_SAMPLES: u32 = 0xffffu;
// How many blocks a workgroup follows rays for, side by side so that near rays
// run together, and how many workgroups go across a dispatch.
const BLOCKS: u32 = 4u;
const ACROSS: u32 = 64u;

// The face kept at a pixel, or beyond the view's border the one at it.
fn kept_within(pixel: vec2<i32>) -> vec3<u32> {
    let first = vec2<i32>(frame.viewport.xy);
    return kept_at(clamp(pixel, first, first + vec2<i32>(frame.viewport.zw) - 1));
}

// How a pixel's rays go through the volume of `part`.
struct Looking {
    in: VolumeFragment,
    grid: VolumeGrid,
    box: Across,
};

fn looking(part: u32, pixel: vec2<i32>) -> Looking {
    let to_clip = cells_to_clip(part);
    let rows = transpose(to_clip);
    let middle = vec2<f32>(pixel) + 0.5;
    var out: Looking;
    out.in.clip = vec4<f32>(middle, 0.0, 1.0);
    out.in.part = part;
    out.in.eye = projection_eye(to_clip);
    out.in.clip_z = rows[2];
    out.in.clip_w = rows[3];
    out.grid = volume_grid(parts[part].palette);
    out.box = screen_across(rows, screen_place(middle), vec2<f32>(2.0, -2.0) / frame.viewport.zw,
        box_depth(out.grid, rows, out.in.eye));
    return out;
}

// Whether the face a pixel sees is of a leaf, which may stop some of its
// samples alone.
fn sees_leaf(pixel: vec2<i32>, face: vec3<u32>) -> bool {
#ifdef SEEN_THROUGH
#ifdef CELLS_LEAVES
    let part = kept_part(face.xy);
    if part != NO_PART {
        let grid = volume_grid(parts[part].palette);
        if !grid.see_through {
            return false;
        }
        let axis = face.y >> 30u;
        let pair = volume_row(grid.palette + face.z)[axis];
        let pos = pair & 0xffffu;
        let neg = pair >> 16u;
        if pos == neg {
            return (volume_row(material_row(pos)).w & MATERIAL_FOLIAGE) != 0u;
        }
        let to_clip = cells_to_clip(part);
        let rows = transpose(to_clip);
        let eye = projection_eye(to_clip);
        let there = screen_point(rows, screen_place(vec2<f32>(pixel) + 0.5), DEPTH_NEAR);
        let point = there.xyz / there.w;
        return is_leaf(grid, kept_hit(face, point, volume_direction(point, eye)));
    }
#endif
#endif
    return false;
}

@compute @workgroup_size(8, 8)
fn cs_gather(@builtin(global_invocation_id) id: vec3<u32>) {
    let block = vec2<u32>(frame.viewport.xy) / 2u + id.xy;
    // The last workgroups go past the view's border.
    let last = (vec2<u32>(frame.viewport.xy + frame.viewport.zw) - 1u) / 2u;
    if any(block > last) {
        return;
    }
    let at = vec2<i32>(block * 2u);
    // Its pixels', then those above, left, right and below them.
    let a = kept_within(at);
    let b = kept_within(at + vec2<i32>(1, 0));
    let c = kept_within(at + vec2<i32>(0, 1));
    let d = kept_within(at + vec2<i32>(1, 1));
    let above_a = kept_within(at + vec2<i32>(0, -1));
    let above_b = kept_within(at + vec2<i32>(1, -1));
    let left_a = kept_within(at + vec2<i32>(-1, 0));
    let left_c = kept_within(at + vec2<i32>(-1, 1));
    let right_b = kept_within(at + vec2<i32>(2, 0));
    let right_d = kept_within(at + vec2<i32>(2, 1));
    let below_c = kept_within(at + vec2<i32>(0, 2));
    let below_d = kept_within(at + vec2<i32>(1, 2));
    let is_whole = is_one_surface(a, b) && is_one_surface(a, c) && is_one_surface(b, d)
        && is_one_surface(a, above_a) && is_one_surface(b, above_b) && is_one_surface(a, left_a)
        && is_one_surface(c, left_c) && is_one_surface(b, right_b) && is_one_surface(d, right_d)
        && is_one_surface(c, below_c) && is_one_surface(d, below_d);
    let is_seen = any(vec4<u32>(kept_part(a.xy), kept_part(b.xy), kept_part(c.xy), kept_part(d.xy)) != vec4<u32>(NO_PART))
        || any(vec4<u32>(kept_part(above_a.xy), kept_part(above_b.xy), kept_part(left_a.xy), kept_part(left_c.xy)) != vec4<u32>(NO_PART))
        || any(vec4<u32>(kept_part(right_b.xy), kept_part(right_d.xy), kept_part(below_c.xy), kept_part(below_d.xy)) != vec4<u32>(NO_PART));
    if !is_seen || (is_whole && !sees_leaf(at, a)) {
        textureStore(own_samples, block, vec4<u32>(ALL_SAMPLES));
        return;
    }
    let index = atomicAdd(&gathered.count, 1u);
    gathered.blocks[index] = block.x | (block.y << 16u);
    atomicMax(&gathered.down, index / (BLOCKS * ACROSS) + 1u);
}

// What the samples of the workgroup's blocks see.
var<workgroup> seen: array<array<vec3<u32>, BLOCK_SAMPLES>, BLOCKS>;
// Which of them see what their pixel's own ray does, and which are the first to
// see a surface that it does not.
var<workgroup> own: array<atomic<u32>, BLOCKS>;
var<workgroup> firsts: array<atomic<u32>, BLOCKS>;
// Where in the unsorted list the surfaces of the first go, and those of each
// after them.
var<workgroup> first_place: u32;
var<workgroup> raw_place: u32;
var<workgroup> places: array<u32, BLOCKS>;
// Where the list has no room for them: each pixel's samples then all see what
// its own ray does.
const NO_ROOM: u32 = 0xffffffffu;

// O(1) lookup of the draw index owning `tag` in `draw_map`.
fn draw_of_tag(tag: u32) -> u32 {
    let len = arrayLength(&draw_map);
    let mask = len - 1u;
    var slot = (tag * 0x9e3779b1u) & mask;
    for (var probe = 0u; probe < len; probe++) {
        let entry = draw_map[slot];
        if entry.y == NO_DRAW {
            return NO_DRAW;
        }
        if entry.x == tag {
            return entry.y;
        }
        slot = (slot + 1u) & mask;
    }
    return NO_DRAW;
}

// Which draw's the surface is that this sample sees.
var<private> drawer: u32;

// The face that sample `index` of a pixel sees, whose own ray met the first of
// `faces` and its neighbours' the others, right, left, below and above it.
fn sample_sees(pixel: vec2<i32>, index: u32, faces: array<vec3<u32>, 5>) -> vec3<u32> {
    var kept = faces;
    var toward = array<vec2<f32>, 5>(vec2<f32>(0.0), vec2<f32>(1.0, 0.0), vec2<f32>(-1.0, 0.0), vec2<f32>(0.0, 1.0), vec2<f32>(0.0, -1.0));
    let samples = frame.counts.z;
    var found = vec3<u32>(0u);
    var nearest = DEPTH_FAR;
    // The nearest that the ray meets of each volume seen there.
    for (var left = 31u; left != 0u;) {
        let part = kept_part(kept[countTrailingZeros(left)].xy);
        for (var at = 0u; at < 5u; at++) {
            left &= ~(u32(kept_part(kept[at].xy) == part) << at);
        }
        if part == NO_PART {
            continue;
        }
        let looks = looking(part, pixel);
        // What a sample sees is hardly in front of all that is seen beside it:
        // its ray starts there.
        var start = NEVER;
        for (var at = 0u; at < 5u; at++) {
            if is_kept_of(kept[at].xy, part) {
                let there = point_across(looks.box, toward[at]);
                start = min(start, kept_time(kept[at].xy, there, volume_direction(there, looks.in.eye)));
            }
        }
        let rays = rays_across(looks.box, sample_place(index, samples), looks.in.eye);
        start -= CELLS_BEFORE / length(volume_direction(rays.point, rays.eye));
        follow_ray(looks.in, index, samples);
        let hit = first_face(looks.in, looks.grid, rays, start);
        let depth = depth_of(looks.in, vec4<f32>(hit.point, 1.0));
        if hit.found && depth >= DEPTH_FAR && (found.x == 0u || depth > nearest) {
            found = kept_face(part, hit, false);
            nearest = depth;
            drawer = face_drawer(looks.grid, hit.entry, volume_normal(hit));
        }
    }
    return found;
}

@compute @workgroup_size(64)
fn cs_rays(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let slot = lane / BLOCK_SAMPLES;
    let index = (group.x + group.y * ACROSS) * BLOCKS + slot;
    let at = lane % BLOCK_SAMPLES;
    let is_edge = index < edges.count;
    var block = vec2<u32>(0u);
    var face = vec3<u32>(0u);
    if is_edge {
        block = vec2<u32>(edges.blocks[index] & 0xffffu, edges.blocks[index] >> 16u);
        let pixel = vec2<i32>(block * 2u + (vec2<u32>(at >> 2u, at >> 3u) & vec2<u32>(1u)));
        let faces = array<vec3<u32>, 5>(kept_within(pixel), kept_within(pixel + vec2<i32>(1, 0)),
            kept_within(pixel - vec2<i32>(1, 0)), kept_within(pixel + vec2<i32>(0, 1)), kept_within(pixel - vec2<i32>(0, 1)));
        let is_whole = is_one_surface(faces[0], faces[1]) && is_one_surface(faces[0], faces[2])
            && is_one_surface(faces[0], faces[3]) && is_one_surface(faces[0], faces[4]) && !sees_leaf(pixel, faces[0]);
        face = faces[0];
        if !is_whole && (at & 3u) < frame.counts.z {
            face = sample_sees(pixel, at & 3u, faces);
        }
        if is_one_surface(faces[0], face) {
            atomicOr(&own[slot], 1u << at);
        }
        seen[slot][at] = face;
    }
    workgroupBarrier();
    let owned = atomicLoad(&own[slot]);
    var covers = 0u;
    if is_edge && face.x != 0u && (owned & (1u << at)) == 0u {
        for (var other = 0u; other < BLOCK_SAMPLES; other++) {
            covers |= u32((owned & (1u << other)) == 0u && is_one_surface(face, seen[slot][other])) << other;
        }
    }
    let is_first = covers != 0u && countTrailingZeros(covers) == at;
    var draw_index = NO_DRAW;
    if is_first {
        let tag = select(
            u32(parts[kept_part(face.xy)].instance.y),
            (drawer - 2u) | MATERIAL_TAG,
            drawer >= 2u,
        );
        draw_index = draw_of_tag(tag);
        if draw_index != NO_DRAW {
            atomicOr(&firsts[slot], 1u << at);
        }
    }
    workgroupBarrier();
    if lane == 0u {
        var count = 0u;
        for (var of_group = 0u; of_group < BLOCKS; of_group++) {
            places[of_group] = count;
            count += countOneBits(atomicLoad(&firsts[of_group]));
        }
        if count != 0u {
            let start = atomicAdd(&drawn.count, count);
            raw_place = start;
            first_place = select(start, NO_ROOM, start + count > arrayLength(&unsorted));
        } else {
            raw_place = 0u;
            first_place = 0u;
        }
    }
    let start = workgroupUniformLoad(&first_place);
    let raw_start = workgroupUniformLoad(&raw_place);
    if is_edge && at == 0u {
        textureStore(own_samples, block, vec4<u32>(select(owned, ALL_SAMPLES, start == NO_ROOM)));
    }
    if is_first && draw_index != NO_DRAW {
        let local = places[slot] + countOneBits(atomicLoad(&firsts[slot]) & ((1u << at) - 1u));
        if start != NO_ROOM {
            let slot_in_draw = atomicAdd(&drawn.draws[draw_index].surfaces, 1u);
            unsorted[start + local] = EdgeSurface(block.x | (block.y << 16u), covers | (drawer << 16u), face.xy);
            surface_order[start + local] = vec2<u32>(draw_index, slot_in_draw);
        } else if raw_start + local < arrayLength(&surface_order) {
            unsorted[raw_start + local] = EdgeSurface(0u, 0u, vec2<u32>(0u, NO_AXIS << 30u));
            surface_order[raw_start + local] = vec2<u32>(NO_DRAW, 0u);
        }
    }
}

// Compute exclusive per-draw `first_surface` offsets and indirect dispatch
// dimensions for `cs_scatter`.
@compute @workgroup_size(1)
fn cs_offsets() {
    let total = min(atomicLoad(&drawn.count), arrayLength(&surfaces));
    let draws = arrayLength(&drawn.draws);
    if drawn.compact == 0u {
        for (var draw = 0u; draw < draws; draw++) {
            let count = atomicLoad(&drawn.draws[draw].surfaces);
            drawn.draws[draw].first_surface = 0u;
            atomicStore(&drawn.draws[draw].surfaces, select(0u, total, count != 0u));
        }
        drawn.scatter_x = 0u;
        drawn.scatter_y = 1u;
        drawn.scatter_z = 1u;
        return;
    }
    var offset = 0u;
    for (var draw = 0u; draw < draws; draw++) {
        let count = atomicLoad(&drawn.draws[draw].surfaces);
        drawn.draws[draw].first_surface = offset;
        offset += count;
    }
    let groups = (total + 63u) / 64u;
    if groups == 0u {
        drawn.scatter_x = 0u;
        drawn.scatter_y = 1u;
        drawn.scatter_z = 1u;
    } else if groups <= SCATTER_ACROSS {
        drawn.scatter_x = groups;
        drawn.scatter_y = 1u;
        drawn.scatter_z = 1u;
    } else {
        drawn.scatter_x = SCATTER_ACROSS;
        drawn.scatter_y = (groups + SCATTER_ACROSS - 1u) / SCATTER_ACROSS;
        drawn.scatter_z = 1u;
    }
}

// Scatter unsorted edge surfaces into each draw's compact contiguous range in
// `surfaces`.
@compute @workgroup_size(64)
fn cs_scatter(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let total = min(drawn_read.count, arrayLength(&surfaces));
    let index = (group.x + group.y * SCATTER_ACROSS) * 64u + lane;
    if index >= total {
        return;
    }
    let ord = surface_order[index];
    if ord.x == NO_DRAW {
        return;
    }
    surfaces[drawn_read.draws[ord.x].first_surface + ord.y] = unsorted[index];
}
