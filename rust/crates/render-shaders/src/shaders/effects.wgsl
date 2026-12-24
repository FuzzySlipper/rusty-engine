// Sprites and particles, lit by the world pass's light rows and finished as
// the world is (`rusty::finish`). Sprite bindings in group 1 start at 10
// and particle bindings at 20, so the two layouts never collide in this
// module.

#import rusty::view::{frame, world_fade, mask_coverage, wind_lean, upright_facing, shadow_views}
#import rusty::lighting::{standard_radiance, irradiance_round, traced_sun}
#ifdef RAY_SHADOWS
#import rusty::ray::ray_pixel
#endif
#import rusty::types::PI
#import rusty::finish::finish
#import rusty::fog_reach::{fogged, fogged_added, fogged_premultiplied, fogged_multiplied}
#ifdef FOG_APART
#import rusty::distance_fog::{Apart, apart, apart_of, apart_straight, apart_added, hidden_at}
#endif
#import rusty::types::{REACTIVE_OVERLAY, REACTIVE_JITTERED}
#import rusty::srgb::{srgb_to_linear, linear_to_srgb}
#ifdef SUBMERGED
#import rusty::submerged::{submerged_surface, submerged_light}
#endif
#ifdef MOTION
#import rusty::motion::{previous_clip, target_pixel_of, previous_pixel, motion_at, marked_motion_output}
#endif

// Sprite: one instanced quad. Rows are built per view pass (billboard
// orientation, pixel size and viewport placement depend on the camera).
struct SpriteIn {
    // Unit-quad corner: x right, y up, both 0..1.
    @location(0) corner: vec2<f32>,
    @location(1) model0: vec4<f32>,
    @location(2) model1: vec4<f32>,
    @location(3) model2: vec4<f32>,
    @location(4) model3: vec4<f32>,
    // Atlas frame: u0, v0 (top), u1, v1 (bottom), image space.
    @location(5) uv_rect: vec4<f32>,
    @location(6) tint: vec4<f32>,
    // Quad in the sprite plane: x0, y0 (bottom left), x1, y1 (top right).
    @location(7) quad: vec4<f32>,
    // x: lighting (0 unlit, 1 synthetic, 2 normal map, 3 bump map),
    // y: alpha cutoff (0 for none), z: normal or bump strength, w: synthetic bias.
    @location(8) params: vec4<f32>,
    // x: softness in metres (0 hard), y: 1 when added to the frame, w: 1 when
    // it leans in whole texels.
    @location(9) soft: vec4<f32>,
    // xyz: emitted light before the emission map; w: its wind bend.
    @location(10) emission: vec4<f32>,
};

struct SpriteOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) tint: vec4<f32>,
    @location(4) params: vec4<f32>,
    // Where the fragment lies in its atlas frame, in image orientation: the
    // whole-texture uv for a whole texture.
    @location(5) cell: vec2<f32>,
    @location(6) soft: vec4<f32>,
    @location(7) emission: vec3<f32>,
    // A sprite leaning in whole texels: x its top's lean as a share of its
    // width (0: smooth, or still); y its frame's width in uv, negative when
    // flipped; z its height.
    @location(8) sway: vec3<f32>,
};

@group(1) @binding(10) var sprite_color: texture_2d<f32>;
@group(1) @binding(11) var sprite_color_sampler: sampler;
// The normal or height map; the colour texture again when there is none.
@group(1) @binding(12) var sprite_detail: texture_2d<f32>;
@group(1) @binding(13) var sprite_detail_sampler: sampler;
// Where the tint's colour applies, by alpha, at the colour texture's uv;
// 1×1 white (the tint everywhere) when the material has no mask.
@group(1) @binding(14) var sprite_tint_mask: texture_2d<f32>;
@group(1) @binding(15) var sprite_tint_mask_sampler: sampler;
// Where the sprite emits and in what colour, by colour times alpha, at the
// colour texture's uv; 1×1 white (all of it) when the material has no map.
@group(1) @binding(16) var sprite_emission_map: texture_2d<f32>;
@group(1) @binding(17) var sprite_emission_sampler: sampler;

// The wind on a sprite (`SetWind`): its top's move in the world, its base
// planted. A sprite leaning in whole texels keeps its shape instead, widened
// on the side it leans by `share` of its width, its lean along its own width
// alone, and `stepped` moves its rows. `origin` phases it, as a part's place
// does; `right` is unit length, `wide` and `tall` the sprite's size in metres.
struct SpriteSway {
    top: vec3<f32>,
    share: f32,
};

fn sprite_sway(origin: vec3<f32>, right: vec3<f32>, wide: f32, tall: f32, bend: f32, whole_texels: f32) -> SpriteSway {
    var sway: SpriteSway;
    if bend <= 0.0 {
        return sway;
    }
    sway.top = vec3<f32>(frame.wind.x, 0.0, frame.wind.y) * wind_lean(origin, frame.time.x) * bend * tall;
    if whole_texels > 0.5 {
        sway.share = dot(sway.top, right) / max(wide, 1e-6);
        sway.top = vec3<f32>(0.0);
    }
    return sway;
}

// How far across its quad a corner stands, widened for `share`.
fn swayed_across(corner: f32, share: f32) -> f32 {
    return corner * (1.0 + abs(share)) - max(-share, 0.0);
}

// A fragment's move in the texture for its row's lean, as a share of the
// texture's width: whole texels, toward the base so a row stays on the quad.
fn stepped(in: SpriteOut) -> f32 {
    let size = vec2<f32>(textureDimensions(sprite_color));
    let rows = max(in.sway.z * size.y, 1.0);
    let lean = in.sway.x * abs(in.sway.y) * size.x;
    // The bottom row stays planted and the top row takes the whole lean.
    let row = min(floor((1.0 - in.cell.y) * rows), rows - 1.0) / max(rows - 1.0, 1.0);
    return -trunc(row * lean) / size.x;
}

@vertex
fn vs_sprite(in: SpriteIn) -> SpriteOut {
    let model = mat4x4<f32>(in.model0, in.model1, in.model2, in.model3);
    let scale = vec2<f32>(length(in.model0.xyz), length(in.model1.xyz));
    let size = (in.quad.zw - in.quad.xy) * scale;
    let sway = sprite_sway(in.model3.xyz, in.model0.xyz / max(scale.x, 1e-6), size.x, size.y, in.emission.w, in.soft.w);
    let across = swayed_across(in.corner.x, sway.share);
    let local = mix(in.quad.xy, in.quad.zw, vec2<f32>(across, in.corner.y));
    let world = model * vec4<f32>(local, 0.0, 1.0) + vec4<f32>(sway.top * in.corner.y, 0.0);
    var out: SpriteOut;
    out.clip = frame.view_proj * world;
    out.world_position = world.xyz / world.w;
    out.normal = normalize((model * vec4<f32>(0.0, 0.0, 1.0, 0.0)).xyz);
    out.uv = vec2<f32>(
        mix(in.uv_rect.x, in.uv_rect.z, across),
        mix(in.uv_rect.w, in.uv_rect.y, in.corner.y),
    );
    let frame_min = min(in.uv_rect.xy, in.uv_rect.zw);
    let frame_size = max(abs(in.uv_rect.zw - in.uv_rect.xy), vec2<f32>(1e-6));
    out.cell = (out.uv - frame_min) / frame_size;
    out.tint = in.tint;
    out.params = in.params;
    out.soft = in.soft;
    out.emission = in.emission.xyz;
    out.sway = vec3<f32>(sway.share, in.uv_rect.z - in.uv_rect.x, abs(in.uv_rect.w - in.uv_rect.y));
    return out;
}

// Sprite batch: many quads of one atlas drawn by one instanced call. The
// rows are built once (world centre, atlas frame, quad around the centre)
// and each view turns them to face its camera here.
struct SpriteBatchIn {
    @location(0) corner: vec2<f32>,
    // What every instance shares, repeated on each corner.
    @location(1) tint: vec4<f32>,
    @location(2) params: vec4<f32>,
    // x: softness in metres, y: 1 when added to the frame, z: facing
    // (0 the node's axes, 1 spherical, 2 cylindrical, 3 cylindrical against
    // the camera's heading), w: 1 when it leans in whole texels.
    @location(3) soft: vec4<f32>,
    // The node's x and y axes, for a batch that does not face the camera;
    // right.w the share of the node's facing an upright batch keeps.
    @location(4) right: vec4<f32>,
    @location(5) up: vec4<f32>,
    @location(6) center: vec4<f32>,
    @location(7) uv_rect: vec4<f32>,
    @location(8) quad: vec4<f32>,
    // Shared like the tint: emitted light before the emission map; w its
    // wind bend.
    @location(9) emission: vec4<f32>,
};

fn unproject(ndc: vec3<f32>) -> vec3<f32> {
    let world = frame.inv_view_proj * vec4<f32>(ndc, 1.0);
    return world.xyz / world.w;
}

