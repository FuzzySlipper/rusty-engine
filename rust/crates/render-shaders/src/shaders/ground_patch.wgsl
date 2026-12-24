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
//
// A mesh's marked triangles (without TERRAIN_PAGE; render-wgpu
// `ground_marks/meshes.rs`) draw as patches too, each a triangle cut into as many a
// side as its mesh's others. The mesh leaves them out, and its surface is the
// soft ground's own, which marks go down from. A vertex that the next level
// lacks eases onto the edge between its two neighbours there. It is lit where
// the surface is: a light's map and a ray have the mesh with no marks.

#import rusty::view::{frame, parts, fade_toward_origin}
#import rusty::types::Part
#import rusty::terrain::terrain_texel
#import rusty::ground_marks::{Soft, soft_layers, soft_whole, soft_snow, soft_facing, ground_at, ground_smooth, ground_held}
#ifdef TERRAIN_PAGE
#import rusty::terrain::{terrain_color, terrain_weights, row_word, unpack_upward, morph_share, TerrainVertex, TERRAIN_FALLING, TERRAIN_WEIGHTS}
#import rusty::ground_marks::ground_lift
#endif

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

struct PatchVertex {
    part: u32,
    // In the tile or the mesh, where it stands without its marks (a tile's
    // without its soft ground too), and in the world with them.
    position: vec3<f32>,
    world: vec3<f32>,
    // Where it is lit: in the world, a mesh's without its marks.
    lit: vec3<f32>,
    normal: vec3<f32>,
    uv: vec2<f32>,
    color: vec4<f32>,
    weights_a: vec4<f32>,
    weights_b: vec4<f32>,
    weights_c: vec4<f32>,
    weights_d: vec4<f32>,
    soft: Soft,
};

// How far a vertex `away` from the eye of a patch of `level` has slid.
fn patch_slides(away: f32, level: u32) -> f32 {
    let range = frame.ground_level.y / f32(1u << (PATCH_LEVELS - 1u - level));
    return saturate((away - range * PATCH_SLIDES) / (range * (1.0 - PATCH_SLIDES)));
}

// How high the marks stand at `world`, `away` from the eye, as smooth as the
// squares there are wide (`wide` near the eye, metres): by the distance
// alone, so patches that meet read the same.
// Marks in steps are met by the sight and not stood up
// (`rusty::ground_marks::step_marks`).
fn patch_marks(world: vec3<f32>, away: f32, wide: f32, soft: Soft) -> f32 {
    if frame.ground_level.z > 0.0 {
        return 0.0;
    }
    let share = away / frame.ground_level.y;
    let square = wide * max(share * f32(1u << (PATCH_LEVELS - 1u)), 1.0);
    let marks = ground_smooth(ground_at(world), log2(max(square * frame.ground_grid.z, 1.0)));
    return ground_held(marks, soft).x * (1.0 - smoothstep(PATCH_FLATTENS, 0.97, share));
}

#ifdef TERRAIN_PAGE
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
    let slides = patch_slides(distance(worlds * shares, frame.camera.xyz), level);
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
    out.world.y += patch_marks(out.world, distance(out.world, frame.camera.xyz),
        cell_wide(row, header) / splits / f32(whole), out.soft);
    out.lit = out.world;
    return out;
}

// A cell's width in the world, metres.
fn cell_wide(row: Part, header: vec4<u32>) -> f32 {
    return bitcast<f32>(header.y) * length(row.model[0].xyz);
}
#else
// A corner of a mesh's patch (`ground_marks/meshes.rs`): its place and its normal,
// its texture's place and its colour, and its sixteen layers' weights.
const CORNER_TEXELS: u32 = 3u;
// Its colour's numbers go up to this.
const CORNER_BRIGHTEST: f32 = 4.0;

struct MeshCorner {
    position: vec3<f32>,
    world: vec3<f32>,
    normal: vec3<f32>,
    uv: vec2<f32>,
    color: vec4<f32>,
    weights: vec4<u32>,
    soft: Soft,
};

fn mesh_corner(row: Part, at: u32, layered: bool) -> MeshCorner {
    let place = terrain_texel(at);
    let look = terrain_texel(at + 1u);
    var out: MeshCorner;
    out.position = bitcast<vec3<f32>>(place.xyz);
    // An octahedron's face, unfolded.
    let flat = unpack2x16snorm(place.w);
    let up = 1.0 - abs(flat.x) - abs(flat.y);
    let fold = saturate(-up);
    out.normal = normalize(vec3<f32>(flat.x - sign(flat.x) * fold, up, flat.y - sign(flat.y) * fold));
    out.uv = bitcast<vec2<f32>>(look.xy);
    out.color = vec4<f32>(unpack2x16unorm(look.z), unpack2x16unorm(look.w)) * CORNER_BRIGHTEST;
    out.world = fade_toward_origin(row, (row.model * vec4<f32>(out.position, 1.0)).xyz);
    if layered {
        out.weights = terrain_texel(at + 2u);
        out.soft = soft_layers(out.weights, row.palette);
    } else {
        out.soft = soft_whole();
    }
    let rises = normalize(mat3x3<f32>(row.normal_x.xyz, row.normal_y.xyz, row.normal_z.xyz) * out.normal).y;
    out.soft = soft_snow(soft_facing(out.soft, rises), out.world, rises);
    return out;
}

