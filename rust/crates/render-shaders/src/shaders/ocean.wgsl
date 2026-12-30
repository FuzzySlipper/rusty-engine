#define_import_path rusty::ocean

// The sea as a view samples it (render-wgpu `ocean.rs`): the wave bands' maps
// (`ocean_waves.wgsl`), summed at a place on the water. What the sea is, its
// coordinates and how a shore calms it are `svc-ocean`'s.
//
// Places are horizontal offsets from the camera, in metres, of water at rest
// (`flat`): each band's row holds where the camera stands in its patch, worked
// out in double precision, so the waves stay put however far out the ship is.

#import rusty::view::frame

const OCEAN_BANDS: u32 = 4u;
const OCEAN_DRY_VOLUMES: u32 = 8u;
// Waves stay within this many standard deviations of the mean surface
// (render-wgpu `ocean.rs` `HIGHEST`).
const OCEAN_HIGHEST: f32 = 5.0;

struct OceanBand {
    // xy: the uv of the water under the camera in the band's maps; z: patches
    // per metre; w: texels per metre.
    place: vec4<f32>,
    // xy: what takes that uv to the foam's, which drifts; z: the wavenumber
    // the shore calms the band by; w: what is left of it in full shelter.
    foam: vec4<f32>,
};

// A space the sea stays out of (render-model `OceanDryVolumeDescriptor`).
struct OceanDryVolume {
    // Rows taking an offset from the camera to the volume's own box: -1 to 1
    // along each axis.
    x: vec4<f32>,
    y: vec4<f32>,
    z: vec4<f32>,
    // The share of its width left at -z and +z, and at its floor.
    shape: vec4<f32>,
};

struct Ocean {
    // The mean surface's height from the camera, now and (same water, in this
    // frame's place of the anchor) at the last output frame; the open sea's
    // depth; the foam's breaking point.
    level: vec4<f32>,
    // xyz: what takes this frame's scene to the last one's where the sea's
    // anchor moved between them (a world-origin rebase); w: dry volumes.
    moved: vec4<f32>,
    // xy: the camera's place in the coast's samples; z: samples per metre (0:
    // no coast); w: the bed's height from the camera at bed 0.
    coast: vec4<f32>,
    // xy: the coast's samples each way; z: slope variance of what is too
    // fine to draw at all, both axes; w: the finest grid's spacing.
    detail: vec4<f32>,
    // rgb: the light deep water sends back; w: the foam's colour's red.
    water: vec4<f32>,
    // rgb: absorption per metre; w: the foam's green.
    absorption: vec4<f32>,
    // rgb: the light through a crest; w: the foam's blue.
    crest: vec4<f32>,
    // xy: the camera from the grid's origin; z: the wash's run in turns;
    // w: the waves' standard height deviation.
    eye: vec4<f32>,
    // The ripples shorter than any band's waves, which are the shortest
    // band's pattern again, smaller and turned: x their slopes' size.
    ripples: vec4<f32>,
    // Where each of their layers has drifted, in its own repeats and turn.
    ripple_drift: vec4<f32>,
    // xy: the camera's place in the outer coast's samples; z: samples per
    // metre (0: no outer coast); w: the bed's height from the camera at bed 0.
    outer_coast: vec4<f32>,
    // xy: the outer coast's samples each way; z: 1 when the fine coast clamps
    // its edges instead of fading out; w: 1 when the outer coast clamps its
    // edges.
    outer_detail: vec4<f32>,
    bands: array<OceanBand, OCEAN_BANDS>,
    dry: array<OceanDryVolume, OCEAN_DRY_VOLUMES>,
};

