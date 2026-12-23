#define_import_path rusty::decals

// Projected decals (render-wgpu `decals.rs`, `CameraView.SetDecal`): marks
// laid over the opaque world inside a box each, projected down the box's -y.
// A world-space grid of `DECAL_CELL_METRES` cells over the ground (x, z),
// hashed into `DECAL_BUCKETS` buckets, lists the decals whose box reaches
// each cell, so a fragment tests only its bucket's.
//
// One buffer of words: a header (the decal count, the rows' first word, the
// lists' first word, the pages' sampler anisotropy, then the colour, normal
// and emission pages' sides, 0 for an image bound as itself, and the image
// table's first word), the buckets' first list entries (`DECAL_BUCKETS` + 1
// words: bucket b's entries are lists[first[b]] up to lists[first[b + 1]]),
// the lists of decal indices, each decal's row of `DECAL_ROW_WORDS` words,
// then the image table: each packed image's place in its pages in texels,
// two words an image (origin x and y, then width and height, 16 bits each,
// x lowest). A row:
// - 0 to 2: the world to the box's own space, a row per axis (xyz, w), the
//   box spanning -0.5 to 0.5 along each;
// - 3: its region of the colour image, in the colour array's coordinates
//   (u0, v0, u1, v1);
// - 4: its linear tint (rgb) and opacity (a);
// - 5: x the roughness it lays (0: the surface's), y how strongly the normal
//   image bends the surface, z flags (1 the angle falloff, 2 over
//   vegetation, 4 over animated meshes; then 4 bits a channel from bit 8,
//   colour, normals, emission: 1 sampled, 2 bits its filter, 8 in pages),
//   w the
//   presentation seconds its fade starts;
// - 6: xyz each channel's image in the image table when it is packed
//   (colour, normals, emission, as u32 bits), w the seconds its fade ends
//   (0: it stays);
// - 7: xyz the linear light it emits (0: none), w each channel's layer (8
//   bits a channel, colour lowest);
// - 8 and 9: its region of the normal and emission images, as row 3.
//
// Each channel binds an array and a sampler: one image bound as itself with
// its own sampler (its filter and wrap), or the pages several were copied
// into with a trilinear sampler, the filters of the images in them chosen
// here (render-wgpu `decals.rs`).

#import rusty::types::Surface
#import rusty::view::frame

@group(3) @binding(0) var<storage, read> decal_words: array<u32>;
@group(3) @binding(1) var decal_colors: texture_2d_array<f32>;
@group(3) @binding(2) var decal_color_sampler: sampler;
@group(3) @binding(3) var decal_normals: texture_2d_array<f32>;
@group(3) @binding(4) var decal_emission: texture_2d_array<f32>;
@group(3) @binding(5) var decal_normal_sampler: sampler;
@group(3) @binding(6) var decal_emission_sampler: sampler;

// `decals.rs` BUCKETS, CELL_METRES and ROW_WORDS.
const DECAL_BUCKETS: u32 = 16384u;
const DECAL_CELL_METRES: f32 = 2.0;
const DECAL_ROW_WORDS: u32 = 40u;
const DECAL_HEADER_WORDS: u32 = 8u;
// The header's word of the pages' sampler anisotropy, then of each
// channel's page side.
const DECAL_ANISOTROPY: u32 = 3u;
const DECAL_SIDES: u32 = 4u;
const DECAL_IMAGES: u32 = 7u;
const DECAL_ANGLE_FALLOFF: u32 = 1u;
const DECAL_ON_VEGETATION: u32 = 2u;
const DECAL_ON_ANIMATED: u32 = 4u;
// `decals.rs` CHANNEL_SHIFT, CHANNEL_BITS and the filters.
const DECAL_CHANNEL_SHIFT: u32 = 8u;
const DECAL_CHANNEL_BITS: u32 = 4u;
const DECAL_PAGED: u32 = 8u;
const DECAL_FILTER_LINEAR: u32 = 0u;
const DECAL_FILTER_CRISP: u32 = 1u;
const DECAL_FILTER_NEAREST: u32 = 2u;
const DECAL_FILTER_BASE: u32 = 3u;
// The angle falloff: whole on faces within about 60 degrees of the box's
// +y, gone from about 80.
const DECAL_FACING_WHOLE: f32 = 0.5;
const DECAL_FACING_NONE: f32 = 0.17;

// The bucket of the grid cell holding `position` (`decals.rs` `bucket`).
fn decal_bucket(position: vec3<f32>) -> u32 {
    let cell = vec2<i32>(floor(position.xz / DECAL_CELL_METRES));
    let hash = (bitcast<u32>(cell.x) * 73856093u) ^ (bitcast<u32>(cell.y) * 19349663u);
    return hash & (DECAL_BUCKETS - 1u);
}