@vertex
fn vs_sprite_batch(in: SpriteBatchIn) -> SpriteOut {
    var right = in.right.xyz;
    var up = in.up.xyz;
    let facing = u32(in.soft.z + 0.5);
    if facing != 0u {
        // The camera's axes, from a plane between near and far.
        let origin = unproject(vec3<f32>(0.0, 0.0, 0.5));
        let camera_right = normalize(unproject(vec3<f32>(1.0, 0.0, 0.5)) - origin);
        let camera_up = normalize(unproject(vec3<f32>(0.0, 1.0, 0.5)) - origin);
        right = camera_right;
        up = camera_up;
        if facing >= 2u {
            // Turn about world up toward the eye, or against the view
            // direction for an orthographic camera or a heading-aligned
            // batch (3), keeping `in.right.w` of the node's own facing.
            let orthographic = frame.view_proj[0].w == 0.0 && frame.view_proj[1].w == 0.0
                && frame.view_proj[2].w == 0.0;
            var toward = frame.camera.xyz - in.center.xyz;
            if orthographic || facing == 3u {
                toward = cross(camera_right, camera_up);
            }
            toward = upright_facing(toward, cross(in.right.xyz, in.up.xyz), in.right.w);
            up = vec3<f32>(0.0, 1.0, 0.0);
            right = normalize(cross(up, toward));
        }
    }
    let size = in.quad.zw - in.quad.xy;
    let sway = sprite_sway(in.center.xyz, right, size.x, size.y, in.emission.w, in.soft.w);
    let across = swayed_across(in.corner.x, sway.share);
    let local = mix(in.quad.xy, in.quad.zw, vec2<f32>(across, in.corner.y));
    let world = in.center.xyz + right * local.x + up * local.y + sway.top * in.corner.y;
    var out: SpriteOut;
    out.clip = frame.view_proj * vec4<f32>(world, 1.0);
    out.world_position = world;
    out.normal = normalize(cross(right, up));
    out.uv = vec2<f32>(
        mix(in.uv_rect.x, in.uv_rect.z, across),
        mix(in.uv_rect.w, in.uv_rect.y, in.corner.y),
    );
    let frame_min = min(in.uv_rect.xy, in.uv_rect.zw);
    let frame_size = max(abs(in.uv_rect.zw - in.uv_rect.xy), vec2<f32>(1e-6));
    out.cell = (out.uv - frame_min) / frame_size;
    out.tint = in.tint;
    out.params = in.params;
    out.soft = vec4<f32>(in.soft.xy, 0.0, 0.0);
    out.emission = in.emission.xyz;
    out.sway = vec3<f32>(sway.share, in.uv_rect.z - in.uv_rect.x, abs(in.uv_rect.w - in.uv_rect.y));
    return out;
}

const SPRITE_ROUGHNESS: f32 = 0.82;

// Screen-space derivatives in GL orientation (y up), the orientation the
// derivative tangent frames below (`perturbNormal2Arb`, `perturbNormalArb`)
// are written for.
fn gl_dpdy3(value: vec3<f32>) -> vec3<f32> {
    return -dpdy(value);
}

fn gl_dpdy2(value: vec2<f32>) -> vec2<f32> {
    return -dpdy(value);
}

// What a sprite's lighting reads at a fragment, taken where control flow is
// still uniform: its place's and its frame's screen derivatives, and its
// detail texture.
struct SpriteSurface {
    pixel: vec2<u32>,
    world_position: vec3<f32>,
    // Toward the side the fragment is seen from: `face` (1 at the front, -1
    // at the back) times the drawn normal.
    normal: vec3<f32>,
    face: f32,
    // Where the fragment lies in its frame, in image orientation.
    cell: vec2<f32>,
    q0: vec3<f32>,
    q1: vec3<f32>,
    cell0: vec2<f32>,
    cell1: vec2<f32>,
    detail: vec4<f32>,
    height_x: f32,
    height_y: f32,
    geometry_roughness: f32,
};

fn sprite_surface(clip: vec4<f32>, world_position: vec3<f32>, normal: vec3<f32>, uv: vec2<f32>, cell: vec2<f32>, front: bool) -> SpriteSurface {
    var surface: SpriteSurface;
    surface.pixel = vec2<u32>(clip.xy);
    surface.world_position = world_position;
    surface.cell = cell;
    surface.q0 = dpdx(world_position);
    surface.q1 = gl_dpdy3(world_position);
    let st0 = dpdx(uv);
    let st1 = gl_dpdy2(uv);
    // The frame's own derivatives: the whole-texture uv's, whatever the
    // frame's share of the sheet.
    surface.cell0 = dpdx(cell);
    surface.cell1 = gl_dpdy2(cell);
    surface.detail = textureSample(sprite_detail, sprite_detail_sampler, uv);
    surface.height_x = textureSample(sprite_detail, sprite_detail_sampler, uv + st0).x;
    surface.height_y = textureSample(sprite_detail, sprite_detail_sampler, uv + st1).x;
    surface.face = select(-1.0, 1.0, front);
    surface.normal = normalize(normal) * surface.face;
    let normal_change = max(abs(dpdx(surface.normal)), abs(dpdy(surface.normal)));
    surface.geometry_roughness = max(max(normal_change.x, normal_change.y), normal_change.z);
    return surface;
}

// `color` and `emitted` lit by the sprite's lighting mode (`params.x`).
fn lit_sprite(surface: SpriteSurface, params: vec4<f32>, color: vec4<f32>, emitted: vec3<f32>) -> vec4<f32> {
    let mode = u32(params.x + 0.5);
    if mode == 0u {
        return finish(vec4<f32>(color.rgb + emitted, color.a), surface.world_position);
    }
    let strength = params.z;
    var normal = surface.normal;
    let q0 = surface.q0;
    let q1 = surface.q1;
    let q1_perp = cross(q1, normal);
    let q0_perp = cross(normal, q0);
    if mode == 1u || mode == 2u {
        // Tangent frame from screen derivatives (perturbNormal2Arb).
        let tangent = q1_perp * surface.cell0.x + q0_perp * surface.cell1.x;
        let bitangent = q1_perp * surface.cell0.y + q0_perp * surface.cell1.y;
        let largest = max(dot(tangent, tangent), dot(bitangent, bitangent));
        var scale = 0.0;
        if largest > 0.0 {
            scale = inverseSqrt(largest);
        }
        let tbn = mat3x3<f32>(tangent * scale, bitangent * scale, normal);
        var local = vec3<f32>(0.0, 0.0, 1.0);
        if mode == 1u {
            // Synthetic dome over the sprite's atlas frame.
            let radius = max(0.001, 1.0 + params.w);
            let xy = (surface.cell * 2.0 - 1.0) * strength / radius;
            local = vec3<f32>(xy, sqrt(max(0.001, 1.0 - min(dot(xy, xy), 0.999))));
        } else {
            local = surface.detail.xyz * 2.0 - 1.0;
            local = vec3<f32>(local.xy * strength, local.z);
        }
        normal = normalize(tbn * local);
    } else {
        // Height map from red (perturbNormalArb).
        let height = strength * surface.detail.x;
        let gradient = vec2<f32>(strength * surface.height_x - height, strength * surface.height_y - height);
        let determinant = dot(q0, q1_perp) * surface.face;
        let direction = sign(determinant) * (gradient.x * q1_perp + gradient.y * q0_perp);
        normal = normalize(abs(determinant) * normal - direction);
    }
    let roughness = min(SPRITE_ROUGHNESS + surface.geometry_roughness, 1.0);
#ifdef RAY_SHADOWS
    ray_pixel = surface.pixel;
#endif
    return finish(
        vec4<f32>(standard_radiance(color.rgb, normal, surface.world_position, roughness, 0.0, 1.0) + emitted, color.a),
        surface.world_position,
    );
}

fn shaded_sprite(drawn: SpriteOut, front: bool, masked: bool) -> vec4<f32> {
    var in = drawn;
    let shift = stepped(in);
    in.uv.x += sign(in.sway.y) * shift;
    in.cell.x += shift / max(abs(in.sway.y), 1e-6);
    // Derivatives and samples first: they need uniform control flow.
    let surface = sprite_surface(in.clip, in.world_position, in.normal, in.uv, in.cell, front);
    let texel = textureSample(sprite_color, sprite_color_sampler, in.uv);
    // An HDR tint (above 1) brightens unclamped.
    let tinted = mix(vec3<f32>(1.0), in.tint.rgb, textureSample(sprite_tint_mask, sprite_tint_mask_sampler, in.uv).a);
    let color = vec4<f32>(texel.rgb * tinted, texel.a * in.tint.a);
    // Light of its own, added after its lighting: its alpha masks it as it
    // does the rest of the sprite, and the tint's colour leaves it alone.
    let map = textureSample(sprite_emission_map, sprite_emission_sampler, in.uv);
    let emitted = in.emission * map.rgb * map.a;

    // A row stepped past its frame's side shows nothing of the next frame.
    if in.sway.x != 0.0 && (in.cell.x < 0.0 || in.cell.x > 1.0) {
        discard;
    }
    let cutoff = in.params.y;
    if masked && cutoff > 0.0 && color.a < cutoff {
        discard;
    }
    return lit_sprite(surface, in.params, color, emitted);
}

// A sprite's colour at `fade` of its alpha, premultiplied when it adds to
// the frame so a faded sprite adds nothing.
fn faded_sprite(in: SpriteOut, front: bool, fade: f32) -> vec4<f32> {
    var color = shaded_sprite(in, front, true);
    color.a = color.a * fade;
    if in.soft.y > 0.5 {
        color = vec4<f32>(color.rgb * color.a, color.a);
    }
    return color;
}

