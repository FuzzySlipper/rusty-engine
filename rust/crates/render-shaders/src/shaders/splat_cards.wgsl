// Card splats (render-wgpu `splats.rs`): a run of one card asset's
// instances, each card a textured rectangle in 3D carrying one tile of the
// asset's atlas. A run's cards are skinned and projected to clip space
// (`cs_project_card`), sorted back to front by their centres' view depth with
// the Gaussians' radix sort (`splats.wgsl`), and drawn into the run's layer in
// display space (`vs_card`, `fs_card*`). The layer is composited as a
// Gaussian run's is (`splats.wgsl` `fs_composite*`).
//
// A card's corner c in {−1, +1}² stands at centre + c.x·u + c.y·v, u and v
// its half-axes. Its corners are full clip-space positions, so its tile's
// texture coordinates are perspective-correct across it and its depth varies
// across it as the plane's does. Its tile reads
// (tile·side + 0.5 + (c + 1) / 2 · (side − 1)) / atlas size, as the cards
// were trained: linear filtering never reaches a neighbouring tile.
//
// Minified, a card reads its atlas's smaller levels (`splats.rs`
// `card_levels`), filtered between the two its footprint, moved by the
// `SplatCardLevelBias` setting, falls between, at the same point of its
// tile clamped at least half the coarser level's texel inside it, so no
// level reaches a neighbouring tile either, and continuously from level 0
// at its uv (`card_texel`).
//
// A card draws only the part of that rectangle its tile can show: the
// corners t = (c + 1) / 2 in [lo, hi]², `card_rect`, where every texel the
// filter reads outside it has zero alpha, so every fragment cut was one
// `card_colour` dropped. A smaller level's texels reach further, so a
// minified card draws its whole tile.
//
// The atlas holds display-referred colour and straight alpha, as a Gaussian's
// colour is: the layer blends it as it is and only the composite decodes it.

#import rusty::depth::{DEPTH_FAR, depth_at_share, depth_nearer}
#import rusty::srgb::{srgb_to_linear, linear_to_srgb}
#import rusty::splat_common::{project, draw_args, skin_of, surface_of, ALPHA_MIN, rotation_matrix, half_float, blended_rows, blended_turn, moved, cull, octahedral, group_tint, keep, hidden}

// One card of a card resource, two words of four:
// [0] centre xyz (f32 bits), its tile's top-left texel (x, y as u16, x
//     lowest);
// [1] rotation xy and zw (snorm16 pairs, xyzw: local x along u, y along v),
//     half-extents along x and y (an f16 pair, metres), the tile's side in
//     texels (u16) and above it the drawn rectangle (`card_rect`).
struct Card {
    centre_tile: vec4<u32>,
    frame: vec4<u32>,
};

// One projected card of a run. `centre`, `u`, `v`: its centre and half-axes
// in the pass's clip space; `motion`: xy its centre's motion in target
// pixels, zw in a lit run its normal's view-space xy; `multiplier`: rgb its
// instance's colour multiplier in linear light; `look`: x its tile's
// top-left texel (as the resource's), y the tile's side and drawn rectangle
// (as the resource's, the whole tile when minified), z its group's tint
// (sRGB target rgb and weight, unorm8), w in its low half what a lit run
// draws (`splats.rs` `ProjectSlot::range`): 0 the colour atlas, 1 the albedo
// atlas, 2 the albedo atlas under `SplatAppearance::material`; in its high
// half the run's level bias (`pack_level_bias`). A card asset has no
// material of its own, so 2 draws as 1, at occlusion and roughness 1 and
// metalness 0 (`card_lit_out`).
struct ProjectedCard {
    centre: vec4<f32>,
    u: vec4<f32>,
    v: vec4<f32>,
    motion: vec4<f32>,
    multiplier: vec4<f32>,
    look: vec4<u32>,
};

@group(0) @binding(1) var<storage, read_write> projected: array<ProjectedCard>;
@group(1) @binding(0) var<storage, read> cards: array<Card>;

@group(0) @binding(20) var<storage, read> drawn: array<ProjectedCard>;
@group(0) @binding(21) var<storage, read> order: array<u32>;
// The run's atlas: Rgba8Unorm with its smaller levels, sampled linearly
// within and between levels and clamped, at an explicit level; and its
// albedo atlas, on the same tiles, which a lit run draws its colour from
// (the colour atlas where the asset has none).
@group(1) @binding(40) var atlas: texture_2d<f32>;
@group(1) @binding(41) var atlas_sampler: sampler;
@group(1) @binding(42) var albedo_atlas: texture_2d<f32>;

