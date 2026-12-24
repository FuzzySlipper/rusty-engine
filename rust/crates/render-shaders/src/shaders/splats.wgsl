// Gaussian splats (render-wgpu `splats.rs`): each view's splat instances in
// runs, a run being the instances that follow each other in the blended
// order. A run's Gaussians are projected to screen ellipses (`cs_project`),
// sorted back to front by a radix sort over their view depth (`cs_sort_*`,
// `cs_scan_*`), drawn into the run's layer in display space (`vs_splat`,
// `fs_splat`) and the layer composited into the HDR target at the run's place
// among the blended draws (`vs_composite`, `fs_composite*`).
//
// The kernel is the one the splats were trained with (PlayCanvas 2.23's
// gsplat): the 3D covariance projected through the view's Jacobian, 0.3 px²
// added to its diagonal, a quad reaching 2·sqrt(2λ) along each eigen-axis
// and the normalised falloff (exp(−4A) − exp(−4)) / (1 − exp(−4)) over
// A = |uv|² inside it, alpha under 1/255 dropped. The quad drawn is cut,
// its uv with it, to where its opacity times the falloff can still reach
// 1/255 (`alpha_reach`): the fragments past that were all dropped.
//
// Splat colours are display-referred (sRGB-encoded) and were trained by
// blending those values, so a layer blends them as they are and only the
// composite decodes the result to linear light.
//
// Beside its colour a layer keeps the depth and motion of what it drew,
// blended as the colour is: each Gaussian's depth and centre's motion
// weighted by its share of the pixel. Where the layer covers at least half
// a pixel the composite writes that depth and motion (divided by the
// coverage) into the view's depth and motion, so the analytic fog
// takes a figure at its own distance, as the composite's own volumetric fog
// does by the layer's depth, later blended draws and soft particles meet it,
// and a temporal stage follows it; elsewhere under the layer it marks the
// reactive mask.

#import rusty::depth::depth_at_share
#import rusty::srgb::{srgb_to_linear, linear_to_srgb}
#import rusty::submerged::{submerged_surface, submerged_light_at}
#import rusty::fog_reach::fogged_premultiplied
#ifdef FOG_APART
#import rusty::distance_fog::{apart, hidden_at}
#endif
#import rusty::splat_layer::{layer, surface_layer, grid, block_sums, snapped, layer_opacity, layer_ndc}
#import rusty::splat_common::{project, project_keys, project_values, draw_args, palettes, skin_of, surface_of, CULLED, ALPHA_MIN, rotation_matrix, half_float, blended_rows, blended_turn, moved, cull, octahedral, group_tint, color_set, keep, hidden}

// One Gaussian of a splat resource, two words of four:
// [0] centre xyz (f32 bits), colour (r, g, b, opacity as unorm8, r lowest);
// [1] rotation xy and zw (snorm16 pairs, xyzw), σ xy and σ z (f16 pairs), in
//     metres along the Gaussian's own axes.
struct Gaussian {
    centre_color: vec4<u32>,
    rotation_scale: vec4<u32>,
};

// One projected Gaussian of a run: where its quad stands and what it draws.
// `centre`: in NDC (x, y, depth); `color`: packed as the resource's;
// `axes`: the quad's two half axes in NDC (x, y, then x, y), at A = 1, which
// the colour pass cuts by `alpha_reach` and a caster by its own cut; `motion`: xy
// its centre's motion in target pixels (`rusty::motion`), zw in a lit run
// its normal's view-space xy.
struct Projected {
    centre: vec3<f32>,
    color: u32,
    axes: vec4<f32>,
    motion: vec4<f32>,
    // A lit run's occlusion, roughness and metalness, a byte each (#11211
    // experiment): occlusion 1, roughness 1, metalness 0 unless the
    // instance reads them from its albedo's alpha byte.
    material: u32,
};

struct Sort {
    // x: the run's splats; y: its blocks of `TILE` (the compaction's);
    // z: a sort pass's digit shift; w: 1 for a run of cards, whose kept
    // splats the compaction tallies apart.
    sizes: vec4<u32>,
};

// What the run's compaction leaves for its sort: the splats that survived
// and their blocks of `TILE`.
struct Sizes {
    count: u32,
    blocks: u32,
};

// The sort's indirect dispatches: by blocks, and by groups of `TILE` digit
// counts.
struct Dispatches {
    by_blocks: vec4<u32>,
    by_groups: vec4<u32>,
};

const WORKGROUP: u32 = 256u;
const ITEMS: u32 = 4u;
const TILE: u32 = 1024u;
const DIGITS: u32 = 256u;
const DIGIT_BITS: u32 = 8u;
const INVALID: u32 = 0xffffffffu;
// Blocks' counts each invocation scans: 256 · 16 = 4096 blocks of `TILE`,
// a run's most.
const COMPACT_ITEMS: u32 = 16u;

