#define_import_path rusty::volume_material

// What a voxel volume's cells are made of: its materials' rows, and their
// maps in arrays all volumes share (render-wgpu `volume_materials.rs`), so
// volumes of any materials draw together.

#import rusty::types::Surface
#import rusty::surface::{voxel_uv, mapped_normal}
#ifdef CELLS_TILED
#import rusty::surface::{hex_tiles_across, hex_rotate, hex_blend, hex_tilt, HexTiles, HexSample}
#endif
#import rusty::volume::{volume_row, volume_direction, volume_sight, volume_next, volume_beside, volume_normal, PixelRays, VolumeGrid, VolumeHit, NO_AXIS, NO_SLOT}

// The groups are `rusty::volume`'s.
#ifdef RAY_TRACE
@group(4) @binding(14) var volume_base: texture_2d_array<f32>;
@group(4) @binding(15) var volume_normals: texture_2d_array<f32>;
@group(4) @binding(16) var volume_orm: texture_2d_array<f32>;
@group(4) @binding(17) var volume_emission: texture_2d_array<f32>;
@group(4) @binding(18) var volume_linear: sampler;
#else
#ifdef MATERIAL_CELLS
// Only the holes are looked for.
@group(2) @binding(10) var volume_base: texture_2d_array<f32>;
@group(2) @binding(11) var volume_linear: sampler;
@group(2) @binding(12) var volume_normals: texture_2d_array<f32>;
@group(2) @binding(13) var volume_orm: texture_2d_array<f32>;
@group(2) @binding(14) var volume_emission: texture_2d_array<f32>;
#else
@group(1) @binding(3) var volume_base: texture_2d_array<f32>;
@group(1) @binding(4) var volume_normals: texture_2d_array<f32>;
@group(1) @binding(5) var volume_orm: texture_2d_array<f32>;
@group(1) @binding(6) var volume_emission: texture_2d_array<f32>;
@group(1) @binding(7) var volume_linear: sampler;
#endif
#endif

// Rows of `volume_rows` a material takes (`VolumeMaterial`).
const MATERIAL_ROWS: u32 = 9u;

const MATERIAL_UNLIT: u32 = 1u;
const MATERIAL_KEEPS_DRY: u32 = 2u;
// Its occlusion map also holds roughness and metalness.
const MATERIAL_ORM: u32 = 4u;
// It has holes where its alpha is under `VolumeMaterial.cutoff`.
const MATERIAL_MASKED: u32 = 8u;
// It is blended over what is behind it, and may cast a shadow even so.
const MATERIAL_BLENDED: u32 = 16u;
const MATERIAL_CASTS: u32 = 32u;
// Its faces show from inside their cells too.
const MATERIAL_TWO_SIDED: u32 = 64u;
// Its maps lie in the volume, however its cells turn.
const MATERIAL_TRIPLANAR: u32 = 128u;
// How each of its maps is sampled, three bits a map from this one on: it
// repeats, it is magnified to square texels, and it has no smaller levels.
const MATERIAL_MAP_BITS: u32 = 8u;
// Where the flags hold the roughness up to which it reflects the scene
// (`MaterialUniform.weather` z), in 255ths: 0 for one that does not.
const MATERIAL_REFLECTS_SHIFT: u32 = 24u;
// Its maps are read through stochastic tiles (CELLS_TILED), and light
// comes through it (CELLS_LEAVES), as row 7 says (`material_more`).
const MATERIAL_TILED: u32 = 0x100000u;
const MATERIAL_FOLIAGE: u32 = 0x200000u;
// Blended glass refraction (GLASS_REFRACTION) and tinted sun shadows, as
// row 8 says (`material_glass`).
const MATERIAL_REFRACTS: u32 = 0x400000u;
const MATERIAL_TINTED_SHADOW: u32 = 0x800000u;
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
    alpha: f32,
    cutoff: f32,
    // As `MaterialUniform.tile` and `sample_rect`.
    tile: vec4<f32>,
    rect: vec4<f32>,
    // Where its base, normal, occlusion and emission maps are, NO_SLOT for
    // one it has not, and their sizes (`held_map`).
    maps: vec4<u32>,
    sizes: vec4<u32>,
};

