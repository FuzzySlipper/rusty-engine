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

#import rusty::eye::projection_eye

// Rows of four words, ROWS_ACROSS to a line (`volume_row`): a texture, since
// the world pass binds as many storage buffers as WebGPU allows already.
//
// The first row's x is where the material rows start. Then, for each volume,
// a row per tile and a row per palette entry (`VolumeGrid`):
// - a tile: x its slot in the textures below, or NO_SLOT when it is empty; yz
//   a bit for each of its 64 bricks that has a solid cell; w the slot with
//   the high bytes of its entries, or NO_SLOT when they fit in one.
// - a palette entry: xyz the material row of each face (+X, -X, +Y, -Y, +Z,
//   -Z), 16 bits each; w its quarter turns.
//
// `volume_bricks` has four texels an axis for each slot: a brick's solid
// cells, a bit each. `volume_cells` has sixteen: a cell's palette entry.
//
// What draws a volume binds them in group 1, in place of a material. A pass
// that traces rays (RAY_TRACE) has other things there and meets any volume,
// so it has them beside the ray scene, in group 4 (`rusty::ray`).
#ifdef RAY_TRACE
@group(4) @binding(11) var volume_rows: texture_2d<u32>;
@group(4) @binding(12) var volume_bricks: texture_3d<u32>;
@group(4) @binding(13) var volume_cells: texture_3d<u32>;
#else
@group(1) @binding(0) var volume_rows: texture_2d<u32>;
@group(1) @binding(1) var volume_bricks: texture_3d<u32>;
@group(1) @binding(2) var volume_cells: texture_3d<u32>;
#endif

const NO_SLOT: u32 = 0xffffffffu;
// Rows across `volume_rows`, a power of two (render-wgpu
// `volumes::ROWS_ACROSS`).
const ROWS_ACROSS: u32 = 1024u;
// Slots across the textures (render-wgpu `volumes::SLOTS_ACROSS`).
const SLOTS_ACROSS: u32 = 16u;

fn volume_row(index: u32) -> vec4<u32> {
    return textureLoad(volume_rows, vec2<u32>(index % ROWS_ACROSS, index / ROWS_ACROSS), 0);
}

// Beyond any crossing: the time a ray that does not move along an axis
// crosses a face of it.
const NEVER: f32 = 1e30;

// More than a hit's depth is out by.
const DEPTH_HAIR: f32 = 1e-6;

// The axis of a hit on the solid cell the ray started inside.
const NO_AXIS: u32 = 3u;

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
};

fn unpack_cell(word: u32) -> vec3<i32> {
    return vec3<i32>(vec3<u32>(word, word >> 10u, word >> 20u) & vec3<u32>(0x3ffu));
}

fn volume_grid(words: vec4<u32>) -> VolumeGrid {
    return VolumeGrid(
        words.x & 0xfffffu,
        (vec2<u32>(words.x >> 20u, words.x >> 26u) & vec2<u32>(0x3fu)) + 1u,
        words.y & 0xffffffu,
        f32(words.y >> 24u) / 255.0,
        unpack_cell(words.z),
        unpack_cell(words.w) + 1,
    );
}

// The box as the rasterizer sees it -----------------------------------------