const EXP4: f32 = 0.018315639;
// Added to the cut's A, so a fragment the falloff's rounding keeps is never
// cut: alpha at A + this is still 1.5% under the cut's.
const REACH_MARGIN: f32 = 1.0 / 256.0;

// How far along its quad's half axes, as |uv|, a Gaussian of `opacity`
// draws: opacity · (e^−4A − e^−4) / (1 − e^−4) ≥ `ALPHA_MIN` within
// |uv|² ≤ A, at most the whole quad.
fn alpha_reach(opacity: f32) -> f32 {
    let falloff = ALPHA_MIN / max(opacity, ALPHA_MIN) * (1.0 - EXP4) + EXP4;
    return sqrt(min(-log(falloff) * 0.25 + REACH_MARGIN, 1.0));
}

@group(0) @binding(1) var<storage, read_write> projected: array<Projected>;
@group(1) @binding(0) var<storage, read> gaussians: array<Gaussian>;

@group(0) @binding(10) var<uniform> sort: Sort;
@group(0) @binding(11) var<storage, read> keys_in: array<u32>;
@group(0) @binding(12) var<storage, read> values_in: array<u32>;
@group(0) @binding(13) var<storage, read_write> keys_out: array<u32>;
@group(0) @binding(14) var<storage, read_write> values_out: array<u32>;
@group(0) @binding(15) var<storage, read_write> counts: array<u32>;
@group(0) @binding(16) var<storage, read_write> sums: array<u32>;
@group(0) @binding(17) var<storage, read> sizes: Sizes;

// The compaction's own: the sizes it writes, and beside them the splats
// every run of the frame kept, for the readout; the run's draw (`DrawArgs`)
// as words, whose count it writes; and the sort's dispatches.
struct Compacted {
    count: u32,
    blocks: u32,
    // The frame's kept Gaussians, then its kept cards.
    tally: array<atomic<u32>, 2>,
};

@group(0) @binding(22) var<storage, read_write> compacted: Compacted;
@group(0) @binding(18) var<storage, read_write> draw_words: array<u32, 4>;
@group(0) @binding(23) var<storage, read_write> dispatches: Dispatches;

@group(0) @binding(20) var<storage, read> drawn: array<Projected>;
@group(0) @binding(21) var<storage, read> order: array<u32>;


