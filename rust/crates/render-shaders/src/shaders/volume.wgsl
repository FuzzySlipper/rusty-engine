#define_import_path rusty::volume

// Voxel volumes drawn by walking their cells (render-wgpu `volumes.rs`).
//
// A volume draws the box around its solid cells. Each fragment of it is a
// ray, which walks the grid to the first solid cell: 16-cell tiles, 4-cell
// bricks and cells, stepping over what is empty at each size. The depth it
// writes is the hit's, so a volume meets the rest of the scene, and shadows
// it, as the shape its cells make.
//
// Everything here is in cells of the volume: cell c fills [c, c + 1), so a
// point on the face between two cells is in the higher one.
//
// Where a ray crosses two or three faces at once it crosses x first, then y,
// then z. The rule holds at every size of step, so a ray visits the same
// cells whatever is empty around them, and a ray through an edge always
// passes through a cell that touches both sides of it: a wall one cell thick
// has no holes.

#import rusty::depth::{DEPTH_NEAR, near_plane}
#import rusty::eye::projection_eye

// Rows of four words, ROWS_ACROSS to a line (`volume_row`): a texture, since
// the world pass binds as many storage buffers as WebGPU allows already.
//
// The first row's x is where the material rows start. Then, for each volume,
// a row per 64^3 macro cell (4x4x4 tiles), a block of 64 tile rows per
// non-empty macro cell, and a row per palette entry (`VolumeGrid`):
// - a macro cell: x the first row of its 64 tile rows, or NO_SLOT when empty.
// - a tile: x its slot in the textures below, or NO_SLOT when it is empty; yz
//   a bit for each of its 64 bricks that has a solid cell; w is NO_SLOT when
//   all entries fit in a byte, a tile-local 8-bit palette descriptor when
//   LOCAL_PALETTE_TAG is set (`cell_entry`), or a second slot with high bytes.
// - a palette entry: xyz the material row of each face (+X, -X, +Y, -Y, +Z,
//   -Z), 16 bits each; w its quarter turns, two bits, then its kind
//   (`see_through_kind`).
//
// `volume_bricks` and `volume_cells` are 2D texture arrays (`SLOTS_ACROSS_X`
// by `SLOTS_ACROSS_Y` slots per layer, z slices unrolled along y) to avoid 3D
// texture copy limits and grow across array layers.
//
// What draws a volume binds them in group 1, in place of a material. A pass
// that traces rays (RAY_TRACE) has other things there and meets any volume,
// so it has them beside the ray scene, in group 4 (`rusty::ray`). A draw of one
// material's faces (MATERIAL_CELLS) has the material there, and those of these
// that find a face after the faces the view kept, in group 2.
#ifdef RAY_TRACE
@group(4) @binding(11) var volume_rows: texture_2d<u32>;
@group(4) @binding(12) var volume_bricks: texture_2d_array<u32>;
@group(4) @binding(13) var volume_cells: texture_2d_array<u32>;
#else
#ifdef MATERIAL_CELLS
@group(2) @binding(7) var volume_rows: texture_2d<u32>;
@group(2) @binding(8) var volume_bricks: texture_2d_array<u32>;
@group(2) @binding(9) var volume_cells: texture_2d_array<u32>;
#else
@group(1) @binding(0) var volume_rows: texture_2d<u32>;
@group(1) @binding(1) var volume_bricks: texture_2d_array<u32>;
@group(1) @binding(2) var volume_cells: texture_2d_array<u32>;
#endif
#endif

const NO_SLOT: u32 = 0xffffffffu;
// Rows across `volume_rows`, a power of two (render-wgpu
// `volumes::ROWS_ACROSS`).
const ROWS_ACROSS: u32 = 1024u;
// `tile.w` tag for a tile-local 8-bit palette stored in `volume_rows`.
const LOCAL_PALETTE_TAG: u32 = 0x80000000u;
const LOCAL_PALETTE_BASE: u32 = 0x003fffffu;

fn volume_row(index: u32) -> vec4<u32> {
    return textureLoad(volume_rows, vec2<u32>(index % ROWS_ACROSS, index / ROWS_ACROSS), 0);
}

// Beyond any crossing: the time a ray that does not move along an axis
// crosses a face of it.
const NEVER: f32 = 1e30;

// More than a hit's depth is out by, and the share of it more than it is out
// by under a perspective, whose far depths are fine.
const DEPTH_HAIR: f32 = 1e-6;
const DEPTH_HAIR_SHARE: f32 = 1e-5;

// The axis of a hit on the solid cell the ray started inside.
const NO_AXIS: u32 = 3u;

// Whether what is compiled may draw a volume with cells that can be seen
// through (`VolumeGrid.see_through`): the parts of such volumes, and rays,
// which meet any volume.
#ifdef SEEN_THROUGH
const MAY_SEE_THROUGH: bool = true;
#else
#ifdef RAY_TRACE
const MAY_SEE_THROUGH: bool = true;
#else
const MAY_SEE_THROUGH: bool = false;
#endif
#endif

// A volume's part as it is packed in its row's `palette` (render-wgpu
// `volumes::part_words`).
struct VolumeGrid {
    // The volume's first tile row, and its tiles along x and y.
    tiles: u32,
    across: vec2<u32>,
    // Its first palette row.
    palette: u32,
    // How dark the corners between its cells are, 0 to 1.
    corner_occlusion: f32,
    // The box around its solid cells, `high` past the last.
    low: vec3<i32>,
    high: vec3<i32>,
    // A ray may go on through some of its cells (`volume_next`).
    see_through: bool,
    // How wide a cell is to its materials' pictures: 1, or half as wide.
    tile: f32,
};