// A blended sprite's `color` behind the fog in front of it: its own or, added
// to the frame, that of what it adds to.
fn fogged_sprite(in: SpriteOut, color: vec4<f32>) -> vec4<f32> {
    if in.soft.y > 0.5 {
        return fogged_added(color, in.clip.xyz);
    }
    return fogged(color, in.clip.xyz);
}

#ifdef FOG_APART
// The same of `color`, as it is blended, for the finish.
fn apart_sprite(in: SpriteOut, color: vec4<f32>) -> Apart {
    let hidden = hidden_at(in.clip.xyz);
    if in.soft.y > 0.5 {
        return apart_added(color, hidden);
    }
    return apart_straight(color, hidden);
}

fn with_apart(shown: SpriteColor, left: Apart) -> SpriteColor {
    var out = shown;
    out.fog_light = left.light;
    out.fog_hidden_rg = left.hidden_rg;
    out.fog_hidden_ba = left.hidden_ba;
    return out;
}
#endif

// A blended sprite's or piece's colour, and in the sea's submerged layer
// where it stands. `fog`: the colour behind the volumetric fog in front of
// it, which the layer's own surface takes in its place.
struct SpriteColor {
    @location(0) color: vec4<f32>,
#ifdef SUBMERGED
    @location(1) surface: vec4<f32>,
#endif
#ifdef FOG_APART
    // For the finish (`rusty::distance_fog` `Apart`).
    @location(2) fog_light: vec4<f32>,
    @location(3) fog_hidden_rg: vec4<f32>,
    @location(4) fog_hidden_ba: vec4<f32>,
#endif
};

fn sprite_out(color: vec4<f32>, fog: vec4<f32>, z: f32, place: vec3<f32>) -> SpriteColor {
    var out: SpriteColor;
#ifdef SUBMERGED
    out.color = vec4<f32>(color.rgb * submerged_light(place - frame.camera.xyz), color.a);
    out.surface = submerged_surface(z, color.a);
#else
    out.color = fog;
#endif
    return out;
}

fn blended_sprite(in: SpriteOut, color: vec4<f32>) -> SpriteColor {
    let shown = sprite_out(color, fogged_sprite(in, color), in.clip.z, in.world_position);
#ifdef FOG_APART
    return with_apart(shown, apart_sprite(in, shown.color));
#else
    return shown;
#endif
}

// Blended sprites: the colour and its alpha, blended over (or added to) the world.
@fragment
fn fs_sprite(in: SpriteOut, @builtin(front_facing) front: bool) -> SpriteColor {
    let color = faded_sprite(in, front, 1.0);
    return blended_sprite(in, color);
}

// What draws with the solid surfaces: the volumetric fog lies over it with
// them, once they are all drawn (`fog_pass.wgsl`).
struct SolidSpriteOut {
    @location(0) color: vec4<f32>,
    @builtin(sample_mask) mask: u32,
};

// Solid sprites cover their pixel (`world.wgsl` `fs_world_opaque`); a masked
// one (a cutoff) covers its samples by its alpha, so its cut edge resolves
// anti-aliased under multisampling.
@fragment
fn fs_sprite_opaque(in: SpriteOut, @builtin(front_facing) front: bool) -> SolidSpriteOut {
    let cutoff = in.params.y;
    let color = shaded_sprite(in, front, false);
    var mask = 0xffffffffu;
    if cutoff > 0.0 {
        mask = mask_coverage(color.a, cutoff);
    }
    return SolidSpriteOut(vec4<f32>(color.rgb, 1.0), mask);
}

// Parts rig: a posed figure's pieces on one plane, placed per view by a
// sprite row (`model`, tint, lighting, emission) whose quad is the frame it
// draws inside, in its plane's units: a viewport-placed rig's frame, or
// everywhere. Each
// vertex is in rig units on that plane, with its piece's page uv, colours
// and page region. Pieces draw in the rig's draw order, each run of one page
// and blend mode by one call (`parts_rigs.rs`).
struct PartsRigIn {
    // x right, y up, in rig units.
    @location(0) position: vec2<f32>,
    @location(1) model0: vec4<f32>,
    @location(2) model1: vec4<f32>,
    @location(3) model2: vec4<f32>,
    @location(4) model3: vec4<f32>,
    // x: rig units per texel of the grid it snaps to, 0 for none; y: -1 for
    // a mirrored view, else 1; zw: a grid rig's shift from the screen into
    // its region of the scratch image, in clip units (`fs_parts_rig_grid`).
    @location(5) snap: vec4<f32>,
    @location(6) tint: vec4<f32>,
    // The frame it draws inside: min x, min y, max x, max y.
    @location(7) quad: vec4<f32>,
    @location(8) params: vec4<f32>,
    // The figure a synthetic dome spans: min x, min y, max x, max y in rig
    // units; no area for each piece's own page region.
    @location(9) dome: vec4<f32>,
    @location(10) emission: vec4<f32>,
    @location(11) uv: vec2<f32>,
    // The piece's colour, sRGB with linear alpha.
    @location(12) light: vec4<f32>,
    // The piece's dark colour, sRGB; a: its page's flags over 255, 1 when
    // premultiplied, 2 when it has a detail map (`parts_rigs.rs`).
    @location(13) dark: vec4<f32>,
    // The piece's page region: u0, v0, u1, v1.
    @location(14) region: vec4<f32>,
};

struct PartsRigOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) tint: vec4<f32>,
    @location(4) params: vec4<f32>,
    @location(5) rig: vec2<f32>,
    @location(6) light: vec4<f32>,
    @location(7) dark: vec4<f32>,
    @location(8) region: vec4<f32>,
    @location(9) emission: vec3<f32>,
    // Rig units per texel, and the view's mirror sign.
    @location(10) snap: vec2<f32>,
    @location(11) bounds: vec4<f32>,
    @location(12) @interpolate(flat) dome: vec4<f32>,
};

@vertex
fn vs_parts_rig(in: PartsRigIn) -> PartsRigOut {
    let model = mat4x4<f32>(in.model0, in.model1, in.model2, in.model3);
    let position = vec2<f32>(in.position.x * in.snap.y, in.position.y);
    let world = model * vec4<f32>(position, 0.0, 1.0);
    var out: PartsRigOut;
    out.clip = frame.view_proj * world;
    out.clip = vec4<f32>(out.clip.xy + in.snap.zw * out.clip.w, out.clip.zw);
    out.world_position = world.xyz / world.w;
    out.normal = normalize((model * vec4<f32>(0.0, 0.0, 1.0, 0.0)).xyz);
    out.uv = in.uv;
    out.tint = in.tint;
    out.params = in.params;
    out.rig = position;
    out.light = vec4<f32>(srgb_to_linear(in.light.rgb), in.light.a);
    out.dark = vec4<f32>(srgb_to_linear(in.dark.rgb), in.dark.a);
    out.region = in.region;
    out.emission = in.emission.xyz;
    out.snap = in.snap.xy;
    out.bounds = in.quad;
    out.dome = in.dome;
    return out;
}

// A rig piece's colour, straight alpha, lit; `masked` discards below the
// alpha cutoff.
fn shaded_parts_rig(in: PartsRigOut, masked: bool) -> vec4<f32> {
    // Derivatives and samples first: they need uniform control flow.
    let rig_x = dpdx(in.rig);
    let rig_y = dpdy(in.rig);
    let uv_x = dpdx(in.uv);
    let uv_y = dpdy(in.uv);
    // Where the fragment lies under its synthetic dome, in image
    // orientation: in the figure, so neighbouring pieces shade as one
    // surface, or else in its piece's page region.
    let figure = in.dome.zw - in.dome.xy;
    var cell = (in.uv - in.region.xy) / max(in.region.zw - in.region.xy, vec2<f32>(1e-6));
    if figure.x > 0.0 && figure.y > 0.0 {
        cell = vec2<f32>(in.rig.x - in.dome.x, in.dome.w - in.rig.y) / figure;
    }
    // The side of the plane it is seen from, by the plane's normal against
    // the screen (its place's derivatives turn right then up, toward the
    // eye): a rig's triangles wind either way, piece by piece, and a
    // mirrored view's turn over with it.
    let toward_eye = cross(dpdx(in.world_position), gl_dpdy3(in.world_position));
    let facing = dot(toward_eye, in.normal) >= 0.0;
    var surface = sprite_surface(in.clip, in.world_position, in.normal, in.uv, cell, facing);
    let flags = u32(in.dark.a * 255.0 + 0.5);
    // Authored normals from a page without a normal map: flat.
    if (flags & 2u) == 0u && u32(in.params.x + 0.5) == 2u {
        surface.detail = vec4<f32>(0.5, 0.5, 1.0, 1.0);
    }
    var texel = textureSample(sprite_color, sprite_color_sampler, in.uv);
    // Outside its frame, nothing.
    var outside = any(in.rig < in.bounds.xy) || any(in.rig > in.bounds.zw);
    if in.snap.x > 0.0 {
        // The colour at the centre of the fragment's cell of the rig's
        // texel grid: the page uv there by the piece's affine map from the
        // rig's plane, which is the triangle's, taken from the screen
        // derivatives. A centre off the piece's region draws nothing.
        let centre = (floor(in.rig / in.snap.x) + 0.5) * in.snap.x;
        var uv = in.uv;
        let determinant = rig_x.x * rig_y.y - rig_x.y * rig_y.x;
        if abs(determinant) > 1e-20 {
            let to_rig = mat2x2<f32>(vec2<f32>(rig_y.y, -rig_x.y), vec2<f32>(-rig_y.x, rig_x.x)) * (1.0 / determinant);
            uv = in.uv + mat2x2<f32>(uv_x, uv_y) * to_rig * (centre - in.rig);
        }
        outside = outside || any(uv < in.region.xy) || any(uv > in.region.zw);
        let size = textureDimensions(sprite_color);
        let at = clamp(vec2<i32>(floor(uv * vec2<f32>(size))), vec2<i32>(0), vec2<i32>(size) - 1);
        texel = textureLoad(sprite_color, at, 0);
    }
    // Straight colour, then the slot's two-colour tint (Spine's): the light
    // colour multiplies the texel and the dark colour fills what it leaves.
    // A premultiplied page was premultiplied in its encoded (sRGB) values,
    // so it is divided there.
    var straight = texel.rgb;
    if (flags & 1u) != 0u {
        straight = srgb_to_linear(min(linear_to_srgb(texel.rgb) / max(texel.a, 1e-6), vec3<f32>(1.0)));
    }
    let rgb = (1.0 - straight) * in.dark.rgb + straight * in.light.rgb;
    let color = vec4<f32>(max(rgb, vec3<f32>(0.0)) * in.tint.rgb, texel.a * in.light.a * in.tint.a);

    if outside {
        discard;
    }
    let cutoff = in.params.y;
    if masked && cutoff > 0.0 && color.a < cutoff {
        discard;
    }
    return lit_sprite(surface, in.params, color, in.emission);
}

