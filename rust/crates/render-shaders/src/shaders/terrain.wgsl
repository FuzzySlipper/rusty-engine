#define_import_path rusty::terrain

// Heightfield tiles drawn from pages of their samples (TERRAIN_PAGE;
// render-wgpu `terrain_pages.rs`). A tile binds no vertex stream: every tile
// of a size draws one index buffer, whose indices name a quad of the patch
// and one of its corners, and the vertex is read from the tile's page. The
// surface is `svc_heightfield`'s, the one the picker reads: the same
// diagonals, triangles, skirts and morph.
//
// A page is a run of texels: its header (cells and `TERRAIN_*` flags, cell
// width, skirt, texels a vertex), then each grid vertex's, x fastest:
// - its surface: height, height change by the morph's end, normal with
//   `TERRAIN_FALLING` and `TERRAIN_DRAWN` for the cell at its near corner, and
//   the morph's target normal;
// - with TERRAIN_DETAIL, its tint (two words), its cell's two triangles'
//   materials (12 bits each) and its own, as places in the tile's list;
// - with TERRAIN_WEIGHTS, its sixteen layer weights;
// - a water page's has its bed depth and that depth's change by the morph's
//   end instead, then with TERRAIN_DATA its product data.
// A last texel names the cells that patches draw (`rusty::ground_patch`).
// `terrain_derive.wgsl` writes them.

#import rusty::types::Part

// The pages' lines, TERRAIN_DOWN in each: a texture of them all would hold up
// a frame whenever it grew.
@group(0) @binding(17) var terrain_pages_0: texture_2d<u32>;
@group(0) @binding(19) var terrain_pages_1: texture_2d<u32>;
@group(0) @binding(20) var terrain_pages_2: texture_2d<u32>;
@group(0) @binding(21) var terrain_pages_3: texture_2d<u32>;
@group(0) @binding(22) var terrain_pages_4: texture_2d<u32>;
@group(0) @binding(23) var terrain_pages_5: texture_2d<u32>;
@group(0) @binding(24) var terrain_pages_6: texture_2d<u32>;
@group(0) @binding(25) var terrain_pages_7: texture_2d<u32>;

// render-wgpu `terrain_pages::TEXELS_ACROSS` and `TEXTURE_LINES`.
const TERRAIN_ACROSS: u32 = 4096u;
const TERRAIN_DOWN: u32 = 1024u;
const TERRAIN_DETAIL: u32 = 0x10000u;
const TERRAIN_WEIGHTS: u32 = 0x20000u;
const TERRAIN_DATA: u32 = 0x40000u;
const TERRAIN_FALLING: u32 = 0x40000000u;
const TERRAIN_DRAWN: u32 = 0x80000000u;
// A height below this is no surface (`svc_heightfield::HOLE`).
const TERRAIN_HOLE: f32 = -3.4e38;

fn terrain_texel(at: u32) -> vec4<u32> {
    let place = vec2<u32>(at % TERRAIN_ACROSS, at / TERRAIN_ACROSS % TERRAIN_DOWN);
    // A `switch` would ask for every other one before the first, where most
    // of them are.
    let texture = at / (TERRAIN_ACROSS * TERRAIN_DOWN);
    if texture == 0u {
        return textureLoad(terrain_pages_0, place, 0);
    }
    if texture == 1u {
        return textureLoad(terrain_pages_1, place, 0);
    }
    if texture == 2u {
        return textureLoad(terrain_pages_2, place, 0);
    }
    if texture == 3u {
        return textureLoad(terrain_pages_3, place, 0);
    }
    if texture == 4u {
        return textureLoad(terrain_pages_4, place, 0);
    }
    if texture == 5u {
        return textureLoad(terrain_pages_5, place, 0);
    }
    if texture == 6u {
        return textureLoad(terrain_pages_6, place, 0);
    }
    return textureLoad(terrain_pages_7, place, 0);
}

struct TwoTexels {
    a: vec4<u32>,
    b: vec4<u32>,
};

