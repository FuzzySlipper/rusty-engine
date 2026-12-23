//! What a tree and its stand-ins cast on level ground, at the shadow texels
//! of near and far cascades, against the mesh's own shadow drawn finely.

use render_host_contracts::{RendererCameraProjection, RendererCompositionCamera};
use render_model::*;
use render_wgpu::OffscreenTarget;

use crate::measure::{difference, Drawn};
use crate::support::{coloured_mesh, floor, instance, named_camera, transform, Harness};
use crate::trees::Tree;
use crate::{Arguments, Sheet, Stand, PATCH};

/// The material an opaque stand-in casts with.
pub const OPAQUE: &str = "material/opaque-caster";
const LIGHT: u64 = 40;
const GROUND: u64 = 41;
/// How high the sun stands: low enough that the crown's shadow falls clear.
const ELEVATION: f32 = 32.0;
/// Pixels a side of a picture of a shadow, and pictures across the view: a
/// wide view spreads the cascades' texels as a far one's are.
const PIXELS: usize = 160;
const WIDE: usize = 4;
const FINE: u32 = 2048;
const RESOLUTIONS: [u32; 3] = [2048, 512, 256];

fn sun(resolution: u32) -> RenderDiff {
    let (sin, cos) = ELEVATION.to_radians().sin_cos();
    RenderDiff::CreateLight {
        handle: RenderHandle::new(LIGHT),
        parent: None,
        light: LightDescriptor::Directional {
            color: [1.0; 3],
            intensity: 2.0,
            enabled: true,
            direction: [0.0, -sin, -cos],
            range: None,
            shadow_intent: LightShadowIntent::Requested,
            shadow: LightShadowSettings {
                resolution,
                ..Default::default()
            },
        },
    }
}

/// The tree, casting as `stand` (none: as its mesh), or not at all.
fn planted(tree: &Tree, stand: Option<Stand>, casts: bool) -> RenderDiff {
    let RenderDiff::CreateScatterPatch {
        handle,
        parent,
        mut patch,
    } = crate::planted(tree, None)
    else {
        unreachable!("a planted tree is a patch")
    };
    if casts {
        patch.shadow_casting = ShadowCasting::Cast;
        patch.casters = (stand.iter())
            .map(|stand| ScatterCaster {
                asset: stand.mesh(tree),
                material_overrides: Vec::new(),
                texels: 0.0,
                impostor: stand.impostor(),
            })
            .collect();
    }
    RenderDiff::CreateScatterPatch {
        handle,
        parent,
        patch,
    }
}

pub fn compare(harness: &mut Harness, tree: &Tree, stands: Vec<RenderDiff>, arguments: &Arguments) {
    harness.apply(vec![RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            double_sided: true,
            ..RenderMaterialDescriptor::plain(OPAQUE.to_owned())
        },
    }]);
    harness.apply(stands);
    harness.apply(coloured_mesh("ground", floor(400.0), [0.8, 0.8, 0.8, 1.0]));
    harness.apply(vec![instance(
        GROUND,
        None,
        "mesh/ground",
        transform([0.0; 3], 0.0, [1.0; 3]),
    )]);
    let cotangent = 1.0 / ELEVATION.to_radians().tan();
    let radius = (tree.max[0] - tree.min[0]).max(tree.max[2] - tree.min[2]) * 0.5;
    let across = 2.0 * radius + tree.height() * cotangent;
    let mut picture = |stand: Option<Stand>, resolution: u32, wide: usize| {
        let view = RendererCompositionCamera {
            projection: RendererCameraProjection::Orthographic {
                vertical_size: f64::from(across) * wide as f64,
                near: 0.5,
                far: 60.0,
            },
            ..named_camera(
                "above",
                [0.0, 50.0, f64::from(-tree.height() * cotangent * 0.5)],
                0.0,
                -90.0,
            )
        };
        let side = PIXELS * wide;
        let target = OffscreenTarget::new(
            &harness.gpu,
            side as u32,
            side as u32,
            harness.renderer.samples(),
        );
        harness.apply(vec![sun(resolution)]);
        let [lit, cast] = [false, true].map(|casts| {
            harness.apply(vec![planted(tree, stand, casts)]);
            harness.renderer.render_offscreen(&view, &target);
            harness.renderer.render_offscreen(&view, &target);
            let picture = target.read_rgba(&harness.gpu);
            harness.apply(vec![RenderDiff::Destroy {
                handle: RenderHandle::new(PATCH),
            }]);
            picture
        });
        harness.apply(vec![RenderDiff::Destroy {
            handle: RenderHandle::new(LIGHT),
        }]);
        Drawn::shade(&lit, &cast, side, PIXELS)
    };
    let reference = picture(None, FINE, 1);
    let mut sheet = Sheet {
        cell: PIXELS,
        zoom: 2,
        rows: Vec::new(),
    };
    for resolution in RESOLUTIONS {
        // A cascade is as wide as its view's diagonal.
        let texel = across * WIDE as f32 * std::f32::consts::SQRT_2 / resolution as f32;
        let mut row = vec![reference.over([1.0; 3])];
        let stands = (arguments.cards.iter()).map(|(name, stand)| (name.as_str(), Some(*stand)));
        for (name, stand) in std::iter::once(("mesh", None)).chain(stands) {
            let shade = picture(stand, resolution, WIDE);
            let one = difference(&reference, &shade, [1.0; 3]);
            println!(
                "{:<6} {resolution:>5} {texel:>5.2} m {name:<18} overlap {:.3} lost {:.3} added {:.3}",
                tree.name, one.overlap, one.lost, one.added,
            );
            row.push(shade.over([1.0; 3]));
        }
        sheet.rows.push(row);
    }
    sheet.write(&arguments.out.join(format!("{}-shadows.png", tree.name)));
}