@compute @workgroup_size(256)
fn cs_project(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = id.x;
    if index >= project.range.y {
        return;
    }
    let slot = project.range.x + index;
    if index == 0u && project.range.z == 1u {
        draw_args.vertex_count = 4u;
    }
    let gaussian = gaussians[index];
    var centre = bitcast<vec3<f32>>(gaussian.centre_color.xyz);
    // Its display colour and opacity, then its albedo and material: its own,
    // or those of the colour set the instance draws.
    var paint = vec2<u32>(gaussian.centre_color.w, 0u);
    if project.color_set.x != 0u {
        paint = color_set(index);
    } else if project.range.w >= 1u {
        let surface = surface_of(index);
        paint.y = (surface.y & 0xffffffu) | (surface.x & 0xff000000u);
    }
    var color = unpack4x8unorm(paint.x);
    // Distance fade over a synchronized base mesh: linear alpha scaling with
    // smoothstep fade keeps the transition perceptually smooth all the way to
    // fade_far (no step right before CPU skip), shrinks `alpha_reach` quads
    // aggressively across the blend band, and culls faint Gaussians early.
    let fade = project.tint.w;
    if fade < 0.9999 {
        color.a = color.a * max(fade, 0.0);
    }
    if color.a < ALPHA_MIN {
        cull(slot);
        return;
    }
    // Skinned: the linear blend of its joints' matrices moves its centre,
    // and the rotation nearest the blend turns it (`blended_turn`), so it
    // keeps its shape where its joints bend apart and a joint's scale never
    // inflates it.
    var turn = mat3x3<f32>(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 0.0, 1.0));
    // Where it stood in the previous frame, in the previous instance space.
    var previous_centre = centre;
    if project.skin.y == 1u {
        let skin = skin_of(index);
        let rows = blended_rows(project.skin.x, skin);
        if rows[3].w > 0.0 {
            let rest = centre;
            centre = moved(rows, rest);
            previous_centre = centre;
            if project.skin.w == 1u && project.skin.z != project.skin.x {
                previous_centre = moved(blended_rows(project.skin.z, skin), rest);
            }
            turn = blended_turn(project.skin.x, skin, rows);
        }
    }
    // A lit run draws the albedo where the set has one, at the colour's
    // opacity.
    var material = pack4x8unorm(vec4<f32>(1.0, 1.0, 0.0, 0.0));
    if project.range.w >= 1u {
        color = vec4<f32>(unpack4x8unorm(paint.y).rgb, color.a);
    }
    if project.range.w == 2u {
        // The albedo's alpha byte: occlusion in the high nibble, roughness
        // in bits 3..1 (0.15 .. 1), metal in bit 0.
        let byte = paint.y >> 24u;
        material = pack4x8unorm(vec4<f32>(
            f32(byte >> 4u) / 15.0,
            0.15 + 0.85 * f32((byte >> 1u) & 7u) / 7.0,
            f32(byte & 1u),
            0.0,
        ));
    }
    // A tinted group's Gaussians move toward its target, in display space as
    // the colour is baked, at its weight.
    let tint = group_tint(index);
    if tint.w > 0.0 {
        color = vec4<f32>(mix(color.rgb, tint.rgb, tint.w), color.a);
    }
    // The multiplier scales the colour in linear light; the layer keeps it
    // in display space.
    if any(project.tint.rgb != vec3<f32>(1.0)) {
        color = vec4<f32>(linear_to_srgb(srgb_to_linear(color.rgb) * project.tint.rgb), color.a);
    }
    let clip = project.clip_from_model * vec4<f32>(centre, 1.0);
    let view = (project.model_view * vec4<f32>(centre, 1.0)).xyz;
    let ortho = project.depth.z > 0.5;
    let depth = -view.z;
    if clip.w <= 1e-6 || (!ortho && depth <= 1e-6) {
        cull(slot);
        return;
    }

    // The Gaussian's covariance in view space: W·R·S·(W·R·S)ᵀ, W the
    // instance's linear part in view space (its scale scales σ too).
    let rotation = vec4<f32>(
        unpack2x16snorm(gaussian.rotation_scale.x),
        unpack2x16snorm(gaussian.rotation_scale.y),
    );
    let q = rotation / max(length(rotation), 1e-8);
    let sigma_xy = vec2<f32>(
        half_float(gaussian.rotation_scale.z & 0xffffu),
        half_float(gaussian.rotation_scale.z >> 16u),
    );
    let sigma_z = half_float(gaussian.rotation_scale.w & 0xffffu);
    let r = turn * rotation_matrix(q);
    let to_view = mat3x3<f32>(
        project.model_view[0].xyz,
        project.model_view[1].xyz,
        project.model_view[2].xyz,
    );
    let m = to_view * mat3x3<f32>(r[0] * sigma_xy.x, r[1] * sigma_xy.y, r[2] * sigma_z);
    let covariance = m * transpose(m);

    // The projection's Jacobian at the centre, in render pixels, y up.
    let focal = project.lens.xy;
    var j0: vec3<f32>;
    var j1: vec3<f32>;
    if ortho {
        j0 = vec3<f32>(focal.x, 0.0, 0.0);
        j1 = vec3<f32>(0.0, focal.y, 0.0);
    } else {
        j0 = vec3<f32>(focal.x / depth, 0.0, focal.x * view.x / (depth * depth));
        j1 = vec3<f32>(0.0, focal.y / depth, focal.y * view.y / (depth * depth));
    }
    let c0 = covariance * j0;
    let c1 = covariance * j1;
    let diagonal1 = dot(j0, c0) + 0.3;
    let off_diagonal = dot(j0, c1);
    let diagonal2 = dot(j1, c1) + 0.3;
    let mid = 0.5 * (diagonal1 + diagonal2);
    let half_difference = 0.5 * (diagonal1 - diagonal2);
    let radius = length(vec2<f32>(half_difference, off_diagonal));
    let lambda1 = mid + radius;
    let lambda2 = max(mid - radius, 0.1);
    let size = project.lens.zw;
    let longest = min(1024.0, min(size.x, size.y));
    let l1 = 2.0 * min(sqrt(2.0 * lambda1), longest);
    let l2 = 2.0 * min(sqrt(2.0 * lambda2), longest);

    var ndc = clip.xyz / clip.w;
    // Pull depth test & Hi-Z occlusion forward toward the camera by
    // `surface_bias` metres so surface detail splats sit cleanly over a
    // full-surface base mesh while back-face splats stay occluded.
    let surface_bias = bitcast<f32>(project.groups.w);
    if surface_bias > 0.0 && !ortho {
        let d_biased = max(depth - surface_bias, 1e-4);
        ndc.z = depth_at_share(ndc.z, d_biased / depth);
    }
    let cut = alpha_reach(color.a);
    let reach = vec2<f32>(max(l1, l2) * cut) * 2.0 / size;
    if any(abs(ndc.xy) - reach > vec2<f32>(1.0)) || ndc.z < 0.0 || ndc.z > 1.0 {
        cull(slot);
        return;
    }
    // Its long axis, from the sum that does not cancel: where the ellipse lies
    // along the view's axes, the difference is only the rounding of a zero.
    let lengthwise = radius + abs(half_difference);
    var direction = select(
        vec2<f32>(off_diagonal, lengthwise),
        vec2<f32>(lengthwise, off_diagonal),
        half_difference >= 0.0,
    );
    let span = length(direction);
    direction = select(vec2<f32>(1.0, 0.0), direction / span, span > 1e-12);
    let to_ndc = 2.0 / size;
    let axis1 = l1 * direction * to_ndc;
    let axis2 = l2 * vec2<f32>(direction.y, -direction.x) * to_ndc;
    // Its quad's box in target pixels, all of it at its centre's depth.
    let centre_pixel = project.pixels.xy + ndc.xy * project.pixels.zw;
    let half_box = (abs(axis1) + abs(axis2)) * cut * abs(project.pixels.zw);
    if hidden(centre_pixel - half_box, centre_pixel + half_box, ndc.z) {
        cull(slot);
        return;
    }
    // The centre's motion: from where it stood to where the pass draws it.
    var motion = vec2<f32>(0.0);
    if project.skin.w == 1u {
        let previous = project.previous_pixels * vec4<f32>(previous_centre, 1.0);
        if previous.w > 1e-6 {
            motion = project.pixels.xy + ndc.xy * project.pixels.zw - previous.xy / previous.w;
        }
    }
    // A lit run's normal, turned as the Gaussian is, in view space.
    var normal = vec2<f32>(0.0);
    if project.depth.w > 0.5 {
        normal = normalize(to_view * (turn * octahedral(surface_of(index).x))).xy;
    }
    projected[slot] = Projected(ndc, pack4x8unorm(color), vec4<f32>(axis1, axis2), vec4<f32>(motion, normal), material);

    keep(slot, depth);
}