fn decal_vec4(word: u32) -> vec4<f32> {
    return vec4<f32>(
        bitcast<f32>(decal_words[word]),
        bitcast<f32>(decal_words[word + 1u]),
        bitcast<f32>(decal_words[word + 2u]),
        bitcast<f32>(decal_words[word + 3u]),
    );
}

// A channel's bits from a row's flags: 1 sampled, 2 bits its filter, 8 in
// pages.
fn decal_channel(flags: u32, channel: u32) -> u32 {
    return (flags >> (DECAL_CHANNEL_SHIFT + DECAL_CHANNEL_BITS * channel)) & 15u;
}

// A decal's texel of one channel: `rect` its region in `images`'s
// coordinates, `local` the box's x and z from 0 to 1, `local_dx` and
// `local_dy` their screen gradients. An image bound as itself (`side` 0) is
// sampled with its own sampler, as an atlas always was, repeating where it
// repeats. In pages (`side` their side in texels) it keeps to its image
// (the image table's entry at `image_word`) as clamping to its edge would
// alone: the footprint is held to the largest power of two within the
// image, so every level read is one the image's chain filled, and each axis
// keeps half a texel of the level read, and the anisotropic taps' spread
// along it, inside the image. A crisp image is minified without anisotropy,
// as its own sampler does, and a nearest one, or a crisp one magnified, is
// read texel by texel.
fn decal_texel(images: texture_2d_array<f32>, own: sampler, image_word: u32, rect: vec4<f32>, layer: u32, sampling: u32, side: f32, local: vec2<f32>, local_dx: vec2<f32>, local_dy: vec2<f32>) -> vec4<f32> {
    let span = rect.zw - rect.xy;
    var uv = rect.xy + local * span;
    var uv_dx = local_dx * span;
    var uv_dy = local_dy * span;
    if side == 0.0 {
        if sampling == DECAL_FILTER_NEAREST || sampling == DECAL_FILTER_BASE {
            return textureSampleLevel(images, own, uv, layer, 0.0);
        }
        return textureSampleGrad(images, own, uv, layer, uv_dx, uv_dy);
    }
    // The footprint in texels: its longer axis and the shorter's length.
    let across = uv_dx * side;
    let down = uv_dy * side;
    let longer = select(down, across, dot(across, across) >= dot(down, down));
    var major = length(longer);
    var minor = min(length(across), length(down));
    // The image in the page, in texels.
    let at = decal_words[DECAL_IMAGES] + 2u * decal_words[image_word];
    let origin = decal_words[at];
    let size = decal_words[at + 1u];
    let region = vec2<f32>(f32(size & 0xffffu), f32(size >> 16u));
    let low = vec2<f32>(f32(origin & 0xffffu), f32(origin >> 16u)) / side;
    let high = low + region / side;
    let room = exp2(floor(log2(max(min(region.x, region.y), 1.0))));
    var held = 1.0;
    if major > room {
        held = room / major;
        uv_dx *= held;
        uv_dy *= held;
        major = room;
        minor *= held;
    }
    let level_read = sampling == DECAL_FILTER_LINEAR || (sampling == DECAL_FILTER_CRISP && major > 1.0);
    var margin = vec2<f32>(0.5);
    if level_read {
        var anisotropy = max(f32(decal_words[DECAL_ANISOTROPY]), 1.0);
        if sampling == DECAL_FILTER_CRISP {
            // Its own sampler has no anisotropy: the level of the longer axis.
            anisotropy = 1.0;
            uv_dx = vec2<f32>(major / side, 0.0);
            uv_dy = vec2<f32>(0.0, major / side);
        }
        // The sampler reads the shorter axis's level, at most `anisotropy`
        // levels finer than the longer's, its taps along the longer.
        let level = ceil(log2(max(max(minor, major / anisotropy), 1.0)));
        margin = vec2<f32>(0.5 * exp2(level));
        if anisotropy > 1.0 && major > minor {
            margin += 0.5 * abs(longer) * held * (1.0 - minor / major);
        }
    }
    let middle = 0.5 * (low + high);
    let inside = margin / side;
    uv = clamp(uv, min(low + inside, middle), max(high - inside, middle));
    if level_read {
        return textureSampleGrad(images, own, uv, layer, uv_dx, uv_dy);
    }
    if sampling == DECAL_FILTER_BASE {
        return textureSampleLevel(images, own, uv, layer, 0.0);
    }
    let texel = clamp(vec2<i32>(floor(uv * side)), vec2<i32>(0), vec2<i32>(i32(side) - 1));
    return textureLoad(images, texel, layer, 0);
}

// A channel's page side from the header, or 0 for an image bound as itself.
fn decal_side(bits: u32, channel: u32) -> f32 {
    if (bits & DECAL_PAGED) == 0u {
        return 0.0;
    }
    return f32(decal_words[DECAL_SIDES + channel]);
}

