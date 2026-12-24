#define_import_path rusty::ground_patch

// A heightfield's marked cells near the eye, drawn as patches of finer
// squares that the marks press down (GROUND_PATCH; render-wgpu
// `ground_marks.rs`). A cell is split into patches of about a metre, each a
// grid of 64 squares a side or, twice as far from the eye, half as many; a
// narrower cell is one patch of squares as wide. A grid's odd vertices slide
// onto its even ones as the next one's range comes near, so where two patches
// meet they have the same vertices.
//
// The tile's own quads of those cells fall to the ground under the soft
// layer (`ground_patched`): what a crack a rounding wide would show.

#import rusty::view::{frame, parts}
#import rusty::types::Part
#import rusty::terrain::{terrain_texel, terrain_color, terrain_weights, row_word, unpack_upward, morph_share, TerrainVertex, TERRAIN_FALLING, TERRAIN_WEIGHTS}
#import rusty::ground_marks::{Soft, soft_layers, soft_whole, soft_snow, ground_lift, ground_at, ground_smooth, ground_held}

// The squares of the finest patch, a side, and the coarser ones after it
// (`ground_marks.rs`).
const PATCH_SQUARES: u32 = 64u;
const PATCH_LEVELS: u32 = 5u;
// From which share of a level's range its odd vertices slide.
const PATCH_SLIDES: f32 = 0.7;
// From which share of the last one's the marks flatten.
const PATCH_FLATTENS: f32 = 0.75;
// How far under the ground a patched cell's own quad lies, metres.
const PATCH_UNDER: f32 = 0.02;

// How near the eye a cell of the page at `base` comes, by the box about its
// corners before they morph.
fn cell_distance(row: Part, base: u32, header: vec4<u32>, cell: vec2<u32>) -> f32 {
    let side = (header.x & 0xffffu) + 1u;
    let at = base + 1u + (cell.y * side + cell.x) * header.w;
    let down = side * header.w;
    let heights = bitcast<vec4<f32>>(vec4<u32>(terrain_texel(at).x, terrain_texel(at + header.w).x,
        terrain_texel(at + down).x, terrain_texel(at + down + header.w).x));
    let width = bitcast<f32>(header.y);
    let low = min(min(heights.x, heights.y), min(heights.z, heights.w));
    let high = max(max(heights.x, heights.y), max(heights.z, heights.w));
    let place = vec2<f32>(cell) * width;
    let a = (row.model * vec4<f32>(place.x, low, place.y, 1.0)).xyz;
    let b = (row.model * vec4<f32>(place.x + width, high, place.y + width, 1.0)).xyz;
    return distance(clamp(frame.camera.xyz, min(a, b), max(a, b)), frame.camera.xyz);
}

// Whether the quad of vertex index `index` in `row`'s page is one that
// patches draw, or the skirt of one, which would stand as a wall in a mark
// that goes on into the next tile. The page's last texel says where its
// cells' bits are.
fn ground_patched(row: Part, index: u32) -> bool {
    let base = row_word(row.instance.z);
    let header = terrain_texel(base);
    let cells = header.x & 0xffffu;
    var quad = index >> 2u;
    if quad >= cells * cells {
        // As `terrain_vertex` goes round the edges.
        let step = (quad - cells * cells) % cells;
        switch (quad - cells * cells) / cells {
            case 0u: { quad = step; }
            case 1u: { quad = step * cells + cells - 1u; }
            case 2u: { quad = (cells - 1u) * cells + step; }
            default: { quad = step * cells; }
        }
    }
    let bits = terrain_texel(base + 1u + (cells + 1u) * (cells + 1u) * header.w).x;
    if bits == 0u {
        return false;
    }
    let word = terrain_texel(bits + (quad >> 7u))[(quad >> 5u) & 3u];
    return ((word >> (quad & 31u)) & 1u) != 0u
        && cell_distance(row, base, header, vec2<u32>(quad % cells, quad / cells)) < frame.ground_level.y;
}