// --- Radix sort --------------------------------------------------------------
//
// Least significant digit first, `DIGIT_BITS` a pass, stable: each block of
// `TILE` keys counts its digits (`cs_sort_count`), the counts, digit-major
// over the blocks, are scanned into each block's first slot per digit
// (`cs_scan_*`), and each block sorts its keys by the digit with one-bit
// splits in workgroup memory and scatters them (`cs_sort_scatter`).

var<workgroup> digit_counts: array<atomic<u32>, 256>;
var<workgroup> scan_scratch: array<u32, 256>;
var<workgroup> tile_keys: array<u32, 1024>;
var<workgroup> tile_values: array<u32, 1024>;
var<workgroup> digit_starts: array<u32, 256>;

fn digit_of(key: u32) -> u32 {
    return (key >> sort.sizes.z) & (DIGITS - 1u);
}

// The workgroup's exclusive prefix sum of `value` by invocation; the total
// is in `scan_scratch[WORKGROUP - 1]` until the next scan.
fn exclusive_scan(local: u32, value: u32) -> u32 {
    scan_scratch[local] = value;
    workgroupBarrier();
    for (var offset = 1u; offset < WORKGROUP; offset = offset * 2u) {
        var before = 0u;
        if local >= offset {
            before = scan_scratch[local - offset];
        }
        workgroupBarrier();
        scan_scratch[local] = scan_scratch[local] + before;
        workgroupBarrier();
    }
    return scan_scratch[local] - value;
}

@compute @workgroup_size(256)
fn cs_sort_count(
    @builtin(local_invocation_index) local: u32,
    @builtin(workgroup_id) block: vec3<u32>,
) {
    atomicStore(&digit_counts[local], 0u);
    workgroupBarrier();
    let first = block.x * TILE + local * ITEMS;
    for (var item = 0u; item < ITEMS; item = item + 1u) {
        let index = first + item;
        if index < sizes.count {
            atomicAdd(&digit_counts[digit_of(keys_in[index])], 1u);
        }
    }
    workgroupBarrier();
    counts[local * sizes.blocks + block.x] = atomicLoad(&digit_counts[local]);
}

// `counts` scanned within each group of `TILE`, each group's total to `sums`.
@compute @workgroup_size(256)
fn cs_scan_local(
    @builtin(local_invocation_index) local: u32,
    @builtin(workgroup_id) group: vec3<u32>,
) {
    let entries = DIGITS * sizes.blocks;
    let first = group.x * TILE + local * ITEMS;
    var values: array<u32, 4>;
    var total = 0u;
    for (var item = 0u; item < ITEMS; item = item + 1u) {
        let index = first + item;
        var value = 0u;
        if index < entries {
            value = counts[index];
        }
        values[item] = value;
        total = total + value;
    }
    var running = exclusive_scan(local, total);
    for (var item = 0u; item < ITEMS; item = item + 1u) {
        let index = first + item;
        if index < entries {
            counts[index] = running;
        }
        running = running + values[item];
    }
    if local == WORKGROUP - 1u {
        sums[group.x] = running;
    }
}