fn material_row(index: u32) -> u32 {
    return volume_row(0u).x + index * MATERIAL_ROWS;
}

fn volume_material(index: u32) -> VolumeMaterial {
    let row = material_row(index);
    let color = volume_row(row);
    let emission = bitcast<vec4<f32>>(volume_row(row + 1u));
    let packed = volume_row(row + 2u);
    let factors = bitcast<vec4<f32>>(packed);
    let alphas = unpack2x16unorm(packed.w);
    return VolumeMaterial(
        bitcast<vec3<f32>>(color.xyz),
        color.w,
        emission.xyz,
        emission.w,
        factors.x,
        factors.y,
        factors.z,
        alphas.x,
        alphas.y,
        bitcast<vec4<f32>>(volume_row(row + 3u)),
        bitcast<vec4<f32>>(volume_row(row + 4u)),
        volume_row(row + 5u),
        volume_row(row + 6u),
    );
}

// The light a leaf lets through (rgb) and the contrast of stochastic tiles.
fn material_more(index: u32) -> vec4<f32> {
    return bitcast<vec4<f32>>(volume_row(material_row(index) + 7u));
}

// Coloured sunlight transmitted through a blended material's shadow (rgb)
// and its thin glass refraction amount (w).
fn material_glass(index: u32) -> vec4<f32> {
    return bitcast<vec4<f32>>(volume_row(material_row(index) + 8u));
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
        return FaceBasis(vec3<f32>(0.0, 0.0, -1.0), vec3<f32>(normal.y, 0.0, 0.0));
    }
    return FaceBasis(vec3<f32>(normal.z, 0.0, -normal.x), vec3<f32>(0.0, -1.0, 0.0));
}

// Where a hit's surface reads its maps: the point in the tile, and how the
// tile coordinate moves over the pixel's right and lower neighbour, in tiles.
struct MapPlace {
    at: vec2<f32>,
    dx: vec2<f32>,
    dy: vec2<f32>,
};

// A map in its array: its slice, and its corner and size there in texels.
struct HeldMap {
    slice: u32,
    corner: vec2<u32>,
    size: vec2<u32>,
    repeats: bool,
};

fn held_map(material: VolumeMaterial, map: u32, bits: u32) -> HeldMap {
    let place = material.maps[map];
    let size = material.sizes[map];
    return HeldMap(
        place & 0xfffu,
        vec2<u32>((place >> 12u) & 0x3ffu, place >> 22u) * 16u,
        vec2<u32>(size & 0xffffu, size >> 16u),
        (bits & MAP_REPEATS) != 0u,
    );
}

// One level of a map at `at` in it, as a sampler of the map's own texture
// reads it: past the middle of its last texel lies that texel, or the first
// where the map repeats. `whole` reads the one texel `at` is in.
fn map_level(images: texture_2d_array<f32>, map: HeldMap, at: vec2<f32>, level: u32, whole: bool) -> vec4<f32> {
    let size = vec2<f32>(max(map.size >> vec2<u32>(level), vec2<u32>(1u)));
    let corner = vec2<f32>(map.corner >> vec2<u32>(level));
    let across = 1.0 / vec2<f32>(textureDimensions(images, level));
    let last = size - 0.5;
    var texel = at * size;
    if whole {
        texel = floor(texel) + 0.5;
    }
    let near = clamp(texel, vec2<f32>(0.5), last);
    let color = textureSampleLevel(images, volume_linear, (corner + near) * across, map.slice, f32(level));
    let past = max(max(0.5 - texel, texel - last), vec2<f32>(0.0));
    if !map.repeats || all(past <= vec2<f32>(0.0)) {
        return color;
    }
    let far = select(vec2<f32>(0.5), last, texel < vec2<f32>(0.5));
    let beside = textureSampleLevel(images, volume_linear, (corner + vec2<f32>(far.x, near.y)) * across,
        map.slice, f32(level));
    let below = textureSampleLevel(images, volume_linear, (corner + vec2<f32>(near.x, far.y)) * across,
        map.slice, f32(level));
    let opposite = textureSampleLevel(images, volume_linear, (corner + far) * across,
        map.slice, f32(level));
    return mix(mix(color, beside, past.x), mix(below, opposite, past.x), past.y);
}