@group(1) @binding(0) var<uniform> ocean: Ocean;
@group(1) @binding(1) var ocean_displacement: texture_2d_array<f32>;
@group(1) @binding(2) var ocean_previous: texture_2d_array<f32>;
@group(1) @binding(3) var ocean_gradient: texture_2d_array<f32>;
@group(1) @binding(4) var ocean_moments: texture_2d_array<f32>;
@group(1) @binding(5) var ocean_foam: texture_2d_array<f32>;
// Trilinear and repeating, and the same with anisotropy.
@group(1) @binding(6) var ocean_sampler: sampler;
@group(1) @binding(7) var ocean_sharp_sampler: sampler;
// The coast's samples: bed height, shelter, the sea's share of the water, and
// the mean level at which the sea gets there.
@group(1) @binding(8) var ocean_coast: texture_2d<f32>;
// Foam's lace (`ocean_pattern.wgsl`): its rank from 0 to 1, evenly spread.
@group(1) @binding(9) var ocean_pattern: texture_2d<f32>;
// The coarse outer coast's samples, read where the fine coast gives way.
@group(1) @binding(10) var ocean_outer_coast: texture_2d<f32>;

// What the shore does to the sea at a place.
struct OceanShore {
    // What is left of each band's waves.
    calm: vec4<f32>,
    // Still water over the bed there, metres: 0 on dry ground.
    depth: f32,
    // The share of the place that is the sea's, not another water's.
    sea: f32,
    // How much of the swell gets here, whatever the depth then makes of it.
    open: f32,
};

// The coast's samples at a place, and how much of it they cover: 0 for none.
struct CoastSamples {
    here: vec4<f32>,
    mapped: f32,
};

// `samples` (as `ocean_coast`) at `flat`: `placed` is `Ocean.coast`, `counts`
// how many there are each way, and `clamp_edge` whether coordinates past the
// grid clamp to the border instead of fading over one spacing.
fn coast_samples(
    samples: texture_2d<f32>,
    placed: vec4<f32>,
    counts: vec2<f32>,
    clamp_edge: bool,
    flat: vec2<f32>,
) -> CoastSamples {
    if placed.z <= 0.0 {
        return CoastSamples(vec4<f32>(0.0), 0.0);
    }
    let at = placed.xy + flat * placed.z;
    let last = counts - 1.0;
    let inside = clamp(at, vec2<f32>(0.0), last);
    var mapped = 1.0;
    if !clamp_edge {
        let out = abs(at - inside);
        mapped = max(1.0 - out.x, 0.0) * max(1.0 - out.y, 0.0);
        if mapped <= 0.0 {
            return CoastSamples(vec4<f32>(0.0), 0.0);
        }
    }
    let low = min(floor(inside), max(last - 1.0, vec2<f32>(0.0)));
    let t = inside - low;
    let a = vec2<i32>(low);
    let b = min(a + 1, vec2<i32>(last));
    let here = mix(
        mix(textureLoad(samples, a, 0), textureLoad(samples, vec2<i32>(b.x, a.y), 0), t.x),
        mix(textureLoad(samples, vec2<i32>(a.x, b.y), 0), textureLoad(samples, b, 0), t.x),
        t.y,
    );
    return CoastSamples(here, mapped);
}

// Whether the sea reaches a coast sample whose mean surface stands `level`
// over the samples' height 0 (`Shore::sea`, `svc-ocean`).
fn coast_reached(here: vec4<f32>, level: f32) -> bool {
    return level >= here.w || here.w - here.x < 0.001;
}

// The share of the place that is the sea's, whose mean surface stands `level`
// over the samples' height 0.
fn coast_sea(found: CoastSamples, level: f32) -> f32 {
    let reached = coast_reached(found.here, level);
    return mix(1.0, select(0.0, found.here.z, reached), found.mapped);
}

// The share of the place that is the sea's, from a fine coast layered over an
// optional outer coast (and open sea past both). `from_eye` is `Ocean.level.x`.
fn coast_sea_layered(
    fine_samples: texture_2d<f32>,
    fine_placed: vec4<f32>,
    fine_counts: vec2<f32>,
    fine_clamp: bool,
    outer_samples: texture_2d<f32>,
    outer_placed: vec4<f32>,
    outer_counts: vec2<f32>,
    outer_clamp: bool,
    from_eye: f32,
    flat: vec2<f32>,
) -> f32 {
    let fine = coast_samples(fine_samples, fine_placed, fine_counts, fine_clamp, flat);
    if fine.mapped >= 1.0 {
        let level = from_eye - fine_placed.w;
        return select(0.0, fine.here.z, coast_reached(fine.here, level));
    }
    var bg = 1.0;
    let outer = coast_samples(outer_samples, outer_placed, outer_counts, outer_clamp, flat);
    if outer.mapped > 0.0 {
        bg = coast_sea(outer, from_eye - outer_placed.w);
    }
    if fine.mapped <= 0.0 {
        return bg;
    }
    let level = from_eye - fine_placed.w;
    return mix(bg, select(0.0, fine.here.z, coast_reached(fine.here, level)), fine.mapped);
}