// The groups' totals scanned in one workgroup (at most `TILE` groups).
@compute @workgroup_size(256)
fn cs_scan_sums(@builtin(local_invocation_index) local: u32) {
    let groups = (DIGITS * sizes.blocks + TILE - 1u) / TILE;
    let first = local * ITEMS;
    var values: array<u32, 4>;
    var total = 0u;
    for (var item = 0u; item < ITEMS; item = item + 1u) {
        let index = first + item;
        var value = 0u;
        if index < groups {
            value = sums[index];
        }
        values[item] = value;
        total = total + value;
    }
    var running = exclusive_scan(local, total);
    for (var item = 0u; item < ITEMS; item = item + 1u) {
        let index = first + item;
        if index < groups {
            sums[index] = running;
        }
        running = running + values[item];
    }
}

@compute @workgroup_size(256)
fn cs_scan_add(
    @builtin(local_invocation_index) local: u32,
    @builtin(workgroup_id) group: vec3<u32>,
) {
    let entries = DIGITS * sizes.blocks;
    let first = group.x * TILE + local * ITEMS;
    let add = sums[group.x];
    for (var item = 0u; item < ITEMS; item = item + 1u) {
        let index = first + item;
        if index < entries {
            counts[index] = counts[index] + add;
        }
    }
}

@compute @workgroup_size(256)
fn cs_sort_scatter(
    @builtin(local_invocation_index) local: u32,
    @builtin(workgroup_id) block: vec3<u32>,
) {
    let first = block.x * TILE + local * ITEMS;
    var keys: array<u32, 4>;
    var values: array<u32, 4>;
    for (var item = 0u; item < ITEMS; item = item + 1u) {
        let index = first + item;
        if index < sizes.count {
            keys[item] = keys_in[index];
            values[item] = values_in[index];
        } else {
            // Past the run: sorts after every key of the tile, never written.
            keys[item] = INVALID;
            values[item] = INVALID;
        }
    }
    // Sort the tile by the digit, one bit at a time, stably.
    for (var bit = 0u; bit < DIGIT_BITS; bit = bit + 1u) {
        let shift = sort.sizes.z + bit;
        var zeros = 0u;
        for (var item = 0u; item < ITEMS; item = item + 1u) {
            zeros = zeros + 1u - ((keys[item] >> shift) & 1u);
        }
        var zeros_before = exclusive_scan(local, zeros);
        let total_zeros = scan_scratch[WORKGROUP - 1u];
        var ones_before = local * ITEMS - zeros_before;
        for (var item = 0u; item < ITEMS; item = item + 1u) {
            var position: u32;
            if ((keys[item] >> shift) & 1u) == 0u {
                position = zeros_before;
                zeros_before = zeros_before + 1u;
            } else {
                position = total_zeros + ones_before;
                ones_before = ones_before + 1u;
            }
            tile_keys[position] = keys[item];
            tile_values[position] = values[item];
        }
        workgroupBarrier();
        for (var item = 0u; item < ITEMS; item = item + 1u) {
            keys[item] = tile_keys[local * ITEMS + item];
            values[item] = tile_values[local * ITEMS + item];
        }
        workgroupBarrier();
    }
    // Where each digit's keys start in the sorted tile.
    atomicStore(&digit_counts[local], 0u);
    workgroupBarrier();
    for (var item = 0u; item < ITEMS; item = item + 1u) {
        if values[item] != INVALID {
            atomicAdd(&digit_counts[digit_of(keys[item])], 1u);
        }
    }
    workgroupBarrier();
    digit_starts[local] = exclusive_scan(local, atomicLoad(&digit_counts[local]));
    workgroupBarrier();
    for (var item = 0u; item < ITEMS; item = item + 1u) {
        if values[item] == INVALID {
            continue;
        }
        let digit = digit_of(keys[item]);
        let rank = local * ITEMS + item - digit_starts[digit];
        let destination = counts[digit * sizes.blocks + block.x] + rank;
        keys_out[destination] = keys[item];
        values_out[destination] = values[item];
    }
}

// --- Compaction --------------------------------------------------------------
//
// The projection writes each splat's key at its slot, `CULLED` where it is
// hidden. Before the sort, the visible keys are copied in slot order into
// the sort's input (`cs_compact_count` counts each block of `TILE`,
// `cs_compact_scan` gives each block its first place, `cs_compact_scatter`
// copies), so the sort orders only them, and equal keys stay in slot order
// frame after frame as they did uncompacted. Here `keys_in`/`values_in` are
// the projection's, `keys_out`/`values_out` the sort's input, `counts` each
// block's visible keys and then its first place, and `sort.sizes` the
// run's splats and blocks.

@compute @workgroup_size(256)
fn cs_compact_count(
    @builtin(local_invocation_index) local: u32,
    @builtin(workgroup_id) block: vec3<u32>,
) {
    var visible = 0u;
    let first = block.x * TILE + local * ITEMS;
    for (var item = 0u; item < ITEMS; item = item + 1u) {
        let index = first + item;
        if index < sort.sizes.x && keys_in[index] != CULLED {
            visible = visible + 1u;
        }
    }
    let before = exclusive_scan(local, visible);
    if local == WORKGROUP - 1u {
        counts[block.x] = before + visible;
    }
}

