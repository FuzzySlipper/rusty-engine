// The sun's traced shadow for a world view, one ray per pixel (render-wgpu
// `ray_shadows.rs`): from the view's opaque depth, drawn by the occlusion
// pre-pass's pipelines, each pixel's surface is found again and traced
// toward the sun (`rusty::ray`). The world pass reads the result where its
// fragment is that surface, so a pixel the world pass shades several times
// traces once. Each pixel keeps its surface's distance from the camera,
// negative where the sun is hidden, or the largest float where nothing is.
//
// `cs_occlusion` is the ambient occlusion pass of the `RayTraced` path: from
// the occlusion pre-pass's half-resolution depth, a few short rays over the
// hemisphere of each texel's surface, each taking as much light away as it
// falls short of the radius. The blur and the world pass read the result as
// they read the other paths'.

#import rusty::depth::depth_empty
#import rusty::depth_surface::{depth_pixel_width, depth_surface}
#import rusty::ray::{ray_distance, ray_drawn_at, ray_lift, ray_noise, ray_sun_visibility}

struct MaskParams {
    // Places from the camera, by the pre-pass's clip space.
    inverse_view_proj: mat4x4<f32>,
    // xyz: the camera; w unused.
    camera: vec4<f32>,
    // xyz: toward the sun; w: the occlusion radius, metres.
    toward: vec4<f32>,
    // The viewport's origin and size, pixels.
    viewport: vec4<u32>,
};

@group(0) @binding(0) var depth: texture_depth_2d;
@group(0) @binding(1) var mask: texture_storage_2d<rgba16float, write>;
@group(0) @binding(2) var<uniform> params: MaskParams;
@group(0) @binding(3) var occlusion_out: texture_storage_2d<rgba8unorm, write>;

// Fits finite f16 (max 65504) with headroom past any clamped surface distance.
const NOTHING: f32 = 65000.0;
// Rays per texel of `cs_occlusion`, and how far along its normal they start,
// as a share of the radius.
const OCCLUSION_RAYS: u32 = 2u;
const OCCLUSION_START: f32 = 0.2;
const OCCLUSION_RAY_STEP: vec2<u32> = vec2<u32>(23u, 37u);

@compute @workgroup_size(8, 8)
fn cs_mask(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= params.viewport.zw) {
        return;
    }
    let pixel = id.xy + params.viewport.xy;
    let d = textureLoad(depth, pixel, 0);
    if depth_empty(d) {
        textureStore(mask, pixel, vec4<f32>(1.0, 1.0, 1.0, NOTHING));
        return;
    }
    let at = depth_surface(depth, params.inverse_view_proj, params.viewport, pixel, d);
    let place = at.place;
    let normal = at.normal;
    let lift = ray_lift(length(place));
    let along = lift + depth_pixel_width(params.inverse_view_proj, params.viewport, pixel, d);
    let visible = ray_sun_visibility(pixel, ray_drawn_at(params.camera.xyz + place), normal, params.toward.xyz, lift, along);
    let away = min(length(place), 60000.0);
    textureStore(mask, pixel, vec4<f32>(visible, away));
}

@compute @workgroup_size(8, 8)
fn cs_occlusion(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= params.viewport.zw) {
        return;
    }
    let pixel = id.xy + params.viewport.xy;
    let d = textureLoad(depth, pixel, 0);
    if depth_empty(d) {
        textureStore(occlusion_out, pixel, vec4<f32>(1.0));
        return;
    }
    let at = depth_surface(depth, params.inverse_view_proj, params.viewport, pixel, d);
    let place = at.place;
    let normal = at.normal;
    let lift = ray_lift(length(place));
    let side = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 0.0, 1.0), abs(normal.x) > 0.9);
    let across = normalize(cross(normal, side));
    let up = cross(normal, across);
    let radius = params.toward.w;
    // Past the surface's own triangles: a thin card's normal, read from
    // half-resolution depth, is rough, and a ray that hits at once counts as
    // full occlusion.
    let offset = max(lift, OCCLUSION_START * radius);
    let origin = ray_drawn_at(params.camera.xyz + place) + normal * offset;
    var open = 0.0;
    for (var ray = 0u; ray < OCCLUSION_RAYS; ray++) {
        // A cosine-weighted direction: the ambient light a surface sees.
        // Each ray reads the noise elsewhere in its tile.
        let noise = ray_noise(pixel + ray * OCCLUSION_RAY_STEP);
        let height = noise.x;
        let angle = 6.2831853 * noise.y;
        let lean = sqrt(height);
        let direction = across * (lean * cos(angle)) + up * (lean * sin(angle)) + normal * sqrt(1.0 - height);
        open += ray_distance(origin, direction, radius) / radius;
    }
    textureStore(occlusion_out, pixel, vec4<f32>(open / f32(OCCLUSION_RAYS)));
}
