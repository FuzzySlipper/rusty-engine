#define_import_path rusty::card

// A mesh drawn as a card (IMPOSTOR; render-wgpu `impostor.rs`): its outline,
// facing the eye, whose every fragment is a ray through the views baked of the
// mesh from a hemi-octahedral grid of directions around it.
//
// The grid's points are its views, the outermost at the lowest elevation
// baked, so a direction always lies in a triangle of three views and slides
// between them without a seam. Each view is a parallel projection of the mesh
// onto a plane through its middle, with how far in front of that plane the
// mesh stood at each texel. The fragment's ray is followed to that depth in
// each view, so the views agree on where a branch is, and the three are
// mixed by how near they are and by how near the eye each says the surface
// is: a branch in front is not mixed with the crown behind it.
//
// Everything a texel holds is multiplied by its coverage, so texels average
// (filtering, smaller levels) into what they show together, without the
// colour of what is not there. The three atlases, on the material's base,
// normal and occlusion slots:
// - the base colour, and coverage;
// - the mean normal in the mesh's space, from 0 to 1, and how much light the
//   surface lets through, as a share of the material's `foliage`;
// - the depth toward the view from 0 to 1 across the mesh, roughness,
//   occlusion, and coverage again.
//
// The material's `parameters` hold:
// 0: the middle of the mesh's bounds; the sine of how far below level the
//    lowest views look up from
// 1: the bounds' half size; the mesh's radius about its middle's vertical
// 2: views a side of the grid, texels a side of a view, the texels around a
//    view left empty, the smallest level
// 3: views mixed (1 or 3), times the depth is looked up, how much finer a
//    level is read than the pixel's size asks for; the levels of the card's
//    corners (4 or 2)

#import rusty::depth::{DEPTH_FAR, DEPTH_NEAR}
#import rusty::types::Part
#import rusty::wind::CardLean
#import rusty::material::{material, albedo, albedo_sampler, emissive_map, normal_map, normal_sampler, occlusion_map, occlusion_sampler}

// How far the mesh reaches from its middle along `axis` (of unit length):
// within its bounds, and within the cylinder around it.
fn card_reach(axis: vec3<f32>) -> f32 {
    let half = material.parameters[1];
    return min(dot(abs(axis), half.xyz), half.w * length(axis.xz) + half.y * abs(axis.y));
}

// The right of a view seen from `toward`: level.
fn card_right(toward: vec3<f32>) -> vec3<f32> {
    let level = vec2<f32>(toward.z, -toward.x);
    let across = length(level);
    if across < 1e-4 {
        return vec3<f32>(1.0, 0.0, 0.0);
    }
    return vec3<f32>(level.x / across, 0.0, level.y / across);
}

// The table of outlines, in the place of a glow map: for each of the sides and
// of the bands of heights the eye looks from, the right and the left corner at
// four levels (render-wgpu `card_outlines.rs`). A row a band: first those of
// cards of four levels, then of two, which have the lowest and the highest.
const CARD_SIDES: f32 = 24.0;
const CARD_BANDS: f32 = 8.0;
const CARD_WIDEST: f32 = 2.0;

// Where the outline of the mesh seen from `toward` has its corner on the
// `right` or the left at `level` (0 at the bottom to 3): how far out, in
// radii, and how far up, of what the cylinder around the mesh reaches.
fn card_corner(toward: vec3<f32>, right: bool, level: u32) -> vec2<f32> {
    // From below, the mirror of what it shows from the opposite side above.
    let below = toward.y < 0.0;
    let flat = select(toward.xz, -toward.xz, below);
    // The view from straight above has its right along x (`card_right`).
    let turn = select(0.0, fract(atan2(flat.x, flat.y) / 6.2831853), dot(flat, flat) > 1e-8);
    let side = u32(min(turn * CARD_SIDES, CARD_SIDES - 1.0));
    let band = u32(min(abs(toward.y) * CARD_BANDS, CARD_BANDS - 1.0));
    let row = band + select(u32(CARD_BANDS), 0u, material.parameters[3].w > 2.0);
    let corners = textureLoad(emissive_map, vec2<u32>(side * 4u + level, row), 0);
    let at = select(corners.zw, corners.xy, right != below);
    return vec2<f32>(at.x * CARD_WIDEST, at.y * 2.0 - 1.0);
}

