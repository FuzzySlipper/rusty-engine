#define_import_path rusty::cubes_ray

// Rays against meshes of cubes, which the ray scene holds as triangles made
// for its build alone (render-wgpu `cube_corners.rs`): what a ray needs of the
// one it hit is read from the face (`rusty::cubes`).

#import rusty::cubes::{
    cube_cells, cube_level, cube_normal, cube_place, cube_split, cube_tile, CUBE_FIRST, CUBE_HEADER, CUBE_SHADED,
}
#import rusty::terrain_ray::ray_rows

// Dedicated cube-page storage buffer (`render-wgpu/src/cube_pages.rs`),
// addressed in 64-byte blocks (`<< 2u` to `vec4<u32>` texels).
@group(4) @binding(36) var<storage, read> ray_cube_pages: array<vec4<u32>>;

// The share of the way along each of its face's sides that a corner of a
// triangle is: the triangles join the face's corners 0, 1, 2 and 0, 2, 3.
fn cube_corner_share(triangle: u32, corner: u32) -> vec2<f32> {
    let at = select(corner, corner + 1u, corner != 0u && (triangle & 1u) != 0u);
    return vec2<f32>(select(0.0, 1.0, at == 1u || at == 2u), f32(at >> 1u));
}

fn ray_cube(part: u32, index: u32) -> vec2<u32> {
    let pair = ray_cube_pages[((ray_rows[part].palette.x & CUBE_FIRST) << 2u) + CUBE_HEADER + (index >> 1u)];
    return select(pair.xy, pair.zw, (index & 1u) != 0u);
}

// Where corner `corner` of `triangle` of `part` is, in the part's own space;
// the part's faces start at `first`.
fn ray_cube_corner(part: u32, first: u32, triangle: u32, corner: u32) -> vec3<f32> {
    let share = cube_corner_share(triangle, corner);
    let header = ray_cube_pages[(ray_rows[part].palette.x & CUBE_FIRST) << 2u];
    let place = cube_place(ray_cube(part, first + (triangle >> 1u)), share.x, share.y);
    return (vec3<f32>(bitcast<vec3<i32>>(header.xyz)) + place) * bitcast<f32>(header.w);
}

// What a ray met of a mesh of cubes.
struct CubeHit {
    // The way its face looks, in the part's own space.
    normal: vec3<f32>,
    // Its place on its picture, in the picture's cells, and its light.
    tile: vec2<f32>,
    light: f32,
};

fn ray_cube_hit(part: u32, first: u32, triangle: u32, barycentrics: vec2<f32>) -> CubeHit {
    let palette = ray_rows[part].palette;
    let mesh = palette.x;
    let face = ray_cube(part, first + (triangle >> 1u));
    let both = barycentrics.x + barycentrics.y;
    let share = select(vec2<f32>(both, barycentrics.y), vec2<f32>(barycentrics.x, both), (triangle & 1u) != 0u);
    let base = bitcast<vec3<i32>>(ray_cube_pages[(mesh & CUBE_FIRST) << 2u].xyz);
    let cell = vec3<f32>(base) + cube_place(face, share.x, share.y);
    var light = 1.0;
    if (mesh & CUBE_SHADED) != 0u {
        let levels = bitcast<vec4<f32>>(ray_cube_pages[((mesh & CUBE_FIRST) << 2u) + 1u]);
        let at = vec4<f32>(
            levels[cube_level(face, 0u)],
            levels[cube_level(face, 1u)],
            levels[cube_level(face, 2u)],
            levels[cube_level(face, 3u)],
        );
        // Between the corners of the triangle drawn there.
        if cube_split(mesh, face) {
            if share.x + share.y < 1.0 {
                light = at.x + share.x * (at.y - at.x) + share.y * (at.w - at.x);
            } else {
                light = at.z + (1.0 - share.x) * (at.w - at.z) + (1.0 - share.y) * (at.y - at.z);
            }
        } else if share.x > share.y {
            light = at.x + share.x * (at.y - at.x) + share.y * (at.z - at.y);
        } else {
            light = at.x + share.y * (at.w - at.x) + share.x * (at.z - at.w);
        }
    }
    return CubeHit(cube_normal(face), cube_tile(face, cube_cells(palette, cell)), light);
}