// The corners a card draws, as t = (c + 1) / 2 along its x and y: xy the
// lowest, zw the highest. The word's top half cuts each edge in fifteenths
// of the tile's span, 4 bits each, lowest first: left, top, right, bottom.
// No cut draws the whole card; cuts that cross draw nothing.
fn card_rect(word: u32) -> vec4<f32> {
    let lo = vec2<f32>(f32((word >> 16u) & 0xfu), f32((word >> 20u) & 0xfu));
    let hi = vec2<f32>(f32(15u - ((word >> 24u) & 0xfu)), f32(15u - (word >> 28u)));
    return vec4<f32>(lo, hi) / 15.0;
}

@compute @workgroup_size(256)
fn cs_project_card(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = id.x;
    if index >= project.range.y {
        return;
    }
    let slot = project.range.x + index;
    if index == 0u && project.range.z == 1u {
        draw_args.vertex_count = 4u;
    }
    let card = cards[index];
    var rect = card_rect(card.frame.w);
    if any(rect.xy > rect.zw) {
        cull(slot);
        return;
    }
    var centre = bitcast<vec3<f32>>(card.centre_tile.xyz);
    let rotation = vec4<f32>(unpack2x16snorm(card.frame.x), unpack2x16snorm(card.frame.y));
    let r = rotation_matrix(rotation / max(length(rotation), 1e-8));
    var u = r[0] * half_float(card.frame.z & 0xffffu);
    var v = r[1] * half_float(card.frame.z >> 16u);
    // Skinned: the linear blend of its joints' matrices moves its centre,
    // and the rotation nearest the blend turns its half-axes and normal
    // (`blended_turn`), as a Gaussian's: it keeps its size and shape where
    // its joints bend apart.
    var previous_centre = centre;
    // What turns its normal: the blend's rotation, when skinned.
    var carried = mat3x3<f32>(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 0.0, 1.0));
    if project.skin.y == 1u {
        let skin = skin_of(index);
        let rows = blended_rows(project.skin.x, skin);
        if rows[3].w > 0.0 {
            let rest = centre;
            centre = moved(rows, rest);
            previous_centre = centre;
            if project.skin.w == 1u && project.skin.z != project.skin.x {
                previous_centre = moved(blended_rows(project.skin.z, skin), rest);
            }
            carried = blended_turn(project.skin.x, skin, rows);
            u = carried * u;
            v = carried * v;
        }
    }
    var clip = project.clip_from_model * vec4<f32>(centre, 1.0);
    let clip_u = project.clip_from_model * vec4<f32>(u, 0.0);
    let clip_v = project.clip_from_model * vec4<f32>(v, 0.0);
    let depth = -(project.model_view * vec4<f32>(centre, 1.0)).z;
    let ortho = project.depth.z > 0.5;
    if clip.w <= 1e-6 || (!ortho && depth <= 1e-6) {
        cull(slot);
        return;
    }
    let surface_bias = bitcast<f32>(project.groups.w);
    if surface_bias > 0.0 && !ortho {
        let d_biased = max(depth - surface_bias, 1e-4);
        clip.z = depth_at_share(clip.z / clip.w, d_biased / depth) * clip.w;
    }
    // Minified, it draws its whole tile: where its fragments read smaller
    // levels, whose texels reach past its cut. A fragment's footprint is
    // the texels one pixel step spans (`card_colour`): through the inverse
    // of its half-axes on the screen, J = [u v], (side − 1) / 2 times the
    // longer column of J⁻¹, which is past 2^−bias at its centre when
    // (side − 1) / 2 · |column| > 2^−bias · |det J|. Short of that it draws
    // as it always did.
    var look = card.frame.w;
    let side = f32(look & 0xffffu);
    let pixel_u = on_screen(clip, clip_u);
    let pixel_v = on_screen(clip, clip_v);
    let spans = max(
        length(vec2<f32>(pixel_v.y, pixel_u.y)),
        length(vec2<f32>(pixel_v.x, pixel_u.x)),
    );
    let det = pixel_u.x * pixel_v.y - pixel_u.y * pixel_v.x;
    let level_bias = bitcast<f32>(project.color_set.y);
    if (side - 1.0) * 0.5 * spans > exp2(-level_bias) * abs(det) {
        look = look & 0xffffu;
        rect = vec4<f32>(0.0, 0.0, 1.0, 1.0);
    }
    // Dropped when all four corners it draws lie beyond one side of the
    // view, or when, all in front of the eye, they lie behind the opaque
    // depth over their box from their nearest depth on.
    var beyond = vec3<bool>(true);
    var behind = vec3<bool>(true);
    var in_front = true;
    var low = vec2<f32>(1e30);
    var high = vec2<f32>(-1e30);
    var nearest = DEPTH_FAR;
    for (var corner = 0u; corner < 4u; corner = corner + 1u) {
        let c = select(rect.xy, rect.zw, vec2<bool>((corner & 1u) != 0u, (corner >> 1u) != 0u)) * 2.0 - 1.0;
        let p = clip + c.x * clip_u + c.y * clip_v;
        beyond = beyond & (p.xyz > vec3<f32>(p.w));
        behind = behind & (p.xyz < vec3<f32>(-p.w, -p.w, 0.0));
        in_front = in_front && p.w > 1e-6;
        let ndc = p.xyz / max(p.w, 1e-6);
        let pixel = project.pixels.xy + ndc.xy * project.pixels.zw;
        low = min(low, pixel);
        high = max(high, pixel);
        nearest = depth_nearer(nearest, ndc.z);
    }
    if any(beyond) || any(behind) || (in_front && hidden(low, high, nearest)) {
        cull(slot);
        return;
    }
    // The centre's motion: from where it stood to where the pass draws it.
    var motion = vec2<f32>(0.0);
    if project.skin.w == 1u {
        let previous = project.previous_pixels * vec4<f32>(previous_centre, 1.0);
        if previous.w > 1e-6 {
            motion = project.pixels.xy + clip.xy / clip.w * project.pixels.zw - previous.xy / previous.w;
        }
    }
    // A lit run's normal (the asset's, or the card's outward guess,
    // `splats.rs` `card_normals`), carried as the card is, in view space.
    var normal = vec2<f32>(0.0);
    if project.depth.w > 0.5 {
        let to_view = mat3x3<f32>(
            project.model_view[0].xyz,
            project.model_view[1].xyz,
            project.model_view[2].xyz,
        );
        normal = normalize(to_view * (carried * octahedral(surface_of(index).x))).xy;
    }
    projected[slot] = ProjectedCard(
        clip,
        clip_u,
        clip_v,
        vec4<f32>(motion, normal),
        vec4<f32>(project.tint.rgb, project.tint.w),
        vec4<u32>(
            card.centre_tile.w,
            look,
            pack4x8unorm(group_tint(index)),
            project.range.w | (pack_level_bias(level_bias) << 16u),
        ),
    );
    keep(slot, depth);
}