fn unpack_cell(word: u32) -> vec3<i32> {
    return vec3<i32>(vec3<u32>(word, word >> 10u, word >> 20u) & vec3<u32>(0x3ffu));
}

fn volume_grid(words: vec4<u32>) -> VolumeGrid {
    return VolumeGrid(
        words.x & 0x3fffffu,
        (vec2<u32>(words.x >> 22u, words.x >> 26u) & vec2<u32>(0xfu)) + 1u,
        words.y & 0xffffffu,
        f32(words.y >> 24u) / 255.0,
        unpack_cell(words.z),
        unpack_cell(words.w) + 1,
        (words.z & 0x40000000u) != 0u,
        select(1.0, 0.5, (words.z >> 31u) != 0u),
    );
}

// The box as the rasterizer sees it -----------------------------------------

// A model matrix taking cells of `size` to their offset from `eye`: the large
// coordinates of the two cancel before anything is multiplied by them.
fn cells_from(model: mat4x4<f32>, size: f32, eye: vec3<f32>) -> mat4x4<f32> {
    return mat4x4<f32>(model[0] * size, model[1] * size, model[2] * size, vec4<f32>(model[3].xyz - eye, 1.0));
}

// How far in front of the near plane all of the box is, through the rows of
// cells to clip space: 0 or less where the plane cuts it.
fn box_clearance(grid: VolumeGrid, rows: mat4x4<f32>) -> f32 {
    let low = vec3<f32>(grid.low);
    let high = vec3<f32>(grid.high);
    let beyond = near_plane(rows[2], rows[3]);
    return dot(beyond, vec4<f32>((low + high) * 0.5, 1.0)) - dot(abs(beyond.xyz), (high - low) * 0.5);
}

// The one depth all of a box draws at, seen from `eye` (`VolumeCorner`): a hair
// nearer than its nearest corner, or the near plane's where that cuts it.
fn box_depth(grid: VolumeGrid, rows: mat4x4<f32>, eye: vec4<f32>) -> f32 {
    if box_clearance(grid, rows) <= 0.0 {
        return DEPTH_NEAR;
    }
    let low = vec3<f32>(grid.low);
    let high = vec3<f32>(grid.high);
    let middle = vec4<f32>((low + high) * 0.5, 1.0);
    let half = (high - low) * 0.5;
    // The nearest corner has the least w and the most z.
    let w = dot(rows[3], middle) - dot(abs(rows[3].xyz), half);
    let z = dot(rows[2], middle) + dot(abs(rows[2].xyz), half);
    let hair = select(DEPTH_HAIR, z / w * DEPTH_HAIR_SHARE, eye.w > 0.0);
    return min(z / w + hair, DEPTH_NEAR);
}

// A corner of the box a volume draws, and what its fragments need to find
// their rays.
struct VolumeCorner {
    clip: vec4<f32>,
    // The corner: interpolated, a point every fragment's ray passes through.
    point: vec3<f32>,
    // Where every ray comes from: a point (w 1), or minus the direction all
    // of them share (w 0) under an orthographic view.
    eye: vec4<f32>,
};

// A vertex of the unit cube (`corner` within half a unit, `normal` its
// face's) as a corner of the volume's box, seen through `to_clip`.
//
// Each ray must raise one fragment. Where the whole box is in front of the
// near plane its faces toward the eye do; where the plane cuts it, or the eye
// is inside, those faces are cut away and the faces turned from the eye do.
// The other faces draw nothing. All of them draw at one depth (`box_depth`): so
// neither plane clips the box, and no fragment writes a depth nearer than it
// was drawn at. That promise (EARLY_DEPTH) lets the GPU drop a fragment
// behind what is drawn already before it walks.
fn volume_corner(grid: VolumeGrid, corner: vec3<f32>, normal: vec3<f32>, to_clip: mat4x4<f32>) -> VolumeCorner {
    let low = vec3<f32>(grid.low);
    let high = vec3<f32>(grid.high);
    var out: VolumeCorner;
    out.point = select(low, high, corner > vec3<f32>(0.0));
    out.eye = projection_eye(to_clip);
    let rows = transpose(to_clip);
    let toward_eye = dot(normal, out.eye.xyz - out.eye.w * out.point) > 0.0;
    if toward_eye == (box_clearance(grid, rows) > 0.0) {
        let clip = to_clip * vec4<f32>(out.point, 1.0);
        out.clip = vec4<f32>(clip.xy, box_depth(grid, rows, out.eye) * clip.w, clip.w);
    } else {
        out.clip = vec4<f32>(2.0, 2.0, 0.0, 1.0);
    }
    return out;
}

// Rays -----------------------------------------------------------------------

// The direction of the ray through `point` from `eye` (`VolumeCorner`).
fn volume_direction(point: vec3<f32>, eye: vec4<f32>) -> vec3<f32> {
    return point * eye.w - eye.xyz;
}

// When the ray through `point` along `direction` crosses the near plane, the
// zero of `beyond` (`rusty::depth::near_plane`, from cells). It starts there.
fn near_crossing(point: vec3<f32>, direction: vec3<f32>, beyond: vec4<f32>) -> f32 {
    return -dot(beyond, vec4<f32>(point, 1.0)) / dot(beyond.xyz, direction);
}

// The volume as far as that ray sees at the time `end`: its box ends just past
// the cell the ray is in then, so the walk does.
fn volume_until(grid: VolumeGrid, point: vec3<f32>, direction: vec3<f32>, end: f32) -> VolumeGrid {
    let last = vec3<i32>(floor(clamp(point + direction * end, vec3<f32>(-2.0), vec3<f32>(1024.0))));
    let climbs = direction >= vec3<f32>(0.0);
    var out = grid;
    out.low = select(max(grid.low, last - 1), grid.low, climbs);
    out.high = select(grid.high, min(grid.high, last + 2), climbs);
    return out;
}