// Blended pieces, premultiplied: each slot blend mode is a blend state over
// this (`parts_rigs.rs`).
fn blended_parts_rig(in: PartsRigOut) -> vec4<f32> {
    let color = shaded_parts_rig(in, true);
    return vec4<f32>(color.rgb * color.a, color.a);
}

@fragment
fn fs_parts_rig(in: PartsRigOut) -> SpriteColor {
    let color = blended_parts_rig(in);
    let shown = sprite_out(color, fogged_premultiplied(color, in.clip.xyz), in.clip.z, in.world_position);
#ifdef FOG_APART
    return with_apart(shown, apart(shown.color, hidden_at(in.clip.xyz)));
#else
    return shown;
#endif
}

// The pieces that add to the frame, or screen it.
@fragment
fn fs_parts_rig_added(in: PartsRigOut) -> SpriteColor {
    let color = blended_parts_rig(in);
    let shown = sprite_out(color, fogged_added(color, in.clip.xyz), in.clip.z, in.world_position);
#ifdef FOG_APART
    return with_apart(shown, apart_added(shown.color, hidden_at(in.clip.xyz)));
#else
    return shown;
#endif
}

@fragment
fn fs_parts_rig_multiplied(in: PartsRigOut) -> SpriteColor {
    let color = blended_parts_rig(in);
    let shown = sprite_out(color, fogged_multiplied(color, in.clip.xyz), in.clip.z, in.world_position);
#ifdef FOG_APART
    // It draws no light of its own: what it darkens keeps its fog.
    return with_apart(shown, apart(vec4<f32>(0.0), 0.0));
#else
    return shown;
#endif
}

// A grid rig's pieces in its scratch image: the fog lies over its blocks.
@fragment
fn fs_parts_rig_scratch(in: PartsRigOut) -> @location(0) vec4<f32> {
    return blended_parts_rig(in);
}

// Solid pieces, as solid sprites are drawn. A texel-snapped rig's alpha
// steps at its cells' edges, so its cutoff is hard: smoothed by the alpha's
// screen derivative, a pixel beside a cell edge would take part coverage.
struct SolidRig {
    color: vec3<f32>,
    mask: u32,
};

fn solid_parts_rig(in: PartsRigOut) -> SolidRig {
    let cutoff = in.params.y;
    let color = shaded_parts_rig(in, false);
    let edge = mask_coverage(color.a, cutoff);
    var mask = 0xffffffffu;
    if cutoff > 0.0 {
        mask = select(edge, select(0u, 0xffffffffu, color.a >= cutoff), in.snap.x > 0.0);
    }
    return SolidRig(color.rgb, mask);
}

// A solid rig that draws with the blended draws (`effects.rs`
// `RigState::late`), as solid sprites are drawn but behind the volumetric fog
// in front of it.
struct LateRigOut {
    @location(0) color: vec4<f32>,
#ifdef SUBMERGED
    @location(1) surface: vec4<f32>,
#endif
#ifdef FOG_APART
    // For the finish (`rusty::distance_fog` `Apart`).
    @location(2) fog_light: vec4<f32>,
    @location(3) fog_hidden_rg: vec4<f32>,
    @location(4) fog_hidden_ba: vec4<f32>,
#endif
    @builtin(sample_mask) mask: u32,
};

fn late_rig_out(color: vec3<f32>, clip: vec4<f32>, place: vec3<f32>, mask: u32) -> LateRigOut {
    var out: LateRigOut;
#ifdef SUBMERGED
    out.color = vec4<f32>(color * submerged_light(place - frame.camera.xyz), 1.0);
    out.surface = submerged_surface(clip.z, 1.0);
#else
    out.color = fogged(vec4<f32>(color, 1.0), clip.xyz);
#endif
#ifdef FOG_APART
    let fogged_apart = apart(out.color, hidden_at(clip.xyz));
    out.fog_light = fogged_apart.light;
    out.fog_hidden_rg = fogged_apart.hidden_rg;
    out.fog_hidden_ba = fogged_apart.hidden_ba;
#endif
    out.mask = mask;
    return out;
}

@fragment
fn fs_parts_rig_late(in: PartsRigOut) -> LateRigOut {
    let solid = solid_parts_rig(in);
    return late_rig_out(solid.color, in.clip, in.world_position, solid.mask);
}

// Any other solid rig, with the solid surfaces or in a scratch image.
@fragment
fn fs_parts_rig_opaque(in: PartsRigOut) -> SolidSpriteOut {
    let solid = solid_parts_rig(in);
    return SolidSpriteOut(vec4<f32>(solid.color, 1.0), solid.mask);
}

// A rig placed in the viewport draws after its view's finish, into the
// finished image, one sample a pixel: its pages' colours as they are, not
// exposed, graded or tone mapped (`effects.rs`). Solid pieces cover their
// pixel from the cutoff up; blended ones are premultiplied as
// `fs_parts_rig`'s.
fn finished_parts_rig(in: PartsRigOut, solid: bool) -> vec4<f32> {
    let color = shaded_parts_rig(in, true);
    if solid {
        return vec4<f32>(color.rgb, 1.0);
    }
    return vec4<f32>(color.rgb * color.a, color.a);
}

@fragment
fn fs_parts_rig_finished(in: PartsRigOut) -> @location(0) vec4<f32> {
    return finished_parts_rig(in, false);
}

@fragment
fn fs_parts_rig_finished_solid(in: PartsRigOut) -> @location(0) vec4<f32> {
    return finished_parts_rig(in, true);
}

// Beside a temporal stage's motion target it also marks the reactive mask
// by its opacity, as labels do (`labels.wgsl`): the stage keeps none of its
// history there, so it never smears with what moves behind it.
struct ReactivePartsRig {
    @location(0) color: vec4<f32>,
    @location(1) mask: vec4<f32>,
};

@fragment
fn fs_parts_rig_finished_reactive(in: PartsRigOut) -> ReactivePartsRig {
    let color = finished_parts_rig(in, false);
    return ReactivePartsRig(color, vec4<f32>(0.0, 0.0, REACTIVE_OVERLAY, color.a));
}

@fragment
fn fs_parts_rig_finished_solid_reactive(in: PartsRigOut) -> ReactivePartsRig {
    let color = finished_parts_rig(in, true);
    return ReactivePartsRig(color, vec4<f32>(0.0, 0.0, REACTIVE_OVERLAY, 1.0));
}

// A parts rig on a screen-pixel grid (render-wgpu `effects/grid.rs`): drawn
// smooth and lit into its region of a scratch image, its colour
// premultiplied by its coverage, then here one quad on its plane, so its
// depth is the plane's, whose fragments each average their block of that
// image. A block is square, `grid.z` target pixels a side, on a grid with a
// corner at the rig origin's projection (`grid.xy`), and draws where the
// figure covers at least `grid.w` of it, in the figure's colour there, or
// the nearest of its palette's colours by their sRGB values.
@group(1) @binding(40) var grid_scratch: texture_2d<f32>;
// Each palette colour: its linear value, then its sRGB values.
@group(1) @binding(41) var<storage, read> grid_palette: array<vec4<f32>>;

struct PartsRigGridIn {
    @location(0) corner: vec2<f32>,
    @location(1) model0: vec4<f32>,
    @location(2) model1: vec4<f32>,
    @location(3) model2: vec4<f32>,
    @location(4) model3: vec4<f32>,
    // The quad on the plane, in rig units: min x, min y, max x, max y.
    @location(5) quad: vec4<f32>,
    @location(6) grid: vec4<f32>,
    // The screen rectangle its blocks cover, target pixels, max exclusive.
    @location(7) rect: vec4<f32>,
    // xy: from the screen to its scratch region, pixels; z: its palette's
    // first colour; w: their count.
    @location(8) shift: vec4<f32>,
};