// A direction from the mesh to its place in the grid, 0 to 1 each way: its
// height above the lowest views stretched over the hemisphere, then
// hemi-octahedrally. A direction below them has the place of the one above.
fn card_place(toward: vec3<f32>) -> vec2<f32> {
    let low = material.parameters[0].w;
    let height = clamp((toward.y + low) / (1.0 + low), 0.0, 1.0);
    let level = toward.xz * sqrt((1.0 - height * height) / max(1.0 - toward.y * toward.y, 1e-8));
    let p = level / max(abs(level.x) + height + abs(level.y), 1e-6);
    return vec2<f32>(p.x + p.y, p.x - p.y) * 0.5 + 0.5;
}

// The direction a place in the grid is seen from (render-wgpu
// `impostor::card_direction` is the same).
fn card_direction(place: vec2<f32>) -> vec3<f32> {
    let low = material.parameters[0].w;
    let f = place * 2.0 - 1.0;
    let p = vec2<f32>(f.x + f.y, f.x - f.y) * 0.5;
    let spread = normalize(vec3<f32>(p.x, max(1.0 - abs(p.x) - abs(p.y), 0.0), p.y));
    let y = spread.y * (1.0 + low) - low;
    let level = spread.xz * sqrt(max(1.0 - y * y, 0.0) / max(1.0 - spread.y * spread.y, 1e-8));
    return vec3<f32>(level.x, y, level.y);
}

struct CardVertex {
    // The corner, in the world before the wind, and how far the wind moves it:
    // by the straight lean the rays take.
    world: vec3<f32>,
    leaned: vec3<f32>,
    // The corner and the eye (`rusty::eye::projection_eye`), in the mesh's
    // space as it stands before the wind leans it: a lean is the same shear
    // of the mesh and of the rays that see it. And the bow of what the wind
    // moves (`rusty::wind::CardLean`), of the mesh's metres: `point.w`.
    point: vec4<f32>,
    eye: vec4<f32>,
    // The mesh's space to the world, without the wind.
    turn: mat3x3<f32>,
    // The three views around the eye's direction: the lower corner of their
    // cell in the grid, 1 for its upper triangle; and the first two's shares.
    // Then `card_bowed`'s scale, in the mesh's space: `cell.w`, `shares.zw`.
    // Packed, as a fragment stage takes no more inputs than the world pass's
    // cards have.
    cell: vec4<f32>,
    shares: vec4<f32>,
    // The straight lean, in the world: at the ground, and how much more each
    // metre up.
    lean: mat2x3<f32>,
};

// How far a mesh with a bow of `bow.w` stands, at `height`, from the straight
// lean the card's rays take: the bow's tangent at the middle of the mesh.
// `bow.xyz`: how far the wind moves the straight lean's each metre, times
// `bow.w² / (middle + bow.w)²`.
fn card_bowed(bow: vec4<f32>, height: f32) -> vec3<f32> {
    let up = max(height, 0.0);
    let away = up - max(material.parameters[0].y, 0.0);
    return bow.xyz * (away * away / max(up + bow.w, 1e-6));
}