// `svc_ocean::coast::resolve` at `flat`.
fn ocean_shore(flat: vec2<f32>) -> OceanShore {
    var shore: OceanShore;
    shore.calm = vec4<f32>(1.0);
    let open = ocean.level.z;
    shore.depth = open;
    shore.sea = 1.0;
    shore.open = 1.0;

    let fine = coast_samples(
        ocean_coast,
        ocean.coast,
        ocean.detail.xy,
        ocean.outer_detail.z > 0.5,
        flat,
    );
    var depth = open;
    var shelter = 0.0;
    var sea = 1.0;
    var touched = false;

    if fine.mapped < 1.0 {
        let outer = coast_samples(
            ocean_outer_coast,
            ocean.outer_coast,
            ocean.outer_detail.xy,
            ocean.outer_detail.w > 0.5,
            flat,
        );
        if outer.mapped > 0.0 {
            touched = true;
            let level = ocean.level.x - ocean.outer_coast.w;
            let reached = coast_reached(outer.here, level);
            let outer_depth = select(0.0, max(level - outer.here.x, 0.0), reached);
            let outer_sea = select(0.0, outer.here.z, reached);
            depth = mix(open, outer_depth, outer.mapped);
            shelter = clamp(outer.here.y, 0.0, 1.0) * outer.mapped;
            sea = mix(1.0, outer_sea, outer.mapped);
        }
    }
    if fine.mapped > 0.0 {
        touched = true;
        let level = ocean.level.x - ocean.coast.w;
        let reached = coast_reached(fine.here, level);
        let fine_depth = select(0.0, max(level - fine.here.x, 0.0), reached);
        let fine_sea = select(0.0, fine.here.z, reached);
        depth = mix(depth, fine_depth, fine.mapped);
        shelter = mix(shelter, clamp(fine.here.y, 0.0, 1.0), fine.mapped);
        sea = mix(sea, fine_sea, fine.mapped);
    }
    if !touched {
        return shore;
    }
    shore.depth = depth;
    shore.sea = sea;
    shore.open = (1.0 - shelter * (1.0 - ocean.bands[1].foam.w)) * sea;
    for (var band = 0u; band < OCEAN_BANDS; band++) {
        let k = ocean.bands[band].foam.z;
        let shoal = min(tanh(min(k * depth, 20.0)) / tanh(min(k * open, 20.0)), 1.0);
        shore.calm[band] = shoal * (1.0 - shelter * (1.0 - ocean.bands[band].foam.w)) * sea;
    }
    return shore;
}

// The uv of `flat` in `band`'s maps.
fn ocean_uv(band: u32, flat: vec2<f32>) -> vec2<f32> {
    let place = ocean.bands[band].place;
    return place.xy + flat * place.z;
}

// The map level whose texels are `cell` metres apart.
fn ocean_level(band: u32, cell: f32) -> f32 {
    return max(log2(cell * ocean.bands[band].place.w), 0.0);
}

// Where the water that rests at `flat` is now, from its place at rest, as a
// mesh `cell` metres apart can show it.
fn ocean_displaced(flat: vec2<f32>, calm: vec4<f32>, cell: f32) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    for (var band = 0u; band < OCEAN_BANDS; band++) {
        sum += calm[band] * textureSampleLevel(ocean_displacement, ocean_sampler, ocean_uv(band, flat), band,
            ocean_level(band, cell)).xyz;
    }
    return sum;
}

// The same at the last output frame.
fn ocean_displaced_before(flat: vec2<f32>, calm: vec4<f32>, cell: f32) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    for (var band = 0u; band < OCEAN_BANDS; band++) {
        sum += calm[band] * textureSampleLevel(ocean_previous, ocean_sampler, ocean_uv(band, flat), band,
            ocean_level(band, cell)).xyz;
    }
    return sum;
}

