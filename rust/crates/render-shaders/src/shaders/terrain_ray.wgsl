#define_import_path rusty::terrain_ray

// Rays against heightfield tiles, read from their pages (`rusty::terrain`)
// as the picture draws them: the same triangles, morph included, with no
// mesh of them made. The ray scene holds a page as boxes, one for each block
// of its cells (render-wgpu `ray_scene.rs`, `terrain_boxes.wgsl`); a ray that
// reaches a box walks the block's cells here.

#import rusty::types::Part
#import rusty::terrain::{
    cell_beside, cell_falls, cell_far_side, cell_plane, cell_side, morph_share, row_word, unpack_tint, unpack_upward,
    TerrainCell, TerrainCorner, TERRAIN_ACROSS, TERRAIN_DETAIL, TERRAIN_DOWN, TERRAIN_DRAWN,
}

// The parts' rows and the pages, as the world pass binds them in group 0.
@group(4) @binding(9) var<storage, read> ray_rows: array<Part>;
@group(4) @binding(10) var ray_pages_0: texture_2d<u32>;
@group(4) @binding(27) var ray_pages_1: texture_2d<u32>;
@group(4) @binding(28) var ray_pages_2: texture_2d<u32>;
@group(4) @binding(29) var ray_pages_3: texture_2d<u32>;
@group(4) @binding(30) var ray_pages_4: texture_2d<u32>;
@group(4) @binding(31) var ray_pages_5: texture_2d<u32>;
@group(4) @binding(32) var ray_pages_6: texture_2d<u32>;
@group(4) @binding(33) var ray_pages_7: texture_2d<u32>;

// Cells along a block's side (`terrain_boxes.wgsl`, `ray_scene.rs`).
const TERRAIN_BLOCK: u32 = 4u;
// How far past a cell's edges its triangles are still met, as a share of the
// cells from the ray's origin: a few times what a place along the ray rounds
// by, so two cells' answers overlap and none lets a ray between them.
const TERRAIN_OVERLAP: f32 = 4e-7;

fn page_texel(at: u32) -> vec4<u32> {
    let place = vec2<u32>(at % TERRAIN_ACROSS, at / TERRAIN_ACROSS % TERRAIN_DOWN);
    // A `switch` would ask for every other one before the first, where most
    // of them are.
    let texture = at / (TERRAIN_ACROSS * TERRAIN_DOWN);
    if texture == 0u {
        return textureLoad(ray_pages_0, place, 0);
    }
    if texture == 1u {
        return textureLoad(ray_pages_1, place, 0);
    }
    if texture == 2u {
        return textureLoad(ray_pages_2, place, 0);
    }
    if texture == 3u {
        return textureLoad(ray_pages_3, place, 0);
    }
    if texture == 4u {
        return textureLoad(ray_pages_4, place, 0);
    }
    if texture == 5u {
        return textureLoad(ray_pages_5, place, 0);
    }
    if texture == 6u {
        return textureLoad(ray_pages_6, place, 0);
    }
    return textureLoad(ray_pages_7, place, 0);
}

// A part's page, and what moves its vertices.
struct RayPage {
    first: u32,
    stride: u32,
    cells: u32,
    owner: u32,
    detailed: bool,
    width: f32,
    fade: vec4<f32>,
    floors: vec2<f32>,
};

fn ray_page(part: u32) -> RayPage {
    let place = ray_rows[part].instance;
    let base = row_word(place.z);
    let header = page_texel(base);
    return RayPage(
        base + 1u,
        header.w,
        header.x & 0xffffu,
        row_word(place.w),
        (header.x & TERRAIN_DETAIL) != 0u,
        bitcast<f32>(header.y),
        ray_rows[part].fade,
        place.xy,
    );
}

fn page_share(page: RayPage, place: vec2<u32>) -> f32 {
    let at = vec2<f32>(place);
    return morph_share(page.fade.xy, page.fade.zw, page.floors, at * page.width, at / f32(page.cells));
}

fn page_place(page: RayPage, place: vec2<u32>) -> u32 {
    return page.first + (place.y * (page.cells + 1u) + place.x) * page.stride;
}

// A vertex as it draws.
fn ray_vertex(page: RayPage, place: vec2<u32>) -> TerrainCorner {
    let texel = page_texel(page_place(page, place));
    return TerrainCorner(bitcast<f32>(texel.x) + bitcast<f32>(texel.y) * page_share(page, place), texel.z);
}