// The outline's `corner` (its side, -1 or 1, and its level) of a copy placed by
// `row` and drawn at `keep` of its size, for the eye at `eye` from the copy's
// origin, in the world. `lean`: how the wind has the mesh. The rays take a
// straight lean, one shear of the whole mesh, and `card_layer` the rest of a
// bow.
fn card_vertex(row: Part, corner: vec2<f32>, eye: vec4<f32>, lean: CardLean, keep: f32) -> CardVertex {
    let size = length(row.model[0].xyz);
    let turn = mat3x3<f32>(row.model[0].xyz / size, row.model[1].xyz / size, row.model[2].xyz / size);
    let drawn = size * max(keep, 1e-3);
    var out: CardVertex;
    out.turn = mat3x3<f32>(turn[0] * drawn, turn[1] * drawn, turn[2] * drawn);
    let middle = material.parameters[0].xyz;
    // A copy its distance fade shrinks bows as it did at its size.
    let bow = lean.bow / max(keep, 1e-3);
    // The tangent of `rusty::wind::wind_reach` at the middle: its value at
    // the ground (x) and its rise (y).
    let share = max(middle.y, 0.0) / max(max(middle.y, 0.0) + bow, 1e-6);
    let line = vec2<f32>(-share * share * bow, share * (2.0 - share));
    let bowed = transpose(turn) * lean.along * ((1.0 - share) * (1.0 - share));
    out.eye = vec4<f32>(transpose(turn) * (eye.xyz - lean.along * (line.x * drawn * eye.w + line.y * eye.y))
        / select(1.0, drawn, eye.w > 0.0), eye.w);
    let offset_from_middle = out.eye.xyz - middle * eye.w;
    let away = length(offset_from_middle);
    let toward = offset_from_middle / max(away, 1e-6);
    let right = card_right(toward);
    let up = cross(toward, right);
    // A bow stands off its tangent to one side, most at an end of the mesh:
    // the outline reaches that much further there.
    let half_height = material.parameters[1].y;
    let low = card_bowed(vec4<f32>(bowed, bow), middle.y - half_height);
    let high = card_bowed(vec4<f32>(bowed, bow), middle.y + half_height);
    let off = select(low, high, dot(high, high) > dot(low, low));
    let half = material.parameters[1];
    let at = card_corner(toward, corner.x > 0.0, u32(corner.y));
    let upper_half = corner.y > 1.5;
    let bows = vec2<f32>(dot(off, right), dot(off, up));
    let across = corner.x * (at.x * half.w + abs(bows.y)) + select(min(bows.x, 0.0), max(bows.x, 0.0), corner.x > 0.0);
    let along = clamp(at.y * (half.w * length(up.xz) + half.y * abs(up.y)), -card_reach(up), card_reach(up))
        + select(min(bows.y, 0.0), max(bows.y, 0.0), upper_half);
    // What stands nearer the eye than the middle shows wider than it is.
    var widened = 1.0;
    if eye.w > 0.0 {
        widened = away / max(away - card_reach(toward) - max(dot(off, toward), 0.0), away * 0.2);
    }
    let offset = (right * across + up * along) * widened;
    out.point = vec4<f32>(middle + offset, bow);
    let placed = out.turn * out.point.xyz;
    out.world = row.model[3].xyz + placed;
    out.lean = mat2x3<f32>(lean.along * (line.x * drawn), lean.along * line.y);
    out.leaned = out.lean[0] + out.lean[1] * placed.y;

    let steps = max(material.parameters[2].x - 1.0, 1.0);
    let place = card_place(toward) * steps;
    let cell = clamp(floor(place), vec2<f32>(0.0), vec2<f32>(steps - 1.0));
    let within = place - cell;
    let upper = within.x + within.y > 1.0;
    out.cell = vec4<f32>(cell, select(0.0, 1.0, upper), bowed.x);
    var shares = select(vec3<f32>(1.0 - within.x - within.y, within.x, within.y),
        vec3<f32>(within.x + within.y - 1.0, 1.0 - within.x, 1.0 - within.y), upper);
    if material.parameters[3].x < 2.0 {
        let most = max(shares.x, max(shares.y, shares.z));
        shares = select(vec3<f32>(0.0, 0.0, 1.0),
            select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), shares.x == most),
            max(shares.x, shares.y) == most);
    }
    out.shares = vec4<f32>(shares.xy, bowed.yz);
    return out;
}

// The depth of the nearest that the mesh `card` shows can stand, through
// `to_clip`, which takes places from `camera`: a near card is drawn there, so
// that no fragment of it writes a nearer one. That promise (EARLY_DEPTH) lets
// the GPU drop a fragment behind what is drawn already before it looks into
// the views.
fn card_front(row: Part, card: CardVertex, to_clip: mat4x4<f32>, camera: vec3<f32>) -> f32 {
    let rows = transpose(to_clip);
    let half = material.parameters[1].y;
    let middle = material.parameters[0].xyz;
    let place = card.turn * middle;
    let at = vec4<f32>(row.model[3].xyz - camera + place + card.lean[0] + card.lean[1] * place.y, 1.0);
    // The lean is a line in the height: how much more half the mesh further up.
    let more = card.lean[1] * (card.turn * vec3<f32>(0.0, half, 0.0)).y;
    let bow = vec4<f32>(card.cell.w, card.shares.zw, card.point.w);
    let bowed = max(length(card_bowed(bow, middle.y - half)), length(card_bowed(bow, middle.y + half)));
    let z = dot(rows[2], at) + card_spans(rows[2].xyz, card.turn, more, bowed);
    let w = dot(rows[3], at) - card_spans(rows[3].xyz, card.turn, more, bowed);
    if w <= 0.0 {
        return DEPTH_NEAR;
    }
    return clamp(z / w, DEPTH_FAR, DEPTH_NEAR);
}