struct PartsRigGridOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) @interpolate(flat) grid: vec4<f32>,
    @location(1) @interpolate(flat) rect: vec4<f32>,
    @location(2) @interpolate(flat) shift: vec4<f32>,
};

@vertex
fn vs_parts_rig_grid(in: PartsRigGridIn) -> PartsRigGridOut {
    let model = mat4x4<f32>(in.model0, in.model1, in.model2, in.model3);
    let local = mix(in.quad.xy, in.quad.zw, in.corner);
    var out: PartsRigGridOut;
    out.clip = frame.view_proj * model * vec4<f32>(local, 0.0, 1.0);
    out.grid = in.grid;
    out.rect = in.rect;
    out.shift = in.shift;
    return out;
}

// The block's colour, its coverage-weighted average of the scratch image;
// a fragment outside the rectangle or of a block covered too little draws
// nothing.
fn grid_block(in: PartsRigGridOut) -> vec3<f32> {
    let pixel = vec2<i32>(floor(in.clip.xy));
    let low = vec2<i32>(in.rect.xy);
    let high = vec2<i32>(in.rect.zw);
    if any(pixel < low) || any(pixel >= high) {
        discard;
    }
    let side = i32(in.grid.z);
    let anchor = vec2<i32>(in.grid.xy);
    let block = anchor + vec2<i32>(floor(vec2<f32>(pixel - anchor) / in.grid.z)) * side;
    let shift = vec2<i32>(in.shift.xy);
    var sum = vec4<f32>(0.0);
    var count = 0.0;
    for (var y = 0; y < side; y++) {
        for (var x = 0; x < side; x++) {
            let at = block + vec2<i32>(x, y);
            if all(at >= low) && all(at < high) {
                sum += textureLoad(grid_scratch, at + shift, 0);
                count += 1.0;
            }
        }
    }
    if sum.a <= 0.0 || sum.a < in.grid.w * count {
        discard;
    }
    var rgb = sum.rgb / sum.a;
    let colours = u32(in.shift.w);
    if colours > 0u {
        let first = u32(in.shift.z);
        let seen = linear_to_srgb(rgb);
        var nearest = 1e30;
        for (var index = 0u; index < colours; index++) {
            let offset = seen - grid_palette[(first + index) * 2u + 1u].rgb;
            let distance = dot(offset, offset);
            if distance < nearest {
                nearest = distance;
                rgb = grid_palette[(first + index) * 2u].rgb;
            }
        }
    }
    return rgb;
}

@fragment
fn fs_parts_rig_grid(in: PartsRigGridOut) -> @location(0) vec4<f32> {
    return vec4<f32>(grid_block(in), 1.0);
}

// Beside a temporal stage's motion target its blocks mark the reactive
// mask, as labels do: the stage keeps none of its history there.
@fragment
fn fs_parts_rig_grid_reactive(in: PartsRigGridOut) -> ReactivePartsRig {
    return ReactivePartsRig(vec4<f32>(grid_block(in), 1.0), vec4<f32>(0.0, 0.0, REACTIVE_OVERLAY, 1.0));
}

// Shadow casters: a sprite or a parts rig whose material casts, drawn into
// one shadow layer's depth (`effects.rs` `prepare_sprite_casters`). Its row was placed by the
// layer's light as by a camera there, so its plane turns to the light and a
// rig shows the view nearest the light's bearing. It covers its texels
// whose alpha reaches the row's cutoff, all of its quad without one. The
// shadow pass binds its casters' group 0, which holds `shadow_views`, and
// the layer in group 2.
struct CasterLayer {
    index: u32,
};

@group(2) @binding(0) var<uniform> caster_layer: CasterLayer;

struct CasterOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    // The row's alpha (a rig's times its piece's) and its cutoff.
    @location(1) alpha: vec2<f32>,
    // Where it lies on a rig's plane, and the frame it draws inside.
    @location(2) rig: vec2<f32>,
    @location(3) bounds: vec4<f32>,
};

@vertex
fn vs_sprite_caster(in: SpriteIn) -> CasterOut {
    let model = mat4x4<f32>(in.model0, in.model1, in.model2, in.model3);
    let scale = vec2<f32>(length(in.model0.xyz), length(in.model1.xyz));
    let size = (in.quad.zw - in.quad.xy) * scale;
    let sway = sprite_sway(in.model3.xyz, in.model0.xyz / max(scale.x, 1e-6), size.x, size.y, in.emission.w, in.soft.w);
    let across = swayed_across(in.corner.x, sway.share);
    let local = mix(in.quad.xy, in.quad.zw, vec2<f32>(across, in.corner.y));
    let world = model * vec4<f32>(local, 0.0, 1.0) + vec4<f32>(sway.top * in.corner.y, 0.0);
    var out: CasterOut;
    out.clip = shadow_views[caster_layer.index].view_proj * world;
    out.uv = vec2<f32>(
        mix(in.uv_rect.x, in.uv_rect.z, across),
        mix(in.uv_rect.w, in.uv_rect.y, in.corner.y),
    );
    out.alpha = vec2<f32>(in.tint.a, in.params.y);
    out.bounds = vec4<f32>(-1.0, -1.0, 1.0, 1.0);
    return out;
}

// A batch's light, shared by its instances (a vertex buffer of stride 0):
// where the layer's light is (w 1) or the way toward it (w 0), and its
// cutoff (`caster.x`).
struct BatchCasterIn {
    @location(10) light: vec4<f32>,
    @location(11) caster: vec4<f32>,
};

// A batch's quads turned to its layer's light as `vs_sprite_batch` turns
// them to a camera there.
@vertex
fn vs_sprite_batch_caster(in: SpriteBatchIn, caster: BatchCasterIn) -> CasterOut {
    var right = in.right.xyz;
    var up = in.up.xyz;
    let facing = u32(in.soft.z + 0.5);
    if facing != 0u {
        var toward = caster.light.xyz;
        if caster.light.w > 0.5 {
            toward = caster.light.xyz - in.center.xyz;
        }
        toward = normalize(toward);
        if facing >= 2u {
            toward = upright_facing(toward, cross(in.right.xyz, in.up.xyz), in.right.w);
            up = vec3<f32>(0.0, 1.0, 0.0);
            right = normalize(cross(up, toward));
        } else {
            let level = abs(toward.y) > 0.999;
            right = normalize(cross(select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 0.0, 1.0), level), toward));
            up = cross(toward, right);
        }
    }
    let size = in.quad.zw - in.quad.xy;
    let sway = sprite_sway(in.center.xyz, right, size.x, size.y, in.emission.w, in.soft.w);
    let across = swayed_across(in.corner.x, sway.share);
    let local = mix(in.quad.xy, in.quad.zw, vec2<f32>(across, in.corner.y));
    let world = in.center.xyz + right * local.x + up * local.y + sway.top * in.corner.y;
    var out: CasterOut;
    out.clip = shadow_views[caster_layer.index].view_proj * vec4<f32>(world, 1.0);
    out.uv = vec2<f32>(
        mix(in.uv_rect.x, in.uv_rect.z, across),
        mix(in.uv_rect.w, in.uv_rect.y, in.corner.y),
    );
    out.alpha = vec2<f32>(in.tint.a, caster.caster.x);
    out.bounds = vec4<f32>(-1.0, -1.0, 1.0, 1.0);
    return out;
}

@vertex
fn vs_parts_rig_caster(in: PartsRigIn) -> CasterOut {
    let model = mat4x4<f32>(in.model0, in.model1, in.model2, in.model3);
    let position = vec2<f32>(in.position.x * in.snap.y, in.position.y);
    var out: CasterOut;
    out.clip = shadow_views[caster_layer.index].view_proj * (model * vec4<f32>(position, 0.0, 1.0));
    out.uv = in.uv;
    out.alpha = vec2<f32>(in.light.a * in.tint.a, in.params.y);
    out.rig = position;
    out.bounds = in.quad;
    return out;
}

@fragment
fn fs_sprite_caster(in: CasterOut) {
    let alpha = textureSampleLevel(sprite_color, sprite_color_sampler, in.uv, 0.0).a * in.alpha.x;
    if any(in.rig < in.bounds.xy) || any(in.rig > in.bounds.zw) || (in.alpha.y > 0.0 && alpha < in.alpha.y) {
        discard;
    }
}

// Particle billboard: a screen-aligned quad, of constant pixel size
// (`size × 24` pixels) or of a world size, with a horizontal flipbook strip.
// A hard billboard draws in the world pass under its depth test; a soft one
// (`params.x` > 0) draws in the particle pass after it, with the world's
// depth bound in group 2, and tests and fades against that depth itself.
struct ParticleIn {
    @location(0) corner: vec2<f32>,
    // xyz: world position; w: 1 for one of a world size, 0 for one sized on
    // the screen.
    @location(1) center: vec4<f32>,
    @location(2) color: vec4<f32>,
    // xyz: from its middle to its side and to its top, in the world or
    // (x and y) in clip units; w: its frame, and the frames there are.
    @location(6) across: vec4<f32>,
    @location(3) up: vec4<f32>,
    // x: the metres over which the billboard fades out as it nears the
    // world behind it (0: a hard depth edge); y: 1 when its colour adds to
    // the frame (premultiplied by its alpha here), 0 when it blends by alpha;
    // z: the quarters rays found hidden from the sun (`ray_particles.wgsl`).
    @location(4) params: vec4<f32>,
#ifdef MOTION
    // xyz: where the particle was drawn in the previous frame.
    @location(5) previous: vec4<f32>,
#endif
};