fn ray_cell(page: RayPage, cell: vec2<u32>) -> TerrainCell {
    let a = ray_vertex(page, cell);
    let b = ray_vertex(page, cell + vec2<u32>(1u, 0u));
    let c = ray_vertex(page, cell + vec2<u32>(0u, 1u));
    let d = ray_vertex(page, cell + vec2<u32>(1u, 1u));
    return TerrainCell(vec4<f32>(a.height, b.height, c.height, d.height), vec4<u32>(a.bits, b.bits, c.bits, d.bits));
}

// The cell a step along x or z from `held`, whose far or near side it shares.
fn next_cell(page: RayPage, held: TerrainCell, cell: vec2<u32>, along_x: bool, forward: bool) -> TerrainCell {
    let ends = cell_far_side(cell, along_x, forward);
    return cell_beside(held, ray_vertex(page, ends[0]), ray_vertex(page, ends[1]), along_x, forward);
}

// Whether one of a cell's triangles is the page's part's.
fn cell_owned(page: RayPage, cell: vec2<u32>, second: bool) -> bool {
    if !page.detailed {
        return true;
    }
    let owners = page_texel(page_place(page, cell) + 1u).z;
    return ((owners >> select(0u, 12u, second)) & 0xfffu) == page.owner;
}

// How far along a ray in the part's own space the first of the triangles in
// `block` of its page is, from `near` to `far`; negative for none.
fn terrain_block_hit(part: u32, block: u32, origin: vec3<f32>, direction: vec3<f32>, near: f32, far: f32) -> f32 {
    let page = ray_page(part);
    let blocks = (page.cells + TERRAIN_BLOCK - 1u) / TERRAIN_BLOCK;
    let low = vec2<u32>(block % blocks, block / blocks) * TERRAIN_BLOCK;
    let high = min(low + TERRAIN_BLOCK, vec2<u32>(page.cells));
    // In cells.
    let start = origin.xz / page.width;
    let step = direction.xz / page.width;
    let overlap = TERRAIN_OVERLAP * (abs(start.x) + abs(start.y) + f32(page.cells));
    let inverse = select(1.0 / step, vec2<f32>(1e30), abs(step) < vec2<f32>(1e-20));
    let lows = (vec2<f32>(low) - overlap - start) * inverse;
    let highs = (vec2<f32>(high) + overlap - start) * inverse;
    let enters = min(lows, highs);
    let leaves = max(lows, highs);
    var t = max(near, max(enters.x, enters.y));
    let end = min(far, min(leaves.x, leaves.y));
    if t > end {
        return -1.0;
    }
    let forward = step >= vec2<f32>(0.0);
    let first = vec2<i32>(low);
    let last = vec2<i32>(high) - 1;
    var cell = clamp(vec2<i32>(floor(start + step * t)), first, last);
    let slack = overlap * min(abs(inverse.x), abs(inverse.y));
    var corners = ray_cell(page, vec2<u32>(cell));
    for (var walked = 0u; walked < 2u * TERRAIN_BLOCK; walked++) {
        // Where the ray leaves the cell.
        let exits = (vec2<f32>(cell + select(vec2<i32>(0), vec2<i32>(1), forward)) - start) * inverse;
        let leave = min(min(exits.x, exits.y), end);
        if (corners.bits.x & TERRAIN_DRAWN) != 0u {
            let from_corner = start - vec2<f32>(cell);
            var best = -1.0;
            for (var second = 0u; second < 2u; second++) {
                let plane = cell_plane(corners, second == 1u);
                // The ray over the plane at its origin, and how fast it falls.
                let over = origin.y - plane.x - dot(plane.yz, from_corner);
                let fall = dot(plane.yz, step) - direction.y;
                let hit = over / fall;
                if !(hit >= max(t - slack, near) && hit <= min(leave + slack, far)) {
                    continue;
                }
                let side = cell_side(corners, from_corner + step * hit);
                if select(-side, side, second == 1u) < -2.0 * overlap {
                    continue;
                }
                if (best < 0.0 || hit < best) && cell_owned(page, vec2<u32>(cell), second == 1u) {
                    best = hit;
                }
            }
            if best >= 0.0 {
                return best;
            }
        }
        if leave >= end {
            break;
        }
        t = leave;
        let along_x = exits.x < exits.y;
        let ahead = select(forward.y, forward.x, along_x);
        cell += select(vec2<i32>(0, 1), vec2<i32>(1, 0), along_x) * select(-1, 1, ahead);
        if any(cell < first) || any(cell > last) {
            break;
        }
        corners = next_cell(page, corners, vec2<u32>(cell), along_x, ahead);
    }
    return -1.0;
}