struct VolumeHit {
    // Whether the ray met a solid cell.
    found: bool,
    cell: vec3<i32>,
    // The axis of the face it entered the cell by, or NO_AXIS for a ray that
    // started inside it and does not see out.
    axis: u32,
    // -1 or 1: the way the face looks along the axis.
    side: f32,
    // Where, along `direction` from `point`.
    time: f32,
    point: vec3<f32>,
    // The cell's palette entry.
    entry: u32,
    // It met the face from inside the cell, on its way out (`volume_next`).
    back: bool,
    // It went on through a blended face before (`rusty::volume_material`
    // `volume_see`), whether it then met one that stops it or not.
    through: bool,
};

// A ray ready to be walked: `inverse` is one over its direction, and `ahead`
// is 1 along the axes it climbs, 0 along those it descends. An axis it does
// not move along climbs from the middle of its cell and never gets there.
struct Walk {
    origin: vec3<f32>,
    direction: vec3<f32>,
    inverse: vec3<f32>,
    step: vec3<i32>,
    ahead: vec3<i32>,
};

fn walk_along(point: vec3<f32>, direction: vec3<f32>) -> Walk {
    let still = abs(direction) < vec3<f32>(1e-20);
    let climbs = still | (direction > vec3<f32>(0.0));
    return Walk(
        select(point, floor(point) + 0.5, still),
        select(direction, vec3<f32>(0.0), still),
        select(1.0 / direction, vec3<f32>(NEVER), still),
        select(vec3<i32>(-1), vec3<i32>(1), climbs),
        select(vec3<i32>(0), vec3<i32>(1), climbs),
    );
}

// When the ray crosses the planes at `plane` along each axis. Always worked
// out from the plane's own number, never added up, so every way of reaching a
// plane agrees on when.
fn crossing(walk: Walk, plane: vec3<i32>) -> vec3<f32> {
    return (vec3<f32>(plane) - walk.origin) * walk.inverse;
}

// The first and the last axis to be crossed, x before y before z.
fn first_axis(times: vec3<f32>) -> u32 {
    if times.x <= times.y && times.x <= times.z {
        return 0u;
    }
    return select(2u, 1u, times.y <= times.z);
}

fn last_axis(times: vec3<f32>) -> u32 {
    if times.z >= times.x && times.z >= times.y {
        return 2u;
    }
    return select(0u, 1u, times.y >= times.x);
}

// The axes crossed before `axis` where all are crossed at once.
fn before(axis: u32) -> vec3<bool> {
    return vec3<u32>(0u, 1u, 2u) < vec3<u32>(axis);
}

// The cell the ray is in just after `time`, between `low` and `high`: every
// plane is behind it that it crosses before then, or at that moment along the
// axes in `also`. The point there only says where to look; the planes' own
// times decide.
fn cell_after(walk: Walk, time: f32, also: vec3<bool>, low: vec3<i32>, high: vec3<i32>) -> vec3<i32> {
    var cell = clamp(vec3<i32>(floor(walk.origin + walk.direction * time)), low, high);
    let leaves = crossing(walk, cell + walk.ahead);
    let enters = crossing(walk, cell + 1 - walk.ahead);
    let now = vec3<f32>(time);
    let left = (leaves < now) | (also & (leaves == now));
    let entered = (enters < now) | (also & (enters == now));
    cell += walk.step * (select(vec3<i32>(0), vec3<i32>(1), left) - select(vec3<i32>(1), vec3<i32>(0), entered));
    return clamp(cell, low, high);
}

fn slot_layer(slot: u32) -> u32 {
    return slot >> 8u;
}

fn brick_texel(slot: u32, brick: vec3<u32>) -> vec2<i32> {
    let sx = (slot & 63u) << 2u;
    let sy = ((slot >> 6u) & 3u) << 4u;
    return vec2<i32>(i32(sx + brick.x), i32(sy + brick.y + (brick.z << 2u)));
}

fn cell_texel(slot: u32, within: vec3<u32>) -> vec2<i32> {
    let sx = (slot & 63u) << 4u;
    let sy = ((slot >> 6u) & 3u) << 8u;
    return vec2<i32>(i32(sx + within.x), i32(sy + within.y + (within.z << 4u)));
}

// The first tile row of a 64^3 macro cell, or NO_SLOT when empty.
fn macro_base(grid: VolumeGrid, macro_at: vec3<u32>) -> u32 {
    return volume_row(grid.tiles + macro_at.x + (macro_at.y + macro_at.z * grid.across.y) * grid.across.x).x;
}

// The row of the tile with `cell` inside the macro cell whose tiles start at
// `base`. An empty macro cell returns `w == 0u` so `empty_around` skips all 64
// cells; an empty tile inside a populated macro cell returns `w == NO_SLOT`
// (skip 16).
fn tile_in_macro(base: u32, cell: vec3<i32>) -> vec4<u32> {
    if base == NO_SLOT {
        return vec4<u32>(NO_SLOT, 0u, 0u, 0u);
    }
    let sub = (vec3<u32>(cell) >> vec3<u32>(4u)) & vec3<u32>(3u);
    return volume_row(base + sub.x + (sub.y + sub.z * 4u) * 4u);
}

// The row of the tile with `cell`, via its 64^3 macro cell (4x4x4 tiles).
fn tile_row(grid: VolumeGrid, cell: vec3<i32>) -> vec4<u32> {
    return tile_in_macro(macro_base(grid, vec3<u32>(cell) >> vec3<u32>(6u)), cell);
}

