// How high the ground's shadow stands over each place, for a sun too low for
// its cascades (render-wgpu `terrain_horizon.rs`): square maps about the
// camera, each twice as wide as the one before, with as many texels.
//
// - `fs_height` draws the shown tiles' ground into one map from above, a
//   quad a tile, off their pages. A texel takes the ground's whole stretch
//   from its place to the next one toward the sun: how high the highest of
//   the drawn triangles there reaches over its place, less what the sun's
//   rays fall on the way back. No crest stands between two texels. Where no
//   tile has ground it stays at `MISSING`, which is neither ground nor open
//   sky: it casts nothing.
// - `cs_march` spreads it away from the sun. The shadow over a place is the
//   highest of each place toward the sun less what the sun's rays fall on
//   the way. Each march takes the farther three quarters from the map so
//   far, so n of them reach 4^n texels; past the map's edge it goes on in
//   the wider one.
// - `fs_shadow` writes that into the map's tile of the shadow atlas, as the
//   depth of a view from above: lit is nearer than what is stored, as in
//   every other shadow layer. Where the ground stands in the light it writes
//   no shadow, or lower ground beside it would find itself under one.
//
// The first two work on lines that run toward the sun, a texel apart: along
// its longer axis (`along`) a texel's place is whole, and across it is moved
// by the part of a texel its line has come (`moved`). A march then goes from
// texel to texel, and only looking a finished map up mixes two lines.

#import rusty::depth::DEPTH_FAR
#import rusty::terrain::{
    cell_beside, cell_far_side, cell_plane, cell_side, morph_share, terrain_texel, TerrainCell, TerrainCorner, TERRAIN_DRAWN,
}

const LEVELS: u32 = 8u;
const MISSING: f32 = -1.0e9;
// Below this a height is `MISSING`, or what was blended with it.
const COVERED: f32 = -1.0e8;

struct Params {
    // xy: the low corner of the map; z: a texel's width; w: texels across.
    window: vec4<f32>,
    // A march: x how many texels each quarter of it is. The shadow: xy how far
    // toward the sun in world units, z how far the rays rise over it.
    step: vec4<f32>,
    // xy: toward the sun, one unit along its longer axis; z: how far the rays
    // rise over that; w: 1 where the longer axis is x.
    sun: vec4<f32>,
    // x: the highest the atlas view sees; y: 1 over how far down it sees;
    // z: the first map to look in past this one's edge; w: the maps drawn.
    depth: vec4<f32>,
    // Each map's window.
    levels: array<vec4<f32>, LEVELS>,
};

// A shown tile.
struct Tile {
    // x, y, z of its origin and its scale.
    place: vec4<f32>,
    // Its morph, as its part's row has it (`rusty::terrain::morph_share`).
    fade: vec4<f32>,
    floors: vec2<f32>,
    // Its page's first texel.
    base: u32,
    unused: u32,
};

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> tiles: array<Tile>;
// The map so far; the shadow's is as `fs_height` left it.
@group(0) @binding(2) var marched: texture_2d<f32>;
@group(0) @binding(3) var levels: texture_2d_array<f32>;
@group(0) @binding(4) var spread: texture_storage_2d<r32float, write>;

// (x, z) as (along, across) the sun's longer axis, and back.
fn along(at: vec2<f32>) -> vec2<f32> {
    return select(at.yx, at, params.sun.w > 0.5);
}

fn along_texel(at: vec2<i32>) -> vec2<i32> {
    return select(at.yx, at, params.sun.w > 0.5);
}

// How far across the line through the map's first column has come by
// `column`: whole texels, and the part of one left over.
fn moved(column: i32) -> vec2<f32> {
    let sun = along(params.sun.xy);
    let across = f32(column) * sun.x * sun.y;
    return vec2<f32>(floor(across), across - floor(across));
}

// Where a texel's place is, in texels from the middle of the map's first.
fn place_of(texel: vec2<i32>) -> vec2<f32> {
    let line = along_texel(texel);
    return along(vec2<f32>(f32(line.x), f32(line.y) + moved(line.x).y));
}

struct HeightOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) @interpolate(flat) tile: u32,
    // Its page's header (`rusty::terrain`).
    @location(1) @interpolate(flat) header: vec4<u32>,
};