// Where in `block` of its page a hit at `local` lies: its cell, how much of
// each of the cell's corners its triangle has there, and the triangle's plane
// (`cell_plane`).
struct TerrainPlace {
    cell: vec2<u32>,
    weights: vec4<f32>,
    plane: vec3<f32>,
};

fn terrain_place(page: RayPage, block: u32, local: vec3<f32>) -> TerrainPlace {
    let blocks = (page.cells + TERRAIN_BLOCK - 1u) / TERRAIN_BLOCK;
    let low = vec2<u32>(block % blocks, block / blocks) * TERRAIN_BLOCK;
    let high = min(low + TERRAIN_BLOCK, vec2<u32>(page.cells));
    let place = local.xz / page.width;
    let cell = clamp(vec2<i32>(floor(place)), vec2<i32>(low), vec2<i32>(high) - 1);
    let at = clamp(place - vec2<f32>(cell), vec2<f32>(0.0), vec2<f32>(1.0));
    let corners = ray_cell(page, vec2<u32>(cell));
    // On the diagonal, the one that is the part's.
    let side = cell_side(corners, at);
    let second = side > 0.0 && (side > 1e-3 || cell_owned(page, vec2<u32>(cell), true));
    var weights: vec4<f32>;
    if cell_falls(corners) {
        weights = select(
            vec4<f32>(1.0 - at.y, 0.0, at.y - at.x, at.x),
            vec4<f32>(1.0 - at.x, at.x - at.y, 0.0, at.y),
            second,
        );
    } else {
        weights = select(
            vec4<f32>(1.0 - at.x - at.y, at.x, at.y, 0.0),
            vec4<f32>(0.0, 1.0 - at.y, 1.0 - at.x, at.x + at.y - 1.0),
            second,
        );
    }
    return TerrainPlace(vec2<u32>(cell), weights, cell_plane(corners, second));
}

// A page's place in the heightfield, as a tile's uvs name it.
fn terrain_uv(part: u32, local: vec3<f32>) -> vec2<f32> {
    return local.xz + vec2<f32>(ray_rows[part].normal_x.w, ray_rows[part].normal_z.w);
}

// The tint's alpha at a hit.
fn terrain_alpha(part: u32, block: u32, local: vec3<f32>) -> f32 {
    let page = ray_page(part);
    if !page.detailed {
        return 1.0;
    }
    let place = terrain_place(page, block, local);
    var alpha = 0.0;
    for (var corner = 0u; corner < 4u; corner++) {
        let texel = page_place(page, place.cell + vec2<u32>(corner & 1u, corner >> 1u));
        alpha += place.weights[corner] * unpack_tint(page_texel(texel + 1u).xy).a;
    }
    return alpha;
}

// The surface of a part's page at a hit, in the part's own space.
struct TerrainPoint {
    // Smooth, and its triangle's.
    normal: vec3<f32>,
    geometric: vec3<f32>,
    // Its linear tint.
    color: vec3<f32>,
    // The width of its cells.
    width: f32,
};

fn terrain_point(part: u32, block: u32, local: vec3<f32>) -> TerrainPoint {
    let page = ray_page(part);
    let place = terrain_place(page, block, local);
    var normal = vec3<f32>(0.0);
    var color = vec3<f32>(0.0);
    for (var corner = 0u; corner < 4u; corner++) {
        let weight = place.weights[corner];
        if weight <= 0.0 {
            continue;
        }
        let vertex = place.cell + vec2<u32>(corner & 1u, corner >> 1u);
        let texel = page_place(page, vertex);
        let surface = page_texel(texel);
        normal += weight * normalize(mix(unpack_upward(surface.z), unpack_upward(surface.w), page_share(page, vertex)));
        color += weight * select(vec3<f32>(1.0), unpack_tint(page_texel(texel + 1u).xy).rgb, page.detailed);
    }
    return TerrainPoint(
        normalize(normal),
        normalize(vec3<f32>(-place.plane.y, page.width, -place.plane.z)),
        color,
        page.width,
    );
}