struct PatchVertex {
    part: u32,
    // In the tile, where it stands without the soft ground, and in the world
    // with it and its marks.
    position: vec3<f32>,
    world: vec3<f32>,
    normal: vec3<f32>,
    color: vec4<f32>,
    weights_a: vec4<f32>,
    weights_b: vec4<f32>,
    weights_c: vec4<f32>,
    weights_d: vec4<f32>,
    soft: Soft,
};

// One corner of a cell as the tile's own quads draw it.
struct PatchCorner {
    position: vec3<f32>,
    world: vec3<f32>,
    normal: vec3<f32>,
    color: vec4<f32>,
    weights: vec4<u32>,
    soft: Soft,
};

fn patch_corner(row: Part, base: u32, header: vec4<u32>, place: vec2<u32>) -> PatchCorner {
    let cells = header.x & 0xffffu;
    let at = base + 1u + (place.y * (cells + 1u) + place.x) * header.w;
    let surface = terrain_texel(at);
    let width = bitcast<f32>(header.y);
    let across = vec2<f32>(place) / f32(cells);
    let flat = vec2<f32>(place) * width;
    let share = morph_share(row.fade.xy, row.fade.zw, row.instance.xy, flat, across);
    var vertex: TerrainVertex;
    vertex.detail = at + 1u;
    vertex.flags = header.x;
    var out: PatchCorner;
    out.position = vec3<f32>(flat.x, bitcast<f32>(surface.x) + bitcast<f32>(surface.y) * share, flat.y);
    out.normal = normalize(mix(unpack_upward(surface.z), unpack_upward(surface.w), share));
    out.color = terrain_color(vertex);
    if (header.x & TERRAIN_WEIGHTS) != 0u {
        out.weights = terrain_weights(vertex);
        out.soft = soft_layers(out.weights, row.palette);
    } else {
        out.soft = soft_whole();
    }
    out.world = (row.model * vec4<f32>(out.position, 1.0)).xyz;
    out.soft = soft_snow(out.soft, out.world, out.normal.y);
    out.world.y += ground_lift(out.soft.depth.x, out.world);
    return out;
}

// The shares of a cell's corners (0, 0), (1, 0), (0, 1), (1, 1) at `at`
// across it, in the triangle that place falls in
// (`svc_heightfield::corner_weights`).
fn corner_shares(falls: bool, at: vec2<f32>) -> vec4<f32> {
    if falls {
        if at.y >= at.x {
            return vec4<f32>(1.0 - at.y, 0.0, at.y - at.x, at.x);
        }
        return vec4<f32>(1.0 - at.x, at.x - at.y, 0.0, at.y);
    }
    if at.x + at.y <= 1.0 {
        return vec4<f32>(1.0 - at.x - at.y, at.x, at.y, 0.0);
    }
    return vec4<f32>(0.0, 1.0 - at.y, 1.0 - at.x, at.x + at.y - 1.0);
}