// The bit of a brick in its tile, or of a cell in its brick.
fn bit_of(at: vec3<i32>) -> u32 {
    return u32(at.x + at.y * 4 + at.z * 16);
}

fn has_bit(bits: vec2<u32>, bit: u32) -> bool {
    return ((select(bits.x, bits.y, bit >= 32u) >> (bit & 31u)) & 1u) != 0u;
}

fn brick_cells(slot: u32, cell: vec3<i32>) -> vec2<u32> {
    let brick = (vec3<u32>(cell) >> vec3<u32>(2u)) & vec3<u32>(3u);
    return textureLoad(volume_bricks, brick_texel(slot, brick), slot_layer(slot), 0).xy;
}

// The solid cells of the brick with `cell`, whose tile row is `tile`: a bit
// each.
fn tile_solid(tile: vec4<u32>, cell: vec3<i32>) -> vec2<u32> {
    if tile.x == NO_SLOT || !has_bit(tile.yz, bit_of((cell >> vec3<u32>(2u)) & vec3<i32>(3))) {
        return vec2<u32>(0u);
    }
    return brick_cells(tile.x, cell);
}

fn cell_entry(tile: vec4<u32>, cell: vec3<i32>) -> u32 {
    let within = vec3<u32>(cell) & vec3<u32>(15u);
    let entry = textureLoad(volume_cells, cell_texel(tile.x, within), slot_layer(tile.x), 0).x;
    if tile.w == NO_SLOT {
        return entry;
    }
    if (tile.w & LOCAL_PALETTE_TAG) != 0u {
        if entry == 0u {
            return 0u;
        }
        let idx = entry - 1u;
        let word = volume_row((tile.w & LOCAL_PALETTE_BASE) + (idx >> 3u))[(idx >> 1u) & 3u];
        return (word >> ((idx & 1u) * 16u)) & 0xffffu;
    }
    return entry | (textureLoad(volume_cells, cell_texel(tile.w, within), slot_layer(tile.w), 0).x << 8u);
}

// Where a ray is in a volume: in `cell`, which it came into at `time` across
// `axis`, NO_AXIS for one that started inside the box.
struct Entered {
    walk: Walk,
    // It meets the box at all.
    inside: bool,
    cell: vec3<i32>,
    axis: u32,
    time: f32,
};

// The ray through `point` along `direction` where it comes into the box, from
// the time `start` on (which may be before `point`).
fn volume_enter(grid: VolumeGrid, point: vec3<f32>, direction: vec3<f32>, start: f32) -> Entered {
    var out: Entered;
    out.walk = walk_along(point, direction);
    let climbs = out.walk.ahead == vec3<i32>(1);
    let enters = crossing(out.walk, select(grid.high, grid.low, climbs));
    let leaves = crossing(out.walk, select(grid.low, grid.high, climbs));
    let entered = last_axis(enters);
    let left = first_axis(leaves);
    let entry_time = enters[entered];
    let exit_time = leaves[left];
    if entry_time > exit_time || (entry_time == exit_time && entered > left) || exit_time <= start {
        return out;
    }
    out.inside = true;
    // Into the box by a face, or inside it from the start, where a ray on a
    // plane is in the cell it goes on into.
    out.time = start;
    out.axis = NO_AXIS;
    var also = vec3<bool>(true);
    if entry_time > start {
        out.time = entry_time;
        out.axis = entered;
        also = before(entered);
    }
    out.cell = cell_after(out.walk, out.time, also, grid.low, grid.high - 1);
    if out.axis != NO_AXIS {
        out.cell[out.axis] = select(grid.high[out.axis] - 1, grid.low[out.axis], climbs[out.axis]);
    }
    return out;
}

// How far the ray may step from `cell`, whose tile's row is `tile`: over the
// empty block of so many cells an edge it is in, or 1 where the brick around
// it has a solid cell.
fn empty_around(tile: vec4<u32>, cell: vec3<i32>) -> i32 {
    if tile.x == NO_SLOT {
        return select(16, 64, tile.w == 0u);
    }
    // The bricks of the tile's octant around the cell, in the half of the
    // bits its z is in.
    let bricks = select(tile.y, tile.z, (cell.z & 8) != 0);
    let brick = (cell >> vec3<u32>(2u)) & vec3<i32>(3);
    let octant = 0x00330033u << u32((brick.x & 2) + (brick.y & 2) * 4);
    if (bricks & octant) == 0u {
        return 8;
    }
    return select(4, 1, has_bit(tile.yz, bit_of(brick)));
}

// Over the empty block of `size` cells an edge around `cell`, to the face the
// ray leaves it by.
fn volume_over(at: Entered, size: i32) -> Entered {
    let climbs = at.walk.ahead == vec3<i32>(1);
    let low = at.cell & vec3<i32>(-size);
    let high = low + size;
    var out = at;
    let leaves = crossing(at.walk, select(low, high, climbs));
    out.axis = first_axis(leaves);
    out.time = leaves[out.axis];
    let next = select(low[out.axis] - 1, high[out.axis], climbs[out.axis]);
    out.cell = cell_after(at.walk, out.time, before(out.axis), select(low, at.cell, climbs),
        select(at.cell, high - 1, climbs));
    out.cell[out.axis] = next;
    return out;
}

fn outside(grid: VolumeGrid, cell: vec3<i32>) -> bool {
    return any(cell < grid.low) || any(cell >= grid.high);
}