// The texels at `a` and `b`, which are mostly in one texture: it is asked for
// once.
fn terrain_two(a: u32, b: u32) -> TwoTexels {
    let texture = a / (TERRAIN_ACROSS * TERRAIN_DOWN);
    if b / (TERRAIN_ACROSS * TERRAIN_DOWN) != texture {
        return TwoTexels(terrain_texel(a), terrain_texel(b));
    }
    let at = vec2<u32>(a % TERRAIN_ACROSS, a / TERRAIN_ACROSS % TERRAIN_DOWN);
    let bt = vec2<u32>(b % TERRAIN_ACROSS, b / TERRAIN_ACROSS % TERRAIN_DOWN);
    if texture == 0u {
        return TwoTexels(textureLoad(terrain_pages_0, at, 0), textureLoad(terrain_pages_0, bt, 0));
    }
    if texture == 1u {
        return TwoTexels(textureLoad(terrain_pages_1, at, 0), textureLoad(terrain_pages_1, bt, 0));
    }
    if texture == 2u {
        return TwoTexels(textureLoad(terrain_pages_2, at, 0), textureLoad(terrain_pages_2, bt, 0));
    }
    if texture == 3u {
        return TwoTexels(textureLoad(terrain_pages_3, at, 0), textureLoad(terrain_pages_3, bt, 0));
    }
    if texture == 4u {
        return TwoTexels(textureLoad(terrain_pages_4, at, 0), textureLoad(terrain_pages_4, bt, 0));
    }
    if texture == 5u {
        return TwoTexels(textureLoad(terrain_pages_5, at, 0), textureLoad(terrain_pages_5, bt, 0));
    }
    if texture == 6u {
        return TwoTexels(textureLoad(terrain_pages_6, at, 0), textureLoad(terrain_pages_6, bt, 0));
    }
    return TwoTexels(textureLoad(terrain_pages_7, at, 0), textureLoad(terrain_pages_7, bt, 0));
}

// A word a part's row carries as a float (render-wgpu `tables::row_word`):
// its low 29 bits, under an exponent that keeps the float finite and normal.
fn row_word(value: f32) -> u32 {
    return bitcast<u32>(value) & 0x1fffffffu;
}

// The share of the way to its coarser surface a place has gone at least
// (`svc_heightfield::Level::floor`): `floors`, the tile's corners' two to a
// word, spread between them. `across` is 0 to 1 over the tile. The ends are
// exact, so two tiles agree along the edge they share.
fn morph_floor(floors: vec2<f32>, across: vec2<f32>) -> f32 {
    let near = row_word(floors.x);
    let far = row_word(floors.y);
    let left = vec2<f32>(vec2<u32>(near, far) & vec2<u32>(0x3fffu));
    let right = vec2<f32>((vec2<u32>(near, far) >> vec2<u32>(14u)) & vec2<u32>(0x3fffu));
    let rows = left * (1.0 - across.x) + right * across.x;
    return (rows.x * (1.0 - across.y) + rows.y * across.y) / 16383.0;
}

// The share at tile-local (x, z) `p` (`svc_heightfield::Level::share`): 0
// within `range.x` of `focus`, 1 from `range.y`, linear between, by the larger
// horizontal distance; nowhere less than the floor. A range that ends at 0
// leaves the floor alone.
fn morph_share(range: vec2<f32>, focus: vec2<f32>, floors: vec2<f32>, p: vec2<f32>, across: vec2<f32>) -> f32 {
    let least = morph_floor(floors, across);
    if range.y <= 0.0 {
        return least;
    }
    let away = abs(p - focus);
    return clamp(max((max(away.x, away.y) - range.x) / (range.y - range.x), least), 0.0, 1.0);
}

// A vertex moved `share` of the way to its target.
fn morphed(position: vec3<f32>, change: f32, share: f32) -> vec3<f32> {
    return vec3<f32>(position.x, position.y + change * share, position.z);
}

// A unit vector at or above the horizon in the low 30 bits of a word,
// hemi-octahedrally; straight up is exact.
fn pack_upward(n: vec3<f32>) -> u32 {
    let p = n.xz / (abs(n.x) + n.y + abs(n.z));
    let e = vec2<u32>(vec2<i32>(round(clamp(vec2<f32>(p.x + p.y, p.x - p.y), vec2<f32>(-1.0), vec2<f32>(1.0)) * 16383.0)) + 16384);
    return e.x | (e.y << 15u);
}

fn unpack_upward(word: u32) -> vec3<f32> {
    let e = vec2<f32>(vec2<i32>(vec2<u32>(word, word >> 15u) & vec2<u32>(0x7fffu)) - 16384) / 16383.0;
    let p = vec2<f32>(e.x + e.y, e.x - e.y) * 0.5;
    return normalize(vec3<f32>(p.x, 1.0 - abs(p.x) - abs(p.y), p.y));
}