struct ParticleOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    // The billboard's centre, for fog.
    @location(2) world_position: vec3<f32>,
    @location(3) params: vec4<f32>,
#ifdef MOTION
    @location(4) previous: vec4<f32>,
    @location(5) @interpolate(flat) passing: f32,
#endif
};

@group(1) @binding(20) var particle_texture: texture_2d<f32>;
@group(1) @binding(21) var particle_sampler: sampler;
// The world's depth for soft billboards, as the view has it: one of these is
// bound, by the view's sample count.
@group(2) @binding(30) var scene_depth: texture_depth_2d;
@group(2) @binding(31) var scene_depth_multisampled: texture_depth_multisampled_2d;

// The view's powder smoke for the same: what it covers of the view's pixels,
// two of them to a texel, how far off it stands there, and the view's place
// in its target (xy its first pixel, zw its size), of none without smoke.
@group(2) @binding(32) var smoke_picture: texture_2d<f32>;
@group(2) @binding(33) var smoke_distances: texture_2d<f32>;
@group(2) @binding(34) var<uniform> smoke_viewport: vec4<f32>;

// The view's first pixel in its target, and how many of its pixels one of the
// broad billboards' picture is wide and high.
@group(2) @binding(35) var<uniform> broad_place: vec4<f32>;

const SMOKE_NOWHERE: f32 = 60000.0;
// The least depth smoke is taken to have on either side of where it stands,
// metres, and as a share of how far that is.
const SMOKE_DEPTH: f32 = 1.0;
const SMOKE_DEPTH_SHARE: f32 = 0.15;

// How much of what is at `place`, seen at `pixel`, the powder smoke before it
// lets through.
fn smoke_leaves(pixel: vec2<f32>, place: vec3<f32>) -> f32 {
    if smoke_viewport.z <= 0.0 {
        return 1.0;
    }
    let size = vec2<f32>(textureDimensions(smoke_picture));
    let at = (pixel - smoke_viewport.xy) / smoke_viewport.zw * size - 0.5;
    let first = floor(at);
    let part = at - first;
    var cover = 0.0;
    var stands = 0.0;
    for (var index = 0u; index < 4u; index += 1u) {
        let corner = vec2<f32>(f32(index & 1u), f32(index >> 1u));
        let texel = vec2<i32>(clamp(first + corner, vec2<f32>(0.0), size - 1.0));
        let far = textureLoad(smoke_distances, texel, 0).x;
        if far < SMOKE_NOWHERE {
            let near = mix(1.0 - part, part, corner);
            let own = textureLoad(smoke_picture, texel, 0).a * near.x * near.y;
            cover += own;
            stands += own * far;
        }
    }
    if cover <= 0.0 {
        return 1.0;
    }
    stands /= cover;
    // The share of it that is nearer: half at where it stands on the whole.
    let past = (distance(place, frame.camera.xyz) - stands) / max(SMOKE_DEPTH, SMOKE_DEPTH_SHARE * stands);
    let nearer = select(0.5 * exp(past), 1.0 - 0.5 * exp(-past), past > 0.0);
    return pow(clamp(1.0 - cover, 1e-4, 1.0), nearer);
}

#ifdef MOTION
// The reactive mask of a particle `size` across that went from `previous` to
// `center` since the last frame: one over the frames it stands in a pixel. A
// spark that is gone from it in the next marks the most, drifting smoke next
// to nothing.
fn passing_mark(center: vec3<f32>, previous: vec3<f32>, size: f32) -> f32 {
    return min(distance(center, previous) / max(size, 1e-6), REACTIVE_JITTERED);
}
#endif

fn billboard_vertex(in: ParticleIn) -> ParticleOut {
    let side = in.corner * 2.0 - 1.0;
    let offset = side.x * in.across.xyz + side.y * in.up.xyz;
    let on_screen = in.center.w < 0.5;
    var clip: vec4<f32>;
    if on_screen {
        clip = frame.view_proj * vec4<f32>(in.center.xyz, 1.0);
        clip = vec4<f32>(clip.xy + offset.xy * clip.w, clip.zw);
    } else {
        clip = frame.view_proj * vec4<f32>(in.center.xyz + offset, 1.0);
    }
    var out: ParticleOut;
    out.clip = clip;
#ifdef MOTION
    // The corner about where the particle was, as it is placed about where
    // it is.
    var size = 2.0 * vec2<f32>(length(in.across.xyz), length(in.up.xyz));
    if on_screen {
        let earlier = previous_clip(in.previous.xyz);
        out.previous = target_pixel_of(vec4<f32>(earlier.xy + offset.xy * earlier.w, earlier.zw));
        // In metres, by how much of the target one takes.
        size *= clip.w / vec2<f32>(
            length(vec3<f32>(frame.view_proj[0].x, frame.view_proj[1].x, frame.view_proj[2].x)),
            length(vec3<f32>(frame.view_proj[0].y, frame.view_proj[1].y, frame.view_proj[2].y)),
        );
    } else {
        out.previous = target_pixel_of(previous_clip(in.previous.xyz + offset));
    }
    out.passing = passing_mark(in.center.xyz, in.previous.xyz, min(size.x, size.y));
#endif
    let count = max(in.up.w, 1.0);
    let frame_index = clamp(floor(in.across.w + 0.5), 0.0, count - 1.0);
    out.uv = vec2<f32>((frame_index + in.corner.x) / count, 1.0 - in.corner.y);
    out.color = in.color;
    out.world_position = in.center.xyz;
    out.params = in.params;
    return out;
}

@vertex
fn vs_particle(in: ParticleIn) -> ParticleOut {
    return billboard_vertex(in);
}

// Whether rays found the quarter at `corner` of a particle's row in the sun.
fn quarter_sunlit(params: vec4<f32>, corner: vec2<f32>) -> f32 {
    let quarter = u32(corner.x) + 2u * u32(corner.y);
    return select(1.0, 0.0, ((u32(params.z) >> quarter) & 1u) == 1u);
}

// A billboard the scene lights: as the other, but each fragment stands at its
// own place on it, for its light, rather than at its middle.
@vertex
fn vs_particle_lit(in: ParticleIn) -> ParticleOut {
    var out = billboard_vertex(in);
    // The share of the traced sun that reaches the corner.
    out.params.z = quarter_sunlit(in.params, in.corner);
    let side = in.corner * 2.0 - 1.0;
    if in.center.w > 0.5 {
        out.world_position += side.x * in.across.xyz + side.y * in.up.xyz;
        return out;
    }
    let offset = (side.x * in.across.xy + side.y * in.up.xy) * out.clip.w;
    // The world's way across and up the target, by which the corner went.
    let across = vec3<f32>(frame.view_proj[0].x, frame.view_proj[1].x, frame.view_proj[2].x);
    let up = vec3<f32>(frame.view_proj[0].y, frame.view_proj[1].y, frame.view_proj[2].y);
    out.world_position += offset.x * across / dot(across, across) + offset.y * up / dot(up, up);
    return out;
}

// The billboard's colour at `fade` of its alpha: premultiplied when it adds
// to the frame, so a faded particle adds nothing.
fn particle_color(in: ParticleOut, fade: f32) -> vec4<f32> {
    var color = textureSample(particle_texture, particle_sampler, in.uv) * in.color;
    color.a = color.a * fade;
    if in.params.y > 0.5 {
        color = vec4<f32>(color.rgb * color.a, color.a);
    }
    return color;
}

// `color` of a billboard in the light at the fragment.
fn particle_lit(in: ParticleOut, color: vec4<f32>) -> vec4<f32> {
    if color.a <= 0.001 {
        return color;
    }
    traced_sun = in.params.z;
    return vec4<f32>(color.rgb * irradiance_round(in.world_position) / PI, color.a);
}

// A billboard's or cube's colour, and with MOTION its motion blended by
// the colour's alpha.
struct ParticleColor {
    @location(0) color: vec4<f32>,
#ifdef MOTION
    @location(1) motion: vec4<f32>,
#endif
#ifdef SUBMERGED
    @location(1) surface: vec4<f32>,
#endif
#ifdef FOG_APART
    // For the finish (`rusty::distance_fog` `Apart`).
    @location(2) fog_light: vec4<f32>,
    @location(3) fog_hidden_rg: vec4<f32>,
    @location(4) fog_hidden_ba: vec4<f32>,
#endif
};

// A billboard's colour, finished, behind the volumetric fog in front of it.
fn particle_seen(in: ParticleOut, color: vec4<f32>) -> vec4<f32> {
    let seen = finish(color, in.world_position);
#ifdef SUBMERGED
    return vec4<f32>(seen.rgb * submerged_light(in.world_position - frame.camera.xyz), seen.a);
#else
    if in.params.y > 0.5 {
        return fogged_added(seen, in.clip.xyz);
    }
    return fogged(seen, in.clip.xyz);
#endif
}

#ifdef FOG_APART
// The same of `seen` for the finish.
fn apart_particle(in: ParticleOut, seen: vec4<f32>) -> Apart {
    let hidden = hidden_at(in.clip.xyz);
    if in.params.y > 0.5 {
        return apart_added(seen, hidden);
    }
    return apart_straight(seen, hidden);
}
#endif

