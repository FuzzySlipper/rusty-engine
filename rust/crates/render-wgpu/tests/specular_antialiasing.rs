//! `SpecularAntialiasing` (#11360): the standard shade stage widens a glossy
//! surface's roughness where its normal turns across the pixel, and leaves a
//! flat one as it is.

mod support;

use render_model::*;
use render_wgpu::RendererOptions;
use std::f32::consts::TAU;
use support::*;

/// A 2.4 m sheet at y 0 rippled by waves of a few centimetres (sub-pixel at
/// the harness size), or flat.
fn sheet(rippled: bool) -> MeshPayloadDescriptor {
    const SIDE: f32 = 2.4;
    const STEP: f32 = 0.01;
    let waves = [(0.37f32, 0.061f32, 0.0009f32), (2.05, 0.043, 0.0006)];
    let n = (SIDE / STEP) as u32 + 1;
    let (mut positions, mut normals, mut indices) = (vec![], vec![], vec![]);
    for j in 0..n {
        for i in 0..n {
            let (x, z) = (-SIDE * 0.5 + i as f32 * STEP, -SIDE * 0.5 + j as f32 * STEP);
            let (mut h, mut dx, mut dz) = (0.0, 0.0, 0.0);
            for (angle, length, amplitude) in waves.iter().filter(|_| rippled) {
                let k = TAU / length;
                let (s, c) = angle.sin_cos();
                let t = k * (c * x + s * z);
                h += amplitude * t.sin();
                dx += amplitude * k * c * t.cos();
                dz += amplitude * k * s * t.cos();
            }
            positions.extend_from_slice(&[x, h, z]);
            let len = (dx * dx + 1.0 + dz * dz).sqrt();
            normals.extend_from_slice(&[-dx / len, 1.0 / len, -dz / len]);
        }
    }
    for j in 0..n - 1 {
        for i in 0..n - 1 {
            let a = j * n + i;
            indices.extend_from_slice(&[a, a + n, a + 1, a + 1, a + n, a + n + 1]);
        }
    }
    plain_payload(positions, normals, indices)
}

/// The sheet at roughness 0.05 under a near lamp, drawn with specular
/// antialiasing on (the default) and then off through the settings.
fn on_and_off(rippled: bool) -> (Vec<u8>, Vec<u8>) {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let mut ops = coloured_mesh("sheet", sheet(rippled), [0.08, 0.09, 0.1, 1.0]);
    if let RenderDiff::DefineMaterial { material } = &mut ops[0] {
        material.roughness = 0.05;
    }
    ops.push(instance(
        1,
        None,
        "mesh/sheet",
        transform([0.0, 0.0, -2.0], 0.0, [1.0; 3]),
    ));
    ops.push(RenderDiff::CreateLight {
        handle: RenderHandle::new(2),
        parent: None,
        light: LightDescriptor::Point {
            color: [1.0, 0.8, 0.55],
            intensity: 4.0,
            enabled: true,
            position: [0.1, 0.6, -2.6],
            range: Some(8.0),
            decay: 2.0,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
        },
    });
    harness.apply(ops);
    let eye = named_camera("eye", [0.0, 1.0, 0.0], 0.0, -30.0);
    assert!(
        harness
            .renderer
            .settings_readout()
            .effective
            .specular_antialiasing,
        "on by default"
    );
    let on = harness.render(&eye).1;
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetRendererSettings {
            settings: RendererSettingsDescriptor {
                specular_antialiasing: false,
                ..RendererSettingsDescriptor::DEFAULT
            },
        },
    )]);
    assert!(
        !harness
            .renderer
            .settings_readout()
            .effective
            .specular_antialiasing
    );
    (on, harness.render(&eye).1)
}

#[test]
fn a_rippled_glossy_surface_is_widened_and_a_flat_one_is_not() {
    let (on, off) = on_and_off(true);
    assert!(
        differing_pixels(&on, &off) > 200,
        "the rippled sheet's highlights soften: {} pixels differ",
        differing_pixels(&on, &off)
    );
    let (on, off) = on_and_off(false);
    assert_eq!(
        differing_pixels(&on, &off),
        0,
        "a flat sheet keeps its roughness"
    );
}