// Map `map` (0 to 3, `VolumeMaterial.maps`) of `material`, at the mip level
// `rusty::surface::voxel_lod` picks a mesh.
fn read_map(images: texture_2d_array<f32>, map: u32, material: VolumeMaterial, place: MapPlace) -> vec4<f32> {
    let bits = material.flags >> (MATERIAL_MAP_BITS + map * 3u);
    let held = held_map(material, map, bits);
    let texels = (material.rect.zw - material.rect.xy) * vec2<f32>(held.size);
    let dx = place.dx * texels;
    let dy = place.dy * texels;
    var level = 0.0;
    if (bits & MAP_ONE_LEVEL) == 0u {
        level = clamp(0.5 * log2(max(max(dot(dx, dx), dot(dy, dy)), 1e-12)), 0.0,
            max(log2(min(texels.x, texels.y)) - 2.0, 0.0));
    }
    let magnified = level <= 0.0;
    let color = map_level(images, held, place.at, u32(level), magnified && (bits & MAP_NEAREST) != 0u);
    let between = fract(level);
    if between <= 0.0 {
        return color;
    }
    return mix(color, map_level(images, held, place.at, u32(level) + 1u, false), between);
}

// How the maps lie on a face, and a point's tile coordinate there: the uv a
// mesh of it has.
struct FacePlace {
    basis: FaceBasis,
    uv: vec2<f32>,
};

// `turns` are those of the face's cell, 0 where its maps do not turn with it,
// and `point` is one of the texture space.
fn face_place(normal: vec3<f32>, turns: u32, point: vec3<f32>) -> FacePlace {
    let basis = face_basis(turned(normal, turns));
    let place = turned(point, turns);
    return FacePlace(basis, vec2<f32>(dot(place, basis.u), dot(place, basis.v)));
}

// How a face reads its maps.
struct FaceMaps {
    basis: FaceBasis,
    // The basis is back in the volume's space by this many quarter turns.
    back: u32,
    uv: vec2<f32>,
    read: MapPlace,
};

// Its base map there, and through what it and the maps of its data were read.
struct FaceBase {
    color: vec4<f32>,
#ifdef CELLS_TILED
    is_tiled: bool,
    tiles: HexTiles,
    shares: vec3<f32>,
#endif
};

// `normal` is the way the hit's face looks and `turned_by` its cell's quarter
// turns; `dx` and
// `dy` say how the hit moves over the pixel's right and lower neighbour, in
// cells; `tile` is `VolumeGrid.tile` and `origin` where the volume's first cell
// lies among the pictures.
fn face_maps(
    material: VolumeMaterial,
    turned_by: u32,
    point: vec3<f32>,
    normal: vec3<f32>,
    dx: vec3<f32>,
    dy: vec3<f32>,
    tile: f32,
    origin: vec3<f32>,
) -> FaceMaps {
    let turns = select(turned_by & 3u, 0u, (material.flags & MATERIAL_TRIPLANAR) != 0u);
    var out: FaceMaps;
    out.back = (4u - turns) & 3u;
    let place = face_place(normal, turns, point * tile + origin);
    out.basis = place.basis;
    out.uv = place.uv;
    let across = turned(dx, turns) * tile;
    let down = turned(dy, turns) * tile;
    out.read.at = voxel_uv(out.uv, material.tile, material.rect);
    out.read.dx = vec2<f32>(dot(across, out.basis.u), dot(across, out.basis.v)) / material.tile.xy;
    out.read.dy = vec2<f32>(dot(down, out.basis.u), dot(down, out.basis.v)) / material.tile.xy;
    return out;
}

#ifdef CELLS_TILED
// Patch `i` of a map read through stochastic tiles.
fn read_patch(images: texture_2d_array<f32>, map: u32, material: VolumeMaterial, tiles: HexTiles, i: u32) -> vec4<f32> {
    let turn = tiles.turn[i];
    let repeats = ((material.flags >> (MATERIAL_MAP_BITS + map * 3u)) & MAP_REPEATS) != 0u;
    return read_map(images, map, material, MapPlace(select(tiles.uv[i], fract(tiles.uv[i]), repeats),
        hex_rotate(turn, tiles.dx), hex_rotate(turn, tiles.dy)));
}
#endif

