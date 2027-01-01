#define_import_path rusty::cubes

// A mesh of cubes drawn from its faces (CUBE_FACES; render-wgpu
// `cube_pages.rs`), eight bytes each, which `svc_cube_faces` defines. It binds
// no vertex stream: every such mesh draws one index buffer, whose indices name
// a face and one of its corners, and what the vertex is follows from the face.
//
// The faces lie in a dedicated storage buffer (`cube_pages.rs`), two to a
// `vec4<u32>` element, after two header elements per 64-byte-aligned mesh:
// - the cell its faces' cells count from, and a cell's width;
// - the light at a corner of each of the four levels.

#import rusty::types::Part

@group(0) @binding(28) var<storage, read> cube_page_data: array<vec4<u32>>;

// The bits of `Part.palette.x`: the mesh's first 64-byte block, how many times a cell
// is twice as wide as half of one of its pictures' (`cube_cells`), whether it shades
// its corners, and whether a face is split between its brighter corners. The
// rest of the palette is where its pictures' places count from.
const CUBE_FIRST: u32 = 0x1ffffffu;
const CUBE_WIDER_AT: u32 = 25u;
const CUBE_SHADED: u32 = 0x40000000u;
const CUBE_BRIGHTER: u32 = 0x80000000u;
const CUBE_HEADER: u32 = 2u;

// The bits of a face of a cell that is cut, and of its third corner
// (`svc_cube_faces::Cut`).
const CUBE_CUT: u32 = 0x80000000u;
const CUBE_CUT_CORNERS: u32 = 0x40000000u;

// Corner `at` of its first three, in its first cell.
fn cube_cut_corner(face: vec2<u32>, at: u32) -> vec3<f32> {
    let corner = ((face.y & 0xffu) | ((face.y & CUBE_CUT_CORNERS) >> 22u)) >> (3u * at);
    return vec3<f32>(vec3<u32>(corner, corner >> 1u, corner >> 2u) & vec3<u32>(1u));
}

fn cube_direction(face: vec2<u32>) -> u32 {
    return (face.y >> 16u) & 7u;
}

fn cube_level(face: vec2<u32>, corner: u32) -> u32 {
    return (face.y >> (8u + 2u * corner)) & 3u;
}

// Whether `face`, of a mesh with a part's `flags`, is split from its corner 1
// to 3, and not from 0 to 2.
fn cube_split(flags: u32, face: vec2<u32>) -> bool {
    return (flags & CUBE_BRIGHTER) != 0u && (face.y & CUBE_CUT) == 0u
        && cube_level(face, 1u) + cube_level(face, 3u) > cube_level(face, 0u) + cube_level(face, 2u);
}

// `u` and `v` along a face's two axes and `out` across it, as x, y and z
// (`svc_cube_faces::in_plane_axes`).
fn cube_axes(direction: u32, u: f32, v: f32, out: f32) -> vec3<f32> {
    let level = select(vec3<f32>(u, v, out), vec3<f32>(v, out, u), (direction >> 1u) == 1u);
    return select(level, vec3<f32>(out, u, v), direction < 2u);
}

fn cube_normal(face: vec2<u32>) -> vec3<f32> {
    if (face.y & CUBE_CUT) != 0u {
        let second = cube_cut_corner(face, 1u);
        return normalize(cross(second - cube_cut_corner(face, 0u), cube_cut_corner(face, 2u) - second));
    }
    let direction = cube_direction(face);
    return cube_axes(direction, 0.0, 0.0, select(1.0, -1.0, (direction & 1u) != 0u));
}

// The place on `face` a share `along` of the way from its corner 0 to 1 and
// `over` of the way to 3, in cells from its mesh's base.
fn cube_place(face: vec2<u32>, along: f32, over: f32) -> vec3<f32> {
    let direction = cube_direction(face);
    let away = (direction & 1u) != 0u;
    let lo = vec3<u32>(face.x, face.x >> 8u, face.x >> 16u) & vec3<u32>(0xffu);
    let hi = (vec3<u32>(face.y >> 21u, face.y >> 24u, face.y >> 27u) & vec3<u32>(7u)) << vec3<u32>(8u);
    let first = vec3<f32>(lo | hi);
    if (face.y & CUBE_CUT) != 0u {
        let corner = cube_cut_corner(face, 0u);
        let second = cube_cut_corner(face, 1u);
        let runs = face.x >> 24u;
        // A triangle's fourth corner is its first.
        let up = select(over, min(along, over), runs == 0u);
        return first + corner + along * f32(max(runs, 1u)) * (second - corner) + up * (cube_cut_corner(face, 2u) - second);
    }
    let u = f32((face.x >> 24u) + 1u) * select(along, over, away);
    let v = f32((face.y & 0xffu) + 1u) * select(over, along, away);
    return first + cube_axes(direction, u, v, select(1.0, 0.0, away));
}

