#define_import_path rusty::volume_material

// What a voxel volume's cells are made of: its materials' rows, and their
// maps as slices of arrays all volumes share (render-wgpu
// `volume_materials.rs`), so volumes of any materials draw together.

#import rusty::types::Surface
#import rusty::surface::{voxel_uv, mapped_normal}
#import rusty::volume::{volume_row, VolumeGrid, VolumeHit, NO_SLOT}

// The samplers magnify smoothly, clamped to the edge or repeating, or to
// square texels. The groups are `rusty::volume`'s.
#ifdef RAY_TRACE
@group(4) @binding(14) var volume_base: texture_2d_array<f32>;
@group(4) @binding(15) var volume_normals: texture_2d_array<f32>;
@group(4) @binding(16) var volume_orm: texture_2d_array<f32>;
@group(4) @binding(17) var volume_emission: texture_2d_array<f32>;
@group(4) @binding(18) var volume_smooth: sampler;
@group(4) @binding(19) var volume_repeating: sampler;
@group(4) @binding(20) var volume_nearest: sampler;
#else
@group(1) @binding(3) var volume_base: texture_2d_array<f32>;
@group(1) @binding(4) var volume_normals: texture_2d_array<f32>;
@group(1) @binding(5) var volume_orm: texture_2d_array<f32>;
@group(1) @binding(6) var volume_emission: texture_2d_array<f32>;
@group(1) @binding(7) var volume_smooth: sampler;
@group(1) @binding(8) var volume_repeating: sampler;
@group(1) @binding(9) var volume_nearest: sampler;
#endif

// Rows of `volume_rows` a material takes (`VolumeMaterial`).
const MATERIAL_ROWS: u32 = 6u;

const MATERIAL_UNLIT: u32 = 1u;
const MATERIAL_KEEPS_DRY: u32 = 2u;
// Its occlusion map also holds roughness and metalness.
const MATERIAL_ORM: u32 = 4u;
// How each of its maps is sampled, three bits a map from this one on: it
// repeats, it is magnified to square texels, and it has no smaller levels.
const MATERIAL_MAP_BITS: u32 = 8u;
const MAP_REPEATS: u32 = 1u;
const MAP_NEAREST: u32 = 2u;
const MAP_ONE_LEVEL: u32 = 4u;

struct VolumeMaterial {
    color: vec3<f32>,
    flags: u32,
    emission: vec3<f32>,
    normal_scale: f32,
    roughness: f32,
    metalness: f32,
    occlusion: f32,
    // As `MaterialUniform.tile` and `sample_rect`.
    tile: vec4<f32>,
    rect: vec4<f32>,
    // The slices of its base, normal, occlusion and emission maps, NO_SLOT
    // for one it has not.
    maps: vec4<u32>,
};

fn volume_material(index: u32) -> VolumeMaterial {
    let row = volume_row(0u).x + index * MATERIAL_ROWS;
    let color = volume_row(row);
    let emission = bitcast<vec4<f32>>(volume_row(row + 1u));
    let factors = bitcast<vec4<f32>>(volume_row(row + 2u));
    return VolumeMaterial(
        bitcast<vec3<f32>>(color.xyz),
        color.w,
        emission.xyz,
        emission.w,
        factors.x,
        factors.y,
        factors.z,
        bitcast<vec4<f32>>(volume_row(row + 3u)),
        bitcast<vec4<f32>>(volume_row(row + 4u)),
        volume_row(row + 5u),
    );
}

// The face of a cell that looks along `normal`: +X, -X, +Y, -Y, +Z, -Z.
fn face_of(normal: vec3<f32>) -> u32 {
    if normal.x != 0.0 {
        return select(1u, 0u, normal.x > 0.0);
    }
    if normal.y != 0.0 {
        return select(3u, 2u, normal.y > 0.0);
    }
    return select(5u, 4u, normal.z > 0.0);
}

// A palette entry's row: `rusty::volume` `volume_rows`.
fn face_material(palette: vec4<u32>, face: u32) -> u32 {
    return (palette[face >> 1u] >> ((face & 1u) * 16u)) & 0xffffu;
}

// `v` as a cell turned `turns` quarters about the vertical holds it before
// its turn, and back (svc-mesh `state_direction`, `voxel_tile_offset`).
fn turned(v: vec3<f32>, turns: u32) -> vec3<f32> {
    switch turns {
        case 1u: { return vec3<f32>(-v.z, v.y, v.x); }
        case 2u: { return vec3<f32>(-v.x, v.y, -v.z); }
        case 3u: { return vec3<f32>(v.z, v.y, -v.x); }
        default: { return v; }
    }
}

// The way a face's textures run along +u and +v (svc-mesh
// `voxel_surface_texture_basis`).
struct FaceBasis {
    u: vec3<f32>,
    v: vec3<f32>,
};

