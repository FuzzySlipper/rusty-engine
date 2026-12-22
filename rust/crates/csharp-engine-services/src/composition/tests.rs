mod backdrop;
mod calls;
mod clouds;
mod decals;
mod fog;
mod image_effects;
mod image_look;
mod sky;
mod spatial_content;
mod weather;

use super::*;
use crate::composition::calls::CsharpEngineCall;
use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};
use std::collections::BTreeMap;

/// The last change `ops` makes to each fact: a fact set again in one
/// call goes out again.
fn last_of_each(ops: &[render_model::RenderDiff]) -> Vec<render_model::RenderDiff> {
    let fact = |op: &render_model::RenderDiff| match op {
        render_model::RenderDiff::Environment(op) => std::mem::discriminant(op),
        other => panic!("not of the environment: {other:?}"),
    };
    ops.iter()
        .enumerate()
        .filter(|(index, op)| ops[index + 1..].iter().all(|later| fact(later) != fact(op)))
        .map(|(_, op)| op.clone())
        .collect()
}

fn binding() -> RuntimeUiRuntimeBinding {
    RuntimeUiRuntimeBinding::new(
        RuntimeInstanceId::new(1),
        RuntimeGeneration::new(1),
        RuntimeControlRevision::new(1),
    )
}

/// A service set publishing its diagnostics to `sink`.
fn services_warning_to(sink: &RuntimeDiagnosticsSink) -> EngineServiceSet {
    EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).expect("default catalog"),
        BTreeMap::new(),
        None,
        sink.clone(),
    )
    .expect("service set")
}

/// The codes `sink` was warned of, in order.
fn warned(sink: &RuntimeDiagnosticsSink) -> Vec<String> {
    sink.snapshot()
        .events
        .iter()
        .map(|event| event.code().to_owned())
        .collect()
}

/// Views of the textures the camera view names, for the swap tests: a
/// service set whose content holds `count` distinct textures per kind
/// and an image effect's shader, and the world its calls build.
struct ViewTextureScene {
    services: EngineServiceSet,
    sink: RuntimeDiagnosticsSink,
    world: render_presentation::PresentationWorld,
    /// Every op each call published, appearance frames first, as the
    /// runtime applies them.
    published: Vec<render_model::RenderDiff>,
}

const VIEW_TEXTURE_KINDS: [&str; 4] = ["sky", "moon", "decal", "effect"];

impl ViewTextureScene {
    fn new(count: usize) -> Self {
        let mut content = BTreeMap::from([(
            "effect.wgsl".to_owned(),
            crate::ContentBytes::from(b"fn effect() {}".as_slice()),
        )]);
        for index in 0..count {
            content.insert(
                format!("effect-{index}.wgsl"),
                crate::ContentBytes::from(format!("fn effect_{index}() {{}}").into_bytes()),
            );
        }
        // Each file is its own body: a byte after the image's end sets
        // it apart without changing the image.
        let mut body = 0u8;
        for kind in VIEW_TEXTURE_KINDS {
            for index in 0..count {
                body += 1;
                let bytes = [crate::appearance::tests::RGBA_PNG, &[body]].concat();
                content.insert(
                    format!("{kind}-{index}.png"),
                    crate::ContentBytes::from(bytes),
                );
            }
        }
        let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
        Self {
            services: EngineServiceSet::new(
                parse_runtime_appearance_catalog(None).expect("default catalog"),
                content,
                None,
                sink.clone(),
            )
            .expect("service set"),
            sink,
            world: render_presentation::PresentationWorld::default(),
            published: Vec::new(),
        }
    }

    fn open(&mut self, path: &str) -> NativeRenderResourceHandle {
        let api = self.services.api();
        let request = NativeRenderResourceRequest {
            path: NativeUtf8Slice {
                bytes: path.as_ptr(),
                len: path.len(),
            },
            ..crate::appearance::tests::resource_request("")
        };
        let mut info = NativeRenderResourceInfo::default();
        assert_eq!(
            unsafe {
                (api.graphics.open_resource)(
                    api.graphics.context,
                    &request,
                    &mut info,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK,
            "{path}"
        );
        info.handle
    }

    /// Ends the call and applies what it published to the world.
    fn finish(&mut self) {
        let mut call = self.services.finish_call().expect("call");
        let output = call.take_output();
        let frames = output
            .appearance
            .into_iter()
            .filter_map(|output| match output {
                CsharpAppearanceCallOutput::Frame(frame) => Some(frame),
                CsharpAppearanceCallOutput::Presentation(_) => None,
            })
            .chain(output.frames);
        for frame in frames {
            self.world
                .apply(frame.clone())
                .expect("the world applies it");
            self.published.extend(frame.ops);
        }
    }

    /// The shaders the world defines: what a renderer applying the same
    /// frames holds.
    fn defined_shaders(&self) -> Vec<String> {
        self.world
            .snapshot()
            .frame
            .ops
            .into_iter()
            .filter_map(|op| match op {
                render_model::RenderDiff::DefineShader { shader } => Some(shader.id),
                _ => None,
            })
            .collect()
    }

    /// The textures the world defines: what a renderer applying the
    /// same frames holds.
    fn defined_textures(&self) -> Vec<String> {
        self.world
            .snapshot()
            .frame
            .ops
            .into_iter()
            .filter_map(|op| match op {
                render_model::RenderDiff::DefineTexture { texture } => Some(texture.id),
                _ => None,
            })
            .collect()
    }
}

fn view_texture_reference(handle: NativeRenderResourceHandle) -> NativeRenderResourceReference {
    NativeRenderResourceReference {
        value: handle.value,
    }
}

fn textured_moon(
    slot: u32,
    radiance: f32,
    texture: NativeRenderResourceHandle,
    x: f32,
) -> NativeMoonRequest {
    NativeMoonRequest {
        direction: NativeVec3 { x, y: 1.0, z: -1.0 },
        radius_degrees: 2.0,
        color: NativeVec3 {
            x: 1.0,
            y: 1.0,
            z: 1.0,
        },
        radiance,
        phase: 1.0,
        earthshine: 0.0,
        halo: 0.0,
        light_intensity: 0.0,
        slot,
        texture: NativeRenderResourceReference {
            value: texture.value,
        },
        uv_min: NativeVec2::default(),
        uv_max: NativeVec2::default(),
    }
}

fn set_moon(services: &mut EngineServiceSet, request: NativeMoonRequest) {
    let api = services.api();
    assert_eq!(
        unsafe {
            (api.camera_view.set_moon)(api.camera_view.context, &request, std::ptr::null_mut())
        },
        ABI_OK
    );
}

fn release(services: &mut EngineServiceSet, texture: NativeRenderResourceHandle) {
    let api = services.api();
    assert_eq!(
        unsafe {
            (api.graphics.destroy_resource)(api.graphics.context, texture, std::ptr::null_mut())
        },
        ABI_OK
    );
}