// Over every texel whose stretch may meet the tile.
@vertex
fn vs_height(@builtin(vertex_index) corner: u32, @builtin(instance_index) index: u32) -> HeightOut {
    let tile = tiles[index];
    let header = terrain_texel(tile.base);
    let width = f32(header.x & 0xffffu) * bitcast<f32>(header.y) * tile.place.w;
    let low = (tile.place.xz - params.window.xy) / params.window.z - max(params.sun.xy, vec2<f32>(0.0)) - 1.01;
    let high = (tile.place.xz + width - params.window.xy) / params.window.z - min(params.sun.xy, vec2<f32>(0.0)) + 0.01;
    let at = select(low, high, vec2<bool>((corner & 1u) != 0u, corner > 1u)) / params.window.w;
    var out: HeightOut;
    out.clip = vec4<f32>(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0);
    out.tile = index;
    out.header = header;
    return out;
}

// A vertex as it draws, in the tile's own units.
fn corner_at(tile: Tile, header: vec4<u32>, place: vec2<u32>) -> TerrainCorner {
    let cells = header.x & 0xffffu;
    let texel = terrain_texel(tile.base + 1u + (place.y * (cells + 1u) + place.x) * header.w);
    let at = vec2<f32>(place);
    let share = morph_share(tile.fade.xy, tile.fade.zw, tile.floors, at * bitcast<f32>(header.y), at / f32(cells));
    return TerrainCorner(bitcast<f32>(texel.x) + bitcast<f32>(texel.y) * share, texel.z);
}

struct HeightTexel {
    @location(0) height: f32,
    // The highest of the tiles a stretch crosses stands.
    @builtin(frag_depth) depth: f32,
};

// The highest the tile's triangles stand over the texel's stretch. A line
// over them is straight between a cell's sides and its diagonal, so it is
// highest at one of those.
@fragment
fn fs_height(in: HeightOut) -> HeightTexel {
    let tile = tiles[in.tile];
    let header = in.header;
    let cells = i32(header.x & 0xffffu);
    // In cells: where the stretch starts, and how far it goes.
    let texel = params.window.z / (bitcast<f32>(header.y) * tile.place.w);
    let start = (params.window.xy - tile.place.xz) / (bitcast<f32>(header.y) * tile.place.w)
        + (place_of(vec2<i32>(in.clip.xy)) + 0.5) * texel;
    let way = params.sun.xy * texel;
    let fall = params.sun.z * params.window.z / tile.place.w;
    let forward = way >= vec2<f32>(0.0);
    let inverse = select(1.0 / way, vec2<f32>(1e30), abs(way) < vec2<f32>(1e-20));
    let lows = -start * inverse;
    let highs = (f32(cells) - start) * inverse;
    let enters = min(lows, highs);
    let leaves = max(lows, highs);
    var at = max(0.0, max(enters.x, enters.y));
    let end = min(1.0, min(leaves.x, leaves.y));
    if at > end {
        discard;
    }
    var cell = clamp(vec2<i32>(floor(start + way * at)), vec2<i32>(0), vec2<i32>(cells - 1));
    let near = vec2<u32>(cell);
    let a = corner_at(tile, header, near);
    let b = corner_at(tile, header, near + vec2<u32>(1u, 0u));
    let c = corner_at(tile, header, near + vec2<u32>(0u, 1u));
    let d = corner_at(tile, header, near + vec2<u32>(1u, 1u));
    var held = TerrainCell(vec4<f32>(a.height, b.height, c.height, d.height), vec4<u32>(a.bits, b.bits, c.bits, d.bits));
    var highest = MISSING;
    for (var walked = 0; walked < 2 * cells; walked++) {
        let exits = (vec2<f32>(cell + select(vec2<i32>(0), vec2<i32>(1), forward)) - start) * inverse;
        let leave = min(min(exits.x, exits.y), end);
        if (held.bits.x & TERRAIN_DRAWN) != 0u {
            // How far the stretch is from the diagonal where it enters and
            // where it leaves; between them it may cross.
            let enter_at = clamp(start + way * at - vec2<f32>(cell), vec2<f32>(0.0), vec2<f32>(1.0));
            let leave_at = clamp(start + way * leave - vec2<f32>(cell), vec2<f32>(0.0), vec2<f32>(1.0));
            let sides = vec2<f32>(cell_side(held, enter_at), cell_side(held, leave_at));
            let entered = cell_plane(held, sides.x > 0.0);
            let left = cell_plane(held, sides.y > 0.0);
            highest = max(highest, max(
                entered.x + dot(entered.yz, enter_at) - at * fall,
                left.x + dot(left.yz, leave_at) - leave * fall,
            ));
            if sides.x * sides.y < 0.0 {
                let share = sides.x / (sides.x - sides.y);
                let crossed = mix(enter_at, leave_at, share);
                highest = max(highest, entered.x + dot(entered.yz, crossed) - mix(at, leave, share) * fall);
            }
        }
        if leave >= end {
            break;
        }
        at = leave;
        let along_x = exits.x < exits.y;
        let ahead = select(forward.y, forward.x, along_x);
        cell += select(vec2<i32>(0, 1), vec2<i32>(1, 0), along_x) * select(-1, 1, ahead);
        if any(cell < vec2<i32>(0)) || any(cell >= vec2<i32>(cells)) {
            break;
        }
        let ends = cell_far_side(vec2<u32>(cell), along_x, ahead);
        held = cell_beside(held, corner_at(tile, header, ends[0]), corner_at(tile, header, ends[1]), along_x, ahead);
    }
    if highest < COVERED {
        discard;
    }
    let height = tile.place.y + highest * tile.place.w;
    return HeightTexel(height, depth_from_above(height));
}