// The point `cell` cells from the grid's origin, in cells of the pictures of a
// mesh whose parts' palette is `palette`, from where their places count.
fn cube_cells(palette: vec4<u32>, cell: vec3<f32>) -> vec3<f32> {
    return cell * cube_width(palette) + bitcast<vec3<f32>>(palette.yzw);
}

// How many of their pictures' cells the cubes of such a mesh are wide.
fn cube_width(palette: vec4<u32>) -> f32 {
    return 0.5 * f32(1u << ((palette.x >> CUBE_WIDER_AT) & 31u));
}

// Where a face's picture has the grid point `point`
// (`svc_cube_faces::state_tile_point`): upright on its sides, whichever way
// its cell is turned, and turned with the cell on its top and bottom.
fn cube_tile(face: vec2<u32>, point: vec3<f32>) -> vec2<f32> {
    let direction = cube_direction(face);
    let away = (direction & 1u) != 0u;
    if (direction >> 1u) != 1u {
        let level = select(point.x, -point.z, direction < 2u);
        return vec2<f32>(select(level, -level, away), -point.y);
    }
    let turns = (face.y >> 19u) & 3u;
    let half = select(point.xz, -point.xz, turns >= 2u);
    let turned = select(half, vec2<f32>(-half.y, half.x), (turns & 1u) != 0u);
    return vec2<f32>(-turned.y, select(turned.x, -turned.x, away));
}

struct CubeVertex {
    position: vec3<f32>,
    normal: vec3<f32>,
    // Its place on its picture, in the picture's cells.
    tile: vec2<f32>,
    // White, its alpha its corner's light.
    color: vec4<f32>,
};

// The vertex index `index` stands for in the mesh `row`'s part draws: four a
// face. Its two triangles join their corners 0, 1, 2 and 0, 2, 3, so a face
// split the other way counts its corners from its second.
//
// `share` is of a mesh that comes in place of others, or goes (render-wgpu
// `pieces.rs`): above 0, how many of its faces have come; below 0, how many
// have gone. A face not there is a point.
fn cube_vertex(row: Part, index: u32, share: f32) -> CubeVertex {
    let mesh = row.palette.x;
    let first = (mesh & CUBE_FIRST) << 2u;
    let header = cube_page_data[first];
    let pair = cube_page_data[first + CUBE_HEADER + (index >> 3u)];
    let face = select(pair.xy, pair.zw, (index & 4u) != 0u);
    let corner = (index + select(0u, 1u, cube_split(mesh, face))) & 3u;
    let place = f32(((index >> 2u) * 2654435769u) >> 8u) / 16777216.0;
    let there = share == 0.0 || (place < abs(share)) == (share > 0.0);
    let along = select(0.0, 1.0, there && (corner == 1u || corner == 2u));
    let over = select(0.0, 1.0, there && corner >= 2u);
    let cell = vec3<f32>(bitcast<vec3<i32>>(header.xyz)) + cube_place(face, along, over);
    var light = 1.0;
    if (mesh & CUBE_SHADED) != 0u {
        light = bitcast<vec4<f32>>(cube_page_data[first + 1u])[cube_level(face, corner)];
    }
    return CubeVertex(
        cell * bitcast<f32>(header.w),
        cube_normal(face),
        cube_tile(face, cube_cells(row.palette, cell)),
        vec4<f32>(1.0, 1.0, 1.0, light),
    );
}

// Position alone, for depth-only shadow and prepass casters (`shadow.wgsl`):
// preserves the exact split diagonal and position of `cube_vertex` while
// skipping normal, tile coordinates, and the corner-occlusion texel read.
fn cube_position(row: Part, index: u32, share: f32) -> vec3<f32> {
    let mesh = row.palette.x;
    let first = (mesh & CUBE_FIRST) << 2u;
    let header = cube_page_data[first];
    let pair = cube_page_data[first + CUBE_HEADER + (index >> 3u)];
    let face = select(pair.xy, pair.zw, (index & 4u) != 0u);
    let corner = (index + select(0u, 1u, cube_split(mesh, face))) & 3u;
    let place = f32(((index >> 2u) * 2654435769u) >> 8u) / 16777216.0;
    let there = share == 0.0 || (place < abs(share)) == (share > 0.0);
    let along = select(0.0, 1.0, there && (corner == 1u || corner == 2u));
    let over = select(0.0, 1.0, there && corner >= 2u);
    let cell = vec3<f32>(bitcast<vec3<i32>>(header.xyz)) + cube_place(face, along, over);
    return cell * bitcast<f32>(header.w);
}
