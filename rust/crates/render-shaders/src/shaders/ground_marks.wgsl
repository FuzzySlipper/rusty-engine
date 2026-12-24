#define_import_path rusty::ground_marks

// Soft ground and the marks pressed into it (SOFT_GROUND; `svc_ground_marks`,
// render-wgpu `ground_marks.rs`). A soft ground is a layer lying some way
// deep over the ground: a heightfield's vertices are lifted by it, and a mark
// presses them back toward the ground, never below it. What lies on it by
// layer weight is summed in the vertex stage (`Soft`), so a fragment reads
// one interpolated ground however many of its layers are soft.
//
// The marks are runs of texels in the terrain pages (`frame.ground_marks`):
// - the soft grounds, two texels each by id (`soft_add`), 0 the one that the
//   weather's snow is (`soft_snow`);
// - a table of the tiles, open addressing by `ground_hash`: a tile's place
//   over the ground, its level, and its first texel;
// - each tile: its cells' heights in tenths of a millimetre, below 0 pressed,
//   four across and two down to a texel, with the cells about it one deep,
//   then the same of its means over 2, 4 and on to 64 cells a side.

#import rusty::view::frame
#import rusty::terrain::terrain_texel
#import rusty::types::{Part, Surface}
#import rusty::material::material
#import rusty::snow::{snow_depth, snow_texel}

// `svc_ground_marks::TILE_CELLS`, as a shift, and the means of it kept.
const GROUND_TILE_BITS: u32 = 6u;
const GROUND_MEANS: u32 = 6u;
// The places a tile may be from its own in the table (`ground_marks.rs`).
const GROUND_PROBES: u32 = 8u;
const GROUND_LOOKS: u32 = 16u;
const GROUND_STEP: f32 = 0.0001;

// The soft grounds at a place, each by its share of the surface there.
struct Soft {
    // How a mark pressed all the way in looks: rgb its colour as a share of
    // the ground's own, a its roughness.
    look: vec4<f32>,
    // Metres: x how deep it lies, y the least of that a mark leaves, z the
    // depth left under which water stands; w its share.
    depth: vec4<f32>,
};

fn soft_add(sum: Soft, ground: u32, share: f32) -> Soft {
    let at = frame.ground_marks.x + ground * 2u;
    return Soft(
        sum.look + bitcast<vec4<f32>>(terrain_texel(at)) * share,
        sum.depth + bitcast<vec4<f32>>(terrain_texel(at + 1u)) * share,
    );
}

// The soft ground a material's terrain layer has (`material.soft`), 0 for
// none.
fn layer_ground(layer: u32) -> u32 {
    return (material.soft[(layer >> 3u) & 3u] >> ((layer & 7u) * 4u)) & 15u;
}

// The soft ground of a surface with no layers.
fn soft_whole() -> Soft {
    let ground = layer_ground(0u);
    let none = Soft(vec4<f32>(0.0), vec4<f32>(0.0));
    if ground == 0u || frame.ground_marks.y == 0u {
        return none;
    }
    return soft_add(none, ground, 1.0);
}

// The soft ground of a layered surface: its sixteen weights, a byte each, and
// its part's palette.
fn soft_layers(weights: vec4<u32>, palette: vec4<u32>) -> Soft {
    var sum = Soft(vec4<f32>(0.0), vec4<f32>(0.0));
    if frame.ground_marks.y == 0u {
        return sum;
    }
    for (var slot = 0u; slot < 16u; slot++) {
        let byte = (slot & 3u) * 8u;
        let weight = (weights[slot >> 2u] >> byte) & 255u;
        if weight == 0u {
            continue;
        }
        let ground = layer_ground((palette[slot >> 2u] >> byte) & 255u);
        if ground != 0u {
            sum = soft_add(sum, ground, f32(weight) / 255.0);
        }
    }
    return sum;
}

// With the weather's snow, where that is soft ground too
// (`GroundMarksDescriptor::snow`), over what else lies at `world`, whose
// normal's up part is `up`. It lies as under an open sky: a view's depth is
// drawn before what could tell of a shelter.
fn soft_snow(sum: Soft, world: vec3<f32>, up: f32) -> Soft {
    if frame.weather.z <= 0.0 || frame.ground_marks.y == 0u {
        return sum;
    }
    let share = snow_depth(snow_texel(world), up);
    if share <= 0.0 {
        return sum;
    }
    return soft_add(sum, 0u, share);
}

// How far soft ground lifts a heightfield at `world`: it lies its whole depth
// near the eye and eases to nothing away from it.
fn ground_lift(depth: f32, world: vec3<f32>) -> f32 {
    return depth * (1.0 - smoothstep(frame.ground_level.z, frame.ground_level.w, distance(world, frame.camera.xyz)));
}