// A tint in two words: red, green and blue in 16 bits each under one
// exponent, exact at powers of two, and an alpha of 8 bits.
fn pack_tint(tint: vec4<f32>) -> vec2<u32> {
    let color = max(tint.rgb, vec3<f32>(0.0));
    let exponent = min(((bitcast<u32>(max(max(color.r, color.g), color.b)) >> 23u) & 0xffu) + 1u, 254u);
    let steps = min(vec3<u32>(round(color / bitcast<f32>(exponent << 23u) * 65536.0)), vec3<u32>(65535u));
    let alpha = u32(round(clamp(tint.a, 0.0, 1.0) * 255.0));
    return vec2<u32>(steps.r | (steps.g << 16u), steps.b | (exponent << 16u) | (alpha << 24u));
}

fn unpack_tint(words: vec2<u32>) -> vec4<f32> {
    let steps = vec3<f32>(vec3<u32>(words.x, words.x >> 16u, words.y) & vec3<u32>(0xffffu));
    let scale = bitcast<f32>(((words.y >> 16u) & 0xffu) << 23u) / 65536.0;
    return vec4<f32>(steps * scale, f32(words.y >> 24u) / 255.0);
}

struct TerrainVertex {
    // Where it stands before the morph, in the tile's own units.
    position: vec3<f32>,
    // Its place across the tile, 0 to 1.
    across: vec2<f32>,
    normal: vec3<f32>,
    // Its height change by the morph's end, and its normal there.
    change: f32,
    goal: vec3<f32>,
    // Its first texel past its surface.
    detail: u32,
    // The page's `TERRAIN_*` flags.
    flags: u32,
};

// The grid vertex index `index` of the patch stands for in the page `row`
// names. A triangle that is a hole's, or another material's part's, falls
// together to nothing.
fn terrain_vertex(row: Part, index: u32) -> TerrainVertex {
    let base = row_word(row.instance.z);
    let owner = row_word(row.instance.w);
    let header = terrain_texel(base);
    let cells = header.x & 0xffffu;
    let side = cells + 1u;
    let stride = header.w;
    let detailed = (header.x & TERRAIN_DETAIL) != 0u;
    let quad = index >> 2u;
    var corner = index & 3u;
    var place: vec2<u32>;
    var hang = 0.0;
    if quad < cells * cells {
        // The quad's triangles are its corners 0, 1, 2 and 0, 2, 3.
        let cell = vec2<u32>(quad % cells, quad / cells);
        let at = base + 1u + (cell.y * side + cell.x) * stride;
        let bits = terrain_texel(at).z;
        var drawn = vec2<bool>((bits & TERRAIN_DRAWN) != 0u);
        if detailed {
            let owners = terrain_texel(at + 1u).z;
            drawn = drawn & (vec2<u32>(owners & 0xfffu, (owners >> 12u) & 0xfffu) == vec2<u32>(owner));
        }
        if (!drawn.x && (corner == 1u || !drawn.y)) || (!drawn.y && corner == 3u) {
            corner = 0u;
        }
        // Two bits a corner, x then z: a, c, d, b split along a-d, else
        // b, a, c, d along b-c (`svc_heightfield::triangles`).
        let turn = select(0xe1u, 0x78u, (bits & TERRAIN_FALLING) != 0u) >> (corner * 2u);
        place = cell + vec2<u32>(turn & 1u, (turn >> 1u) & 1u);
    } else {
        // A skirt hangs below each edge, facing out, drawn as its first
        // vertex's material: along z = 0, then x at its end, z at its end
        // and x = 0.
        let edge = (quad - cells * cells) / cells;
        let step = (quad - cells * cells) % cells;
        let along = vec2<u32>(1u - (edge & 1u), edge & 1u);
        let start = vec2<u32>(select(0u, cells, edge == 1u), select(0u, cells, edge == 2u)) + along * step;
        let end = start + along;
        let at = base + 1u + vec2<u32>(start.y * side + start.x, end.y * side + end.x) * stride;
        var drawn = bitcast<f32>(terrain_texel(at.x).x) > TERRAIN_HOLE && bitcast<f32>(terrain_texel(at.y).x) > TERRAIN_HOLE;
        if detailed {
            drawn = drawn && terrain_texel(at.x + 1u).w == owner;
        }
        place = start;
        if drawn {
            place = select(start, end, (corner >= 2u) != (edge >= 2u));
            hang = select(0.0, bitcast<f32>(header.z), corner == 0u || corner == 3u);
        }
    }
    let at = base + 1u + (place.y * side + place.x) * stride;
    let surface = terrain_texel(at);
    let width = bitcast<f32>(header.y);
    let height = bitcast<f32>(surface.x);
    var out: TerrainVertex;
    out.position = vec3<f32>(f32(place.x) * width, select(0.0, height, height > TERRAIN_HOLE) - hang, f32(place.y) * width);
    out.across = vec2<f32>(place) / f32(cells);
    out.normal = unpack_upward(surface.z);
    out.change = bitcast<f32>(surface.y);
    out.goal = unpack_upward(surface.w);
    out.detail = at + 1u;
    out.flags = header.x;
    return out;
}