// The hit of a ray on the face it crosses into `at.cell`, whose palette entry
// is `entry`, or by which it leaves the cell `back` from there.
fn volume_met(at: Entered, point: vec3<f32>, direction: vec3<f32>, entry: u32, back: bool) -> VolumeHit {
    var hit: VolumeHit;
    hit.found = true;
    hit.cell = at.cell;
    hit.axis = at.axis;
    hit.time = at.time;
    hit.point = point + direction * at.time;
    hit.entry = entry;
    hit.back = back;
    if at.axis != NO_AXIS {
        let onward = at.walk.step[at.axis];
        hit.side = f32(select(-onward, onward, back));
        // On the face itself, whatever the time rounds to.
        hit.point[at.axis] = f32(at.cell[at.axis] + 1 - at.walk.ahead[at.axis]);
        if back {
            hit.cell[at.axis] -= onward;
        }
    }
    return hit;
}

// The first solid cell on the ray through `point` along `direction`, from the
// time `start` on. A ray that starts in solid cells `sees_out` of them, as an
// eye sees out through the back faces of a mesh, or stops there, as a light
// in them is shut in. For a volume with no cell a ray goes on through.
fn volume_trace(grid: VolumeGrid, point: vec3<f32>, direction: vec3<f32>, start: f32, sees_out: bool) -> VolumeHit {
    var nothing: VolumeHit;
    var at = volume_enter(grid, point, direction, start);
    if !at.inside {
        return nothing;
    }
    // Still in the solid cells it started in.
    var within = sees_out && at.axis == NO_AXIS;
    var macro_at = at.cell >> vec3<u32>(6u);
    var macro_tiles = macro_base(grid, vec3<u32>(macro_at));
    var tile_at = at.cell >> vec3<u32>(4u);
    var tile = tile_in_macro(macro_tiles, at.cell);
    // Every pass leaves the block the ray is in, so the walk ends with the box.
    loop {
        let next_tile = at.cell >> vec3<u32>(4u);
        if any(next_tile != tile_at) {
            tile_at = next_tile;
            let next_macro = next_tile >> vec3<u32>(2u);
            if any(next_macro != macro_at) {
                macro_at = next_macro;
                macro_tiles = macro_base(grid, vec3<u32>(macro_at));
            }
            tile = tile_in_macro(macro_tiles, at.cell);
        }
        let size = empty_around(tile, at.cell);
        if size == 1 {
            let solid = brick_cells(tile.x, at.cell);
            let brick = at.cell >> vec3<u32>(2u);
            var times = crossing(at.walk, at.cell + at.walk.ahead);
            loop {
                let is_solid = has_bit(solid, bit_of(at.cell & vec3<i32>(3)));
                if is_solid && !within {
                    return volume_met(at, point, direction, cell_entry(tile, at.cell), false);
                }
                within &= is_solid;
                at.axis = first_axis(times);
                at.time = times[at.axis];
                at.cell[at.axis] += at.walk.step[at.axis];
                if (at.cell[at.axis] >> 2u) != brick[at.axis] {
                    break;
                }
                times[at.axis] = crossing(at.walk, at.cell + at.walk.ahead)[at.axis];
            }
        } else {
            within = false;
            at = volume_over(at, size);
        }
        if outside(grid, at.cell) {
            return nothing;
        }
    }
    return nothing;
}

// Cells seen through --------------------------------------------------------
//
// A ray that goes on through cells, of glass or with holes in them, meets the
// faces a mesh of the cells has (svc-mesh `binary.rs`), one after another. A
// cell hides the faces of what is beside it, but one that is seen through
// those of its own kind alone: glass in glass has none, and stone behind it
// shows.

// A ray on its way through a volume.
struct Sight {
    at: Entered,
    // The entry of the cell it came from, 0 for air.
    left: u32,
    // It has met the face it left that cell by.
    past: bool,
    // It goes on out of the solid cells it starts in.
    sees_out: bool,
};

fn volume_sight(grid: VolumeGrid, point: vec3<f32>, direction: vec3<f32>, start: f32, sees_out: bool) -> Sight {
    return Sight(volume_enter(grid, point, direction, start), 0u, false, sees_out);
}

// 0 for a cell that hides every face it touches; one that is seen through
// hides those of its own kind.
fn see_through_kind(grid: VolumeGrid, entry: u32) -> u32 {
    return (volume_row(grid.palette + entry).w & 0xffffffu) >> 2u;
}

// Whether a cell of palette entry `own` has a face toward one of `beside`.
fn has_face(grid: VolumeGrid, own: u32, beside: u32) -> bool {
    if own == 0u || own == beside {
        return false;
    }
    if beside == 0u {
        return true;
    }
    let kind = see_through_kind(grid, beside);
    return kind != 0u && kind != see_through_kind(grid, own);
}

