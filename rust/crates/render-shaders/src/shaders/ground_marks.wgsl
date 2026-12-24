#define_import_path rusty::ground_marks

// Soft ground and the marks pressed into it (SOFT_GROUND; `svc_ground_marks`,
// render-wgpu `ground_marks.rs`). A soft ground is a layer lying some way
// deep over the ground: a heightfield's vertices are lifted by it, and a mark
// presses them back toward the ground, never below it. What lies on it by
// layer weight is summed in the vertex stage (`Soft`), so a fragment reads
// one interpolated ground however many of its layers are soft.
//
// The marks are runs of texels (`frame.ground_marks`):
// - the soft grounds, two texels each by id (`soft_add`), 0 the one that the
//   weather's snow is (`soft_snow`);
// - a table of the tiles, open addressing by `ground_hash`: a tile's place
//   over the ground, its level, and its first texel;
// - each tile: its cells' heights in tenths of a millimetre, below 0 pressed,
//   four across and two down to a texel, with the cells about it one deep,
//   then the same of its means over 2, 4 and on to 64 cells a side.

#import rusty::view::{frame, view_back}
#import rusty::types::{Part, Surface}
#import rusty::material::material
#import rusty::snow::{snow_depth, snow_texel}

@group(0) @binding(26) var ground_texels: texture_2d<u32>;

// render-wgpu `texel_runs::TEXELS_ACROSS`.
const GROUND_ACROSS: u32 = 4096u;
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

fn ground_texel(at: u32) -> vec4<u32> {
    return textureLoad(ground_texels, vec2<u32>(at % GROUND_ACROSS, at / GROUND_ACROSS), 0);
}