// `index` is the material's.
fn face_base(material: VolumeMaterial, index: u32, maps: FaceMaps) -> FaceBase {
    var out: FaceBase;
    out.color = vec4<f32>(1.0);
    let has_map = material.maps.x != NO_SLOT;
#ifdef CELLS_TILED
    out.is_tiled = (material.flags & MATERIAL_TILED) != 0u;
    if out.is_tiled {
        out.tiles = hex_tiles_across((maps.uv - material.tile.zw) / material.tile.xy, maps.read.dx, maps.read.dy);
        var patches = array<vec4<f32>, 3>(vec4<f32>(1.0), vec4<f32>(1.0), vec4<f32>(1.0));
        if has_map {
            patches[0] = read_patch(volume_base, 0u, material, out.tiles, 0u);
            patches[1] = read_patch(volume_base, 0u, material, out.tiles, 1u);
            patches[2] = read_patch(volume_base, 0u, material, out.tiles, 2u);
        }
        let blend = hex_blend(patches, out.tiles.corner, material_more(index).w);
        out.color = blend.color;
        out.shares = blend.shares;
        return out;
    }
#endif
    if has_map {
        out.color = read_map(volume_base, 0u, material, maps.read);
    }
    return out;
}

// A face's sample of its normal map, in the map's own frame.
fn face_normal_sample(material: VolumeMaterial, maps: FaceMaps, base: FaceBase) -> vec3<f32> {
#ifdef CELLS_TILED
    if base.is_tiled {
        let tiles = base.tiles;
        return (hex_tilt(tiles.turn[0], read_patch(volume_normals, 1u, material, tiles, 0u).xyz) * base.shares.x
            + hex_tilt(tiles.turn[1], read_patch(volume_normals, 1u, material, tiles, 1u).xyz) * base.shares.y
            + hex_tilt(tiles.turn[2], read_patch(volume_normals, 1u, material, tiles, 2u).xyz) * base.shares.z)
            * 0.5 + 0.5;
    }
#endif
    return read_map(volume_normals, 1u, material, maps.read).rgb;
}

// Of its occlusion map, which only with roughness and metalness in it is read
// through the tiles.
fn face_orm(material: VolumeMaterial, maps: FaceMaps, base: FaceBase) -> vec3<f32> {
#ifdef CELLS_TILED
    if base.is_tiled && (material.flags & MATERIAL_ORM) != 0u {
        return read_patch(volume_orm, 2u, material, base.tiles, 0u).rgb * base.shares.x
            + read_patch(volume_orm, 2u, material, base.tiles, 1u).rgb * base.shares.y
            + read_patch(volume_orm, 2u, material, base.tiles, 2u).rgb * base.shares.z;
    }
#endif
    return read_map(volume_orm, 2u, material, maps.read).rgb;
}

struct VolumeSurface {
    // Its normal and position are still in the volume's own space, the
    // position in cells.
    surface: Surface,
    unlit: bool,
    keeps_dry: bool,
    // Its material has holes.
    masked: bool,
    // The roughness up to which it reflects the scene.
    reflects: f32,
    // Thin glass refraction strength (0 to 1).
    refraction: f32,
};