// The atlas view's depth at `height`.
fn depth_from_above(height: f32) -> f32 {
    return clamp(1.0 - (params.depth.x - height) * params.depth.y, 0.0, 1.0);
}

// Between two heights; one that is missing takes no part.
fn between(a: f32, b: f32, share: f32) -> f32 {
    if min(a, b) < COVERED {
        return max(a, b);
    }
    return mix(a, b, share);
}

// The shadow at world (x, z) in the finest map from `first` that holds it.
// It is read back along the rays, where the lines' texels are: what shades
// there shades here, and it stands as much higher as the rays do. x: between
// the two lines beside the place; y: on the nearer one.
fn wider(world: vec2<f32>, first: u32) -> vec2<f32> {
    let sun = along(params.sun.xy);
    for (var level = first; level < u32(params.depth.w); level++) {
        let window = params.levels[level];
        let place = (world - window.xy) / window.z - 0.5;
        if all(place >= vec2<f32>(0.0)) && all(place <= vec2<f32>(window.w - 1.0)) {
            let at = along(place);
            // A place that is a texel's own, but for rounding, is read there.
            let column = select(ceil(at.x - 0.01), floor(at.x + 0.01), sun.x > 0.0);
            let back = (at.x - column) * sun.x;
            let row = clamp(at.y - back * sun.y - moved(i32(column)).y, 0.0, window.w - 1.0);
            let near = vec2<i32>(i32(column), i32(row));
            let next = vec2<i32>(near.x, min(near.y + 1, i32(window.w) - 1));
            let a = textureLoad(levels, along_texel(near), level, 0).x;
            let b = textureLoad(levels, along_texel(next), level, 0).x;
            let share = fract(row);
            return vec2<f32>(between(a, b, share), select(a, b, share > 0.5)) + back * window.z * params.sun.z;
        }
    }
    return vec2<f32>(MISSING);
}

@compute @workgroup_size(8, 8)
fn cs_march(@builtin(global_invocation_id) id: vec3<u32>) {
    let texel = vec2<i32>(id.xy);
    let here = textureLoad(marched, texel, 0).x;
    let line = along_texel(texel);
    let sun = along(params.sun.xy);
    let from_line = moved(line.x).x;
    var highest = here;
    for (var quarter = 1; quarter < 4; quarter++) {
        let texels = f32(quarter) * params.step.x;
        let column = line.x + i32(texels * sun.x);
        let far = vec2<i32>(column, line.y + i32(moved(column).x - from_line));
        var there: f32;
        if all(far >= vec2<i32>(0)) && all(far < vec2<i32>(i32(params.window.w))) {
            there = textureLoad(marched, along_texel(far), 0).x;
        } else {
            let place = place_of(texel) + 0.5 + params.sun.xy * texels;
            there = wider(params.window.xy + place * params.window.z, u32(params.depth.z)).x;
        }
        highest = max(highest, there - texels * params.window.z * params.sun.z);
    }
    textureStore(spread, id.xy, vec4<f32>(highest));
}

@vertex
fn vs_shadow(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u)) * 2.0 - 1.0, 0.0, 1.0);
}

// `step` toward the sun from the texel, so nothing shades itself.
@fragment
fn fs_shadow(@builtin(position) position: vec4<f32>) -> @builtin(frag_depth) f32 {
    // The tile's corner in the atlas is a whole number of tiles.
    let texel = vec2<u32>(position.xy) % vec2<u32>(u32(params.window.w));
    let world = params.window.xy + (vec2<f32>(texel) + 0.5) * params.window.z;
    let shadow = wider(world + params.step.xy, u32(params.depth.z)) - params.step.z;
    let line = along_texel(vec2<i32>(texel));
    let nearest = vec2<i32>(line.x, max(line.y - i32(round(moved(line.x).y)), 0));
    let ground = textureLoad(marched, along_texel(nearest), 0).x;
    if ground > shadow.y {
        return DEPTH_FAR;
    }
    return depth_from_above(shadow.x);
}