fn ground_hash(tile: vec2<i32>, level: i32) -> u32 {
    let h = (bitcast<u32>(tile.x) * 0x9e3779b1u) ^ (bitcast<u32>(tile.y) * 0x85ebca77u)
        ^ (bitcast<u32>(level) * 0xc2b2ae3du);
    return h ^ (h >> 15u);
}

// Where on the grid a place stands: its tile, its first texel there (0:
// nothing is marked), and its place in it, in cells.
struct GroundAt {
    base: u32,
    cell: vec2<f32>,
};

fn ground_at(world: vec3<f32>) -> GroundAt {
    let grid = frame.ground_marks;
    if grid.y == 0u {
        return GroundAt(0u, vec2<f32>(0.0));
    }
    let cells = (world.xz - frame.ground_grid.xy) * frame.ground_grid.z;
    let size = f32(1u << GROUND_TILE_BITS);
    let away = floor(cells / size);
    let tile = bitcast<vec2<i32>>(grid.zw) + vec2<i32>(away);
    let level = i32(floor((world.y - frame.ground_level.x) * frame.ground_grid.w));
    let table = grid.x + GROUND_LOOKS;
    var place = ground_hash(tile, level) & (grid.y - 1u);
    for (var probe = 0u; probe < GROUND_PROBES; probe++) {
        let entry = terrain_texel(table + place);
        if entry.w == 0u {
            break;
        }
        if all(bitcast<vec3<i32>>(entry.xyz) == vec3<i32>(tile, level)) {
            return GroundAt(entry.w, clamp(cells - away * size, vec2<f32>(0.0), vec2<f32>(size - 1e-3)));
        }
        place = (place + 1u) & (grid.y - 1u);
    }
    return GroundAt(0u, vec2<f32>(0.0));
}

// A row of three cells from column `column` on, of the eight that two texels
// side by side have there.
fn ground_row(words: vec4<u32>, column: u32) -> vec3<f32> {
    let at = vec3<u32>(column, column + 1u, column + 2u);
    let halves = vec3<u32>(words[at.x >> 1u], words[at.y >> 1u], words[at.z >> 1u])
        >> ((at & vec3<u32>(1u)) * 16u);
    return vec3<f32>(bitcast<vec3<i32>>(halves << vec3<u32>(16u)) >> vec3<u32>(16u));
}

// The marks in the tile at `at`, of its means over `1 << mean` cells: how
// high they stand (x, metres) and how that rises along x and z (yz), by a
// quadratic B-spline over three cells each way, four texels.
fn ground_mean(at: GroundAt, mean: u32) -> vec3<f32> {
    // Each table of means follows the finer one's.
    var first = at.base;
    for (var finer = 0u; finer < mean; finer++) {
        let side = (1u << (GROUND_TILE_BITS - finer)) + 2u;
        first += ((side + 3u) >> 2u) * ((side + 1u) >> 1u);
    }
    let across = ((1u << (GROUND_TILE_BITS - mean)) + 5u) >> 2u;
    let width = f32(1u << mean);
    let place = at.cell / width;
    let low = floor(place);
    let part = place - low;
    let cell = vec2<u32>(low);
    let texel = cell >> vec2<u32>(2u, 1u);
    let last = (cell + vec2<u32>(2u)) >> vec2<u32>(2u, 1u);
    let near = first + texel.y * across;
    let far = first + last.y * across;
    let a = terrain_texel(near + texel.x);
    var b = a;
    if last.x != texel.x {
        b = terrain_texel(near + last.x);
    }
    var c = a;
    var d = b;
    if last.y != texel.y {
        c = terrain_texel(far + texel.x);
        d = c;
        if last.x != texel.x {
            d = terrain_texel(far + last.x);
        }
    }
    let column = cell.x & 3u;
    let odd = (cell.y & 1u) != 0u;
    let upper = ground_row(vec4<u32>(a.xy, b.xy), column);
    let lower = ground_row(vec4<u32>(a.zw, b.zw), column);
    let under = ground_row(vec4<u32>(c.xy, d.xy), column);
    // An even row's three are a texel's two and the next one's first.
    let rows = mat3x3<f32>(
        select(upper, lower, odd),
        select(lower, under, odd),
        select(under, ground_row(vec4<u32>(c.zw, d.zw), column), odd),
    );
    let back = vec2<f32>(1.0) - part;
    let middle = part * back + 0.5;
    let along = vec3<f32>(0.5 * back.x * back.x, middle.x, 0.5 * part.x * part.x);
    let down = vec3<f32>(0.5 * back.y * back.y, middle.y, 0.5 * part.y * part.y);
    let along_rise = vec3<f32>(-back.x, back.x - part.x, part.x);
    let down_rise = vec3<f32>(-back.y, back.y - part.y, part.y);
    let heights = along * rows;
    let rises = along_rise * rows;
    let slope = frame.ground_grid.z / width;
    return vec3<f32>(dot(heights, down), dot(rises, down) * slope, dot(heights, down_rise) * slope) * GROUND_STEP;
}