fn particle_output(in: ParticleOut, color: vec4<f32>) -> ParticleColor {
    if color.a <= 0.001 {
        discard;
    }
    var out: ParticleColor;
    out.color = particle_seen(in, color);
#ifdef FOG_APART
    let fogged_apart = apart_particle(in, out.color);
    out.fog_light = fogged_apart.light;
    out.fog_hidden_rg = fogged_apart.hidden_rg;
    out.fog_hidden_ba = fogged_apart.hidden_ba;
#endif
#ifdef MOTION
    out.motion = marked_motion_output(in.clip, in.previous, color.a, in.passing);
#endif
#ifdef SUBMERGED
    out.surface = submerged_surface(in.clip.z, color.a);
#endif
    return out;
}

@fragment
fn fs_particle(in: ParticleOut) -> ParticleColor {
    return particle_output(in, particle_color(in, 1.0));
}

@fragment
fn fs_particle_lit(in: ParticleOut) -> ParticleColor {
    return particle_output(in, particle_lit(in, particle_color(in, 1.0)));
}

// A soft billboard against the world's depth at its pixel: hidden where the
// world is in front of it, faded out over `params.x` metres as it nears the
// world behind it.
fn soft_fade(in: ParticleOut) -> f32 {
    return world_fade(in.clip.z, textureLoad(scene_depth, vec2<i32>(in.clip.xy), 0), in.params.x);
}

@fragment
fn fs_particle_soft(in: ParticleOut) -> ParticleColor {
    return particle_output(in, particle_color(in, soft_fade(in) * smoke_leaves(in.clip.xy, in.world_position)));
}

@fragment
fn fs_particle_soft_lit(in: ParticleOut) -> ParticleColor {
    return particle_output(in, particle_lit(in, particle_color(in, soft_fade(in) * smoke_leaves(in.clip.xy, in.world_position))));
}

// Broad billboards, which draw into a picture half the view's size of their
// own (render-wgpu `effects/broad.rs`): each fragment stands for the pixel of
// the view at its middle, and meets the world there. Its motion is gathered
// as its colour is, for `fs_broad_over`.
fn at_view(in: ParticleOut) -> ParticleOut {
    var out = in;
    out.clip = vec4<f32>(broad_place.xy + in.clip.xy * broad_place.zw, in.clip.zw);
    return out;
}

fn broad_output(in: ParticleOut, color: vec4<f32>) -> ParticleColor {
    var out = particle_output(in, color);
#ifdef MOTION
    out.motion = vec4<f32>(motion_at(in.clip, in.previous), in.passing, 1.0) * color.a;
#endif
    return out;
}

fn broad_color(in: ParticleOut, depth: f32) -> vec4<f32> {
    let fade = world_fade(in.clip.z, depth, in.params.x);
    return particle_color(in, fade * smoke_leaves(in.clip.xy, in.world_position));
}

@fragment
fn fs_particle_broad(in: ParticleOut) -> ParticleColor {
    let at = at_view(in);
    return broad_output(at, broad_color(at, textureLoad(scene_depth, vec2<i32>(at.clip.xy), 0)));
}

@fragment
fn fs_particle_broad_lit(in: ParticleOut) -> ParticleColor {
    let at = at_view(in);
    return broad_output(at, particle_lit(at, broad_color(at, textureLoad(scene_depth, vec2<i32>(at.clip.xy), 0))));
}

@fragment
fn fs_particle_broad_multisampled(in: ParticleOut) -> ParticleColor {
    let at = at_view(in);
    return broad_output(at, broad_color(at, textureLoad(scene_depth_multisampled, vec2<i32>(at.clip.xy), 0)));
}

@fragment
fn fs_particle_broad_multisampled_lit(in: ParticleOut) -> ParticleColor {
    let at = at_view(in);
    return broad_output(at, particle_lit(at, broad_color(at, textureLoad(scene_depth_multisampled, vec2<i32>(at.clip.xy), 0))));
}

// The broad billboards' picture, and their motion.
@group(1) @binding(22) var broad_picture: texture_2d<f32>;
@group(1) @binding(23) var broad_motion: texture_2d<f32>;
#ifdef FOG_APART
// What the distance fog hides of it (`rusty::distance_fog` `Apart`): its colour
// is already the light and the cover.
@group(1) @binding(24) var broad_hidden_rg: texture_2d<f32>;
@group(1) @binding(25) var broad_hidden_ba: texture_2d<f32>;
#endif

@vertex
fn vs_broad_over(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(vec2<f32>(vec2<u32>((index << 1u) & 2u, index & 2u)) * 2.0 - 1.0, 0.0, 1.0);
}

// How unlike two depths at one pixel are, as a share of how far off they lie.
fn depth_unlike(one: f32, other: f32) -> f32 {
    return abs(one - other) / max(max(one, other), 1e-7);
}

struct BroadTexels {
    first: vec2<f32>,
    part: vec2<f32>,
    last: vec2<f32>,
};

fn broad_texels(pixel: vec2<f32>) -> BroadTexels {
    let at = (pixel - broad_place.xy) / broad_place.zw - 0.5;
    return BroadTexels(floor(at), fract(at), vec2<f32>(textureDimensions(broad_picture)) - 1.0);
}

fn broad_texel(texels: BroadTexels, index: u32) -> vec2<f32> {
    return clamp(texels.first + vec2<f32>(f32(index & 1u), f32(index >> 1u)), vec2<f32>(0.0), texels.last);
}

// The pixel of the view a texel of the picture met the world at.
fn broad_met(texel: vec2<f32>) -> vec2<i32> {
    return vec2<i32>(broad_place.xy + (texel + 0.5) * broad_place.zw);
}

// The picture at a pixel, of the four texels round it by how near they are
// and how alike the world lies there (`unlike`).
fn broad_over(texels: BroadTexels, unlike: vec4<f32>) -> ParticleColor {
    var color = vec4<f32>(0.0);
#ifdef MOTION
    var motion = vec4<f32>(0.0);
#endif
#ifdef FOG_APART
    var hidden = vec4<f32>(0.0);
#endif
    var weights = 0.0;
    for (var index = 0u; index < 4u; index += 1u) {
        let corner = vec2<f32>(f32(index & 1u), f32(index >> 1u));
        let near = mix(1.0 - texels.part, texels.part, corner);
        let weight = (near.x * near.y + 0.002) * (exp2(-24.0 * unlike[index]) + 1e-4);
        let texel = vec2<i32>(broad_texel(texels, index));
        color += textureLoad(broad_picture, texel, 0) * weight;
#ifdef MOTION
        motion += textureLoad(broad_motion, texel, 0) * weight;
#endif
#ifdef FOG_APART
        hidden += vec4<f32>(textureLoad(broad_hidden_rg, texel, 0).xy, textureLoad(broad_hidden_ba, texel, 0).xy) * weight;
#endif
        weights += weight;
    }
    color /= weights;
    if all(color <= vec4<f32>(1e-4)) {
        discard;
    }
    var out: ParticleColor;
    out.color = color;
#ifdef MOTION
    // Their mean, where they cover what lies behind (`marked_motion_output`).
    let mean = motion.xyz / max(motion.w, 1e-6);
    let covers = step(0.5, motion.w / weights);
    let marks = select(mean.z, 0.0, covers > 0.0 && mean.z < REACTIVE_JITTERED) * step(1e-6, motion.w);
    out.motion = vec4<f32>(mean.xy * covers, marks, covers);
#endif
#ifdef SUBMERGED
    out.surface = vec4<f32>(0.0);
#endif
#ifdef FOG_APART
    let fogged_apart = apart_of(color, hidden / weights);
    out.fog_light = fogged_apart.light;
    out.fog_hidden_rg = fogged_apart.hidden_rg;
    out.fog_hidden_ba = fogged_apart.hidden_ba;
#endif
    return out;
}

@fragment
fn fs_broad_over(@builtin(position) position: vec4<f32>) -> ParticleColor {
    let texels = broad_texels(position.xy);
    let own = textureLoad(scene_depth, vec2<i32>(position.xy), 0);
    var unlike: vec4<f32>;
    for (var index = 0u; index < 4u; index += 1u) {
        unlike[index] = depth_unlike(own, textureLoad(scene_depth, broad_met(broad_texel(texels, index)), 0));
    }
    return broad_over(texels, unlike);
}

@fragment
fn fs_broad_over_multisampled(@builtin(position) position: vec4<f32>) -> ParticleColor {
    let texels = broad_texels(position.xy);
    let own = textureLoad(scene_depth_multisampled, vec2<i32>(position.xy), 0);
    var unlike: vec4<f32>;
    for (var index = 0u; index < 4u; index += 1u) {
        unlike[index] = depth_unlike(own, textureLoad(scene_depth_multisampled, broad_met(broad_texel(texels, index)), 0));
    }
    return broad_over(texels, unlike);
}

struct SoftMultisampledOut {
    @location(0) color: vec4<f32>,
#ifdef FOG_APART
    // For the finish (`rusty::distance_fog` `Apart`).
    @location(2) fog_light: vec4<f32>,
    @location(3) fog_hidden_rg: vec4<f32>,
    @location(4) fog_hidden_ba: vec4<f32>,
#endif
    // Only the samples the world leaves uncovered take the billboard, as the
    // fixed-function depth test of the world pass would decide per sample.
    @builtin(sample_mask) mask: u32,
};