// The blocks' counts scanned into their first places in one workgroup (at
// most `TILE · TILE / DIGITS / TILE` = 4096 blocks), and the sort's sizes.
@compute @workgroup_size(256)
fn cs_compact_scan(@builtin(local_invocation_index) local: u32) {
    let blocks = sort.sizes.y;
    let first = local * COMPACT_ITEMS;
    var values: array<u32, 16>;
    var total = 0u;
    for (var item = 0u; item < COMPACT_ITEMS; item = item + 1u) {
        let index = first + item;
        var value = 0u;
        if index < blocks {
            value = counts[index];
        }
        values[item] = value;
        total = total + value;
    }
    var running = exclusive_scan(local, total);
    for (var item = 0u; item < COMPACT_ITEMS; item = item + 1u) {
        let index = first + item;
        if index < blocks {
            counts[index] = running;
        }
        running = running + values[item];
    }
    if local == WORKGROUP - 1u {
        let sorted_blocks = (running + TILE - 1u) / TILE;
        let groups = (DIGITS * sorted_blocks + TILE - 1u) / TILE;
        compacted.count = running;
        compacted.blocks = sorted_blocks;
        dispatches = Dispatches(vec4<u32>(sorted_blocks, 1u, 1u, 0u), vec4<u32>(groups, 1u, 1u, 0u));
        draw_words[1] = running;
        atomicAdd(&compacted.tally[sort.sizes.w], running);
    }
}

@compute @workgroup_size(256)
fn cs_compact_scatter(
    @builtin(local_invocation_index) local: u32,
    @builtin(workgroup_id) block: vec3<u32>,
) {
    let first = block.x * TILE + local * ITEMS;
    var visible = 0u;
    for (var item = 0u; item < ITEMS; item = item + 1u) {
        let index = first + item;
        if index < sort.sizes.x && keys_in[index] != CULLED {
            visible = visible + 1u;
        }
    }
    var place = counts[block.x] + exclusive_scan(local, visible);
    for (var item = 0u; item < ITEMS; item = item + 1u) {
        let index = first + item;
        if index < sort.sizes.x && keys_in[index] != CULLED {
            keys_out[place] = keys_in[index];
            values_out[place] = values_in[index];
            place = place + 1u;
        }
    }
}

// --- The layer ---------------------------------------------------------------

struct SplatVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
    @location(2) @interpolate(flat) motion: vec2<f32>,
    @location(3) @interpolate(flat) normal: vec2<f32>,
    @location(4) @interpolate(flat) material: vec4<f32>,
};

@vertex
fn vs_splat(
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) instance: u32,
) -> SplatVarying {
    let splat = drawn[order[instance]];
    let color = unpack4x8unorm(splat.color);
    let corner = (vec2<f32>(f32(vertex & 1u), f32((vertex >> 1u) & 1u)) * 2.0 - 1.0) * alpha_reach(color.a);
    var out: SplatVarying;
    out.position = vec4<f32>(
        splat.centre.xy + corner.x * splat.axes.xy + corner.y * splat.axes.zw,
        splat.centre.z,
        1.0,
    );
    out.uv = corner;
    out.color = color;
    out.motion = splat.motion.xy;
    out.normal = splat.motion.zw;
    out.material = unpack4x8unorm(splat.material);
    return out;
}

struct SplatOut {
    // Premultiplied, in display space.
    @location(0) color: vec4<f32>,
    // Its depth (the quad stands at its centre's) and its centre's
    // motion, premultiplied by its alpha as the colour is: a view that
    // draws no motion keeps only the depth.
    @location(1) surface: vec4<f32>,
};

// The Gaussian's alpha at the fragment; fragments past its reach or too
// faint to show are discarded.
fn splat_alpha(in: SplatVarying) -> f32 {
    let a = dot(in.uv, in.uv);
    if a > 1.0 {
        discard;
    }
    let alpha = (exp(-4.0 * a) - EXP4) / (1.0 - EXP4) * in.color.a;
    if alpha < ALPHA_MIN {
        discard;
    }
    return alpha;
}

@fragment
fn fs_splat(in: SplatVarying) -> SplatOut {
    let alpha = splat_alpha(in);
    return SplatOut(
        vec4<f32>(in.color.rgb * alpha, alpha),
        vec4<f32>(vec3<f32>(in.position.z, in.motion) * alpha, alpha),
    );
}

struct LitOut {
    @location(0) color: vec4<f32>,
    @location(1) surface: vec4<f32>,
    // The normal's view-space xy and the occlusion, premultiplied by
    // alpha, and the alpha its blend takes.
    @location(2) normal: vec4<f32>,
    // Roughness and metalness, premultiplied by alpha, and the alpha.
    @location(3) material: vec4<f32>,
};