// Vertex `index` of the patch `instance` names, two to a texel: its part (20
// bits), its level (3), as a power of two how many fewer than 64 its triangle
// is cut into a side (3), and whether it has layers; then where its corners
// are. The last three are the plain triangle under the deepest a mark goes:
// what a crack a rounding wide between two patches shows.
fn patch_vertex(instance: u32, index: u32) -> PatchVertex {
    let pair = terrain_texel(instance >> 1u);
    let entry = select(pair.xy, pair.zw, (instance & 1u) != 0u);
    let part = entry.x & 0xfffffu;
    let row = parts[part];
    let level = (entry.x >> 20u) & 7u;
    let layered = (entry.x >> 26u) != 0u;
    let a = mesh_corner(row, entry.y, layered);
    let b = mesh_corner(row, entry.y + CORNER_TEXELS, layered);
    let c = mesh_corner(row, entry.y + 2u * CORNER_TEXELS, layered);
    let squares = max((PATCH_SQUARES >> ((entry.x >> 23u) & 7u)) >> level, 1u);
    let side = squares + 1u;
    let under = index >= side * side && frame.ground_level.z <= 0.0;
    var grid = vec2<u32>(index % side, index / side);
    if index >= side * side {
        grid = vec2<u32>(0u);
    }
    if under {
        grid = select(vec2<u32>(0u), vec2<u32>(squares), vec2<bool>(index == side * side + 1u, index == side * side + 2u));
    }
    let step = 1.0 / f32(squares);
    let across = vec2<f32>(grid) * step;
    let shares = vec3<f32>(1.0 - across.x - across.y, across);
    let worlds = mat3x3<f32>(a.world, b.world, c.world);
    var out: PatchVertex;
    out.part = part;
    out.position = mat3x3<f32>(a.position, b.position, c.position) * shares;
    out.normal = mat3x3<f32>(a.normal, b.normal, c.normal) * shares;
    out.uv = mat3x2<f32>(a.uv, b.uv, c.uv) * shares;
    out.color = mat3x4<f32>(a.color, b.color, c.color) * shares;
    if layered {
        out.weights_a = mat3x4<f32>(unpack4x8unorm(a.weights.x), unpack4x8unorm(b.weights.x), unpack4x8unorm(c.weights.x)) * shares;
        out.weights_b = mat3x4<f32>(unpack4x8unorm(a.weights.y), unpack4x8unorm(b.weights.y), unpack4x8unorm(c.weights.y)) * shares;
        out.weights_c = mat3x4<f32>(unpack4x8unorm(a.weights.z), unpack4x8unorm(b.weights.z), unpack4x8unorm(c.weights.z)) * shares;
        out.weights_d = mat3x4<f32>(unpack4x8unorm(a.weights.w), unpack4x8unorm(b.weights.w), unpack4x8unorm(c.weights.w)) * shares;
    }
    let looks = mat3x4<f32>(a.soft.look, b.soft.look, c.soft.look);
    let depths = mat3x4<f32>(a.soft.depth, b.soft.depth, c.soft.depth);
    out.soft = Soft(looks * shares, depths * shares);
    out.world = worlds * shares;
    out.lit = out.world;
    if under {
        out.world.y -= max(out.soft.depth.x - out.soft.depth.y, 0.0) + PATCH_UNDER;
        return out;
    }
    let wide = 1.0 / f32(PATCH_SQUARES);
    let away = distance(out.world, frame.camera.xyz);
    var height = patch_marks(out.world, away, wide, out.soft);
    let odd = grid & vec2<u32>(1u);
    if any(odd != vec2<u32>(0u)) && squares > 1u {
        let slides = patch_slides(away, level);
        if slides > 0.0 {
            // Its neighbours on the next level's edge, which runs across the
            // triangle, down it, or from side to side.
            let way = vec2<f32>(odd) * step * select(vec2<f32>(1.0), vec2<f32>(1.0, -1.0), odd.x == odd.y);
            let turn = vec3<f32>(-way.x - way.y, way);
            var ends = 0.0;
            for (var end = -1.0; end < 2.0; end += 2.0) {
                let there = shares + turn * end;
                let world = worlds * there;
                ends += patch_marks(world, distance(world, frame.camera.xyz), wide, Soft(looks * there, depths * there));
            }
            height = mix(height, ends * 0.5, slides);
        }
    }
    out.world.y += height;
    return out;
}
#endif