fn face_basis(normal: vec3<f32>) -> FaceBasis {
    if normal.y != 0.0 {
        return FaceBasis(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(normal.y, 0.0, 0.0));
    }
    return FaceBasis(vec3<f32>(-normal.z, 0.0, normal.x), vec3<f32>(0.0, -1.0, 0.0));
}

// Where a hit's surface reads its maps: the point in the tile, and how the
// tile coordinate moves over the pixel's right and lower neighbour, in tiles.
struct MapPlace {
    at: vec2<f32>,
    dx: vec2<f32>,
    dy: vec2<f32>,
};

// Map `map` (0 to 3, `VolumeMaterial.maps`) of `material`, at the mip level
// `rusty::surface::voxel_lod` picks a mesh.
fn read_map(images: texture_2d_array<f32>, map: u32, material: VolumeMaterial, place: MapPlace) -> vec3<f32> {
    let bits = material.flags >> (MATERIAL_MAP_BITS + map * 3u);
    let slice = material.maps[map];
    let texels = (material.rect.zw - material.rect.xy) * vec2<f32>(textureDimensions(images, 0));
    let dx = place.dx * texels;
    let dy = place.dy * texels;
    var level = 0.0;
    if (bits & MAP_ONE_LEVEL) == 0u {
        level = clamp(0.5 * log2(max(max(dot(dx, dx), dot(dy, dy)), 1e-12)), 0.0,
            max(log2(min(texels.x, texels.y)) - 2.0, 0.0));
    }
    if (bits & MAP_NEAREST) != 0u {
        return textureSampleLevel(images, volume_nearest, place.at, slice, level).rgb;
    }
    if (bits & MAP_REPEATS) != 0u {
        return textureSampleLevel(images, volume_repeating, place.at, slice, level).rgb;
    }
    return textureSampleLevel(images, volume_smooth, place.at, slice, level).rgb;
}

struct VolumeSurface {
    // Its normal and position are still in the volume's own space, the
    // position in cells.
    surface: Surface,
    unlit: bool,
    keeps_dry: bool,
};

// The surface where a ray hit, facing `normal`. `dx` and `dy` say how the hit
// moves over the pixel's right and lower neighbour, in cells; `origin` is the
// texture-space cell of the volume's first.
fn volume_surface(
    grid: VolumeGrid,
    hit: VolumeHit,
    normal: vec3<f32>,
    dx: vec3<f32>,
    dy: vec3<f32>,
    origin: vec3<f32>,
) -> VolumeSurface {
    let palette = volume_row(grid.palette + hit.entry);
    let material = volume_material(face_material(palette, face_of(normal)));
    let turns = palette.w;
    let basis = face_basis(turned(normal, turns));
    let place = turned(hit.point + origin, turns);
    let uv = vec2<f32>(dot(place, basis.u), dot(place, basis.v));
    let across = turned(dx, turns);
    let down = turned(dy, turns);
    var read: MapPlace;
    read.at = voxel_uv(uv, material.tile, material.rect);
    read.dx = vec2<f32>(dot(across, basis.u), dot(across, basis.v)) / material.tile.xy;
    read.dy = vec2<f32>(dot(down, basis.u), dot(down, basis.v)) / material.tile.xy;

    var out: VolumeSurface;
    out.unlit = (material.flags & MATERIAL_UNLIT) != 0u;
    out.keeps_dry = (material.flags & MATERIAL_KEEPS_DRY) != 0u;
    var surface: Surface;
    surface.world_position = hit.point;
    surface.normal = normal;
    surface.uv = uv;
    surface.occlusion = 1.0;
    surface.tint = vec4<f32>(material.color, 1.0);
    surface.base = surface.tint;
    if material.maps.x != NO_SLOT {
        surface.base *= vec4<f32>(read_map(volume_base, 0u, material, read), 1.0);
    }
    surface.emission = material.emission;
    if material.maps.w != NO_SLOT {
        surface.emission *= read_map(volume_emission, 3u, material, read);
    }
    var roughness = material.roughness;
    surface.metalness = material.metalness;
    if material.maps.z != NO_SLOT {
        let orm = read_map(volume_orm, 2u, material, read);
        surface.occlusion *= 1.0 + material.occlusion * (orm.r - 1.0);
        if (material.flags & MATERIAL_ORM) != 0u {
            roughness *= orm.g;
            surface.metalness *= orm.b;
        }
    }
    surface.roughness = clamp(roughness, 0.0525, 1.0);
    if material.maps.y != NO_SLOT {
        // The basis back in the volume's space: a turn less makes up for the
        // turns before.
        let back = (4u - turns) & 3u;
        surface.normal = mapped_normal(normal, turned(basis.u, back), -turned(basis.v, back),
            read_map(volume_normals, 1u, material, read), material.normal_scale);
    }
    out.surface = surface;
    return out;
}