// A level bias within −4 to 4 in 16 bits, to 1/8192 of a level.
const LEVEL_BIAS_OFFSET: f32 = 4.0;
const LEVEL_BIAS_SCALE: f32 = 8192.0;

fn pack_level_bias(bias: f32) -> u32 {
    return u32(round(clamp(bias + LEVEL_BIAS_OFFSET, 0.0, 7.99) * LEVEL_BIAS_SCALE));
}

// How far, in the target's pixels, the card's centre moves for one step
// of `axis` (clip space) from `clip`, its centre in clip space.
fn on_screen(clip: vec4<f32>, axis: vec4<f32>) -> vec2<f32> {
    let w = clip.w;
    return (axis.xy * w - clip.xy * axis.w) / (w * w) * project.pixels.zw;
}

struct CardVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) tint: vec4<f32>,
    @location(2) @interpolate(flat) multiplier: vec4<f32>,
    @location(3) @interpolate(flat) motion: vec2<f32>,
    @location(4) @interpolate(flat) normal: vec2<f32>,
    @location(5) @interpolate(flat) albedo: u32,
    // Its tile on level 0: xy its first texel, zw past its last.
    @location(6) @interpolate(flat) tile: vec4<f32>,
    // Levels its footprint's level of detail moves by.
    @location(7) @interpolate(flat) level_bias: f32,
};

@vertex
fn vs_card(
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) instance: u32,
) -> CardVarying {
    let card = drawn[order[instance]];
    let rect = card_rect(card.look.y);
    let t = select(rect.xy, rect.zw, vec2<bool>((vertex & 1u) != 0u, (vertex & 2u) != 0u));
    let corner = t * 2.0 - 1.0;
    let tile = vec2<f32>(f32(card.look.x & 0xffffu), f32(card.look.x >> 16u));
    let side = f32(card.look.y & 0xffffu);
    var out: CardVarying;
    out.position = card.centre + corner.x * card.u + corner.y * card.v;
    out.uv = (tile + 0.5 + t * (side - 1.0)) / vec2<f32>(textureDimensions(atlas));
    out.tile = vec4<f32>(tile, tile + side);
    out.tint = unpack4x8unorm(card.look.z);
    out.multiplier = card.multiplier;
    out.motion = card.motion.xy;
    out.normal = card.motion.zw;
    out.albedo = card.look.w & 0xffffu;
    out.level_bias = f32(card.look.w >> 16u) / LEVEL_BIAS_SCALE - LEVEL_BIAS_OFFSET;
    return out;
}