// How far the mesh reaches from its middle along `axis`, in the world and of
// any length.
fn card_spans(axis: vec3<f32>, turn: mat3x3<f32>, more: vec3<f32>, bowed: f32) -> f32 {
    let own = axis * turn;
    let far = length(own);
    return card_reach(own / max(far, 1e-12)) * far + bowed * far + abs(dot(axis, more));
}

// What one view shows a ray.
struct CardLayer {
    // Its depth, roughness, occlusion and coverage, as baked.
    surface: vec4<f32>,
    // Where along the ray it was met: 0 at the card.
    along: f32,
    // Where in the atlases that is, and the level.
    at: vec3<f32>,
};

const CARD_NO_LAYER: CardLayer = CardLayer(vec4<f32>(0.0), 1e6, vec3<f32>(0.0));

// What the view at `grid` shows a ray through `point` along `ray`, with
// `pixel` the mesh's metres a pixel spans there. A bowed mesh is looked up
// from where the wind has it at the height the ray is at.
fn card_layer(grid: vec2<f32>, point: vec3<f32>, ray: vec3<f32>, pixel: f32, bow: vec4<f32>) -> CardLayer {
    let grid_shape = material.parameters[2];
    let toward = card_direction(grid / max(grid_shape.x - 1.0, 1.0));
    let right = card_right(toward);
    let up = cross(toward, right);
    let reach = vec3<f32>(card_reach(right), card_reach(up), card_reach(toward));
    let offset_from_middle = point - material.parameters[0].xyz;
    let start = vec3<f32>(dot(offset_from_middle, right), dot(offset_from_middle, up), dot(offset_from_middle, toward)) / reach;
    var run = vec3<f32>(dot(ray, right), dot(ray, up), dot(ray, toward)) / reach;
    run.z = min(run.z, -0.2 * length(ray) / reach.z);
    let slope = run.xy / run.z;
    // The texels a side the mesh spans, and the level whose texel is a pixel.
    let texels = grid_shape.y - 2.0 * grid_shape.z;
    let finest = log2(max(pixel * texels * 0.5 / sqrt(reach.x * reach.y), 1e-3)) - material.parameters[3].z;
    let level = clamp(finest, 0.0, grid_shape.w);
    var depth = 0.0;
    let across = mat2x3<f32>(right / reach.x, up / reach.y);
    let climb = ray.y / run.z;
    var at = start.xy + slope * (depth - start.z) - card_bowed(bow, point.y + climb * (depth - start.z)) * across;
    let looks = i32(material.parameters[3].y);
    for (var look = 0; look < looks; look++) {
        // First over a wide patch, which has a depth beside a thin branch
        // as well as on it; then finer.
        let wide = min(max(level, 0.0) + f32(looks - look), grid_shape.w);
        let met = textureSampleLevel(occlusion_map, occlusion_sampler, card_uv(grid, at, wide), wide);
        if met.a > 0.02 {
            depth = clamp(met.r / met.a, 0.0, 1.0) * 2.0 - 1.0;
        }
        at = start.xy + slope * (depth - start.z) - card_bowed(bow, point.y + climb * (depth - start.z)) * across;
    }
    let uv = card_uv(grid, at, level);
    let inside = f32(all(abs(at) <= vec2<f32>(1.0 + 2.0 * grid_shape.z / texels)));
    var layer: CardLayer;
    layer.at = vec3<f32>(uv, level);
    layer.surface = textureSampleLevel(occlusion_map, occlusion_sampler, uv, level) * inside;
    layer.along = (clamp(layer.surface.r / max(layer.surface.a, 1e-3), 0.0, 1.0) * 2.0 - 1.0 - start.z) / run.z;
    return layer;
}

// The atlas place of `at` (-1 to 1 each way) in the view at `grid`, kept
// where a filtered read at `level` stays within the view.
fn card_uv(grid: vec2<f32>, at: vec2<f32>, level: f32) -> vec2<f32> {
    let grid_shape = material.parameters[2];
    let edge = 0.5 * exp2(ceil(level));
    let within = grid_shape.y * 0.5 + vec2<f32>(at.x, -at.y) * (grid_shape.y * 0.5 - grid_shape.z);
    return (grid * grid_shape.y + clamp(within, vec2<f32>(edge), vec2<f32>(grid_shape.y - edge))) / (grid_shape.x * grid_shape.y);
}

// The mesh where a ray meets it: how much of the pixel it covers and where it
// stands, and for `card_surface` the views it was met in.
struct CardMet {
    // The share of the pixel it covers.
    coverage: f32,
    // From the card to the surface, in the mesh's space.
    offset: vec3<f32>,
    // The share of each view in what shows.
    shown: vec3<f32>,
    a: CardLayer,
    b: CardLayer,
    c: CardLayer,
};