fn lit_out(in: SplatVarying, motion: vec2<f32>) -> LitOut {
    let alpha = splat_alpha(in);
    return LitOut(
        vec4<f32>(in.color.rgb * alpha, alpha),
        vec4<f32>(vec3<f32>(in.position.z, motion) * alpha, alpha),
        vec4<f32>(vec3<f32>(in.normal, in.material.x) * alpha, alpha),
        vec4<f32>(in.material.y * alpha, in.material.z * alpha, 0.0, alpha),
    );
}

// A lit run without motion: its depth, normal and material.
@fragment
fn fs_splat_lit(in: SplatVarying) -> LitOut {
    return lit_out(in, vec2<f32>(0.0));
}

// A lit run under motion: its motion beside its depth as well.
@fragment
fn fs_splat_lit_motion(in: SplatVarying) -> LitOut {
    return lit_out(in, in.motion);
}

// A layer that keeps no surface: nothing after its run reads the view's
// depth or motion.
@fragment
fn fs_splat_colour(in: SplatVarying) -> @location(0) vec4<f32> {
    let alpha = splat_alpha(in);
    return vec4<f32>(in.color.rgb * alpha, alpha);
}

// --- The composite -----------------------------------------------------------

struct CompositeVarying {
    @builtin(position) position: vec4<f32>,
};

@vertex
fn vs_composite(@builtin(vertex_index) vertex: u32) -> CompositeVarying {
    let uv = vec2<f32>(f32((vertex << 1u) & 2u), f32(vertex & 2u));
    var out: CompositeVarying;
    out.position = vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
    return out;
}