// The marks where `at` is, smoothed over cells `1 << mean` wide.
fn ground_smooth(at: GroundAt, mean: f32) -> vec3<f32> {
    if at.base == 0u {
        return vec3<f32>(0.0);
    }
    let held = clamp(mean, 0.0, f32(GROUND_MEANS));
    let finer = u32(held);
    let marks = ground_mean(at, finer);
    let share = held - f32(finer);
    if share < 0.02 {
        return marks;
    }
    return mix(marks, ground_mean(at, finer + 1u), share);
}

// A mark held to the soft ground it is in: it goes no lower than that leaves
// it, where its bottom lies as the ground does.
fn ground_held(marks: vec3<f32>, soft: Soft) -> vec3<f32> {
    let room = max(soft.depth.x - soft.depth.y, 0.0);
    // A rim is of what lies there, so it thins with it.
    let thin = saturate(room * 20.0);
    let height = select(marks.x, marks.x * thin, marks.x > 0.0);
    // Its edge onto the hard ground is a little round.
    let over = height + room;
    let round = min(0.01, room * 0.25);
    if over <= -round {
        return vec3<f32>(-room, 0.0, 0.0);
    }
    if over < round {
        let eased = (over + round) * (over + round) / (4.0 * max(round, 1e-5));
        return vec3<f32>(eased - room, marks.yz * ((over + round) / (2.0 * max(round, 1e-5))));
    }
    return vec3<f32>(height, marks.yz * select(1.0, thin, marks.x > 0.0));
}

// How far aside of a surface that is drawn flat, over the ground, its marks
// are met: down the line of sight, for as deep as they go.
fn marks_beside(world: vec3<f32>, room: f32, mean: f32) -> vec2<f32> {
    let sight = world - frame.camera.xyz;
    if frame.cluster_depth.w == 1.0 || sight.y > -0.02 * length(sight) || mean > 3.0 {
        return vec2<f32>(0.0);
    }
    let way = sight.xz / -sight.y;
    let deepest = min(room, SIGHT_REACH / max(length(way), 1e-3));
    let level = min(u32(mean + 0.5), GROUND_MEANS);
    // How far the sight is over the marks, before and after each step.
    var over = 0.0;
    var down = 0.0;
    for (var step = 1u; step <= SIGHT_STEPS; step++) {
        let next = deepest * f32(step) / f32(SIGHT_STEPS);
        let at = ground_at(world + vec3<f32>(way.x, 0.0, way.y) * next);
        var height = 0.0;
        if at.base != 0u {
            height = ground_mean(at, level).x;
        }
        let clear = -next - height;
        if clear <= 0.0 {
            down += (next - down) * saturate(over / max(over - clear, 1e-5));
            return way * down;
        }
        over = clear;
        down = next;
    }
    return way * down;
}

const SIGHT_STEPS: u32 = 6u;
const SIGHT_REACH: f32 = 0.6;

// What the light over a surface with marks has to know of them: its soft
// ground (a depth of 0 is none), how high it stands in it, how wide a pixel
// reads, and how far aside its marks are met.
var<private> marked_depth: vec4<f32>;
var<private> marked_height: f32;
var<private> marked_mean: f32;
var<private> marked_aside: vec2<f32>;