// `image` at the fragment at level of detail `lod`, filtered between the
// two levels about it. Level 0 reads at its uv, kept within its tile's
// texel centres. A smaller
// level reads the same point of the tile kept 2^max(lod, 1) texels inside
// it, at least half a texel of the coarser level, or at most its middle,
// so no level's filter reaches a neighbouring tile: from level 1 on in one
// sample, and between levels 0 and 1 as level 0 at its uv blended with
// level 1 so kept, which meets level 0 at lod 0 and the one sample at 1.
fn card_texel(image: texture_2d<f32>, in: CardVarying, lod: f32) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(image));
    let texel = in.uv * size;
    // Level 0 within its tile's texel centres, where its uv runs: a pixel
    // drawn for a sample its centre misses reads past them.
    let level_0 = clamp(texel, in.tile.xy + 0.5, in.tile.zw - 0.5) / size;
    if lod == 0.0 {
        return textureSampleLevel(image, atlas_sampler, level_0, 0.0);
    }
    let inset = min(vec2<f32>(exp2(max(lod, 1.0))), (in.tile.zw - in.tile.xy) * 0.5);
    let inside = clamp(texel, in.tile.xy + inset, in.tile.zw - inset) / size;
    if lod >= 1.0 {
        return textureSampleLevel(image, atlas_sampler, inside, lod);
    }
    return mix(
        textureSampleLevel(image, atlas_sampler, level_0, 0.0),
        textureSampleLevel(image, atlas_sampler, inside, 1.0),
        lod,
    );
}

// The card's premultiplied display colour at the fragment: its texel (from
// the albedo atlas when a lit run draws one), its alpha the colour atlas's,
// at most 0.99 as the cards were trained, moved toward its group's tint in
// display space and scaled by the multiplier in linear light. Fragments
// too faint to show are discarded. The level of detail is the log2 of the
// atlas texels the fragment spans along its longer side, as a hardware
// sampler would choose it, taken before anything is discarded, plus the
// run's level bias.
fn card_colour(in: CardVarying) -> vec4<f32> {
    let texel = in.uv * vec2<f32>(textureDimensions(atlas));
    let span = max(length(dpdx(texel)), length(dpdy(texel)));
    let lod = clamp(
        log2(max(span, 1e-3)) + in.level_bias,
        0.0,
        f32(textureNumLevels(atlas) - 1u),
    );
    let sampled = card_texel(atlas, in, lod);
    var alpha = min(0.99, sampled.a);
    let fade = in.multiplier.w;
    if fade < 0.9999 {
        alpha = alpha * max(fade, 0.0);
    }
    if alpha < ALPHA_MIN {
        discard;
    }
    var colour = sampled.rgb;
    if in.albedo >= 1u {
        colour = card_texel(albedo_atlas, in, lod).rgb;
    }
    var rgb = mix(colour, in.tint.rgb, in.tint.a);
    if any(in.multiplier.rgb != vec3<f32>(1.0)) {
        rgb = linear_to_srgb(srgb_to_linear(rgb) * in.multiplier.rgb);
    }
    return vec4<f32>(rgb * alpha, alpha);
}

struct CardOut {
    // Premultiplied, in display space.
    @location(0) color: vec4<f32>,
    // Its depth at the fragment and its centre's motion, premultiplied
    // by its alpha as the colour is.
    @location(1) surface: vec4<f32>,
};

@fragment
fn fs_card(in: CardVarying) -> CardOut {
    let color = card_colour(in);
    return CardOut(color, vec4<f32>(vec3<f32>(in.position.z, in.motion) * color.a, color.a));
}

struct CardLitOut {
    @location(0) color: vec4<f32>,
    @location(1) surface: vec4<f32>,
    // The normal's view-space xy and occlusion (1), premultiplied by alpha.
    @location(2) normal: vec4<f32>,
    // Roughness (1) and metalness (0), premultiplied by alpha.
    @location(3) material: vec4<f32>,
};

fn card_lit_out(in: CardVarying, motion: vec2<f32>) -> CardLitOut {
    let color = card_colour(in);
    return CardLitOut(
        color,
        vec4<f32>(vec3<f32>(in.position.z, motion) * color.a, color.a),
        vec4<f32>(vec3<f32>(in.normal, 1.0) * color.a, color.a),
        vec4<f32>(color.a, 0.0, 0.0, color.a),
    );
}

// A lit run without motion.
@fragment
fn fs_card_lit(in: CardVarying) -> CardLitOut {
    return card_lit_out(in, vec2<f32>(0.0));
}

// A lit run under motion.
@fragment
fn fs_card_lit_motion(in: CardVarying) -> CardLitOut {
    return card_lit_out(in, in.motion);
}

// A layer that keeps no surface: nothing after its run reads the view's
// depth or motion.
@fragment
fn fs_card_colour(in: CardVarying) -> @location(0) vec4<f32> {
    return card_colour(in);
}