// Its linear tint, white where the page has none.
fn terrain_color(v: TerrainVertex) -> vec4<f32> {
    if (v.flags & TERRAIN_DETAIL) == 0u {
        return vec4<f32>(1.0);
    }
    return unpack_tint(terrain_texel(v.detail).xy);
}

// Its sixteen layer weights, a byte each.
fn terrain_weights(v: TerrainVertex) -> vec4<u32> {
    return terrain_texel(v.detail + select(0u, 1u, (v.flags & TERRAIN_DETAIL) != 0u));
}

// A water vertex's bed depth, and its change by the morph's end.
fn terrain_bed(v: TerrainVertex) -> vec2<f32> {
    return bitcast<vec2<f32>>(terrain_texel(v.detail).xy);
}

fn terrain_data(v: TerrainVertex) -> vec4<f32> {
    if (v.flags & TERRAIN_DATA) == 0u {
        return vec4<f32>(0.0);
    }
    return bitcast<vec4<f32>>(terrain_texel(v.detail + 1u));
}

// The ground read cell by cell along a line, for whatever follows one over it
// (`rusty::terrain_ray`, `terrain_horizon.wgsl`).

// A vertex as it draws: its height, and its bits.
struct TerrainCorner {
    height: f32,
    bits: u32,
};

// The heights of a cell's corners (0, 0), (1, 0), (0, 1) and (1, 1), and the
// corners' bits: the first's are the cell's.
struct TerrainCell {
    heights: vec4<f32>,
    bits: vec4<u32>,
};

fn cell_falls(cell: TerrainCell) -> bool {
    return (cell.bits.x & TERRAIN_FALLING) != 0u;
}

// The two corners of `cell` that the cell before it, a step along x or z,
// does not share.
fn cell_far_side(cell: vec2<u32>, along_x: bool, forward: bool) -> array<vec2<u32>, 2> {
    let side = select(0u, 1u, forward);
    return array<vec2<u32>, 2>(
        cell + select(vec2<u32>(0u, side), vec2<u32>(side, 0u), along_x),
        cell + select(vec2<u32>(1u, side), vec2<u32>(side, 1u), along_x),
    );
}

// The cell a step along x or z from `held`: the side they share, and its own.
fn cell_beside(held: TerrainCell, first: TerrainCorner, second: TerrainCorner, along_x: bool, forward: bool) -> TerrainCell {
    let h = held.heights;
    let b = held.bits;
    if along_x {
        if forward {
            return TerrainCell(vec4<f32>(h.y, first.height, h.w, second.height), vec4<u32>(b.y, first.bits, b.w, second.bits));
        }
        return TerrainCell(vec4<f32>(first.height, h.x, second.height, h.z), vec4<u32>(first.bits, b.x, second.bits, b.z));
    }
    if forward {
        return TerrainCell(vec4<f32>(h.zw, first.height, second.height), vec4<u32>(b.zw, first.bits, second.bits));
    }
    return TerrainCell(vec4<f32>(first.height, second.height, h.xy), vec4<u32>(first.bits, second.bits, b.xy));
}

// The plane of one of a cell's triangles over the cell's u and v (0 to 1):
// its height at the corner (0, 0), and its rise along each
// (`terrain_vertex` names the triangles' corners).
fn cell_plane(cell: TerrainCell, second: bool) -> vec3<f32> {
    let h = cell.heights;
    if cell_falls(cell) {
        // a, c, d, then a, d, b.
        return select(vec3<f32>(h.x, h.w - h.z, h.z - h.x), vec3<f32>(h.x, h.y - h.x, h.w - h.y), second);
    }
    // b, a, c, then b, c, d.
    return select(
        vec3<f32>(h.x, h.y - h.x, h.z - h.x),
        vec3<f32>(h.y + h.z - h.w, h.w - h.z, h.w - h.y),
        second,
    );
}

// Whether the cell's second triangle lies under (u, v), and how far (u, v) is
// from the diagonal.
fn cell_side(cell: TerrainCell, at: vec2<f32>) -> f32 {
    return select(at.x + at.y - 1.0, at.x - at.y, cell_falls(cell));
}