// The water surface over `offset`, a place from the camera: xy the water at
// rest that is there now, z its height from the camera.
fn ocean_over(offset: vec2<f32>) -> vec3<f32> {
    let calm = ocean_shore(offset).calm;
    var flat = offset;
    var moved = vec3<f32>(0.0);
    for (var step = 0u; step < 4u; step++) {
        moved = ocean_displaced(flat, calm, 0.0);
        flat = offset - moved.xz;
    }
    return vec3<f32>(flat, ocean.level.x + moved.y);
}

// `offset` from the camera in a dry volume's own box.
fn ocean_dry_place(volume: OceanDryVolume, offset: vec3<f32>) -> vec3<f32> {
    let at = vec4<f32>(offset, 1.0);
    return vec3<f32>(dot(volume.x, at), dot(volume.y, at), dot(volume.z, at));
}

// The share of its width it has at height `y` and length `z`.
fn ocean_dry_width(shape: vec4<f32>, y: f32, z: f32) -> f32 {
    let end = select(shape.x, shape.y, z > 0.0);
    return (1.0 - (1.0 - end) * z * z) * mix(shape.z, 1.0, 0.5 * y + 0.5);
}

// Whether it holds `offset` from the camera, or has it within `margin`
// metres of its sides.
fn ocean_dry_holds(volume: OceanDryVolume, offset: vec3<f32>, margin: f32) -> bool {
    let at = ocean_dry_place(volume, offset);
    let past = margin * vec3<f32>(length(volume.x.xyz), length(volume.y.xyz), length(volume.z.xyz));
    return all(abs(at) <= 1.0 + past) && abs(at.x) <= ocean_dry_width(volume.shape, at.y, at.z) + past.x;
}

// Whether `offset` from the camera is in a space the sea stays out of, or
// within `margin` metres of its sides. A hull's planks may lie on them.
fn ocean_dry(offset: vec3<f32>, margin: f32) -> bool {
    for (var index = 0u; index < u32(ocean.moved.w); index++) {
        if ocean_dry_holds(ocean.dry[index], offset, margin) {
            return true;
        }
    }
    return false;
}

// How far along `ray` from the camera the dry volume the camera is in ends;
// 0 where it is in none.
fn ocean_dry_exit(ray: vec3<f32>) -> f32 {
    var far = 0.0;
    for (var index = 0u; index < u32(ocean.moved.w); index++) {
        let volume = ocean.dry[index];
        let eye_at = ocean_dry_place(volume, vec3<f32>(0.0));
        if any(abs(eye_at) > vec3<f32>(1.0)) || abs(eye_at.x) > ocean_dry_width(volume.shape, eye_at.y, eye_at.z) {
            continue;
        }
        let along = ocean_dry_place(volume, ray) - eye_at;
        let faces = (sign(along) - eye_at) / select(along, vec3<f32>(1e-9), abs(along) < vec3<f32>(1e-9));
        var leave = min(faces.x, min(faces.y, faces.z));
        // The narrowing sides: the ray has left once it is outside, found
        // by halving.
        var low = 0.0;
        for (var step = 0u; step < 12u; step++) {
            let middle = 0.5 * (low + leave);
            let at = eye_at + along * middle;
            if abs(at.x) <= ocean_dry_width(volume.shape, at.y, at.z) {
                low = middle;
            } else {
                leave = middle;
            }
        }
        far = max(far, leave);
    }
    return far;
}

// How the light through the waves gathers and thins on what lies `depth`
// metres under the water at rest at `flat`: 1 on average. The surface bends
// each ray by a quarter of its slope there, so rays from one patch of it
// spread over the patch they land on; the squeeze, times the wavenumber, is
// how the slopes change over the surface.
fn ocean_caustics(flat: vec2<f32>, calm: vec4<f32>, depth: f32) -> f32 {
    return ocean_caustics_over(flat, calm, depth, 0.0);
}