// The surface where a ray hit a face that looks along `normal`; the rest is
// `face_maps`'.
fn volume_surface(
    grid: VolumeGrid,
    hit: VolumeHit,
    normal: vec3<f32>,
    dx: vec3<f32>,
    dy: vec3<f32>,
    origin: vec3<f32>,
) -> VolumeSurface {
    let palette = volume_row(grid.palette + hit.entry);
    let index = face_material(palette, face_of(normal));
    let material = volume_material(index);
    let maps = face_maps(material, palette.w, hit.point, normal, dx, dy, grid.tile, origin);
    let base = face_base(material, index, maps);
    let read = maps.read;

    var out: VolumeSurface;
    out.unlit = (material.flags & MATERIAL_UNLIT) != 0u;
    out.keeps_dry = (material.flags & MATERIAL_KEEPS_DRY) != 0u;
    out.masked = (material.flags & MATERIAL_MASKED) != 0u;
    out.reflects = f32(material.flags >> MATERIAL_REFLECTS_SHIFT) / 255.0;
    out.refraction = select(0.0, material_glass(index).w, (material.flags & MATERIAL_REFRACTS) != 0u);
    var surface: Surface;
    surface.world_position = hit.point;
    surface.normal = normal;
    surface.uv = maps.uv;
    surface.cube_width = 1.0;
    surface.occlusion = 1.0;
    surface.tint = vec4<f32>(material.color, material.alpha);
    surface.base = surface.tint * base.color;
    surface.emission = material.emission;
    if material.maps.w != NO_SLOT {
        surface.emission *= read_map(volume_emission, 3u, material, read).rgb;
    }
    var roughness = material.roughness;
    surface.metalness = material.metalness;
    if material.maps.z != NO_SLOT {
        let orm = face_orm(material, maps, base);
        surface.occlusion *= 1.0 + material.occlusion * (orm.r - 1.0);
        if (material.flags & MATERIAL_ORM) != 0u {
            roughness *= orm.g;
            surface.metalness *= orm.b;
        }
    }
    surface.roughness = clamp(roughness, 0.0525, 1.0);
    if material.maps.y != NO_SLOT {
        surface.normal = mapped_normal(normal, turned(maps.basis.u, maps.back), -turned(maps.basis.v, maps.back),
            face_normal_sample(material, maps, base), material.normal_scale);
    }
#ifdef CELLS_LEAVES
    if (material.flags & MATERIAL_FOLIAGE) != 0u {
        surface.transmission = material_more(index).rgb;
    }
#endif
    if hit.back {
        surface.normal = -surface.normal;
    }
    out.surface = surface;
    return out;
}

// Cells seen through --------------------------------------------------------

// What a ray stops at that goes on through some of a volume's cells: what an
// eye is shown opaque, the holes and the unseen backs of faces aside; what is
// opaque from either side, as a mesh is to any ray; with that, what casts a
// shadow though it blends; only what has no holes at all; or what casts by the
// faces toward a lamp alone, as a mesh through the lamp's near view.
const SEES_SHOWN: u32 = 0u;
const SEES_OPAQUE: u32 = 1u;
const SEES_CASTERS: u32 = 2u;
const SEES_SOLID: u32 = 3u;
const SEES_TOWARD: u32 = 4u;

// What a ray's hit on a face means to it.
const FACE_UNSEEN: u32 = 0u;
const FACE_BLENDED: u32 = 1u;
const FACE_STOPS: u32 = 2u;

#ifdef CELLS_LEAVES
// How the ray is taken through leaves: its pixel's place in a dither, which of
// the pixel's samples it is and of how many. Of none, they stop it where their
// alpha is not under the cutoff.
var<private> foliage_ray: vec3<f32>;

// Whether a leaf with `alpha` where the ray meets it stops it: as `rusty::view`
// `foliage_share` has it cover its pixel, where `texels` of its map fall in
// one, by as many of the pixel's rays, which ones by its cell.
fn leaf_stops(alpha: f32, cutoff: f32, texels: f32, cell: vec3<i32>) -> bool {
    let share = mix(select(0.0, 1.0, alpha >= cutoff), alpha, clamp(log2(max(texels, 1.0)), 0.0, 1.0));
    let samples = u32(foliage_ray.z);
    let hash = (bitcast<u32>(cell.x) * 73856093u) ^ (bitcast<u32>(cell.y) * 19349663u) ^ (bitcast<u32>(cell.z) * 83492791u);
    let place = fract(foliage_ray.x + f32((hash >> 13u) & 15u) / 16.0);
    let rank = (u32(foliage_ray.y) + (hash >> 7u)) % samples;
    return share * foliage_ray.z + place >= f32(rank) + 1.0;
}

fn is_leaf(grid: VolumeGrid, hit: VolumeHit) -> bool {
    let index = face_material(volume_row(grid.palette + hit.entry), face_of(volume_normal(hit)));
    return (volume_row(material_row(index)).w & MATERIAL_FOLIAGE) != 0u;
}
#endif