// A model matrix taking cells of `size` to their offset from `eye`: the large
// coordinates of the two cancel before anything is multiplied by them.
fn cells_from(model: mat4x4<f32>, size: f32, eye: vec3<f32>) -> mat4x4<f32> {
    return mat4x4<f32>(model[0] * size, model[1] * size, model[2] * size, vec4<f32>(model[3].xyz - eye, 1.0));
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
// The other faces draw nothing. All of them draw at one depth, a hair nearer
// than the box's nearest corner, or the near plane's where that cuts it: so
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
    let middle = vec4<f32>((low + high) * 0.5, 1.0);
    let half = (high - low) * 0.5;
    let nearest = dot(rows[2], middle) - dot(abs(rows[2].xyz), half);
    let toward_eye = dot(normal, out.eye.xyz - out.eye.w * out.point) > 0.0;
    if toward_eye == (nearest > 0.0) {
        let clip = to_clip * vec4<f32>(out.point, 1.0);
        var depth = 0.0;
        if nearest > 0.0 {
            // The nearest corner has the least of both.
            depth = max(nearest / (dot(rows[3], middle) - dot(abs(rows[3].xyz), half)) - DEPTH_HAIR, 0.0);
        }
        out.clip = vec4<f32>(clip.xy, depth * clip.w, clip.w);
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
// zero of `depth` (the third row of cells to clip space). It starts there.
fn near_crossing(point: vec3<f32>, direction: vec3<f32>, depth: vec4<f32>) -> f32 {
    return -dot(depth, vec4<f32>(point, 1.0)) / dot(depth.xyz, direction);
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

fn slot_corner(slot: u32) -> vec3<u32> {
    return vec3<u32>(slot % SLOTS_ACROSS, slot / SLOTS_ACROSS % SLOTS_ACROSS, slot / (SLOTS_ACROSS * SLOTS_ACROSS));
}

// The row of the tile with `cell`, a cell of the grid.
fn tile_row(grid: VolumeGrid, cell: vec3<i32>) -> vec4<u32> {
    let tile = vec3<u32>(cell) >> vec3<u32>(4u);
    return volume_row(grid.tiles + tile.x + (tile.y + tile.z * grid.across.y) * grid.across.x);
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
    return textureLoad(volume_bricks, vec3<i32>(slot_corner(slot) * 4u + brick), 0).xy;
}

// The solid cells of the brick with `cell`, a cell of the grid: a bit each.
fn solid_around(grid: VolumeGrid, cell: vec3<i32>) -> vec2<u32> {
    let tile = tile_row(grid, cell);
    if tile.x == NO_SLOT || !has_bit(tile.yz, bit_of((cell >> vec3<u32>(2u)) & vec3<i32>(3))) {
        return vec2<u32>(0u);
    }
    return brick_cells(tile.x, cell);
}

fn cell_entry(tile: vec4<u32>, cell: vec3<i32>) -> u32 {
    let within = vec3<u32>(cell) & vec3<u32>(15u);
    let entry = textureLoad(volume_cells, vec3<i32>(slot_corner(tile.x) * 16u + within), 0).x;
    if tile.w == NO_SLOT {
        return entry;
    }
    return entry | (textureLoad(volume_cells, vec3<i32>(slot_corner(tile.w) * 16u + within), 0).x << 8u);
}

// The first solid cell on the ray through `point` along `direction`, from the
// time `start` on (which may be before `point`). A ray that starts in solid
// cells `sees_out` of them, as an eye sees out through the back faces of a
// mesh, or stops there, as a light in them is shut in.
fn volume_trace(grid: VolumeGrid, point: vec3<f32>, direction: vec3<f32>, start: f32, sees_out: bool) -> VolumeHit {
    var hit: VolumeHit;
    let walk = walk_along(point, direction);
    let climbs = walk.ahead == vec3<i32>(1);
    let enters = crossing(walk, select(grid.high, grid.low, climbs));
    let leaves = crossing(walk, select(grid.low, grid.high, climbs));
    let entered = last_axis(enters);
    let left = first_axis(leaves);
    let entry_time = enters[entered];
    let exit_time = leaves[left];
    if entry_time > exit_time || (entry_time == exit_time && entered > left) || exit_time <= start {
        return hit;
    }
    // Into the box by a face, or inside it from the start, where a ray on a
    // plane is in the cell it goes on into.
    var time = start;
    var axis = NO_AXIS;
    var also = vec3<bool>(true);
    if entry_time > start {
        time = entry_time;
        axis = entered;
        also = before(entered);
    }
    var cell = cell_after(walk, time, also, grid.low, grid.high - 1);
    if axis != NO_AXIS {
        cell[axis] = select(grid.high[axis] - 1, grid.low[axis], climbs[axis]);
    }
    // Still in the solid cells it started in.
    var within = sees_out && axis == NO_AXIS;
    var tile = tile_row(grid, cell);
    var tile_at = cell >> vec3<u32>(4u);
    // Every pass leaves the block the ray is in, so the walk ends with the box.
    loop {
        let at = cell >> vec3<u32>(4u);
        if any(at != tile_at) {
            tile_at = at;
            tile = tile_row(grid, cell);
        }
        var size = 16;
        if tile.x != NO_SLOT {
            // The bricks of the tile's octant around the cell, in the half
            // of the bits its z is in.
            let bricks = select(tile.y, tile.z, (cell.z & 8) != 0);
            let brick_at = (cell >> vec3<u32>(2u)) & vec3<i32>(3);
            let octant = 0x00330033u << u32((brick_at.x & 2) + (brick_at.y & 2) * 4);
            size = select(4, 8, (bricks & octant) == 0u);
            if size == 4 && has_bit(tile.yz, bit_of(brick_at)) {
                let solid = brick_cells(tile.x, cell);
                let brick = cell >> vec3<u32>(2u);
                var times = crossing(walk, cell + walk.ahead);
                loop {
                    let is_solid = has_bit(solid, bit_of(cell & vec3<i32>(3)));
                    if is_solid && !within {
                        hit.found = true;
                        hit.cell = cell;
                        hit.axis = axis;
                        hit.time = time;
                        hit.point = point + direction * time;
                        hit.entry = cell_entry(tile, cell);
                        if axis != NO_AXIS {
                            hit.side = -f32(walk.step[axis]);
                            // On the face itself, whatever the time rounds to.
                            hit.point[axis] = f32(cell[axis] + 1 - walk.ahead[axis]);
                        }
                        return hit;
                    }
                    within &= is_solid;
                    axis = first_axis(times);
                    time = times[axis];
                    cell[axis] += walk.step[axis];
                    if (cell[axis] >> 2u) != brick[axis] {
                        break;
                    }
                    times[axis] = crossing(walk, cell + walk.ahead)[axis];
                }
                if any(cell < grid.low) || any(cell >= grid.high) {
                    return hit;
                }
                continue;
            }
        }
        // Over an empty block, to the face the ray leaves it by.
        within = false;
        let low = cell & vec3<i32>(-size);
        let high = low + size;
        let out = crossing(walk, select(low, high, climbs));
        axis = first_axis(out);
        time = out[axis];
        let next = select(low[axis] - 1, high[axis], climbs[axis]);
        cell = cell_after(walk, time, before(axis), select(low, cell, climbs), select(cell, high - 1, climbs));
        cell[axis] = next;
        if any(cell < grid.low) || any(cell >= grid.high) {
            return hit;
        }
    }
    return hit;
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
// solid, and wholly where the two beside the face are. The face is two
// triangles, split between its lighter pair of corners.
fn volume_corner_light(grid: VolumeGrid, hit: VolumeHit) -> f32 {
    if grid.corner_occlusion == 0.0 || hit.axis == NO_AXIS {
        return 1.0;
    }
    let u_axis = (hit.axis + 1u) % 3u;
    let v_axis = (hit.axis + 2u) % 3u;
    var over = hit.cell;
    over[hit.axis] += i32(hit.side);
    // A bit for each cell of the ring; neighbours share their bricks.
    var ring = 0u;
    var brick = vec3<i32>(-1);
    var solid = vec2<u32>(0u);
    for (var index = 0u; index < 8u; index++) {
        var cell = over;
        cell[u_axis] += i32((RING_U >> (index * 2u)) & 3u) - 1;
        cell[v_axis] += i32((RING_V >> (index * 2u)) & 3u) - 1;
        if any(cell < grid.low) || any(cell >= grid.high) {
            continue;
        }
        if any((cell >> vec3<u32>(2u)) != brick) {
            brick = cell >> vec3<u32>(2u);
            solid = solid_around(grid, cell);
        }
        ring |= u32(has_bit(solid, bit_of(cell & vec3<i32>(3)))) << index;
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