// How far behind the nearest a view's surface is, as a share of the mesh's
// size, before it is taken for something behind it.
const CARD_APART: f32 = 0.06;

// The view of a triangle's corner: `corner` in the lower triangle of a cell,
// the opposite corner in the upper; nothing where it has no share.
fn card_shared_layer(cell: vec3<f32>, corner: vec2<f32>, share: f32, point: vec3<f32>, ray: vec3<f32>, pixel: f32,
    bow: vec4<f32>) -> CardLayer {
    if share <= 0.0 {
        return CARD_NO_LAYER;
    }
    return card_layer(cell.xy + select(corner, 1.0 - corner, cell.z > 0.5), point, ray, pixel, bow);
}

// The mesh along the ray from the eye through a card's point (`CardVertex`).
// `pixel`: how far the point moves in a pixel. The three views are written
// out, never looped over in an array: drivers keep those in memory.
fn card_met(card_point: vec4<f32>, eye: vec4<f32>, card_cell: vec4<f32>, card_shares: vec4<f32>, pixel: f32) -> CardMet {
    let point = card_point.xyz;
    let cell = card_cell.xyz;
    let shares = vec3<f32>(card_shares.xy, 1.0 - card_shares.x - card_shares.y);
    let bow = vec4<f32>(card_cell.w, card_shares.zw, card_point.w);
    let ray = point * eye.w - eye.xyz;
    let apart = CARD_APART * (material.parameters[1].y + material.parameters[1].w) / length(ray);
    var out: CardMet;
    out.a = card_shared_layer(cell, vec2<f32>(0.0, 0.0), shares.x, point, ray, pixel, bow);
    out.b = card_shared_layer(cell, vec2<f32>(1.0, 0.0), shares.y, point, ray, pixel, bow);
    out.c = card_shared_layer(cell, vec2<f32>(0.0, 1.0), shares.z, point, ray, pixel, bow);
    let covers = vec3<f32>(out.a.surface.a, out.b.surface.a, out.c.surface.a);
    let along = vec3<f32>(out.a.along, out.b.along, out.c.along);
    let met = select(vec3<f32>(1e6), along, covers > vec3<f32>(0.1));
    let nearest = min(met.x, min(met.y, met.z));
    out.shown = shares * exp(-max(along - nearest, vec3<f32>(0.0)) / apart);
    out.coverage = dot(covers, shares);
    out.offset = ray * (dot(min(along, vec3<f32>(1e3)), covers * out.shown) / max(dot(covers, out.shown), 1e-4));
    return out;
}

struct CardSurface {
    color: vec3<f32>,
    // The mean normal in the mesh's space, shorter the more the normals it
    // stands for differ.
    normal: vec3<f32>,
    transmission: f32,
    roughness: f32,
    occlusion: f32,
};

// Its surface there.
fn card_surface(met: CardMet) -> CardSurface {
    // Nothing outside its views.
    let shown = met.shown * vec3<f32>(vec3<f32>(met.a.surface.a, met.b.surface.a, met.c.surface.a) > vec3<f32>(0.0));
    let color = textureSampleLevel(albedo, albedo_sampler, met.a.at.xy, met.a.at.z) * shown.x
        + textureSampleLevel(albedo, albedo_sampler, met.b.at.xy, met.b.at.z) * shown.y
        + textureSampleLevel(albedo, albedo_sampler, met.c.at.xy, met.c.at.z) * shown.z;
    let normal = textureSampleLevel(normal_map, normal_sampler, met.a.at.xy, met.a.at.z) * shown.x
        + textureSampleLevel(normal_map, normal_sampler, met.b.at.xy, met.b.at.z) * shown.y
        + textureSampleLevel(normal_map, normal_sampler, met.c.at.xy, met.c.at.z) * shown.z;
    let surface = met.a.surface * met.shown.x + met.b.surface * met.shown.y + met.c.surface * met.shown.z;
    let whole = 1.0 / max(color.a, 1e-4);
    var out: CardSurface;
    out.color = color.rgb * whole;
    out.normal = normal.xyz * whole * 2.0 - 1.0;
    out.transmission = clamp(normal.w * whole, 0.0, 1.0);
    out.roughness = clamp(surface.g * whole, 0.0, 1.0);
    out.occlusion = clamp(surface.b * whole, 0.0, 1.0);
    return out;
}