// The layer's premultiplied display colour at the fragment, decoded to
// premultiplied linear light, at the run's opacity.
fn composited(position: vec4<f32>) -> vec4<f32> {
    let layered = textureLoad(layer, vec2<i32>(position.xy), 0);
    if layered.a <= 0.0 {
        discard;
    }
    let display = clamp(layered.rgb / layered.a, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(srgb_to_linear(display) * layered.a, layered.a) * layer_opacity();
}

// The same behind the volumetric fog in front of the figure.
fn fogged_composite(position: vec4<f32>) -> vec4<f32> {
    let color = composited(position);
    return fogged_premultiplied(color, vec3<f32>(position.xy, mean_depth(position)));
}

@fragment
fn fs_composite(in: CompositeVarying) -> @location(0) vec4<f32> {
    return fogged_composite(in.position);
}

struct ReactiveComposite {
    @location(0) color: vec4<f32>,
    @location(1) motion: vec4<f32>,
};

// `rusty::types::REACTIVE_OVERLAY`: the temporal stage keeps no history
// where the layer blends over what lies under it; `fs_composite_depth_motion`
// then writes the figure's own motion where it covers at least half.
const REACTIVE_OVERLAY: f32 = 1.0;

@fragment
fn fs_composite_reactive(in: CompositeVarying) -> ReactiveComposite {
    let color = fogged_composite(in.position);
    return ReactiveComposite(color, vec4<f32>(0.0, 0.0, REACTIVE_OVERLAY, color.a));
}

struct SubmergedComposite {
    @location(0) color: vec4<f32>,
    @location(1) surface: vec4<f32>,
};

// A run under the sea, into its submerged layer.
@fragment
fn fs_composite_submerged(in: CompositeVarying) -> SubmergedComposite {
    let color = composited(in.position);
    let depth = mean_depth(in.position);
    let light = submerged_light_at(layer_ndc(in.position.xy), depth);
    return SubmergedComposite(vec4<f32>(color.rgb * light, color.a), submerged_surface(depth, color.a));
}

// The layer's depth at the fragment, where it covers any of it.
fn mean_depth(position: vec4<f32>) -> f32 {
    let pixel = vec2<i32>(position.xy);
    return textureLoad(surface_layer, pixel, 0).x / textureLoad(layer, pixel, 0).a;
}

// The composite of a run whose layer was drawn before the sea was, which
// may hide it now: at the layer's own depth, for the depth test.
@fragment
fn fs_composite_tested(in: CompositeVarying) -> DepthComposite {
    let color = fogged_composite(in.position);
    return DepthComposite(mean_depth(in.position), color);
}

@fragment
fn fs_composite_tested_reactive(in: CompositeVarying) -> MotionComposite {
    let color = fogged_composite(in.position);
    return MotionComposite(mean_depth(in.position), color, vec4<f32>(0.0, 0.0, REACTIVE_OVERLAY, color.a));
}

// The layer's depth and motion at the fragment where it covers at least
// half of it (its colour's alpha), each its Gaussians' weighted by their
// shares; none (discarded) elsewhere.
fn surface_at(position: vec4<f32>) -> vec3<f32> {
    let pixel = vec2<i32>(position.xy);
    let coverage = textureLoad(layer, pixel, 0).a;
    if coverage < 0.5 {
        discard;
    }
    return textureLoad(surface_layer, pixel, 0).xyz / coverage;
}

struct DepthComposite {
    @builtin(frag_depth) depth: f32,
    @location(0) color: vec4<f32>,
};

@fragment
fn fs_composite_depth(in: CompositeVarying) -> DepthComposite {
    return DepthComposite(surface_at(in.position).x, vec4<f32>(0.0));
}

struct MotionComposite {
    @builtin(frag_depth) depth: f32,
    @location(0) color: vec4<f32>,
    @location(1) motion: vec4<f32>,
};

@fragment
fn fs_composite_depth_motion(in: CompositeVarying) -> MotionComposite {
    let surface = surface_at(in.position);
    return MotionComposite(surface.x, vec4<f32>(0.0), vec4<f32>(surface.yz, 0.0, 1.0));
}

// --- The pixel finish --------------------------------------------------------

struct Block {
    // Linear, opaque.
    color: vec3<f32>,
    depth: f32,
};

// The block of a run's one instance on a screen-pixel grid
// (`rusty::splat_layer` `Grid`) under the fragment: its colour the layer's
// coverage-weighted average in display space, snapped to the palette by
// its display value, and its depth the layer's, weighted as its colour is.
// None (discarded) where the layer covers less than the cutoff.
fn grid_block(position: vec4<f32>) -> Block {
    let sums = block_sums(position, false);
    if sums.color.a <= 0.0 || sums.color.a < grid.cutoff.x * sums.count {
        discard;
    }
    let display = clamp(sums.color.rgb / sums.color.a, vec3<f32>(0.0), vec3<f32>(1.0));
    return Block(snapped(display, srgb_to_linear(display)), sums.depth / sums.color.a);
}

// A block's colour at the run's opacity, premultiplied, behind the fog in
// front of it: opaque but for a see-through figure's, whose pipeline blends it.
fn shown_block(block: Block, position: vec4<f32>) -> vec4<f32> {
    return fogged_premultiplied(vec4<f32>(block.color, 1.0) * layer_opacity(), vec3<f32>(position.xy, block.depth));
}

@fragment
fn fs_composite_grid(in: CompositeVarying) -> DepthComposite {
    let block = grid_block(in.position);
    return DepthComposite(block.depth, shown_block(block, in.position));
}

struct SubmergedBlock {
    @builtin(frag_depth) depth: f32,
    @location(0) color: vec4<f32>,
    @location(1) surface: vec4<f32>,
};

@fragment
fn fs_composite_grid_submerged(in: CompositeVarying) -> SubmergedBlock {
    let block = grid_block(in.position);
    let opacity = layer_opacity();
    let light = submerged_light_at(layer_ndc(in.position.xy), block.depth);
    return SubmergedBlock(block.depth, vec4<f32>(block.color * light, 1.0) * opacity,
        submerged_surface(block.depth, opacity));
}

// Beside a temporal stage's motion target its blocks mark the reactive
// mask, as a parts rig's do: the stage keeps none of its history there.
@fragment
fn fs_composite_grid_motion(in: CompositeVarying) -> MotionComposite {
    let block = grid_block(in.position);
    return MotionComposite(
        block.depth,
        shown_block(block, in.position),
        vec4<f32>(0.0, 0.0, REACTIVE_OVERLAY, 1.0),
    );
}

#ifdef FOG_APART
// A run's composites in a view with distance fog, which leave the finish what it
// fogs them by (`rusty::distance_fog` `Apart`). The depth is for a layer or a
// block that tests it, and the mark for a view that draws motion.
struct ApartComposite {
    @builtin(frag_depth) depth: f32,
    @location(0) color: vec4<f32>,
    @location(1) motion: vec4<f32>,
    @location(2) fog_light: vec4<f32>,
    @location(3) fog_hidden_rg: vec4<f32>,
    @location(4) fog_hidden_ba: vec4<f32>,
};

fn apart_composite(color: vec4<f32>, position: vec4<f32>, depth: f32, mark: f32) -> ApartComposite {
    let left = apart(color, hidden_at(vec3<f32>(position.xy, depth)));
    return ApartComposite(depth, color, vec4<f32>(0.0, 0.0, REACTIVE_OVERLAY, mark), left.light, left.hidden_rg, left.hidden_ba);
}

@fragment
fn fs_composite_apart(in: CompositeVarying) -> ApartComposite {
    let color = fogged_composite(in.position);
    return apart_composite(color, in.position, mean_depth(in.position), color.a);
}

@fragment
fn fs_composite_grid_apart(in: CompositeVarying) -> ApartComposite {
    let block = grid_block(in.position);
    return apart_composite(shown_block(block, in.position), in.position, block.depth, 1.0);
}
#endif