fn soft_add(sum: Soft, ground: u32, share: f32) -> Soft {
    let at = frame.ground_marks.x + ground * 2u;
    return Soft(
        sum.look + bitcast<vec4<f32>>(ground_texel(at)) * share,
        sum.depth + bitcast<vec4<f32>>(ground_texel(at + 1u)) * share,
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

// What of the soft ground a surface that no page says the way up of has: none
// on a wall or a ceiling, `up` its normal's up part.
fn soft_facing(soft: Soft, up: f32) -> Soft {
    let share = smoothstep(SOFT_FACES.x, SOFT_FACES.y, up);
    return Soft(soft.look * share, soft.depth * share);
}

// render-wgpu `ground_marks/meshes.rs`.
const SOFT_FACES: vec2<f32> = vec2<f32>(0.25, 0.5);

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
    return depth * (1.0 - smoothstep(LIFT_FADES.x, LIFT_FADES.y, distance(world, frame.camera.xyz)));
}

const LIFT_FADES: vec2<f32> = vec2<f32>(64.0, 128.0);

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
        let entry = ground_texel(table + place);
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
    let a = ground_texel(near + texel.x);
    var b = a;
    if last.x != texel.x {
        b = ground_texel(near + last.x);
    }
    var c = a;
    var d = b;
    if last.y != texel.y {
        c = ground_texel(far + texel.x);
        d = c;
        if last.x != texel.x {
            d = ground_texel(far + last.x);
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

// Marks in steps (`GroundMarksDescriptor::texels_per_metre`): each texel of
// the world over the ground is a column that a mark presses down by whole
// texels, and a pixel shows what its line of sight meets of them. A surface
// is drawn as if it had no marks, so the way goes down from it.
struct Stepped {
    // How much of the look the steps have: none where a pixel is about as
    // wide as one of them, 1 near the eye.
    share: f32,
    // How far across and down the screen, in pixels, the surface is that lies
    // over what the pixel meets.
    slide: vec2<f32>,
    // The middle of the column seen into, and how far down in it.
    middle: vec2<f32>,
    height: f32,
    // Which way a wall that it meets faces, and 0 of a column's top.
    face: vec2<f32>,
    // Where the sight meets it.
    met: vec3<f32>,
};
var<private> stepped: Stepped;

const STEPS_MOST: u32 = 40u;
// From how much of a step a pixel's width is on the steps ease away, and
// where they are gone.
const STEPS_EASE: vec2<f32> = vec2<f32>(0.4, 0.8);
// How far into a wall's own column its look is read, of a texel.
const STEPS_INTO: f32 = 0.02;

// How high the column whose middle is `middle` stands, metres: a whole number
// of `texels` to a metre.
fn column_height(middle: vec2<f32>, y: f32, soft: Soft, mean: u32, texels: f32) -> f32 {
    let at = ground_at(vec3<f32>(middle.x, y, middle.y));
    if at.base == 0u {
        return 0.0;
    }
    let marks = min(ground_held(ground_mean(at, mean), soft).x, 0.0);
    return max(round(marks * texels) / texels, -max(soft.depth.x - soft.depth.y, 0.0));
}

// Find `stepped` at a surface's `world`, whose normal is `normal` and which
// moves by `along` and `down` over the ground from one pixel to the next.
fn step_marks(world: vec3<f32>, normal: vec3<f32>, soft: Soft, along: vec2<f32>, down: vec2<f32>) {
    stepped.share = 0.0;
    stepped.met = world;
    stepped.slide = vec2<f32>(0.0);
    let whole = frame.ground_level.z;
    if whole <= 0.0 || soft.depth.w <= 0.002 || frame.ground_marks.y == 0u || normal.y < SOFT_FACES.x {
        return;
    }
    let wide = sqrt(length(along) * length(down)) * whole;
    stepped.share = 1.0 - smoothstep(STEPS_EASE.x, STEPS_EASE.y, wide);
#ifdef GROUND_STEPS
    // A patch has its depth where the look has none of the steps too: of
    // columns as wide as a pixel is.
    let texels = whole / exp2(ceil(log2(max(wide, 1.0))));
#else
    if stepped.share <= 0.0 {
        return;
    }
    let texels = whole;
#endif
    var sight = world - frame.camera.xyz;
    if frame.cluster_depth.w == 1.0 {
        sight = -view_back();
    }
    // How far the sight goes over the ground for each metre that it sinks
    // under the surface.
    let sinks = -dot(sight, normal) / normal.y;
    let way = sight.xz / max(sinks, 1e-3 * length(sight));
    let mean = min(u32(round(log2(max(frame.ground_grid.z / texels, 1.0)))), GROUND_MEANS);
    let ahead = select(vec2<f32>(-1.0), vec2<f32>(1.0), way >= vec2<f32>(0.0));
    let slow = max(abs(way), vec2<f32>(1e-6));
    var column = floor(world.xz * texels);
    // How far down the sight is as it leaves the column on either side.
    let edges = select(world.xz * texels - column, column + 1.0 - world.xz * texels, way >= vec2<f32>(0.0));
    var leaves = edges / texels / slow;
    let across = 1.0 / texels / slow;
    var deep = 0.0;
    var face = vec2<f32>(0.0);
    var height = column_height((column + 0.5) / texels, world.y, soft, mean, whole);
    for (var step = 0u; step < STEPS_MOST; step++) {
        let next = min(leaves.x, leaves.y);
        if -height <= next {
            break;
        }
        let aside = select(vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), leaves.x <= leaves.y);
        let beyond = column + ahead * aside;
        let stands = column_height((beyond + 0.5) / texels, world.y, soft, mean, whole);
        if -stands < next {
            face = -ahead * aside;
            deep = next;
            break;
        }
        column = beyond;
        height = stands;
        leaves += across * aside;
    }
    stepped.middle = (column + 0.5) / texels;
    stepped.face = face;
    var over = way * deep - face * (STEPS_INTO / texels);
    if all(face == vec2<f32>(0.0)) {
        deep = -height;
        over = way * deep;
        stepped.height = height;
    } else {
        // A wall is lit a texel at a time too.
        stepped.height = max(-(floor(deep * whole) + 0.5) / whole, height);
    }
    stepped.met = world + sight * (deep / max(sinks, 1e-3 * length(sight)));
    let turn = along.x * down.y - along.y * down.x;
    if abs(turn) > 1e-12 {
        stepped.slide = vec2<f32>(over.x * down.y - over.y * down.x, along.x * over.y - along.y * over.x) / turn;
    }
}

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
    let steps = stepped.share;
    if steps > 0.0 {
        marked_aside = stepped.middle - place.xz;
    }
#ifndef TERRAIN_PAGE
#ifndef GROUND_PATCH
    if steps <= 0.0 {
        marked_aside = marks_beside(place, soft.depth.x - soft.depth.y, mean);
    }
#endif
#endif
    place += vec3<f32>(marked_aside.x, 0.0, marked_aside.y);
    let at = ground_at(place);
    if at.base == 0u {
        return surface;
    }
    let read = ground_smooth(at, mean);
    var marks = ground_held(read, soft);
    if steps > 0.0 {
        marks.x = mix(marks.x, stepped.height, steps);
    }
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
    if steps > 0.0 {
        let face = select(n, vec3<f32>(stepped.face.x, 0.0, stepped.face.y), any(stepped.face != vec2<f32>(0.0)));
        normal = normalize(mix(normal, face, steps));
    }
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