// A surface with the marks pressed into its soft ground. `wide`: how far
// apart the pixels about it are over the ground, metres.
fn marked(surface: Surface, soft: Soft, wide: f32) -> Surface {
    marked_depth = vec4<f32>(0.0);
    if soft.depth.w <= 0.002 || frame.ground_marks.y == 0u {
        return surface;
    }
    let mean = log2(max(wide * frame.ground_grid.z, 1.0));
    var place = surface.world_position;
    marked_aside = vec2<f32>(0.0);
#ifndef TERRAIN_PAGE
    marked_aside = marks_beside(place, soft.depth.x - soft.depth.y, mean);
    place += vec3<f32>(marked_aside.x, 0.0, marked_aside.y);
#endif
    let at = ground_at(place);
    if at.base == 0u {
        return surface;
    }
    let read = ground_smooth(at, mean);
    let marks = ground_held(read, soft);
    marked_depth = soft.depth;
    marked_height = marks.x;
    marked_mean = mean;
    let share = soft.depth.w;
    let room = max(soft.depth.x - soft.depth.y, 1e-3);
    var out = surface;
    // The relief: a rise of the surface along x and z leans its normal back.
    let n = surface.normal;
    let up = max(n.y, 0.05);
    var normal = normalize(vec3<f32>(n.x, n.y, n.z) - vec3<f32>(marks.y, 0.0, marks.z) * up);
    // Trodden ground: the look of it by how far it is pressed.
    let pressed = smoothstep(0.05, 0.6, -marks.x / room) * min(share * 1.5, 1.0);
    let look = soft.look / max(share, 1e-3);
    out.base = vec4<f32>(surface.base.rgb * mix(vec3<f32>(1.0), look.rgb, pressed), surface.base.a);
    out.roughness = mix(surface.roughness, min(surface.roughness, look.a), pressed);
    // Less of the sky is seen from in a mark: the ground about it, a hand's
    // breadth off, stands over it.
    let about = ground_smooth(at, max(mean, 2.5)).x;
    out.occlusion = surface.occlusion * (1.0 - 0.65 * saturate((about - marks.x) * 6.0));
    // Water stands in what is left less deep than its level.
    let left = soft.depth.x + marks.x;
    let water = soft.depth.z;
    if water > 0.0 && marks.x < 0.0 {
        let wet = share * smoothstep(-0.006, 0.004, water - left) * smoothstep(0.9, 0.97, n.y);
        out.base = vec4<f32>(out.base.rgb * mix(1.0, 0.45, wet), out.base.a);
        out.roughness = mix(out.roughness, 0.06, wet);
        normal = normalize(mix(normal, vec3<f32>(0.0, 1.0, 0.0), wet));
        out.metalness *= 1.0 - wet;
    }
    out.normal = normal;
    return out;
}

// The steps a mark's own shadow takes toward the light, and how far a mark's
// reaches at most, metres.
const MARK_SHADOW_STEPS: u32 = 6u;
const MARK_SHADOW_REACH: f32 = 1.5;

// The share of a light from `toward` that the marks about a marked surface
// at `position` let onto it: how the ground beside it stands over the way to
// the light, followed in lengthening steps and read more smoothly the farther
// it is, so the edge softens with distance.
fn marks_light(position: vec3<f32>, toward: vec3<f32>) -> f32 {
    if marked_depth.w <= 0.0 || toward.y <= 0.0 || marked_mean > 3.0 {
        return 1.0;
    }
    let level = length(toward.xz);
    if level < 1e-3 {
        return 1.0;
    }
    let rise = toward.y / level;
    let along = toward.xz / level;
    // Nothing stands higher than a rim does.
    let over = marked_depth.x * 0.6 - marked_height;
    let reach = min(over / rise, MARK_SHADOW_REACH);
    let cell = 1.0 / frame.ground_grid.z;
    if reach <= cell {
        return 1.0;
    }
    var light = 1.0;
    let ratio = pow(reach / cell, 1.0 / f32(MARK_SHADOW_STEPS - 1u));
    var away = cell;
    for (var step = 0u; step < MARK_SHADOW_STEPS; step++) {
        let beside = marked_aside + along * away;
        let place = position + vec3<f32>(beside.x, 0.0, beside.y);
        let at = ground_at(place);
        if at.base != 0u {
            let mean = max(log2(max(away * 0.3 / cell, 1.0)), marked_mean);
            let stands = ground_mean(at, min(u32(mean + 0.5), GROUND_MEANS)).x - marked_height;
            let clear = away * rise - stands;
            light = min(light, saturate(0.5 + clear / (0.35 * away * rise + 0.004)));
        }
        away *= ratio;
    }
    // Where a pixel covers several cells the shadow is a share of it.
    return mix(light, 1.0, saturate(marked_mean - 2.0));
}

// A low plant that sinks under snow (a scatter copy whose vertex is at
// `world`) is trodden down with the ground it grows from, at `root`.
const TRODDEN: f32 = 0.85;

fn trodden(world: vec3<f32>, root: vec3<f32>) -> vec3<f32> {
    let at = ground_at(root);
    if at.base == 0u {
        return world;
    }
    let down = TRODDEN * smoothstep(0.008, 0.05, -ground_mean(at, 2u).x);
    return vec3<f32>(world.x, mix(world.y, root.y, down), world.z);
}