// The next face on the ray through `point` along `direction`, from inside its
// cell (`VolumeHit.back`) or from outside; no more once it is not `found`.
fn volume_next(grid: VolumeGrid, point: vec3<f32>, direction: vec3<f32>, sight: ptr<function, Sight>) -> VolumeHit {
    var nothing: VolumeHit;
    var at = (*sight).at;
    var left = (*sight).left;
    var past = (*sight).past;
    if !at.inside {
        return nothing;
    }
    var macro_at = vec3<i32>(-1);
    var macro_tiles = NO_SLOT;
    var tile = vec4<u32>(NO_SLOT);
    var tile_at = vec3<i32>(-1);
    loop {
        let gone = outside(grid, at.cell);
        var size = 16;
        if !gone {
            let next_tile = at.cell >> vec3<u32>(4u);
            if any(next_tile != tile_at) {
                tile_at = next_tile;
                let next_macro = next_tile >> vec3<u32>(2u);
                if any(next_macro != macro_at) {
                    macro_at = next_macro;
                    macro_tiles = macro_base(grid, vec3<u32>(macro_at));
                }
                tile = tile_in_macro(macro_tiles, at.cell);
            }
            size = empty_around(tile, at.cell);
            if size == 1 {
                let brick = at.cell >> vec3<u32>(2u);
                let solid = brick_cells(tile.x, at.cell);
                var times = crossing(at.walk, at.cell + at.walk.ahead);
                loop {
                    var entry = 0u;
                    if has_bit(solid, bit_of(at.cell & vec3<i32>(3))) {
                        entry = cell_entry(tile, at.cell);
                    }
                    if at.axis == NO_AXIS {
                        if entry != 0u && !(*sight).sees_out && see_through_kind(grid, entry) == 0u {
                            (*sight).at.inside = false;
                            return volume_met(at, point, direction, entry, false);
                        }
                    } else if entry != left {
                        let back = !past && has_face(grid, left, entry);
                        if back || has_face(grid, entry, left) {
                            (*sight).at = at;
                            (*sight).left = select(entry, left, back);
                            (*sight).past = back;
                            return volume_met(at, point, direction, select(entry, left, back), back);
                        }
                    }
                    left = entry;
                    past = false;
                    at.axis = first_axis(times);
                    at.time = times[at.axis];
                    at.cell[at.axis] += at.walk.step[at.axis];
                    if (at.cell[at.axis] >> 2u) != brick[at.axis] || outside(grid, at.cell) {
                        break;
                    }
                    times[at.axis] = crossing(at.walk, at.cell + at.walk.ahead)[at.axis];
                }
                continue;
            }
        }
        if at.axis != NO_AXIS && left != 0u {
            let back = !past && has_face(grid, left, 0u);
            if back {
                (*sight).at = at;
                (*sight).left = left;
                (*sight).past = true;
                return volume_met(at, point, direction, left, true);
            }
        }
        if gone {
            return nothing;
        }
        left = 0u;
        past = false;
        at = volume_over(at, size);
    }
    return nothing;
}

// Faces kept ----------------------------------------------------------------
//
// The opaque face each pixel's own ray meets, which a view finds once and
// keeps (render-wgpu `volume_faces.rs`), in four words (the fourth unused, for
// an `rgba32uint` target): one more than the part's index in the low 29 bits,
// whether the face draws apart from the volume's others (`rusty::volume_view`),
// whether the ray went through a blended face before, and whether it met this
// one from inside; then the cell, 10 bits an axis, and the face's axis,
// NO_AXIS where only blended faces were met; then the cell's full palette
// entry. All are 0 where nothing was.

const KEPT_PART: u32 = 0x1fffffffu;
const KEPT_APART: u32 = 0x20000000u;
const KEPT_THROUGH: u32 = 0x40000000u;
const KEPT_BACK: u32 = 0x80000000u;

fn kept_face(part: u32, hit: VolumeHit, apart: bool) -> vec3<u32> {
    let cell = vec3<u32>(hit.cell);
    let first = (part + 1u) | select(0u, KEPT_THROUGH, hit.through);
    if !hit.found {
        return vec3<u32>(first, NO_AXIS << 30u, 0u);
    }
    return vec3<u32>(
        first | select(0u, KEPT_APART, apart) | select(0u, KEPT_BACK, hit.back),
        cell.x | (cell.y << 10u) | (cell.z << 20u) | (hit.axis << 30u),
        hit.entry,
    );
}

// Whether what is kept says what the ray met of `part`, and whether that was
// an opaque face.
fn is_kept_by(face: vec2<u32>, part: u32) -> bool {
    return (face.x & KEPT_PART) == part + 1u;
}

fn is_kept_of(face: vec2<u32>, part: u32) -> bool {
    return is_kept_by(face, part) && (face.y >> 30u) != NO_AXIS;
}

fn kept_apart(face: vec2<u32>) -> bool {
    return (face.x & KEPT_APART) != 0u;
}

// Whether the ray of a kept face went through a blended one of `part`: known
// where nothing is kept, or something by `part`.
fn kept_through(face: vec2<u32>, part: u32) -> bool {
    return is_kept_by(face, part) && (face.x & KEPT_THROUGH) != 0u;
}

fn kept_clear(face: vec2<u32>, part: u32) -> bool {
    return face.x == 0u || (is_kept_by(face, part) && (face.x & KEPT_THROUGH) == 0u);
}

// The part whose opaque face it is.
const NO_PART: u32 = 0xffffffffu;

fn kept_part(face: vec2<u32>) -> u32 {
    return select((face.x & KEPT_PART) - 1u, NO_PART, (face.y >> 30u) == NO_AXIS);
}

// The bits of a kept face's second word that say which plane it is in.
fn plane_bits(cell: u32) -> u32 {
    return 0xc0000000u | (0x3ffu << ((cell >> 30u) * 10u));
}

// Whether two kept faces are of one surface: in one plane, and of cells that
// look alike, which one draw draws.
fn is_one_surface(a: vec3<u32>, b: vec3<u32>) -> bool {
    return ((a.x ^ b.x) & ~(KEPT_THROUGH | KEPT_APART)) == 0u
        && ((a.y ^ b.y) & plane_bits(a.y)) == 0u
        && a.z == b.z;
}

// When the ray through `point` along `direction` meets the plane of a kept
// face.
fn kept_time(face: vec2<u32>, point: vec3<f32>, direction: vec3<f32>) -> f32 {
    let axis = face.y >> 30u;
    let back = (face.x & KEPT_BACK) != 0u;
    let plane = f32(unpack_cell(face.y)[axis] + select(1, 0, (direction[axis] >= 0.0) != back));
    return (plane - point[axis]) / direction[axis];
}