// The decals over `surface`, in the order they were placed: each blends its
// colour texel (white without a colour image) times its tint over the base
// colour by the texel's alpha times its opacity, fade and angle falloff, and
// may lay its roughness and bend the normal by its normal image. A decal
// that emits adds its emission times its emission image's texel (the colour
// texel without one) by the same cover, to the light the surface emits after
// it is lit. `vegetation` and `animated` say what the surface belongs to: a
// decal lays over those only when it asks to. Each image is sampled with the
// gradients of the box's projection, so its mip follows the screen.
fn decaled(surface: Surface, vegetation: bool, animated: bool) -> Surface {
    let position = surface.world_position;
    return decaled_across(surface, dpdx(position), dpdy(position), vegetation, animated);
}

// The same for a surface whose position moves by `dx` and `dy` over the
// pixel's right and lower neighbour: a volume's, which jumps where its cells
// do (`volume_world.wgsl`).
fn decaled_across(surface: Surface, dx: vec3<f32>, dy: vec3<f32>, vegetation: bool, animated: bool) -> Surface {
    let position = surface.world_position;
    let count = decal_words[0];
    if count == 0u {
        return surface;
    }
    let rows = decal_words[1];
    let lists = decal_words[2];
    let bucket = decal_bucket(position);
    let first = decal_words[DECAL_HEADER_WORDS + bucket];
    let last = decal_words[DECAL_HEADER_WORDS + bucket + 1u];
    var result = surface;
    for (var entry = first; entry < last; entry = entry + 1u) {
        let row = rows + decal_words[lists + entry] * DECAL_ROW_WORDS;
        let detail = decal_vec4(row + 20u);
        let flags = u32(detail.z);
        if (vegetation && (flags & DECAL_ON_VEGETATION) == 0u) || (animated && (flags & DECAL_ON_ANIMATED) == 0u) {
            continue;
        }
        let x = decal_vec4(row);
        let y = decal_vec4(row + 4u);
        let z = decal_vec4(row + 8u);
        let local = vec3<f32>(dot(x.xyz, position) + x.w, dot(y.xyz, position) + y.w, dot(z.xyz, position) + z.w);
        if any(abs(local) > vec3<f32>(0.5)) {
            continue;
        }
        let tint = decal_vec4(row + 16u);
        let fade_end = bitcast<f32>(decal_words[row + 27u]);
        var opacity = tint.a;
        if fade_end > 0.0 {
            opacity *= 1.0 - smoothstep(detail.w, fade_end, frame.time.x);
        }
        if (flags & DECAL_ANGLE_FALLOFF) != 0u {
            opacity *= smoothstep(DECAL_FACING_NONE, DECAL_FACING_WHOLE, dot(result.normal, normalize(y.xyz)));
        }
        if opacity <= 0.0 {
            continue;
        }
        let local_uv = local.xz + 0.5;
        let local_dx = vec2<f32>(dot(x.xyz, dx), dot(z.xyz, dx));
        let local_dy = vec2<f32>(dot(x.xyz, dy), dot(z.xyz, dy));
        let emission = decal_vec4(row + 28u);
        let layers = u32(emission.w);
        var texel = vec4<f32>(1.0);
        let color = decal_channel(flags, 0u);
        if (color & 1u) != 0u {
            texel = decal_texel(decal_colors, decal_color_sampler, row + 24u, decal_vec4(row + 12u), layers & 255u, (color >> 1u) & 3u, decal_side(color, 0u), local_uv, local_dx, local_dy);
        }
        let cover = texel.a * opacity;
        result.base = vec4<f32>(mix(result.base.rgb, texel.rgb * tint.rgb, cover), result.base.a);
        if detail.x > 0.0 {
            result.roughness = mix(result.roughness, detail.x, cover);
        }
        let normals = decal_channel(flags, 1u);
        if (normals & 1u) != 0u && detail.y > 0.0 {
            // The normal image's x along the box's +x, its y up the region
            // (toward the box's -z).
            let bend = decal_texel(decal_normals, decal_normal_sampler, row + 25u, decal_vec4(row + 32u), (layers >> 8u) & 255u, (normals >> 1u) & 3u, decal_side(normals, 1u), local_uv, local_dx, local_dy).xy * 2.0 - 1.0;
            let along = normalize(x.xyz) * bend.x - normalize(z.xyz) * bend.y;
            result.normal = normalize(result.normal + along * detail.y * cover);
        }
        if any(emission.xyz > vec3<f32>(0.0)) {
            var glow = texel.rgb;
            let emitting = decal_channel(flags, 2u);
            if (emitting & 1u) != 0u {
                glow = decal_texel(decal_emission, decal_emission_sampler, row + 26u, decal_vec4(row + 36u), (layers >> 16u) & 255u, (emitting >> 1u) & 3u, decal_side(emitting, 2u), local_uv, local_dx, local_dy).rgb;
            }
            result.emission += glow * emission.xyz * cover;
        }
    }
    return result;
}