// The same, averaged over about `width` metres of the water.
fn ocean_caustics_over(flat: vec2<f32>, calm: vec4<f32>, depth: f32, width: f32) -> f32 {
    if depth <= 0.0 {
        return 1.0;
    }
    // Along x, along z, and across.
    var spread = vec3<f32>(0.0);
    for (var band = OCEAN_BANDS - 2u; band < OCEAN_BANDS; band++) {
        // The sun's disc and the ripples blur the pattern with depth.
        let blur = ocean_level(band, max(0.04 + 0.035 * depth, width));
        let uv = ocean_uv(band, flat);
        let squeeze = vec3<f32>(
            textureSampleLevel(ocean_gradient, ocean_sampler, uv, band, blur).zw,
            textureSampleLevel(ocean_moments, ocean_sampler, uv, band, blur).z,
        );
        spread += calm[band] * squeeze * min(0.25 * depth * ocean.bands[band].foam.z, 6.0);
    }
    let landed = abs((1.0 + spread.x) * (1.0 + spread.y) - spread.z * spread.z);
    return mix(1.0, 0.86 * min(1.0 / max(landed, 0.18), 4.0), 1.0 - exp(-2.0 * depth));
}

// The light deep water shows an eye in it looking along `direction`, under
// daylight of `light`: more toward the surface, where it comes from.
fn ocean_depths(light: vec3<f32>, direction: vec3<f32>) -> vec3<f32> {
    return (ocean.water.rgb + 0.35 * ocean.crest.rgb) * light / (1.0 - min(direction.y, 0.95));
}

// The mean normal of water whose bands' maps say `slope`, `squeeze` and
// `shear` (`svc_ocean::Motion::normal`); a fold keeps its facets the right
// way up.
fn ocean_normal(slope: vec2<f32>, squeeze: vec2<f32>, shear: f32) -> vec3<f32> {
    let stretch = max(1.0 + squeeze, vec2<f32>(0.25));
    return normalize(vec3<f32>(
        slope.y * shear - slope.x * stretch.y,
        max(stretch.x * stretch.y - shear * shear, 0.06),
        slope.x * shear - slope.y * stretch.x,
    ));
}

// How much of the surface foams where it was crushed by `crushed` on
// average, with a variance of `hidden` about it: the share past breaking,
// whose edge is `softness` wide.
fn ocean_foam_cover(crushed: f32, hidden: f32, softness: f32) -> f32 {
    let past = (crushed - ocean.level.w) / sqrt(hidden + softness * softness);
    // The normal distribution's integral.
    return clamp(0.5 + 0.5 * sign(past) * sqrt(max(1.0 - exp(-0.6366198 * past * past), 0.0)), 0.0, 1.0);
}

// The wash along the shore: the swell breaks over the last of the depth and
// runs in as bores, each a white front with its foam thinning to lace behind
// it, and a thin line where the water meets anything. `open` is how much of
// the sea's height gets there.
fn ocean_wash(flat: vec2<f32>, depth: f32, open: f32, below: f32) -> f32 {
    let line = 0.55 * (1.0 - smoothstep(0.02, 0.35, below));
    // Waves break in water about as deep as they are high.
    let breaks = 1.2 * 4.0 * ocean.eye.w * open;
    if ocean.coast.z <= 0.0 || depth > breaks || breaks < 0.05 {
        return line;
    }
    let out = depth / breaks;
    // A front is never straight: whole waves along the second band's patch,
    // 80 to 220 m long, bend it and break it up.
    let along = 6.2831853 * ocean_uv(1u, flat);
    let bend = 0.10 * sin(dot(along, vec2<f32>(3.0, -2.0))) + 0.07 * sin(dot(along, vec2<f32>(5.0, 7.0)) + 1.3);
    let strength = 0.75 + 0.25 * sin(dot(along, vec2<f32>(-9.0, 4.0)) + 0.6);
    // A bore's time to the shore goes with the root of its depth, so they
    // crowd together as they slow. 0 at a front, 1 just ahead of the next.
    let behind = fract(1.6 * sqrt(out) + ocean.eye.z + bend);
    let ahead = smoothstep(0.94, 1.0, behind);
    let front = max(pow(1.0 - behind, 4.0), ahead * ahead);
    return max(line, (1.0 - smoothstep(0.55, 1.0, out)) * (0.07 + 0.88 * front * strength));
}