struct SoftParticleMultisampledOut {
    @location(0) color: vec4<f32>,
#ifdef MOTION
    @location(1) motion: vec4<f32>,
#endif
#ifdef FOG_APART
    // For the finish (`rusty::distance_fog` `Apart`).
    @location(2) fog_light: vec4<f32>,
    @location(3) fog_hidden_rg: vec4<f32>,
    @location(4) fog_hidden_ba: vec4<f32>,
#endif
    @builtin(sample_mask) mask: u32,
};

// The samples of the pixel the world leaves a soft billboard uncovered at,
// and its mean fade over them.
struct SampleFade {
    mask: u32,
    fade: f32,
};

// The multisampled soft billboard: each of the world's samples at the pixel
// is tested and faded on its own, the fragment covers the samples the world
// is behind, and its colour fades by their mean gap.
fn sample_fade(in: ParticleOut) -> SampleFade {
    let samples = i32(textureNumSamples(scene_depth_multisampled));
    var mask = 0u;
    var fade = 0.0;
    var covered = 0.0;
    for (var sample = 0; sample < samples; sample++) {
        let scene = textureLoad(scene_depth_multisampled, vec2<i32>(in.clip.xy), sample);
        let gap = world_fade(in.clip.z, scene, in.params.x);
        if gap > 0.0 {
            mask |= 1u << u32(sample);
            fade += gap;
            covered += 1.0;
        }
    }
    return SampleFade(mask, fade / max(covered, 1.0));
}

fn soft_multisampled_output(in: ParticleOut, mask: u32, color: vec4<f32>) -> SoftParticleMultisampledOut {
    if mask == 0u || color.a <= 0.001 {
        discard;
    }
    var out: SoftParticleMultisampledOut;
    out.color = particle_seen(in, color);
#ifdef FOG_APART
    let fogged_apart = apart_particle(in, out.color);
    out.fog_light = fogged_apart.light;
    out.fog_hidden_rg = fogged_apart.hidden_rg;
    out.fog_hidden_ba = fogged_apart.hidden_ba;
#endif
#ifdef MOTION
    out.motion = marked_motion_output(in.clip, in.previous, color.a, in.passing);
#endif
    out.mask = mask;
    return out;
}

@fragment
fn fs_particle_soft_multisampled(in: ParticleOut) -> SoftParticleMultisampledOut {
    let seen = sample_fade(in);
    return soft_multisampled_output(in, seen.mask, particle_color(in, seen.fade * smoke_leaves(in.clip.xy, in.world_position)));
}

@fragment
fn fs_particle_soft_multisampled_lit(in: ParticleOut) -> SoftParticleMultisampledOut {
    let seen = sample_fade(in);
    return soft_multisampled_output(in, seen.mask, particle_lit(in, particle_color(in, seen.fade * smoke_leaves(in.clip.xy, in.world_position))));
}

// A soft sprite against the world's depth at its pixel, as a soft billboard:
// hidden where the world is in front, faded over `soft.x` metres toward it.
@fragment
fn fs_sprite_soft(in: SpriteOut, @builtin(front_facing) front: bool) -> SpriteColor {
    let fade = world_fade(in.clip.z, textureLoad(scene_depth, vec2<i32>(in.clip.xy), 0), in.soft.x);
    let color = faded_sprite(in, front, fade * smoke_leaves(in.clip.xy, in.world_position));
    if fade <= 0.0 || color.a <= 0.001 {
        discard;
    }
    return blended_sprite(in, color);
}

@fragment
fn fs_sprite_soft_multisampled(in: SpriteOut, @builtin(front_facing) front: bool) -> SoftMultisampledOut {
    let samples = i32(textureNumSamples(scene_depth_multisampled));
    var mask = 0u;
    var fade = 0.0;
    var covered = 0.0;
    for (var sample = 0; sample < samples; sample++) {
        let scene = textureLoad(scene_depth_multisampled, vec2<i32>(in.clip.xy), sample);
        let sample_fade = world_fade(in.clip.z, scene, in.soft.x);
        if sample_fade > 0.0 {
            mask |= 1u << u32(sample);
            fade += sample_fade;
            covered += 1.0;
        }
    }
    // Sampled before the branch: the sprite's derivatives need uniform control flow.
    let color = faded_sprite(
        in, front, fade / max(covered, 1.0) * smoke_leaves(in.clip.xy, in.world_position));
    if covered <= 0.0 || color.a <= 0.001 {
        discard;
    }
    var out: SoftMultisampledOut;
    out.color = fogged_sprite(in, color);
#ifdef FOG_APART
    let fogged_apart = apart_sprite(in, out.color);
    out.fog_light = fogged_apart.light;
    out.fog_hidden_rg = fogged_apart.hidden_rg;
    out.fog_hidden_ba = fogged_apart.hidden_ba;
#endif
    out.mask = mask;
    return out;
}

// Particle cube: the builtin unit cube per instance, flat colour.
struct CubeParticleIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    // xyz: world position.
    @location(3) center: vec4<f32>,
    @location(4) color: vec4<f32>,
    // xyz: from its middle to its side and to its top.
    @location(6) across: vec4<f32>,
    @location(7) up: vec4<f32>,
    // `ParticleIn.params`.
    @location(8) params: vec4<f32>,
#ifdef MOTION
    // xyz: where the particle was drawn in the previous frame.
    @location(5) previous: vec4<f32>,
#endif
};

struct CubeParticleOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) world_position: vec3<f32>,
#ifdef MOTION
    @location(2) previous: vec4<f32>,
    @location(3) @interpolate(flat) passing: f32,
#endif
};

// `way`, of the unit cube, as the particle is turned, in half edges.
fn cube_way(in: CubeParticleIn, way: vec3<f32>) -> vec3<f32> {
    let toward = cross(in.across.xyz, in.up.xyz) / max(length(in.up.xyz), 1e-9);
    return way.x * in.across.xyz + way.y * in.up.xyz + way.z * toward;
}

fn cube_vertex(in: CubeParticleIn) -> CubeParticleOut {
    var out: CubeParticleOut;
    let offset = cube_way(in, in.position * 2.0);
    out.world_position = in.center.xyz + offset;
    out.clip = frame.view_proj * vec4<f32>(out.world_position, 1.0);
    out.color = in.color;
#ifdef MOTION
    out.previous = previous_pixel(in.previous.xyz + offset);
    out.passing = passing_mark(in.center.xyz, in.previous.xyz, 2.0 * length(in.up.xyz));
#endif
    return out;
}

@vertex
fn vs_particle_cube(in: CubeParticleIn) -> CubeParticleOut {
    return cube_vertex(in);
}

// A cube the scene lights, with its face's normal.
struct LitCubeOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) world_position: vec3<f32>,
#ifdef MOTION
    @location(2) previous: vec4<f32>,
    @location(4) @interpolate(flat) passing: f32,
#endif
    // w: the share of the traced sun that reaches it.
    @location(3) @interpolate(flat) normal: vec4<f32>,
};

@vertex
fn vs_particle_cube_lit(in: CubeParticleIn) -> LitCubeOut {
    let cube = cube_vertex(in);
    var out: LitCubeOut;
    out.clip = cube.clip;
    out.color = cube.color;
    out.world_position = cube.world_position;
#ifdef MOTION
    out.previous = cube.previous;
    out.passing = cube.passing;
#endif
    out.normal = vec4<f32>(normalize(cube_way(in, in.normal)), quarter_sunlit(in.params, vec2<f32>(0.0)));
    return out;
}

fn cube_output(cube: CubeParticleOut, color: vec3<f32>) -> ParticleColor {
    var out: ParticleColor;
    out.color = finish(vec4<f32>(color, cube.color.a), cube.world_position);
#ifdef MOTION
    out.motion = marked_motion_output(cube.clip, cube.previous, cube.color.a, cube.passing);
#endif
#ifdef SUBMERGED
    out.color = vec4<f32>(out.color.rgb * submerged_light(cube.world_position - frame.camera.xyz), out.color.a);
    out.surface = submerged_surface(cube.clip.z, cube.color.a);
#else
    out.color = fogged(out.color, cube.clip.xyz);
#endif
#ifdef FOG_APART
    let fogged_apart = apart_straight(out.color, hidden_at(cube.clip.xyz));
    out.fog_light = fogged_apart.light;
    out.fog_hidden_rg = fogged_apart.hidden_rg;
    out.fog_hidden_ba = fogged_apart.hidden_ba;
#endif
    return out;
}

@fragment
fn fs_particle_cube(in: CubeParticleOut) -> ParticleColor {
    if in.color.a <= 0.001 {
        discard;
    }
    return cube_output(in, in.color.rgb);
}

// As a rough surface of its colour.
@fragment
fn fs_particle_cube_lit(in: LitCubeOut) -> ParticleColor {
    if in.color.a <= 0.001 {
        discard;
    }
    var cube: CubeParticleOut;
    cube.clip = in.clip;
    cube.color = in.color;
    cube.world_position = in.world_position;
#ifdef MOTION
    cube.previous = in.previous;
    cube.passing = in.passing;
#endif
    traced_sun = in.normal.w;
    return cube_output(cube, standard_radiance(in.color.rgb, in.normal.xyz, in.world_position, 1.0, 0.0, 1.0));
}