// Vertex `index` of the patch that entry `instance` of the terrain pages is,
// two to a texel: its part (20 bits), its level (3), and as powers of two the
// cell's splits (3) and how much narrower than a metre it is (3); then the
// cell in its tile and the patch in its cell, x and z, a byte each.
fn patch_vertex(instance: u32, index: u32) -> PatchVertex {
    let pair = terrain_texel(instance >> 1u);
    let entry = select(pair.xy, pair.zw, (instance & 1u) != 0u);
    let part = entry.x & 0xfffffu;
    let level = (entry.x >> 20u) & 7u;
    let splits = f32(1u << ((entry.x >> 23u) & 7u));
    let cell = vec2<u32>(entry.y & 255u, (entry.y >> 8u) & 255u);
    let own = vec2<f32>(vec2<u32>((entry.y >> 16u) & 255u, entry.y >> 24u));
    let row = parts[part];
    let base = row_word(row.instance.z);
    let header = terrain_texel(base);
    let a = patch_corner(row, base, header, cell);
    let b = patch_corner(row, base, header, cell + vec2<u32>(1u, 0u));
    let c = patch_corner(row, base, header, cell + vec2<u32>(0u, 1u));
    let d = patch_corner(row, base, header, cell + vec2<u32>(1u, 1u));
    let cells = header.x & 0xffffu;
    let falls = (terrain_texel(base + 1u + (cell.y * (cells + 1u) + cell.x) * header.w).z & TERRAIN_FALLING) != 0u;
    let whole = max(PATCH_SQUARES >> ((entry.x >> 26u) & 7u), 1u);
    let squares = max(whole >> level, 1u);
    let grid = vec2<u32>(index % (squares + 1u), index / (squares + 1u));
    // Where it stands before it slides says how far it does.
    var shares = corner_shares(falls, (own + vec2<f32>(grid) / f32(squares)) / splits);
    let worlds = mat4x3<f32>(a.world, b.world, c.world, d.world);
    let range = frame.ground_level.y / f32(1u << (PATCH_LEVELS - 1u - level));
    let slides = saturate((distance(worlds * shares, frame.camera.xyz) - range * PATCH_SLIDES) / (range * (1.0 - PATCH_SLIDES)));
    let odd = select(vec2<u32>(0u), grid & vec2<u32>(1u), squares > 1u);
    let slid = vec2<f32>(grid) - vec2<f32>(odd) * slides;
    shares = corner_shares(falls, (own + slid / f32(squares)) / splits);
    var out: PatchVertex;
    out.part = part;
    out.position = mat4x3<f32>(a.position, b.position, c.position, d.position) * shares;
    out.normal = mat4x3<f32>(a.normal, b.normal, c.normal, d.normal) * shares;
    out.color = mat4x4<f32>(a.color, b.color, c.color, d.color) * shares;
    out.weights_a = mat4x4<f32>(unpack4x8unorm(a.weights.x), unpack4x8unorm(b.weights.x),
        unpack4x8unorm(c.weights.x), unpack4x8unorm(d.weights.x)) * shares;
    out.weights_b = mat4x4<f32>(unpack4x8unorm(a.weights.y), unpack4x8unorm(b.weights.y),
        unpack4x8unorm(c.weights.y), unpack4x8unorm(d.weights.y)) * shares;
    out.weights_c = mat4x4<f32>(unpack4x8unorm(a.weights.z), unpack4x8unorm(b.weights.z),
        unpack4x8unorm(c.weights.z), unpack4x8unorm(d.weights.z)) * shares;
    out.weights_d = mat4x4<f32>(unpack4x8unorm(a.weights.w), unpack4x8unorm(b.weights.w),
        unpack4x8unorm(c.weights.w), unpack4x8unorm(d.weights.w)) * shares;
    out.soft.look = mat4x4<f32>(a.soft.look, b.soft.look, c.soft.look, d.soft.look) * shares;
    out.soft.depth = mat4x4<f32>(a.soft.depth, b.soft.depth, c.soft.depth, d.soft.depth) * shares;
    out.world = worlds * shares;
    // The marks, as smooth as the squares here are wide: by the distance
    // alone, so patches that meet read the same.
    let away = distance(out.world, frame.camera.xyz);
    let farthest = frame.ground_level.y;
    let wide = cell_wide(row, header) / splits / f32(whole)
        * max(away / farthest * f32(1u << (PATCH_LEVELS - 1u)), 1.0);
    let marks = ground_smooth(ground_at(out.world), log2(max(wide * frame.ground_grid.z, 1.0)));
    out.world.y += ground_held(marks, out.soft).x * (1.0 - smoothstep(PATCH_FLATTENS, 0.97, away / farthest));
    return out;
}

// A cell's width in the world, metres.
fn cell_wide(row: Part, header: vec4<u32>) -> f32 {
    return bitcast<f32>(header.y) * length(row.model[0].xyz);
}