// Where the ray through `point` along `direction` meets a kept face's plane,
// without reading the volume's textures.
fn kept_point(face: vec2<u32>, point: vec3<f32>, direction: vec3<f32>) -> vec3<f32> {
    let walk = walk_along(point, direction);
    let axis = face.y >> 30u;
    var cell = unpack_cell(face.y);
    if (face.x & KEPT_BACK) != 0u {
        cell[axis] += walk.step[axis];
    }
    let plane = cell[axis] + 1 - walk.ahead[axis];
    let time = (f32(plane) - walk.origin[axis]) * walk.inverse[axis];
    var met = point + direction * time;
    met[axis] = f32(plane);
    return met;
}

// Where the ray through `point` along `direction` meets a kept face, or its
// plane, taking the palette entry already kept in `face.z`.
fn kept_hit(face: vec3<u32>, point: vec3<f32>, direction: vec3<f32>) -> VolumeHit {
    let walk = walk_along(point, direction);
    var at: Entered;
    at.walk = walk;
    at.axis = face.y >> 30u;
    at.cell = unpack_cell(face.y);
    let back = (face.x & KEPT_BACK) != 0u;
    if back {
        // The cell it goes on into.
        at.cell[at.axis] += walk.step[at.axis];
    }
    at.time = crossing(walk, at.cell + 1 - walk.ahead)[at.axis];
    return volume_met(at, point, direction, face.z, back);
}

// As `kept_hit`, for a compact edge surface whose entry is read from `grid`.
fn kept_edge_hit(grid: VolumeGrid, face: vec2<u32>, point: vec3<f32>, direction: vec3<f32>) -> VolumeHit {
    let cell = unpack_cell(face.y);
    let entry = cell_entry(tile_row(grid, cell), cell);
    return kept_hit(vec3<u32>(face, entry), point, direction);
}

// Where the ray through `point` from `eye` meets the plane of `hit`'s face,
// whether or not it would hit there: how the surface runs on beside the
// fragment, for the texture level and the slope of its depth. The hit itself
// for one without a face.
fn volume_beside(hit: VolumeHit, point: vec3<f32>, eye: vec4<f32>) -> vec3<f32> {
    if hit.axis == NO_AXIS {
        return hit.point;
    }
    let direction = volume_direction(point, eye);
    var along = direction[hit.axis];
    along = select(along, select(-1e-6, 1e-6, along >= 0.0), abs(along) < 1e-6);
    var met = point + direction * ((hit.point[hit.axis] - point[hit.axis]) / along);
    met[hit.axis] = hit.point[hit.axis];
    return met;
}

// The rays of a pixel, by a point on each and their eye (`VolumeCorner`): its
// own, and its right and lower neighbours', which say how a surface runs on
// beside it. All one ray where nothing is beside it: maps are then read at
// their largest.
struct PixelRays {
    point: vec3<f32>,
    right: vec3<f32>,
    below: vec3<f32>,
    eye: vec4<f32>,
};

// The box over a pixel and beside it: its point there (`VolumeCorner`) and
// one, both over the clip-space w, which run straight across the screen.
struct Across {
    middle: vec4<f32>,
    right: vec4<f32>,
    below: vec4<f32>,
};

// Of the fragment whose ray passes through `point`; `clip_w` is the last row
// of cells to clip space.
fn box_across(point: vec3<f32>, clip_w: vec4<f32>) -> Across {
    let middle = vec4<f32>(point, 1.0) / dot(clip_w, vec4<f32>(point, 1.0));
    return Across(middle, dpdx(middle), dpdy(middle));
}

// The point `at` so many pixels from the pixel's middle.
fn point_across(box: Across, at: vec2<f32>) -> vec3<f32> {
    let there = box.middle + box.right * at.x + box.below * at.y;
    return there.xyz / there.w;
}

// The box over the pixel of the view whose middle is at `place` of clip space,
// where a pixel is `pixel` wide, through the rows of cells to clip space.
// `box_across` where nothing draws the box: its points at any one `depth`, on
// the same rays.
fn screen_across(rows: mat4x4<f32>, place: vec2<f32>, pixel: vec2<f32>, depth: f32) -> Across {
    let middle = screen_point(rows, place, depth);
    return Across(middle, screen_point(rows, place + vec2<f32>(pixel.x, 0.0), depth) - middle,
        screen_point(rows, place + vec2<f32>(0.0, pixel.y), depth) - middle);
}

// The point in cells at `place` and `depth` of clip space, over its clip-space
// w: where the three planes of those meet.
fn screen_point(rows: mat4x4<f32>, place: vec2<f32>, depth: f32) -> vec4<f32> {
    let x = rows[0] - rows[3] * place.x;
    let y = rows[1] - rows[3] * place.y;
    let z = rows[2] - rows[3] * depth;
    let yz = cross(y.xyz, z.xyz);
    let there = yz * x.w + cross(z.xyz, x.xyz) * y.w + cross(x.xyz, y.xyz) * z.w;
    let point = vec4<f32>(-there / dot(x.xyz, yz), 1.0);
    return point / dot(rows[3], point);
}

fn rays_across(box: Across, at: vec2<f32>, eye: vec4<f32>) -> PixelRays {
    return PixelRays(point_across(box, at), point_across(box, at + vec2<f32>(1.0, 0.0)),
        point_across(box, at + vec2<f32>(0.0, 1.0)), eye);
}

// How many cells in front of the nearest face seen in and beside a pixel its
// samples' rays start.
const CELLS_BEFORE: f32 = 2.0;

// Where a sample of a pixel of two or of four is from its middle, in pixels:
// the same place on every device.
fn sample_place(index: u32, samples: u32) -> vec2<f32> {
    if samples == 2u {
        return vec2<f32>(select(-0.25, 0.25, index == 0u));
    }
    let across = vec2<u32>((0x4062u >> (index * 4u)) & 7u, index * 2u);
    return (vec2<f32>(across) - 3.0) * 0.125;
}

