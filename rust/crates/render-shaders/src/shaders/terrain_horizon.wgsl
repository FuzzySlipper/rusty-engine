// How high the ground's shadow stands over each place, for a sun too low for
// its cascades (render-wgpu `terrain_horizon.rs`): square maps about the
// camera, each twice as wide as the one before, with as many texels.
//
// - `fs_height` draws the shown tiles' ground into one map from above, a
//   quad a tile, off their pages. Where no tile has ground it stays at
//   `MISSING`, which is neither ground nor open sky: it casts nothing.
// - `cs_march` spreads it away from the sun. The shadow over a place is the
//   highest of each place toward the sun less what the sun's rays fall on
//   the way. Each step takes the farther half from the map so far, so n
//   steps reach 2^n texels; past the map's edge it goes on in the wider one.
// - `fs_shadow` writes that into the map's tile of the shadow atlas, as the
//   depth of a view from above: lit is nearer than what is stored, as in
//   every other shadow layer.

#import rusty::terrain::{terrain_texel, TERRAIN_DRAWN, TERRAIN_FALLING}

const LEVELS: u32 = 8u;
const MISSING: f32 = -1.0e9;
// Below this a height is `MISSING`, or what was blended with it.
const COVERED: f32 = -1.0e8;

struct Params {
    // xy: the low corner of the map; z: a texel's width; w: texels across.
    window: vec4<f32>,
    // A step toward the sun: xy how far (a march: in texels, one of them
    // whole; the shadow: in world units), z how far the rays rise over it.
    step: vec4<f32>,
    // x: the highest the atlas view sees; y: 1 over how far down it sees;
    // z: the first map to look in past this one's edge; w: the maps drawn.
    depth: vec4<f32>,
    // Each map's window.
    levels: array<vec4<f32>, LEVELS>,
};

// A shown tile: x, y, z of its origin and its scale; its page's first texel.
struct Tile {
    place: vec4<f32>,
    page: vec4<u32>,
};

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> tiles: array<Tile>;
@group(0) @binding(2) var marched: texture_2d<f32>;
@group(0) @binding(3) var levels: texture_2d_array<f32>;
@group(0) @binding(4) var spread: texture_storage_2d<r32float, write>;

struct HeightOut {
    @builtin(position) clip: vec4<f32>,
    // The place in the tile's cells.
    @location(0) cell: vec2<f32>,
    @location(1) @interpolate(flat) tile: u32,
};

@vertex
fn vs_height(@builtin(vertex_index) corner: u32, @builtin(instance_index) index: u32) -> HeightOut {
    let tile = tiles[index];
    let header = terrain_texel(tile.page.x);
    let cells = f32(header.x & 0xffffu);
    let across = vec2<f32>(f32(corner & 1u), f32(corner >> 1u));
    let world = tile.place.xz + across * cells * bitcast<f32>(header.y) * tile.place.w;
    let at = (world - params.window.xy) / (params.window.z * params.window.w);
    var out: HeightOut;
    out.clip = vec4<f32>(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0);
    out.cell = across * cells;
    out.tile = index;
    return out;
}

// The ground there, on the triangle the tile draws.
@fragment
fn fs_height(in: HeightOut) -> @location(0) f32 {
    let tile = tiles[in.tile];
    let base = tile.page.x;
    let header = terrain_texel(base);
    let cells = header.x & 0xffffu;
    let stride = header.w;
    let cell = min(vec2<u32>(max(in.cell, vec2<f32>(0.0))), vec2<u32>(cells - 1u));
    let f = in.cell - vec2<f32>(cell);
    let row = (cells + 1u) * stride;
    let at = base + 1u + cell.y * row + cell.x * stride;
    let near = terrain_texel(at);
    if (near.z & TERRAIN_DRAWN) == 0u {
        discard;
    }
    let a = bitcast<f32>(near.x);
    let b = bitcast<f32>(terrain_texel(at + stride).x);
    let c = bitcast<f32>(terrain_texel(at + row).x);
    let d = bitcast<f32>(terrain_texel(at + row + stride).x);
    var height: f32;
    if (near.z & TERRAIN_FALLING) != 0u {
        height = select(a + (d - c) * f.x + (c - a) * f.y, a + (b - a) * f.x + (d - b) * f.y, f.x > f.y);
    } else {
        height = select(a + (b - a) * f.x + (c - a) * f.y, d + (c - d) * (1.0 - f.x) + (b - d) * (1.0 - f.y), f.x + f.y > 1.0);
    }
    return tile.place.y + height * tile.place.w;
}

// Between two heights; one that is missing takes no part.
fn between(a: f32, b: f32, share: f32) -> f32 {
    if min(a, b) < COVERED {
        return max(a, b);
    }
    return mix(a, b, share);
}

// The shadow at world (x, z) in the finest map from `first` that holds it.
fn wider(world: vec2<f32>, first: u32) -> f32 {
    for (var level = first; level < u32(params.depth.w); level++) {
        let window = params.levels[level];
        let at = (world - window.xy) / window.z - 0.5;
        if all(at >= vec2<f32>(0.0)) && all(at <= vec2<f32>(window.w - 1.0)) {
            let low = vec2<u32>(at);
            let high = min(low + 1u, vec2<u32>(u32(window.w) - 1u));
            let f = at - vec2<f32>(low);
            return between(
                between(textureLoad(levels, low, level, 0).x, textureLoad(levels, vec2<u32>(high.x, low.y), level, 0).x, f.x),
                between(textureLoad(levels, vec2<u32>(low.x, high.y), level, 0).x, textureLoad(levels, high, level, 0).x, f.x),
                f.y,
            );
        }
    }
    return MISSING;
}

@compute @workgroup_size(8, 8)
fn cs_march(@builtin(global_invocation_id) id: vec3<u32>) {
    let across = u32(params.window.w);
    let here = textureLoad(marched, id.xy, 0).x;
    let q = vec2<f32>(id.xy) + params.step.xy;
    var there: f32;
    if all(q >= vec2<f32>(0.0)) && all(q <= vec2<f32>(params.window.w - 1.0)) {
        let low = vec2<u32>(q);
        let high = min(low + 1u, vec2<u32>(across - 1u));
        let f = q - vec2<f32>(low);
        // The step is whole along one axis.
        let far = select(vec2<u32>(low.x, high.y), vec2<u32>(high.x, low.y), f.x > 0.0);
        there = between(textureLoad(marched, low, 0).x, textureLoad(marched, far, 0).x, max(f.x, f.y));
    } else {
        there = wider(params.window.xy + (q + 0.5) * params.window.z, u32(params.depth.z));
    }
    textureStore(spread, id.xy, vec4<f32>(max(here, there - params.step.z)));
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
    return clamp((params.depth.x - shadow) * params.depth.y, 0.0, 1.0);
}