// What `hit` is to a ray that stops at what `sees` says.
fn face_seen(grid: VolumeGrid, hit: VolumeHit, rays: PixelRays, origin: vec3<f32>, sees: u32) -> u32 {
    let palette = volume_row(grid.palette + hit.entry);
    let normal = volume_normal(hit);
    let index = face_material(palette, face_of(normal));
    let flags = volume_row(material_row(index)).w;
    let one_sided = (flags & MATERIAL_TWO_SIDED) == 0u;
    let casts = sees == SEES_CASTERS || sees == SEES_TOWARD;
    if hit.back && (sees == SEES_TOWARD || (sees == SEES_SHOWN && one_sided)) {
        return FACE_UNSEEN;
    }
    if (flags & MATERIAL_MASKED) != 0u {
        if sees == SEES_SOLID {
            return FACE_UNSEEN;
        }
        let material = volume_material(index);
        var alpha = material.alpha;
        if material.maps.x != NO_SLOT {
            var dx = volume_beside(hit, rays.right, rays.eye) - hit.point;
            var dy = volume_beside(hit, rays.below, rays.eye) - hit.point;
            if casts && (flags & MATERIAL_TILED) == 0u {
                // At the map's largest level, as a mesh's caster reads it.
                dx = vec3<f32>(0.0);
                dy = vec3<f32>(0.0);
            }
            let maps = face_maps(material, palette.w, hit.point, normal, dx, dy, grid.tile, origin);
            alpha *= face_base(material, index, maps).color.a;
#ifdef CELLS_LEAVES
            if (flags & MATERIAL_FOLIAGE) != 0u && foliage_ray.z > 0.0 {
                let across = max(abs(maps.read.dx) + abs(maps.read.dy), vec2<f32>(0.0));
                let texels = across * vec2<f32>(vec2<u32>(material.sizes.x & 0xffffu, material.sizes.x >> 16u));
                if !leaf_stops(alpha, material.cutoff, max(texels.x, texels.y), hit.cell) {
                    return FACE_UNSEEN;
                }
                alpha = material.cutoff;
            }
#endif
        }
        if alpha < material.cutoff {
            return FACE_UNSEEN;
        }
    }
    if (flags & MATERIAL_BLENDED) == 0u || (casts && (flags & MATERIAL_CASTS) != 0u) {
        return FACE_STOPS;
    }
    return FACE_BLENDED;
}

// Where a palette entry's row has a bit for each of its faces whose material
// has a draw of its own in this volume.
const FACE_APART_SHIFT: u32 = 24u;

// Which draw of a volume's the face with `normal` of a cell of `entry` is one
// of: its own (0), that of the faces that reflect the scene (1), or two more
// than the material, where that has a draw of its own.
fn face_drawer(grid: VolumeGrid, entry: u32, normal: vec3<f32>) -> u32 {
    let palette = volume_row(grid.palette + entry);
    let face = face_of(normal);
    let index = face_material(palette, face);
#ifdef CELLS_APART
    if ((palette.w >> (FACE_APART_SHIFT + face)) & 1u) != 0u {
        return index + 2u;
    }
#endif
#ifdef FACES_REFLECT
    let flags = volume_row(material_row(index)).w;
    return u32((flags & MATERIAL_BLENDED) == 0u && (flags >> MATERIAL_REFLECTS_SHIFT) != 0u);
#else
    return 0u;
#endif
}

// Whether the face with `normal` of a cell of `entry` stops every ray.
fn is_whole(grid: VolumeGrid, entry: u32, normal: vec3<f32>) -> bool {
    let index = face_material(volume_row(grid.palette + entry), face_of(normal));
    return (volume_row(material_row(index)).w & (MATERIAL_MASKED | MATERIAL_BLENDED)) == 0u;
}

// The first face that stops the ray, as `rusty::volume` `volume_trace` finds
// the first of a volume no ray goes through.
fn volume_see(grid: VolumeGrid, rays: PixelRays, origin: vec3<f32>, start: f32, sees_out: bool, sees: u32) -> VolumeHit {
    let direction = volume_direction(rays.point, rays.eye);
    var sight = volume_sight(grid, rays.point, direction, start, sees_out);
    var through = false;
    loop {
        var hit = volume_next(grid, rays.point, direction, &sight);
        hit.through = through;
        if !hit.found || hit.axis == NO_AXIS {
            return hit;
        }
        let seen = face_seen(grid, hit, rays, origin, sees);
        if seen == FACE_STOPS {
            return hit;
        }
        through |= seen == FACE_BLENDED;
    }
    return VolumeHit();
}