// The palette entry of `cell`, which may lie outside the grid: 0 for an empty
// one.
fn entry_at(grid: VolumeGrid, cell: vec3<i32>) -> u32 {
    if any(cell < grid.low) || any(cell >= grid.high) {
        return 0u;
    }
    let tile = tile_row(grid, cell);
    if !has_bit(tile_solid(tile, cell), bit_of(cell & vec3<i32>(3))) {
        return 0u;
    }
    return cell_entry(tile, cell);
}

// `hit` in the cell its point is over, of those the surface it is on goes over:
// one kept for a sample is of the cell another saw. As it is where the surface
// does not go on there.
fn cell_met(grid: VolumeGrid, hit: VolumeHit) -> VolumeHit {
    var out = hit;
    out.cell = vec3<i32>(floor(hit.point));
    out.cell[hit.axis] = hit.cell[hit.axis];
    if entry_at(grid, out.cell) != hit.entry {
        return hit;
    }
    return out;
}

// How light a corner closed on every side is (svc-mesh
// `CUBE_CLOSED_VISIBILITY`).
const CLOSED_VISIBILITY: f32 = 0.35;

// The eight cells around the one over a face, in the face's plane and in
// order from (-1, -1) by (1, -1): one more than each is away along u and v,
// two bits a cell. The axes of u and v follow the face's (svc-mesh
// `in_plane_axes`).
const RING_U: u32 = 0x06a4u;
const RING_V: u32 = 0x6a40u;

// How light the corners between the cells leave a hit, 1 in the open: what a
// mesh of the cells has at the same point (svc-mesh `cube_corner_levels`). A
// corner of the face is as dark as the three cells that meet there over it are
// solid, and wholly where the two beside the face are; one that is seen
// through darkens none. The face is two
// triangles, split between its lighter pair of corners.
fn volume_corner_light(grid: VolumeGrid, hit: VolumeHit) -> f32 {
    if grid.corner_occlusion == 0.0 || hit.axis == NO_AXIS {
        return 1.0;
    }
    let u_axis = (hit.axis + 1u) % 3u;
    let v_axis = (hit.axis + 2u) % 3u;
    var over = hit.cell;
    over[hit.axis] += i32(hit.side);
    // A bit for each cell of the ring; neighbours share their macro, tile and
    // brick rows.
    var ring = 0u;
    var macro_at = vec3<i32>(-1);
    var macro_tiles = NO_SLOT;
    var tile_at = vec3<i32>(-1);
    var tile = vec4<u32>(NO_SLOT);
    var brick = vec3<i32>(-1);
    var solid = vec2<u32>(0u);
    for (var index = 0u; index < 8u; index++) {
        var cell = over;
        cell[u_axis] += i32((RING_U >> (index * 2u)) & 3u) - 1;
        cell[v_axis] += i32((RING_V >> (index * 2u)) & 3u) - 1;
        if any(cell < grid.low) || any(cell >= grid.high) {
            continue;
        }
        let next_brick = cell >> vec3<u32>(2u);
        if any(next_brick != brick) {
            brick = next_brick;
            let next_tile = next_brick >> vec3<u32>(2u);
            if any(next_tile != tile_at) {
                tile_at = next_tile;
                let next_macro = next_tile >> vec3<u32>(2u);
                if any(next_macro != macro_at) {
                    macro_at = next_macro;
                    macro_tiles = macro_base(grid, vec3<u32>(macro_at));
                }
                tile = tile_in_macro(macro_tiles, cell);
            }
            solid = tile_solid(tile, cell);
        }
        var closes = has_bit(solid, bit_of(cell & vec3<i32>(3)));
        if MAY_SEE_THROUGH && grid.see_through && closes {
            closes = see_through_kind(grid, cell_entry(tile, cell)) == 0u;
        }
        ring |= u32(closes) << index;
    }
    if ring == 0u {
        return 1.0;
    }
    // The corners at (0, 0), (1, 0), (1, 1) and (0, 1), and the cells beside
    // each: before and after it in the ring.
    let corners = (vec4<u32>(ring) >> vec4<u32>(0u, 2u, 4u, 6u)) & vec4<u32>(1u);
    let one = (vec4<u32>(ring) >> vec4<u32>(7u, 1u, 3u, 5u)) & vec4<u32>(1u);
    let other = (vec4<u32>(ring) >> vec4<u32>(1u, 3u, 5u, 7u)) & vec4<u32>(1u);
    let open = vec4<f32>(select(3u - corners - one - other, vec4<u32>(0u), (one & other) == vec4<u32>(1u)));
    let u = clamp(hit.point[u_axis] - f32(hit.cell[u_axis]), 0.0, 1.0);
    let v = clamp(hit.point[v_axis] - f32(hit.cell[v_axis]), 0.0, 1.0);
    var level: f32;
    if open.y + open.w > open.x + open.z {
        level = select(
            open.z + (open.w - open.z) * (1.0 - u) + (open.y - open.z) * (1.0 - v),
            open.x + (open.y - open.x) * u + (open.w - open.x) * v,
            u + v <= 1.0,
        );
    } else {
        level = select(
            open.x + (open.w - open.x) * v + (open.z - open.w) * u,
            open.x + (open.y - open.x) * u + (open.z - open.y) * v,
            u >= v,
        );
    }
    return 1.0 - grid.corner_occlusion * (1.0 - CLOSED_VISIBILITY) * (1.0 - level / 3.0);
}

// The way the face a ray met looks.
fn volume_normal(hit: VolumeHit) -> vec3<f32> {
    var normal = vec3<f32>(0.0);
    normal[hit.axis] = hit.side;
    return normal;
}
