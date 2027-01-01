//! Shader variants made on the preparation workers (#10913, #11834): the
//! standard shader's and a product shader's alike. Composing the world and
//! caster entries and making their pipelines costs milliseconds a variant
//! with a warm driver cache and a fifth of a second or more with a cold
//! one, so it never runs where a call is applied or a frame drawn: a part
//! that needs a variant not yet made asks for it here
//! (`Renderer::request_variant`), and draws nothing until a later committed
//! call takes it in (`prepare.rs`). The worker composes with its own
//! family, as the renderer's composes; the modules and pipelines it makes
//! are those `Layouts` would have made, and are kept as if it had.
//!
//! A product shader's variants are its parts' to ask for, which add their
//! meshes' features. Only for a material that nothing draws, once its
//! batch's parts have asked for theirs, is one made ahead
//! (`Renderer::make_ahead`), for what comes to draw it later: no batch waits
//! for it. A shader that does not compose is known by its first variant,
//! which is made with the standard stages instead.
//!
//! A variant's world pipelines are made on the targets its layer draws
//! into. The output's are named before it draws
//! (`Renderer::name_world_targets`), so a level's are made before its first
//! frame. One named after they are known, by a setting changed as the level
//! draws or a world sun published after it, is filled the same way, and
//! the frame draws as it did until it is (`Renderer::realize_options`,
//! `Renderer::traced_world_ready`); a reading's target makes its own as it
//! first draws (`Layouts::draw_world_on`).
//!
//! What sends a ray for its reflection is made without it first, and with it
//! afterwards, for which no batch waits (`Layouts::mirror_work`).

use std::cell::RefCell;
use std::collections::hash_map;

use crate::batch::Pass;
use crate::frame::ViewLayer;
use crate::pipelines::{
    compiled, edges_apart, CasterCull, Drawn, Layouts, Pipelines, ShadowPipelines, VariantLayouts,
};
use crate::shaders::{Entry, Features, ProductShader, Shaders};
use crate::target::ColorTarget;
use crate::volume_edges::EdgesPipelines;

/// One module or pipeline a variant still needs.
#[derive(Clone, Copy)]
enum Need {
    World {
        set: usize,
        target: ColorTarget,
        features: Features,
        pass: Pass,
        drawn: Drawn,
        /// Without the ray its reflection sends (`Layouts::mirror_work`).
        unmirrored: bool,
    },
    /// What finds the edges of the voxel volumes a view sees, by whether rays
    /// go through some of them (`volume_edges.rs`).
    Edges { seen_through: bool },
    Caster {
        features: Features,
        cull: CasterCull,
    },
    DepthOnly {
        features: Features,
        pass: Pass,
        samples: u32,
    },
}

/// Whether what `drawn` draws sends a ray for its reflection.
fn mirrors(target: ColorTarget, features: Features, pass: Pass, drawn: Drawn) -> bool {
    compiled(target, features, pass, drawn).contains(Features::RAY_REFLECTION)
}

/// The target a pipeline for `target` is made as.
fn made_for(target: ColorTarget, unmirrored: bool) -> ColorTarget {
    ColorTarget {
        ray_reflections: target.ray_reflections && !unmirrored,
        ..target
    }
}

/// What a worker makes a variant from: what it needs, the modules made
/// already that it reuses, and the shader its features name.
#[cfg_attr(all(feature = "webgpu", target_arch = "wasm32"), derive(Clone))]
pub(crate) struct VariantWork {
    needs: Vec<Need>,
    world_shaders: Vec<(Features, wgpu::ShaderModule)>,
    shadow_shaders: Vec<(Features, wgpu::ShaderModule)>,
    layouts: VariantLayouts,
    /// None for the standard shader.
    product: Option<ProductShader>,
}

/// What a worker made, to keep as `Layouts` keeps what it makes.
#[derive(Default)]
pub(crate) struct MadeVariant {
    world_shaders: Vec<(Features, wgpu::ShaderModule)>,
    shadow_shaders: Vec<(Features, wgpu::ShaderModule)>,
    /// Each with the `Need::World` it was made for.
    world: Vec<(Need, wgpu::RenderPipeline)>,
    volume_edges: Vec<(bool, EdgesPipelines)>,
    casters: Vec<((Features, CasterCull), wgpu::RenderPipeline)>,
    depth_only: Vec<((Features, Pass, u32), wgpu::RenderPipeline)>,
    /// The shader did not compose under some of the features; those draw
    /// with the standard shade stage. Each names its file and line.
    pub errors: Vec<String>,
}

impl Layouts {
    /// What drawing `features` in `passes` on `layer` needs that is not made
    /// yet (`Self::note_variant`): its pipelines on each target `on` accepts
    /// that the layer draws into, its casters only for what may cast a shadow
    /// (`casts`), its pre-pass pipelines only for the world, whose depth pre-pass is the only one
    /// (`Renderer::encode_view`), and its occluder pipelines only for what
    /// occludes.
    pub(crate) fn variant_work(
        &self,
        sets: &[Pipelines],
        features: Features,
        passes: &[Pass],
        layer: ViewLayer,
        casts: bool,
        on: impl Fn(&ColorTarget) -> bool,
    ) -> Option<VariantWork> {
        let mut needs = Vec::new();
        for &pass in passes {
            for (set, pipelines) in sets.iter().enumerate() {
                if pipelines.layers & layer.bit() != 0
                    && on(&pipelines.target)
                    && pipelines.takes(features, pass)
                    && !pipelines.world.contains_key(&(features, pass))
                {
                    let target = pipelines.target;
                    needs.extend(Drawn::all(target, features, pass).map(|drawn| Need::World {
                        set,
                        target,
                        features,
                        pass,
                        drawn,
                        unmirrored: mirrors(target, features, pass, drawn),
                    }));
                    let seen_through = features.contains(Features::MASK);
                    let found = |need: &Need| matches!(need, Need::Edges { .. });
                    if edges_apart(target, features, pass)
                        && !self.volume_edges.contains_key(&seen_through)
                        && !needs.iter().any(found)
                    {
                        needs.push(Need::Edges { seen_through });
                    }
                }
            }
            let caster = features.map_caster();
            for cull in ShadowPipelines::culls(pass, caster) {
                let asked = |need: &Need| matches!(need, Need::Caster { cull: asked, .. } if *asked == cull);
                if casts
                    && !self.shadow.pipelines.contains_key(&(caster, cull))
                    && !needs.iter().any(asked)
                {
                    needs.push(Need::Caster {
                        features: caster,
                        cull,
                    });
                }
            }
            let in_world = layer == ViewLayer::World;
            if in_world && pass < Pass::Lines && !features.is_material_cells() {
                let caster = features.caster();
                for samples in self.variants.depth_samples(features) {
                    if !self
                        .prepass
                        .pipelines
                        .contains_key(&(caster, pass, samples))
                    {
                        needs.push(Need::DepthOnly {
                            features: caster,
                            pass,
                            samples,
                        });
                    }
                }
            }
        }
        self.work(needs, features)
    }

    /// What `sets` draws with the ray of its reflection and no worker is asked
    /// for yet, each with the work that makes it. A driver takes half a minute
    /// over a shader that lights what that ray meets and two seconds over the
    /// rest of it, so `variant_work` leaves the ray out, and what draws it
    /// reflects what a view without traced reflections does until this is in.
    pub(crate) fn mirror_work(&self, sets: &mut [Pipelines]) -> Vec<(String, VariantWork)> {
        let mut works = Vec::new();
        for (set, pipelines) in sets.iter_mut().enumerate() {
            let target = pipelines.target;
            for (&(features, pass), asked) in &mut pipelines.unmirrored {
                if std::mem::replace(asked, true) {
                    continue;
                }
                let needs = Drawn::all(target, features, pass)
                    .filter(|&drawn| mirrors(target, features, pass, drawn))
                    .map(|drawn| Need::World {
                        set,
                        target,
                        features,
                        pass,
                        drawn,
                        unmirrored: false,
                    })
                    .collect();
                if let Some(work) = self.work(needs, features) {
                    works.push((format!("mirrors {set} {features:?} {pass:?}"), work));
                }
            }
        }
        works
    }

    /// What a worker makes `needs`, of `features`, from.
    fn work(&self, needs: Vec<Need>, features: Features) -> Option<VariantWork> {
        if needs.is_empty() {
            return None;
        }
        // The modules made already that the needs compile with.
        let mut world_shaders = Vec::new();
        let mut shadow_shaders = Vec::new();
        for need in &needs {
            match *need {
                Need::Edges { .. } => {}
                Need::World {
                    target,
                    features,
                    pass,
                    drawn,
                    unmirrored,
                    ..
                } => {
                    let compiled = compiled(made_for(target, unmirrored), features, pass, drawn);
                    if let Some(module) = self.world_shaders.get(&compiled) {
                        world_shaders.push((compiled, module.clone()));
                    }
                }
                Need::Caster { features, .. } | Need::DepthOnly { features, .. } => {
                    if let Some(module) = self.shadow_shaders.get(&features) {
                        shadow_shaders.push((features, module.clone()));
                    }
                }
            }
        }
        Some(VariantWork {
            needs,
            world_shaders,
            shadow_shaders,
            layouts: self.variant_layouts.clone(),
            product: match features.product() {
                0 => None,
                product => Some(self.shaders.product_shader(product)?.clone()),
            },
        })
    }

    /// Keep what a worker made, as if it had been made here; what was made
    /// here meanwhile is kept instead, and a pipeline for a target set that
    /// changed is dropped.
    pub(crate) fn install_variant(&mut self, sets: &mut [Pipelines], made: MadeVariant) {
        for (features, module) in made.world_shaders {
            self.world_shaders.entry(features).or_insert(module);
        }
        for (features, module) in made.shadow_shaders {
            self.shadow_shaders.entry(features).or_insert(module);
        }
        for (need, pipeline) in made.world {
            let Need::World {
                set,
                target,
                features,
                pass,
                drawn,
                unmirrored,
            } = need
            else {
                continue;
            };
            let Some(pipelines) = sets.get_mut(set).filter(|set| set.target == target) else {
                continue;
            };
            let key = (features, pass);
            if unmirrored {
                if let hash_map::Entry::Vacant(free) = pipelines.held(drawn).entry(key) {
                    free.insert(pipeline);
                    pipelines.unmirrored.insert(key, false);
                }
            } else if mirrors(target, features, pass, drawn) {
                // In the place of the one that drew without.
                pipelines.held(drawn).insert(key, pipeline);
                pipelines.unmirrored.remove(&key);
            } else {
                pipelines.held(drawn).entry(key).or_insert(pipeline);
            }
        }
        for (seen_through, pipelines) in made.volume_edges {
            (self.volume_edges.entry(seen_through)).or_insert(pipelines);
        }
        for (key, pipeline) in made.casters {
            self.shadow.pipelines.entry(key).or_insert(pipeline);
        }
        for (key, pipeline) in made.depth_only {
            self.prepass.pipelines.entry(key).or_insert(pipeline);
        }
    }
}

thread_local! {
    /// Each worker's own family: made on a worker's first variant, as a
    /// renderer makes its own.
    static FAMILY: RefCell<Shaders> = RefCell::new(Shaders::new());
}

/// `make` with this worker's family.
pub(crate) fn with_family<Made>(make: impl FnOnce(&mut Shaders) -> Made) -> Made {
    FAMILY.with(|family| make(&mut family.borrow_mut()))
}

impl VariantWork {
    /// Compose and make everything the variant needs.
    pub(crate) fn make(self, device: &wgpu::Device) -> MadeVariant {
        with_family(|family| self.make_with(family, device))
    }

    fn make_with(self, family: &mut Shaders, device: &wgpu::Device) -> MadeVariant {
        let make = |made: &mut MadeVariant, layouts: &VariantLayouts, need, shader| {
            let pipeline = pipeline_with(layouts, need, &shader, |descriptor| {
                device.create_render_pipeline(descriptor)
            });
            made.keep(need, pipeline);
        };
        self.make_each(family, device, make).0
    }

    /// Compose and make each module the variant needs, and hand each
    /// pipeline it needs to `pipeline` with its module, in order. Returns
    /// what is made and the layouts its pipelines are made with.
    fn make_each(
        self,
        family: &mut Shaders,
        device: &wgpu::Device,
        mut pipeline: impl FnMut(&mut MadeVariant, &VariantLayouts, Need, wgpu::ShaderModule),
    ) -> (MadeVariant, VariantLayouts) {
        let product = self.product.map_or(0, |product| family.product(product));
        // The worker's family numbers the shader its own way; the features
        // made here are keyed as the renderer's.
        let local = |features: Features| match features.product() {
            0 => features,
            _ => features.with_product(product),
        };
        let mut made = MadeVariant {
            world_shaders: self.world_shaders,
            shadow_shaders: self.shadow_shaders,
            ..MadeVariant::default()
        };
        let mut module = |made: &mut MadeVariant, entry: Entry, features: Features| {
            let known = match entry {
                Entry::Shadow => &made.shadow_shaders,
                _ => &made.world_shaders,
            };
            if let Some((_, module)) = known.iter().find(|(known, _)| *known == features) {
                return module.clone();
            }
            let errors = &mut made.errors;
            let module = family.module_or_standard(device, entry, local(features), errors);
            match entry {
                Entry::Shadow => made.shadow_shaders.push((features, module.clone())),
                _ => made.world_shaders.push((features, module.clone())),
            }
            module
        };
        let mut edges = Vec::new();
        for need in self.needs {
            let (entry, features) = match need {
                Need::Edges { seen_through } => {
                    edges.push(seen_through);
                    continue;
                }
                Need::World {
                    target,
                    features,
                    pass,
                    drawn,
                    unmirrored,
                    ..
                } => {
                    let target = made_for(target, unmirrored);
                    (Entry::World, compiled(target, features, pass, drawn))
                }
                Need::Caster { features, .. } | Need::DepthOnly { features, .. } => {
                    (Entry::Shadow, features)
                }
            };
            let shader = module(&mut made, entry, features);
            pipeline(&mut made, &self.layouts, need, shader);
        }
        for seen_through in edges {
            let layouts = &self.layouts.volume_edges;
            let pipelines = EdgesPipelines::new(device, family, layouts, seen_through);
            made.volume_edges.push((seen_through, pipelines));
        }
        (made, self.layouts)
    }
}

/// The descriptor of the pipeline `need` names, made with `shader`, handed
/// to `make`.
fn pipeline_with<R>(
    layouts: &VariantLayouts,
    need: Need,
    shader: &wgpu::ShaderModule,
    make: impl FnOnce(&wgpu::RenderPipelineDescriptor<'_>) -> R,
) -> R {
    match need {
        Need::Edges { .. } => unreachable!("made with the modules"),
        Need::World {
            target,
            features,
            pass,
            drawn,
            unmirrored,
            ..
        } => {
            let target = made_for(target, unmirrored);
            layouts.world_pipeline_with(target, shader, features, pass, drawn, make)
        }
        Need::Caster { features, cull } => {
            layouts.caster_pipeline_with(shader, features, cull, make)
        }
        Need::DepthOnly {
            features,
            pass,
            samples,
        } => layouts.depth_only_pipeline_with(shader, features, pass, samples, make),
    }
}

impl MadeVariant {
    /// Keep the pipeline made for `need`.
    fn keep(&mut self, need: Need, pipeline: wgpu::RenderPipeline) {
        match need {
            Need::Edges { .. } => {}
            Need::World { .. } => self.world.push((need, pipeline)),
            Need::Caster { features, cull } => self.casters.push(((features, cull), pipeline)),
            Need::DepthOnly {
                features,
                pass,
                samples,
            } => self.depth_only.push(((features, pass, samples), pipeline)),
        }
    }
}

/// A browser compiles a pipeline asked for with `create_render_pipeline`
/// on its device's queue, one after another, and every frame behind it
/// waits. Asked for with `create_render_pipeline_async` it is compiled off
/// the queue, several at once.
#[cfg(all(feature = "webgpu", target_arch = "wasm32"))]
impl VariantWork {
    /// As [`Self::make`], with each pipeline asked for the browser's
    /// asynchronous way: the modules are made and the first pipelines
    /// asked for before this returns, and the variant is made when the
    /// browser has compiled them all.
    ///
    /// A browser compiles a module's stages again for each pipeline asked
    /// for while the first is compiling, so the first pipeline of each
    /// module is asked for first, and the module's others when those are
    /// made.
    pub(crate) fn make_later(
        self,
        device: &wgpu::Device,
    ) -> impl std::future::Future<Output = MadeVariant> + 'static {
        fn ask(
            layouts: &VariantLayouts,
            device: &wgpu::Device,
            need: Need,
            shader: &wgpu::ShaderModule,
        ) -> impl std::future::Future<Output = Result<wgpu::RenderPipeline, wgpu::Error>> + 'static
        {
            pipeline_with(layouts, need, shader, |descriptor| {
                device.create_render_pipeline_async(descriptor)
            })
        }
        let device = device.clone();
        let (mut first, mut others) = (Vec::new(), Vec::new());
        let (mut made, layouts) = FAMILY.with(|family| {
            let sort = |_: &mut MadeVariant, layouts: &VariantLayouts, need, shader| {
                if first.iter().any(|(_, asked, _)| *asked == shader) {
                    others.push((need, shader));
                } else {
                    let later = ask(layouts, &device, need, &shader);
                    first.push((need, shader, later));
                }
            };
            self.make_each(&mut family.borrow_mut(), &device, sort)
        });
        async move {
            let mut asked = first;
            loop {
                for (need, shader, later) in asked {
                    let pipeline = match later.await {
                        Ok(pipeline) => pipeline,
                        // One the browser refuses is made as every other
                        // pipeline is, so the device reports it the same
                        // way.
                        Err(_) => pipeline_with(&layouts, need, &shader, |descriptor| {
                            device.create_render_pipeline(descriptor)
                        }),
                    };
                    made.keep(need, pipeline);
                }
                if others.is_empty() {
                    return made;
                }
                asked = std::mem::take(&mut others)
                    .into_iter()
                    .map(|(need, shader)| {
                        let later = ask(&layouts, &device, need, &shader);
                        (need, shader, later)
                    })
                    .collect();
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use render_host_contracts::{
        RendererCameraPose, RendererCameraProjection, RendererCompositionCamera,
    };
    use render_model::EnvironmentOp;
    use render_model::{
        Antialiasing, Geometry, Material, RenderDiff, RenderFrameDiff, RenderHandle, RenderLayer,
        RenderMetadata, RenderNode, RendererSettingsDescriptor, ScreenReflectionsQuality,
        SkyLightDescriptor, WindowMode,
    };

    use crate::frame::ViewLayer;
    use crate::pipelines::{Background, Pipelines};
    use crate::{NoResources, OffscreenTarget, Renderer, RendererOptions};

    pub(crate) fn camera() -> RendererCompositionCamera {
        RendererCompositionCamera {
            id: "camera".to_owned(),
            pose: RendererCameraPose {
                position: [0.0, 0.0, 3.0],
                pitch_degrees: 0.0,
                yaw_degrees: 0.0,
            },
            basis: None,
            projection: RendererCameraProjection::Perspective {
                fov_y_degrees: 60.0,
                near: 0.1,
                far: 100.0,
            },
            motion: None,
            viewmodel_fov_y_degrees: 0.0,
        }
    }

    /// A cube and a line in the scene, a cube in the viewmodel, and two
    /// cubes in the backdrop, one as a child of the other, under a sky
    /// light.
    fn level() -> RenderFrameDiff {
        let node = |handle, parent: Option<u64>, layer, geometry| RenderDiff::Create {
            handle: RenderHandle::new(handle),
            parent: parent.map(RenderHandle::new),
            node: RenderNode {
                layer,
                ..RenderNode::new(geometry)
            },
        };
        let cube = |handle, parent, layer| node(handle, parent, layer, Geometry::Cube);
        let line = Geometry::Line {
            a: [-1.0, 0.0, 0.0],
            b: [1.0, 0.0, 0.0],
        };
        let mut world = render_presentation::PresentationWorld::default();
        world
            .apply(RenderFrameDiff {
                ops: vec![
                    cube(1, None, RenderLayer::Scene),
                    cube(5, None, RenderLayer::Viewmodel),
                    node(4, None, RenderLayer::Scene, line),
                    cube(2, None, RenderLayer::Backdrop),
                    cube(3, Some(2), RenderLayer::Scene),
                    RenderDiff::Environment(EnvironmentOp::SetSkyLight {
                        sky_light: Some(SkyLightDescriptor { intensity: 1.0 }),
                    }),
                ],
            })
            .expect("the fixture is admitted")
    }

    /// A standard material named "material" with this alpha mode.
    fn material(
        alpha_mode: render_model::MaterialAlphaModeDescriptor,
    ) -> render_model::RenderMaterialDescriptor {
        use render_model::RenderMaterialDescriptor;
        RenderMaterialDescriptor {
            roughness: 0.5,
            alpha_mode,
            ..RenderMaterialDescriptor::plain("material")
        }
    }

    /// A card facing the camera; `occluded` bakes vertex occlusion into it,
    /// which is a variant of its own, and a caster of its own.
    pub(crate) fn card(occluded: bool) -> render_model::MeshPayloadDescriptor {
        use render_model::{
            MeshAttribute, MeshAttributeKind, MeshAttributeName, MeshBoundsDescriptor,
            MeshBufferLayout, MeshGroupDescriptor, MeshIndexWidth, MeshPayloadDescriptor,
            MeshPayloadSource, MeshProvenance,
        };
        let attribute = |name, components| MeshAttribute {
            name,
            components,
            kind: MeshAttributeKind::F32,
        };
        MeshPayloadDescriptor {
            texture_space: None,
            distance_field: None,
            layout: MeshBufferLayout {
                vertex_count: 4,
                index_count: 6,
                index_width: MeshIndexWidth::U32,
                attributes: [
                    Some(attribute(MeshAttributeName::Position, 3)),
                    Some(attribute(MeshAttributeName::Normal, 3)),
                    occluded.then(|| attribute(MeshAttributeName::Color, 4)),
                ]
                .into_iter()
                .flatten()
                .collect(),
            },
            groups: vec![MeshGroupDescriptor {
                material_slot: 0,
                start: 0,
                count: 6,
            }],
            bounds: MeshBoundsDescriptor {
                min: [-1.0, -1.0, 0.0],
                max: [1.0, 1.0, 0.0],
            },
            source: MeshPayloadSource::Inline {
                positions: vec![
                    -1.0, -1.0, 0.0, 1.0, -1.0, 0.0, 1.0, 1.0, 0.0, -1.0, 1.0, 0.0,
                ]
                .into(),
                normals: [0.0, 0.0, 1.0].repeat(4).into(),
                uvs: None,
                colors: occluded.then(|| [1.0, 1.0, 1.0, 0.5].repeat(4).into()),
                indices: vec![0, 1, 2, 0, 2, 3].into(),
            },
            provenance: MeshProvenance::VoxelChunk,
            layer_weights: None,
            layer_palette: Vec::new(),
            billboard: false,
            vertex_occlusion: occluded,
            morph: None,
            product_data: None,
            water_bed: None,
            closed_solid: None,
        }
    }

    /// A mesh of its own asset, of this material.
    pub(crate) fn static_mesh(
        asset: &str,
        payload: render_model::MeshPayloadDescriptor,
        material: &str,
        deferred: bool,
    ) -> RenderDiff {
        RenderDiff::DefineStaticMesh {
            asset: render_model::StaticMeshAsset {
                asset: asset.to_owned(),
                payload,
                material_slots: vec![render_model::MeshMaterialSlot {
                    slot: 0,
                    material: material.to_owned(),
                }],
                collision: render_model::MeshCollisionPolicy::VisualOnly,
                deferred,
            },
        }
    }

    /// An object in the scene drawing a mesh.
    pub(crate) fn instance(handle: u64, asset: &str) -> RenderDiff {
        RenderDiff::CreateStaticMeshInstance {
            handle: RenderHandle::new(handle),
            parent: None,
            instance: render_model::StaticMeshInstanceDescriptor {
                asset: asset.to_owned(),
                transform: render_model::Transform::IDENTITY,
                visible: true,
                material_overrides: Vec::new(),
                metadata: RenderMetadata::default(),
                layer: RenderLayer::Scene,
                shadow_casting: Default::default(),
            },
        }
    }

    /// A level applied to a renderer whose output's targets are named has
    /// its pipelines made by the workers, in its batch, and draws nothing
    /// until they are taken in; its first frame then makes none, with and
    /// without multisampling, under a temporal stage, and with screen
    /// reflections off and on. A target only the
    /// backdrop draws into (the sky light's capture) holds only the
    /// backdrop's.
    #[test]
    fn a_levels_pipelines_are_made_in_its_batch_on_the_targets_its_layers_draw_into() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let cases = [
            Antialiasing::Off,
            Antialiasing::Msaa4,
            Antialiasing::Temporal,
        ]
        .into_iter()
        .flat_map(|antialiasing| {
            [ScreenReflectionsQuality::Off, ScreenReflectionsQuality::Low]
                .map(|reflections| (antialiasing, reflections))
        });
        for (antialiasing, screen_reflections) in cases {
            let case = format!("{antialiasing:?}, reflections {screen_reflections:?}");
            let settings = RendererSettingsDescriptor {
                antialiasing,
                screen_reflections,
                ..RendererSettingsDescriptor::DEFAULT
            };
            let mut renderer = Renderer::new(
                &gpu,
                RendererOptions {
                    settings,
                    ..RendererOptions::default()
                },
            );
            // As `SceneDriver` applies a call: the sky light the level
            // turns on names its capture's target after the level's parts
            // asked for their pipelines.
            renderer.name_world_targets();
            renderer.set_preparation_batch(1);
            assert!(renderer.apply(&level(), &NoResources).is_empty());
            renderer.name_world_targets();
            let readout = renderer.preparation_readout();
            assert!(readout.pending > 0, "{case}: {readout:?}");
            assert_eq!(readout.completed_batch, 0, "{case}");
            let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
            let waiting = renderer.render_offscreen(&camera(), &target);
            assert_eq!(waiting.instances, 0, "{case}: the level waits");

            assert!(renderer.settle_prepared().is_empty());
            let readout = renderer.preparation_readout();
            assert_eq!(
                (readout.completed_batch, readout.pending, readout.failed),
                (1, 0, 0),
                "{case}"
            );
            let first = renderer.render_offscreen(&camera(), &target);
            assert!(first.instances > 0, "{case}: the level draws");
            assert_eq!(first.pipelines_created, 0, "{case}");

            let known = &renderer.layouts.variants.known;
            assert!(!known.is_empty());
            let backdrop = ViewLayer::Backdrop.bit();
            for set in &renderer.pipelines {
                for variant in set.world.keys() {
                    assert_ne!(
                        known[variant] & set.layers,
                        0,
                        "{case}: {:?} holds {variant:?}",
                        set.target
                    );
                }
                let drawn = known
                    .values()
                    .filter(|layers| **layers & set.layers != 0)
                    .count();
                assert_eq!(set.world.len(), drawn, "{case}: {:?}", set.target);
            }
            // The sky light's capture of the backdrop, and a temporal
            // stage's backdrop pass, draw nothing of the scene. Without
            // multisampling or a temporal stage (asked for, or refused by
            // the adapter) the picture's target is the capture's too.
            let effective = renderer.settings_readout().effective.antialiasing;
            assert_eq!(
                renderer.pipelines.iter().any(|set| set.layers == backdrop
                    && !set.world.is_empty()
                    && set.world.len() < known.len()),
                effective != Antialiasing::Off,
                "{case}: {effective:?} in effect"
            );
        }
    }

    /// A level indoors draws with pipelines that leave out what is outdoors.
    /// Its first sun, or rain, changes nothing it shows and makes nothing in
    /// a frame until the workers have made those that have it; then it is
    /// drawn as if it had been there from the start, and what comes after it
    /// from outdoors makes no more.
    #[test]
    fn what_comes_from_outdoors_into_a_drawn_level_is_taken_in_whole() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let wet = || {
            RenderDiff::Environment(EnvironmentOp::SetWetness {
                wetness: Some(render_model::WetnessDescriptor {
                    wetness: 1.0,
                    puddles: 0.0,
                    frozen: 0.0,
                }),
            })
        };
        // A lit card in a room with a dim lamp.
        let level = || {
            vec![
                RenderDiff::DefineMaterial {
                    material: material(render_model::MaterialAlphaModeDescriptor::Opaque),
                },
                static_mesh("card", card(false), "material", false),
                instance(1, "card"),
                RenderDiff::CreateLight {
                    handle: RenderHandle::new(101),
                    parent: None,
                    light: render_model::LightDescriptor::Point {
                        color: [0.6; 3],
                        intensity: 2.0,
                        enabled: true,
                        position: [0.5, 1.0, 2.0],
                        range: Some(8.0),
                        decay: 2.0,
                        shadow_intent: render_model::LightShadowIntent::Disabled,
                        shadow: Default::default(),
                    },
                },
            ]
        };
        // It shines on what the camera sees of the card.
        let mut sun = sun();
        if let RenderDiff::CreateLight {
            light: render_model::LightDescriptor::Directional { direction, .. },
            ..
        } = &mut sun
        {
            *direction = [0.4, -0.5, -1.0];
        }
        // What comes with it, drawn with a variant of its own.
        let mut other = instance(2, "other");
        if let RenderDiff::CreateStaticMeshInstance { instance, .. } = &mut other {
            instance.transform.translation = [0.6, 0.0, 0.5];
        }
        let meanwhile = [static_mesh("other", card(true), "material", false), other];
        let apply = |renderer: &mut Renderer, batch: u64, ops: Vec<RenderDiff>| {
            renderer.name_world_targets();
            renderer.set_preparation_batch(batch);
            let frame = RenderFrameDiff { ops };
            assert!(renderer.apply(&frame, &NoResources).is_empty());
            renderer.name_world_targets();
        };
        let indoors = |renderer: &Renderer| {
            let count = |indoors: bool| {
                (renderer.pipelines.iter())
                    .filter(|set| set.target.indoors == indoors)
                    .map(|set| set.world.len())
                    .sum::<usize>()
            };
            (count(true), count(false))
        };
        let options = RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                shadows: true,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        };
        let samples = Renderer::new(&gpu, options).samples();
        let target = OffscreenTarget::new(&gpu, 128, 72, samples);
        let frame = |renderer: &mut Renderer| {
            let drawn = renderer.render_offscreen(&camera(), &target);
            assert!(drawn.instances > 0, "the level draws");
            assert_eq!(drawn.pipelines_created, 0, "none made in a frame");
            target.read_rgba(&gpu)
        };
        for (case, brings, then) in [("a sun", sun.clone(), wet()), ("rain", wet(), sun)] {
            let mut renderer = Renderer::new(&gpu, options);
            apply(&mut renderer, 1, level());
            assert!(renderer.settle_prepared().is_empty());
            let before = frame(&mut renderer);
            let (made, none) = indoors(&renderer);
            assert!(made > 0 && none == 0, "{case}: nothing outdoors is made");

            let coming = [vec![brings.clone()], meanwhile.to_vec()].concat();
            apply(&mut renderer, 2, coming.clone());
            assert_eq!(renderer.preparation_readout().completed_batch, 1, "{case}");
            // Debris thrown meanwhile waits too (`flush_debris`), also where
            // the workers have already made what it draws with afterwards.
            let debris = (
                crate::shaders::Features::CUBE_FACES | crate::shaders::Features::VERTEX_OCCLUSION,
                crate::batch::Pass::Opaque,
            );
            for set in (renderer.pipelines.iter_mut()).filter(|set| !set.target.indoors) {
                (renderer.layouts).prepare(&gpu.device, set, debris.0, debris.1);
            }
            renderer.debris.wanted.insert(debris);
            let to_come = indoors(&renderer).1;
            assert!(frame(&mut renderer) == before, "{case}: as it was");
            assert_eq!(indoors(&renderer), (made, to_come), "{case}: none made");

            assert!(renderer.settle_prepared().is_empty());
            let after = frame(&mut renderer);
            assert!(after != before, "{case}: it shows");
            assert_eq!(indoors(&renderer).0, made, "{case}: nor for what came");
            assert!(renderer.debris.drawable.contains(&debris), "{case}");
            let mut always = Renderer::new(&gpu, options);
            apply(&mut always, 1, [level(), coming].concat());
            assert!(always.settle_prepared().is_empty());
            assert!(frame(&mut always) == after, "{case}: as if always there");

            apply(&mut renderer, 3, vec![then]);
            let readout = renderer.preparation_readout();
            assert_eq!((readout.completed_batch, readout.pending), (3, 0), "{case}");
            frame(&mut renderer);
        }
    }

    /// Clouds shade the default lights' key light, with nothing else outdoors:
    /// as the shaders that always had it do.
    #[test]
    fn clouds_alone_shade_the_default_lights() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let options = RendererOptions::default();
        let target = OffscreenTarget::new(&gpu, 128, 72, Renderer::new(&gpu, options).samples());
        let level = vec![
            RenderDiff::DefineMaterial {
                material: material(render_model::MaterialAlphaModeDescriptor::Opaque),
            },
            static_mesh("card", card(false), "material", false),
            instance(1, "card"),
        ];
        let clouds = RenderDiff::Environment(EnvironmentOp::SetClouds {
            clouds: Some(render_model::CloudsDescriptor {
                coverage: 1.0,
                ..Default::default()
            }),
        });
        let draw = |outdoors: bool, calls: &[Vec<RenderDiff>]| {
            let mut renderer = Renderer::new(&gpu, options);
            if outdoors {
                renderer.open_air = crate::open_air::OpenAir::Drawn;
            }
            for ops in calls {
                renderer.name_world_targets();
                let frame = RenderFrameDiff { ops: ops.clone() };
                assert!(renderer.apply(&frame, &NoResources).is_empty());
                renderer.name_world_targets();
                assert!(renderer.settle_prepared().is_empty());
                renderer.render_offscreen(&camera(), &target);
            }
            target.read_rgba(&gpu)
        };
        let calls = [level, vec![clouds]];
        let bare = draw(false, &calls[..1]);
        let shaded = draw(true, &calls);
        // On the card, in the middle: behind it the clouds themselves draw.
        let middle = (36 * 128 + 64) * 4;
        assert!(shaded[middle] < bare[middle], "they shade it");
        assert!(draw(false, &calls) == shaded, "clouds alone do too");
    }

    /// Sky light turned on as a multisampled level draws names its
    /// capture's single-sample target, which the workers fill: the capture
    /// waits for them, so no frame makes the backdrop's pipelines there,
    /// and starts once they are in.
    #[test]
    fn sky_light_turned_on_as_a_level_draws_captures_once_its_target_is_filled() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let settings = RendererSettingsDescriptor {
            antialiasing: Antialiasing::Msaa4,
            ..RendererSettingsDescriptor::DEFAULT
        };
        let world_pipelines = |renderer: &Renderer| {
            renderer
                .pipelines
                .iter()
                .map(|set| set.world.len())
                .sum::<usize>()
        };
        let mut renderer = Renderer::new(
            &gpu,
            RendererOptions {
                settings,
                ..RendererOptions::default()
            },
        );
        renderer.name_world_targets();
        renderer.set_preparation_batch(1);
        let mut dark = level();
        dark.ops.retain(|op| {
            !matches!(
                op,
                RenderDiff::Environment(EnvironmentOp::SetSkyLight { .. })
            )
        });
        // The backdrop shows in every world view.
        dark.ops
            .push(RenderDiff::Environment(EnvironmentOp::SetBackdrop {
                camera: None,
                backdrop: Some(render_model::BackdropDescriptor {
                    anchor: [0.0; 3],
                    origin: [0.0; 3],
                    scale: 1000.0,
                }),
            }));
        assert!(renderer.apply(&dark, &NoResources).is_empty());
        renderer.name_world_targets();
        assert!(renderer.settle_prepared().is_empty());
        let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
        assert!(renderer.render_offscreen(&camera(), &target).instances > 0);

        renderer.set_preparation_batch(2);
        let light = RenderFrameDiff {
            ops: vec![RenderDiff::Environment(EnvironmentOp::SetSkyLight {
                sky_light: Some(SkyLightDescriptor { intensity: 1.0 }),
            })],
        };
        assert!(renderer.apply(&light, &NoResources).is_empty());
        renderer.name_world_targets();
        assert!(
            renderer.preparation_readout().pending > 0,
            "the workers fill the capture's target"
        );
        let made = world_pipelines(&renderer);
        let waiting = renderer.render_offscreen(&camera(), &target);
        assert_eq!(waiting.pipelines_created, 0);
        assert_eq!(world_pipelines(&renderer), made, "none made in the frame");
        assert!(renderer.sky_light.captured().is_none(), "the capture waits");

        assert!(renderer.settle_prepared().is_empty());
        let made = world_pipelines(&renderer);
        for frame in ["first", "second"] {
            let drawn = renderer.render_offscreen(&camera(), &target);
            assert_eq!(drawn.pipelines_created, 0, "{frame} frame");
            assert_eq!(world_pipelines(&renderer), made, "{frame} frame");
        }
        assert!(renderer.sky_light.captured().is_some(), "captured once in");
    }

    /// Under ray-traced settings too: the world's targets with its traced
    /// sun shadows, under multisampling and a temporal stage, with traced
    /// direct light, with ray-traced occlusion, and with rays' light and its
    /// guides. Neither
    /// the first frame nor the next makes a world pipeline, whether or not
    /// it traces yet.
    #[test]
    fn a_levels_pipelines_are_made_in_its_batch_under_ray_traced_settings() {
        use render_model::{
            AmbientOcclusionMode, GlobalIllumination, LightDescriptor, LightShadowIntent,
        };
        let (_turn, gpu) = crate::gpu::test_device::to_trace();
        if let Some((refusal, _)) = crate::ray_scene::refusal(&gpu) {
            eprintln!("this device traces no rays ({refusal:?}): nothing to name");
            return;
        }
        let traced = RendererSettingsDescriptor {
            shadows: true,
            ray_traced_shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        };
        let cases = [
            ("traced shadows, 4x", traced, false),
            (
                "traced shadows, temporal",
                RendererSettingsDescriptor {
                    antialiasing: Antialiasing::Temporal,
                    ..traced
                },
                false,
            ),
            (
                "traced direct light, 4x",
                RendererSettingsDescriptor {
                    shadows: true,
                    ray_traced_direct_light: true,
                    ..RendererSettingsDescriptor::DEFAULT
                },
                false,
            ),
            (
                "traced reflections, 4x",
                RendererSettingsDescriptor {
                    ray_traced_reflections: true,
                    ..RendererSettingsDescriptor::DEFAULT
                },
                false,
            ),
            (
                "traced occlusion",
                RendererSettingsDescriptor {
                    ambient_occlusion: AmbientOcclusionMode::RayTraced,
                    ..RendererSettingsDescriptor::DEFAULT
                },
                false,
            ),
            (
                "traced light, temporal",
                RendererSettingsDescriptor {
                    antialiasing: Antialiasing::Temporal,
                    global_illumination: GlobalIllumination::RayTraced,
                    ..traced
                },
                true,
            ),
            (
                "all of a view's light traced",
                RendererSettingsDescriptor {
                    antialiasing: Antialiasing::Temporal,
                    global_illumination: GlobalIllumination::RayTraced,
                    ray_traced_direct_light: true,
                    ..traced
                },
                true,
            ),
        ];
        let sun = RenderDiff::CreateLight {
            handle: RenderHandle::new(100),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0; 3],
                intensity: 3.0,
                enabled: true,
                direction: [0.8, -1.0, 0.0],
                range: None,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        };
        let world_pipelines = |renderer: &Renderer| {
            renderer
                .pipelines
                .iter()
                .map(|set| set.world.len())
                .sum::<usize>()
        };
        for (case, settings, without_denoiser) in cases {
            let mut renderer = Renderer::new(
                &gpu,
                RendererOptions {
                    settings,
                    ..RendererOptions::default()
                },
            );
            renderer.set_ray_gi_without_denoiser(without_denoiser);
            let mut level = level();
            level.ops.push(sun.clone());
            renderer.name_world_targets();
            renderer.set_preparation_batch(1);
            assert!(renderer.apply(&level, &NoResources).is_empty());
            renderer.name_world_targets();
            assert!(renderer.preparation_readout().pending > 0, "{case}");
            for (traces, named) in [
                (
                    renderer.ray_shadows_drawn(),
                    renderer.pipelines.iter().any(|set| set.target.ray_shadows),
                ),
                (
                    renderer.ray_direct_drawn(),
                    renderer.pipelines.iter().any(|set| set.target.ray_direct),
                ),
                (
                    renderer.ray_reflections_drawn(),
                    (renderer.pipelines.iter()).any(|set| set.target.ray_reflections),
                ),
            ] {
                assert_eq!(named, traces, "{case}: the world's traced target is named");
            }
            if without_denoiser {
                assert!(
                    renderer
                        .pipelines
                        .iter()
                        .any(|set| set.target.ray_gi && set.target.guides),
                    "{case}: the world's lit target is named"
                );
            }

            assert!(renderer.settle_prepared().is_empty());
            let made = world_pipelines(&renderer);
            let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
            for frame in ["first", "second"] {
                let drawn = renderer.render_offscreen(&camera(), &target);
                assert!(drawn.instances > 0, "{case}: the level draws");
                assert_eq!(world_pipelines(&renderer), made, "{case}: {frame} frame");
            }
        }
    }

    /// A casting sun for `level()`.
    fn sun() -> RenderDiff {
        use render_model::{LightDescriptor, LightShadowIntent};
        RenderDiff::CreateLight {
            handle: RenderHandle::new(100),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0; 3],
                intensity: 3.0,
                enabled: true,
                direction: [0.8, -1.0, 0.0],
                range: None,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        }
    }

    /// A setting changed while a level draws that draws into a target, or
    /// casts with pipelines, not made yet waits while the workers make
    /// them: the picture keeps the setting it has, the readout shows the
    /// new one asked for and the work pending, and once it is taken in
    /// neither its first frame nor the next makes a pipeline.
    #[test]
    fn a_setting_changed_as_a_level_draws_waits_for_the_pipelines_it_draws_with() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let msaa = RendererSettingsDescriptor {
            antialiasing: Antialiasing::Msaa4,
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        };
        let cases = [
            (
                "4x to temporal",
                msaa,
                RendererSettingsDescriptor {
                    antialiasing: Antialiasing::Temporal,
                    ..msaa
                },
            ),
            (
                "shadows on",
                RendererSettingsDescriptor {
                    shadows: false,
                    ..msaa
                },
                msaa,
            ),
        ];
        // The world and caster pipelines made.
        let made = |renderer: &Renderer| {
            let world: usize = renderer.pipelines.iter().map(|set| set.world.len()).sum();
            (world, renderer.layouts.shadow.pipelines.len())
        };
        for (case, from, to) in cases {
            let mut renderer = Renderer::new(
                &gpu,
                RendererOptions {
                    settings: from,
                    ..RendererOptions::default()
                },
            );
            let mut level = level();
            level.ops.push(sun());
            renderer.name_world_targets();
            renderer.set_preparation_batch(1);
            assert!(renderer.apply(&level, &NoResources).is_empty());
            renderer.name_world_targets();
            assert!(renderer.settle_prepared().is_empty());
            let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
            let drawn = renderer.render_offscreen(&camera(), &target);
            assert!(drawn.instances > 0, "{case}: the level draws");
            assert_eq!(drawn.pipelines_created, 0, "{case}");

            // What draws, refusals of this adapter's included (screen
            // reflections on some).
            let drawn = renderer.settings_readout().effective;

            // As `SceneDriver` applies the call that changes it.
            renderer.set_settings(&to);
            renderer.name_world_targets();
            let readout = renderer.settings_readout();
            assert_eq!(readout.requested, to, "{case}: asked for at once");
            assert_eq!(readout.effective, drawn, "{case}: what draws");
            assert!(
                renderer.preparation_readout().pending > 0,
                "{case}: its pipelines are pending work"
            );
            let samples = renderer.samples();
            let waiting = renderer.render_offscreen(&camera(), &target);
            assert!(waiting.instances > 0, "{case}: the level goes on drawing");
            assert_eq!(waiting.pipelines_created, 0, "{case}: as it was");
            // The player moves the window meanwhile: the waiting options
            // show it as they apply.
            renderer.adopt_window_mode(WindowMode::Fullscreen);

            assert!(renderer.settle_prepared().is_empty());
            assert_eq!(
                renderer.settings_readout().effective,
                // As a renderer made under `to` draws on this adapter.
                RendererSettingsDescriptor {
                    window_mode: WindowMode::Fullscreen,
                    ..Renderer::new(
                        &gpu,
                        RendererOptions {
                            settings: to,
                            ..RendererOptions::default()
                        }
                    )
                    .settings_readout()
                    .effective
                },
                "{case}"
            );
            let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
            assert_eq!(
                renderer.samples() != samples,
                from.antialiasing != to.antialiasing,
                "{case}"
            );
            // The first temporal frame still makes the sky's motion
            // pipeline (`Layouts::prepare_sky_motion`), one small pipeline
            // per motion target, as any level's first temporal frame does.
            // `made` counts the world's and the casters', which none makes.
            let before = made(&renderer);
            for frame in ["first", "second"] {
                let drawn = renderer.render_offscreen(&camera(), &target);
                assert!(drawn.instances > 0, "{case}: the level draws");
                assert_eq!(made(&renderer), before, "{case}: {frame} frame");
            }
        }
    }

    /// Under traced sun shadows, a world sun published after the level
    /// names the world's traced target after its variants are known: the
    /// workers fill it, the sun's shadows draw as cascades until they are
    /// in, then traced, and no frame makes a world pipeline.
    #[test]
    fn a_sun_published_after_the_level_is_traced_once_its_target_is_filled() {
        let (_turn, gpu) = crate::gpu::test_device::to_trace();
        if let Some((refusal, _)) = crate::ray_scene::refusal(&gpu) {
            eprintln!("this device traces no rays ({refusal:?}): nothing to fill");
            return;
        }
        let settings = RendererSettingsDescriptor {
            shadows: true,
            ray_traced_shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        };
        let world_pipelines = |renderer: &Renderer| {
            renderer
                .pipelines
                .iter()
                .map(|set| set.world.len())
                .sum::<usize>()
        };
        let mut renderer = Renderer::new(
            &gpu,
            RendererOptions {
                settings,
                ..RendererOptions::default()
            },
        );
        renderer.name_world_targets();
        renderer.set_preparation_batch(1);
        assert!(renderer.apply(&level(), &NoResources).is_empty());
        renderer.name_world_targets();
        assert!(renderer.settle_prepared().is_empty());
        let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
        renderer.render_offscreen(&camera(), &target);
        assert!(!renderer.pipelines.iter().any(|set| set.target.ray_shadows));

        renderer.set_preparation_batch(2);
        let sun = RenderFrameDiff { ops: vec![sun()] };
        assert!(renderer.apply(&sun, &NoResources).is_empty());
        renderer.name_world_targets();
        assert!(renderer.pipelines.iter().any(|set| set.target.ray_shadows));
        let made = world_pipelines(&renderer);
        assert!(
            renderer.preparation_readout().pending > 0,
            "the workers fill it"
        );
        renderer.render_offscreen(&camera(), &target);
        assert!(renderer.ray_sun_toward.is_none(), "cascades meanwhile");
        assert_eq!(world_pipelines(&renderer), made);

        assert!(renderer.settle_prepared().is_empty());
        let made = world_pipelines(&renderer);
        for frame in ["first", "second"] {
            renderer.render_offscreen(&camera(), &target);
            assert!(renderer.ray_sun_toward.is_some(), "{frame} frame: traced");
            assert_eq!(world_pipelines(&renderer), made, "{frame} frame");
        }
    }

    /// Settings that average more samples, or draw the clouds another way,
    /// come in with the finish and the clouds they draw with made.
    #[test]
    fn other_settings_come_with_their_finish_and_clouds_made() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let temporal = RendererSettingsDescriptor {
            antialiasing: Antialiasing::Temporal,
            volumetric_clouds: render_model::VolumetricCloudsQuality::Low,
            ..RendererSettingsDescriptor::DEFAULT
        };
        let options = RendererOptions {
            settings: temporal,
            ..RendererOptions::default()
        };
        let mut renderer = Renderer::new(&gpu, options);
        let call = |renderer: &mut Renderer, op: RenderDiff| {
            let mut ops = level().ops;
            ops.push(op);
            if renderer.draws_parts() {
                ops.drain(..ops.len() - 1);
            }
            renderer.name_world_targets();
            assert!(renderer
                .apply(&RenderFrameDiff { ops }, &NoResources)
                .is_empty());
            assert!(renderer.settle_prepared().is_empty());
        };
        let made = |renderer: &Renderer| {
            let clouds = [Background::Clouds, Background::MarchedClouds].map(|part| {
                let made = |set: &&Pipelines| set.background_made(part);
                renderer.pipelines.iter().filter(made).count()
            });
            (renderer.finish.count(), clouds)
        };
        let draw = |renderer: &mut Renderer| {
            let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
            renderer.render_offscreen(&camera(), &target);
        };
        let clouds = RenderDiff::Environment(EnvironmentOp::SetClouds {
            clouds: Some(render_model::CloudsDescriptor {
                coverage: 0.5,
                ..Default::default()
            }),
        });
        call(&mut renderer, clouds);
        draw(&mut renderer);
        let first = made(&renderer);
        let settings = RendererSettingsDescriptor::DEFAULT;
        call(
            &mut renderer,
            RenderDiff::Environment(EnvironmentOp::SetRendererSettings { settings }),
        );
        assert_eq!(
            renderer.options.settings.antialiasing,
            settings.antialiasing
        );
        let ahead = made(&renderer);
        assert!(ahead.0 > first.0, "the finish of more samples: {ahead:?}");
        assert!(ahead.1[0] > 0, "the flat clouds: {ahead:?}");
        draw(&mut renderer);
        assert_eq!(made(&renderer), ahead, "a frame made one");
    }

    /// A sun that comes to a level already drawn outdoors, and one that goes
    /// as the settings the product asks for with that wait for their
    /// pipelines, draw with those there are: no frame makes one, whatever
    /// else rays trace.
    #[test]
    fn a_sun_that_comes_or_goes_under_traced_settings_makes_no_pipeline_in_a_frame() {
        let (_turn, gpu) = crate::gpu::test_device::to_trace();
        if let Some((refusal, _)) = crate::ray_scene::refusal(&gpu) {
            eprintln!("this device traces no rays ({refusal:?}): nothing to fill");
            return;
        }
        let shadows = RendererSettingsDescriptor {
            shadows: true,
            ray_traced_shadows: true,
            antialiasing: Antialiasing::Temporal,
            ..RendererSettingsDescriptor::DEFAULT
        };
        let all = RendererSettingsDescriptor {
            ray_traced_direct_light: true,
            ray_traced_reflections: true,
            ..shadows
        };
        let world_pipelines = |renderer: &Renderer| {
            (renderer.pipelines.iter())
                .map(|set| set.world.len())
                .sum::<usize>()
        };
        let wet = RenderDiff::Environment(EnvironmentOp::SetWetness {
            wetness: Some(render_model::WetnessDescriptor {
                wetness: 0.5,
                puddles: 0.0,
                frozen: 0.0,
            }),
        });
        let cases = [
            ("shadows", shadows, false),
            ("shadows, a sun from the start", shadows, true),
            ("all light", all, false),
            ("all light, a sun from the start", all, true),
        ];
        for (case, settings, early) in cases {
            let mut renderer = Renderer::new(
                &gpu,
                RendererOptions {
                    settings,
                    ..RendererOptions::default()
                },
            );
            let mut batch = 0;
            let mut change = |renderer: &mut Renderer, ops: Vec<RenderDiff>, what: &str| {
                batch += 1;
                renderer.name_world_targets();
                renderer.set_preparation_batch(batch);
                let ops = RenderFrameDiff { ops };
                assert!(renderer.apply(&ops, &NoResources).is_empty());
                renderer.name_world_targets();
                for frame in ["meanwhile", "then"] {
                    let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
                    let made = world_pipelines(renderer);
                    let drawn = renderer.render_offscreen(&camera(), &target);
                    if batch > 1 || frame == "then" {
                        assert!(drawn.instances > 0, "{case}, {what}, {frame}: it draws");
                    }
                    assert_eq!(world_pipelines(renderer), made, "{case}, {what}, {frame}");
                    assert!(renderer.settle_prepared().is_empty());
                }
            };
            let mut ops = level().ops;
            ops.push(wet.clone());
            ops.extend(early.then(sun));
            change(&mut renderer, ops, "the level");
            if !early {
                change(&mut renderer, vec![sun()], "the sun comes");
            }
            assert!(renderer.ray_sun_toward.is_some(), "{case}: it is traced");
            let went = vec![
                RenderDiff::Environment(EnvironmentOp::SetRendererSettings {
                    settings: RendererSettingsDescriptor::DEFAULT,
                }),
                RenderDiff::Destroy {
                    handle: RenderHandle::new(100),
                },
            ];
            change(&mut renderer, went, "the sun goes");
        }
    }

    /// Under traced sun shadows, a sun published hidden under a group
    /// before the level, its hiding already propagated, and shown in the
    /// level's batch: naming reads the sun as the next frame will place it,
    /// so the batch makes the traced target's variants and the level's first
    /// frame traces the sun and makes no world pipeline.
    #[test]
    fn a_hidden_sun_shown_in_the_levels_batch_is_traced_in_its_first_frame() {
        let (_turn, gpu) = crate::gpu::test_device::to_trace();
        if let Some((refusal, _)) = crate::ray_scene::refusal(&gpu) {
            eprintln!("this device traces no rays ({refusal:?}): nothing to name");
            return;
        }
        let settings = RendererSettingsDescriptor {
            shadows: true,
            ray_traced_shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        };
        let world_pipelines = |renderer: &Renderer| {
            renderer
                .pipelines
                .iter()
                .map(|set| set.world.len())
                .sum::<usize>()
        };
        let group = RenderHandle::new(99);
        let mut renderer = Renderer::new(
            &gpu,
            RendererOptions {
                settings,
                ..RendererOptions::default()
            },
        );
        renderer.name_world_targets();
        let mut hidden = RenderNode::new(Geometry::Group);
        hidden.visible = false;
        let RenderDiff::CreateLight { handle, light, .. } = sun() else {
            unreachable!("a light");
        };
        let before = RenderFrameDiff {
            ops: vec![
                RenderDiff::Create {
                    handle: group,
                    parent: None,
                    node: hidden,
                },
                RenderDiff::CreateLight {
                    handle,
                    parent: Some(group),
                    light,
                },
            ],
        };
        // Its hiding propagated before any naming reads it.
        assert!(renderer.apply(&before, &NoResources).is_empty());
        renderer.advance_undrawn();
        assert!(!renderer.pipelines.iter().any(|set| set.target.ray_shadows));

        renderer.set_preparation_batch(1);
        let mut level = level();
        level.ops.push(RenderDiff::Update {
            handle: group,
            transform: None,
            material: None,
            visible: Some(true),
            metadata: None,
        });
        assert!(renderer.apply(&level, &NoResources).is_empty());
        renderer.name_world_targets();
        assert!(renderer.pipelines.iter().any(|set| set.target.ray_shadows));
        assert!(renderer.settle_prepared().is_empty());
        let made = world_pipelines(&renderer);
        let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
        let drawn = renderer.render_offscreen(&camera(), &target);
        assert!(drawn.instances > 0, "the level draws");
        assert!(renderer.ray_sun_toward.is_some(), "traced at once");
        assert_eq!(world_pipelines(&renderer), made, "no world pipeline made");
    }

    /// A sea's layer is a target that traced light waits for, and there is
    /// none before the sea first draws. The frame that makes the sea names
    /// it, so light is traced once the workers have filled it, though no
    /// change is applied after that frame.
    #[test]
    fn light_is_traced_over_a_sea_with_no_change_after_its_first_frame() {
        use svc_ocean::{Sea, SeaConditions, SeaState};
        let (_turn, gpu) = crate::gpu::test_device::to_trace();
        if let Some((refusal, _)) = crate::ray_scene::refusal(&gpu) {
            eprintln!("this device traces no rays ({refusal:?}): nothing to fill");
            return;
        }
        let mut renderer = Renderer::new(
            &gpu,
            RendererOptions {
                settings: RendererSettingsDescriptor {
                    shadows: true,
                    ray_traced_direct_light: true,
                    ..RendererSettingsDescriptor::DEFAULT
                },
                ..RendererOptions::default()
            },
        );
        renderer.name_world_targets();
        let mut level = level();
        level.ops.push(sun());
        level
            .ops
            .push(RenderDiff::Environment(EnvironmentOp::SetOcean {
                ocean: Some(render_model::OceanDescriptor {
                    sea: SeaState::new(
                        Sea {
                            seed: 11,
                            depth: 12.0,
                        },
                        SeaConditions::sheltered_bay(),
                    ),
                    coming: Vec::new(),
                    epoch: 0.0,
                    anchor: [0.0; 3],
                    look: render_model::OceanLook::default(),
                }),
            }));
        assert!(renderer.apply(&level, &NoResources).is_empty());
        renderer.name_world_targets();
        renderer.end_call();
        // Until the workers have made what traces, and the sea, a frame draws
        // without and makes neither itself (`slow_passes.rs`).
        let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
        renderer.render_offscreen(&camera(), &target);
        assert!(!renderer.traces_direct, "shadow maps light it meanwhile");
        assert_eq!(renderer.slow_passes.count(), 0, "a frame made one");
        assert!(renderer.settle_prepared().is_empty());
        let made = renderer.slow_passes.count();
        renderer.render_offscreen(&camera(), &target);
        assert!(renderer.settle_prepared().is_empty());
        renderer.render_offscreen(&camera(), &target);
        assert!(renderer.ocean.is_some(), "the sea draws");
        assert!(renderer.traces_direct, "rays bring the light");
        assert_eq!(renderer.slow_passes.count(), made, "all were asked ahead");
    }

    /// The first particle that is lit does not hold a frame up for the rays of
    /// its shadow, which workers make.
    #[test]
    fn a_frame_with_the_first_lit_particle_does_not_make_what_shades_it() {
        use crate::slow_passes::SlowPass;
        use render_presentation::{
            ParticleAnchor, ParticleBlendMode, ParticleColorKey, ParticleEmitterDescriptor,
            ParticleEmitterHandle, ParticleProjectionOp, ParticleScalarKey, ParticleSizeMode,
            ParticleVisual, PresentationFrameDiff, PresentationOp, PresentationOpMeta,
        };
        let (_turn, gpu) = crate::gpu::test_device::to_trace();
        if let Some((refusal, _)) = crate::ray_scene::refusal(&gpu) {
            eprintln!("this device traces no rays ({refusal:?}): nothing to shade with");
            return;
        }
        let mut renderer = Renderer::new(
            &gpu,
            RendererOptions {
                settings: RendererSettingsDescriptor {
                    shadows: true,
                    ray_traced_shadows: true,
                    ..RendererSettingsDescriptor::DEFAULT
                },
                ..RendererOptions::default()
            },
        );
        renderer.name_world_targets();
        let mut level = level();
        level.ops.push(sun());
        assert!(renderer.apply(&level, &NoResources).is_empty());
        renderer.name_world_targets();
        renderer.end_call();
        let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
        for _ in 0..3 {
            assert!(renderer.settle_prepared().is_empty());
            renderer.render_offscreen(&camera(), &target);
        }
        let made = |renderer: &Renderer| renderer.slow_passes.get(SlowPass::Particles).is_some();
        assert!(!made(&renderer), "nothing is lit by it yet");
        let curve = |value| vec![ParticleScalarKey { age: 0.0, value }];
        let descriptor = ParticleEmitterDescriptor {
            anchor: ParticleAnchor::World {
                position: [0.0, 1.0, -4.0],
            },
            visual: ParticleVisual::Cube,
            size_mode: ParticleSizeMode::World,
            blend: ParticleBlendMode::Alpha,
            softness_metres: 0.0,
            lit: true,
            rate_per_second: 0.0,
            burst_count: 1,
            lifetime_seconds: [1000.0; 2],
            velocity_min: [0.0; 3],
            velocity_max: [0.0; 3],
            acceleration: [0.0; 3],
            size_curve: curve(1.0),
            color_curve: vec![ParticleColorKey {
                age: 0.0,
                color: [1.0; 4],
            }],
            flipbook_frames_per_second: 0.0,
            seed: 5,
            max_particles: 1,
            visible: true,
            collision: None,
            backdrop: false,
            motion: Default::default(),
        };
        let op = PresentationOp::Particle {
            meta: PresentationOpMeta::new(1),
            op: ParticleProjectionOp::Create {
                handle: ParticleEmitterHandle::new(1),
                descriptor,
            },
        };
        let ops = PresentationFrameDiff::from_ops(vec![op]);
        let issues = renderer.apply_presentation(&ops, &NoResources, &|_| None);
        assert!(issues.is_empty(), "{issues:?}");
        renderer.advance_effects(0.01, &|_| None);
        renderer.render_offscreen(&camera(), &target);
        assert!(!made(&renderer), "a frame made it");
        assert!(renderer.settle_prepared().is_empty());
        assert!(made(&renderer), "the frame asked for it");
        renderer.render_offscreen(&camera(), &target);
        assert!(
            renderer.ray_particles.is_some(),
            "and the next shades by it"
        );
    }

    /// The passes whose rays to the sun ask for coloured glass are made once a
    /// material is defined that colours it, not in the frame that shows the
    /// first pane. A scene with no such material has none.
    #[test]
    fn a_pane_is_traced_with_what_was_made_as_its_glass_was_defined() {
        use crate::slow_passes::SlowPass;
        let (_turn, gpu) = crate::gpu::test_device::to_trace();
        if let Some((refusal, _)) = crate::ray_scene::refusal(&gpu) {
            eprintln!("this device traces no rays ({refusal:?}): nothing to fill");
            return;
        }
        let mut renderer = Renderer::new(
            &gpu,
            RendererOptions {
                settings: RendererSettingsDescriptor {
                    shadows: true,
                    ray_traced_direct_light: true,
                    ..RendererSettingsDescriptor::DEFAULT
                },
                ..RendererOptions::default()
            },
        );
        let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
        let call = |renderer: &mut Renderer, ops: Vec<RenderDiff>| {
            renderer.name_world_targets();
            let ops = RenderFrameDiff { ops };
            assert!(renderer.apply(&ops, &NoResources).is_empty());
            renderer.name_world_targets();
            renderer.end_call();
            assert!(renderer.settle_prepared().is_empty());
        };
        let mut ops = level().ops;
        ops.push(sun());
        call(&mut renderer, ops);
        renderer.render_offscreen(&camera(), &target);
        assert!(renderer.settle_prepared().is_empty());
        let made = |renderer: &Renderer, glass| {
            (renderer.slow_passes.get(SlowPass::Lamps(glass))).is_some()
        };
        assert_eq!(
            [false, true].map(|glass| made(&renderer, glass)),
            [true, false]
        );

        let mut glass = material(render_model::MaterialAlphaModeDescriptor::Blend);
        glass.shadow_transmission = [0.9, 0.1, 0.1];
        call(
            &mut renderer,
            vec![RenderDiff::DefineMaterial { material: glass }],
        );
        assert!(made(&renderer, true), "made before there is a pane");
        assert!(!renderer.glass_in_sun());

        let count = renderer.slow_passes.count();
        let pane = static_mesh("pane", card(false), "material", false);
        call(&mut renderer, vec![pane, instance(200, "pane")]);
        renderer.render_offscreen(&camera(), &target);
        // What blends draws into a target of its own, which the next call
        // names; shadow maps light the world until the workers have filled it.
        call(&mut renderer, Vec::new());
        renderer.render_offscreen(&camera(), &target);
        assert!(renderer.glass_in_sun(), "the pane is there");
        assert!(renderer.traces_direct);
        assert_eq!(
            renderer.slow_passes.count(),
            count,
            "a frame asked for more"
        );
    }

    /// The same of the paths of light that go by what the wind bows, which a
    /// frame is the first to ask for.
    #[test]
    fn a_pane_beside_what_bows_is_traced_with_what_was_made_as_its_glass_was_defined() {
        use crate::slow_passes::SlowPass;
        use render_model::{EnvironmentOp, MaterialWindDescriptor, WindDescriptor};
        let (_turn, gpu) = crate::gpu::test_device::to_trace();
        if let Some((refusal, _)) = crate::ray_scene::refusal(&gpu) {
            eprintln!("this device traces no rays ({refusal:?}): nothing to fill");
            return;
        }
        let mut renderer = Renderer::new(
            &gpu,
            RendererOptions {
                settings: RendererSettingsDescriptor {
                    shadows: true,
                    antialiasing: Antialiasing::Temporal,
                    global_illumination: render_model::GlobalIllumination::RayTraced,
                    ..RendererSettingsDescriptor::DEFAULT
                },
                ..RendererOptions::default()
            },
        );
        renderer.set_ray_gi_without_denoiser(true);
        let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
        let call = |renderer: &mut Renderer, ops: Vec<RenderDiff>| {
            renderer.name_world_targets();
            let ops = RenderFrameDiff { ops };
            assert!(renderer.apply(&ops, &NoResources).is_empty());
            renderer.name_world_targets();
            renderer.end_call();
            assert!(renderer.settle_prepared().is_empty());
        };
        let made = |renderer: &Renderer| {
            [false, true]
                .map(|glass| (renderer.slow_passes.get(SlowPass::BowedPaths(glass))).is_some())
        };
        let mut leaf = material(render_model::MaterialAlphaModeDescriptor::Opaque);
        leaf.id = "leaf".to_owned();
        leaf.wind = Some(MaterialWindDescriptor {
            bend: 0.3,
            flutter: 0.0,
            bow: 0.5,
        });
        let wind = WindDescriptor {
            direction: [1.0, 0.0],
            strength: 1.0,
            gust: 0.0,
        };
        let mut ops = level().ops;
        ops.extend([
            sun(),
            RenderDiff::Environment(EnvironmentOp::SetWind { wind: Some(wind) }),
            RenderDiff::DefineMaterial { material: leaf },
            static_mesh("leaf", card(false), "leaf", false),
            instance(200, "leaf"),
        ]);
        call(&mut renderer, ops);
        for _ in 0..4 {
            renderer.render_offscreen(&camera(), &target);
            assert!(renderer.settle_prepared().is_empty());
            call(&mut renderer, Vec::new());
        }
        assert_eq!(made(&renderer), [true, false]);

        let mut glass = material(render_model::MaterialAlphaModeDescriptor::Blend);
        glass.shadow_transmission = [0.9, 0.1, 0.1];
        call(
            &mut renderer,
            vec![RenderDiff::DefineMaterial { material: glass }],
        );
        assert_eq!(made(&renderer), [true; 2], "made before there is a pane");
        assert!(!renderer.glass_in_sun());
    }

    /// An object that draws stays in the picture as it was when a change
    /// brings it a variant not made yet, and no frame makes that: a driver may
    /// take half a minute for one.
    #[test]
    fn an_object_that_draws_stays_as_it_was_until_the_variant_a_change_brings_is_made() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut renderer = Renderer::new(&gpu, RendererOptions::default());
        renderer.name_world_targets();
        let cube = |handle| RenderDiff::Create {
            handle: RenderHandle::new(handle),
            parent: None,
            node: RenderNode::new(Geometry::Cube),
        };
        let wireframe = |handle| RenderDiff::Update {
            handle: RenderHandle::new(handle),
            transform: None,
            material: Some(Material {
                wireframe: true,
                ..Material::DEFAULT
            }),
            visible: None,
            metadata: None,
        };
        let apply = |renderer: &mut Renderer, ops| {
            let frame = RenderFrameDiff { ops };
            assert!(renderer.apply(&frame, &NoResources).is_empty());
        };
        apply(&mut renderer, vec![cube(1)]);
        assert!(renderer.settle_prepared().is_empty());
        let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
        assert!(renderer.render_offscreen(&camera(), &target).instances > 0);

        apply(&mut renderer, vec![wireframe(1)]);
        assert_eq!(renderer.preparation_readout().pending, 1);
        assert_eq!(renderer.waiting_for_variants.len(), 1);
        let meanwhile = renderer.render_offscreen(&camera(), &target);
        assert!(meanwhile.instances > 0, "the cube draws its sides");
        assert_eq!(meanwhile.pipelines_created, 0);

        assert!(renderer.settle_prepared().is_empty());
        assert!(renderer.waiting_for_variants.is_empty());
        let changed = renderer.render_offscreen(&camera(), &target);
        assert!(changed.instances > 0, "it draws its edges");
        assert_eq!(changed.pipelines_created, 0);
    }

    /// A renderer whose targets nobody named (a capture's) draws a level as
    /// it is applied, making its pipelines in its first frame, and a setting changed after it drew takes effect at
    /// once and makes the new target's as that first draws.
    #[test]
    fn a_target_not_named_makes_its_pipelines_as_it_first_draws() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut renderer = Renderer::new(&gpu, RendererOptions::default());
        assert!(renderer.apply(&level(), &NoResources).is_empty());
        assert!(renderer.settle_prepared().is_empty());
        let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
        let first = renderer.render_offscreen(&camera(), &target);
        assert!(first.instances > 0);
        assert!(first.pipelines_created > 0);
        assert_eq!(
            renderer
                .render_offscreen(&camera(), &target)
                .pipelines_created,
            0
        );
        let single = OffscreenTarget::new(&gpu, 128, 72, 1);
        let other = renderer.render_offscreen(&camera(), &single);
        assert!(other.instances > 0);
        assert!(other.pipelines_created > 0);
    }

    /// An entity's node made again under a new handle, as an appearance
    /// that cannot change in place is, stands in for the node that drew:
    /// it does not wait for a variant not yet made. Another entity's
    /// node, made in the same frame, waits for its own.
    #[test]
    fn an_entity_made_again_under_a_new_handle_stays_in_the_picture() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut renderer = Renderer::new(&gpu, RendererOptions::default());
        renderer.name_world_targets();
        let made = |handle, entity, material| RenderDiff::Create {
            handle: RenderHandle::new(handle),
            parent: None,
            node: RenderNode {
                material,
                metadata: RenderMetadata {
                    source_entity: Some(entity),
                    ..RenderMetadata::default()
                },
                ..RenderNode::new(Geometry::Cube)
            },
        };
        let apply = |renderer: &mut Renderer, ops| {
            let frame = RenderFrameDiff { ops };
            assert!(renderer.apply(&frame, &NoResources).is_empty());
        };
        let solid = Material::DEFAULT;
        apply(&mut renderer, vec![made(1, 7, solid)]);
        assert!(renderer.settle_prepared().is_empty());
        let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
        let one = renderer.render_offscreen(&camera(), &target).instances;
        assert!(one > 0);

        let edges = Material {
            wireframe: true,
            ..solid
        };
        let glass = Material {
            color: [1.0, 1.0, 1.0, 0.5],
            ..solid
        };
        apply(
            &mut renderer,
            vec![
                RenderDiff::Destroy {
                    handle: RenderHandle::new(1),
                },
                made(2, 7, edges),
                made(3, 8, glass),
            ],
        );
        assert!(renderer.preparation_readout().pending > 0, "the new one");
        let replaced = renderer.render_offscreen(&camera(), &target);
        assert_eq!(replaced.instances, one, "the entity stays in the picture");
        assert!(renderer.settle_prepared().is_empty());
        let both = renderer.render_offscreen(&camera(), &target);
        assert_eq!(both.instances, 2 * one);
    }

    /// A voxel chunk's node is made as a primitive and given its mesh
    /// after: the mesh is what it first draws, so it waits for a variant
    /// not made yet as a new object does. A later mesh under it does not.
    #[test]
    fn a_nodes_first_mesh_waits_as_a_new_object_and_a_later_one_does_not() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut renderer = Renderer::new(&gpu, RendererOptions::default());
        renderer.name_world_targets();
        let apply = |renderer: &mut Renderer, ops| {
            let frame = RenderFrameDiff { ops };
            assert!(renderer.apply(&frame, &NoResources).is_empty());
        };
        let node = |handle| RenderDiff::Create {
            handle: RenderHandle::new(handle),
            parent: None,
            node: RenderNode::new(Geometry::Cube),
        };
        let mesh = |handle, occluded| RenderDiff::ReplaceMeshPayload {
            handle: RenderHandle::new(handle),
            payload: card(occluded),
        };
        // The plain variant, made for a chunk already there.
        apply(&mut renderer, vec![node(1), mesh(1, false)]);
        assert!(renderer.settle_prepared().is_empty());
        let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
        let one = renderer.render_offscreen(&camera(), &target).instances;
        assert!(one > 0);

        // A new chunk, in one frame and across two: its stand-in drew
        // nothing of it, and its mesh's variant is the workers' to make.
        apply(&mut renderer, vec![node(2)]);
        apply(&mut renderer, vec![mesh(2, true)]);
        assert!(renderer.preparation_readout().pending > 0);
        let waiting = renderer.render_offscreen(&camera(), &target);
        assert_eq!(waiting.instances, one, "the new chunk waits");
        assert_eq!(waiting.pipelines_created, 0);
        assert!(renderer.settle_prepared().is_empty());
        let both = renderer.render_offscreen(&camera(), &target);
        assert_eq!(both.instances, 2 * one);
        assert_eq!(both.pipelines_created, 0);

        // The first chunk meshed again with the other variant: it draws.
        apply(&mut renderer, vec![mesh(1, true)]);
        assert_eq!(renderer.preparation_readout().pending, 0);
        let again = renderer.render_offscreen(&camera(), &target);
        assert_eq!(again.instances, 2 * one);
    }

    /// A piece that broke off a drawn body, and a body taken out of a scene,
    /// were on the screen in the frame before: whichever way they draw now,
    /// they do not wait for a variant not made yet, as another new body does.
    #[test]
    fn a_voxel_body_in_place_of_what_drew_stays_in_the_picture() {
        use core_space::ChunkDims;
        use core_voxel::VoxelValue;
        use engine_spatial::{SurfaceMeshOptions, VoxelBodies, VoxelBody, VoxelBodyId};
        use render_model::InPlaceOf;
        use render_projection::{VoxelBodyDrawing, VoxelBodyDrawings, VoxelBodyLook};

        const SLOT: u16 = 1;
        struct Bodies {
            all: VoxelBodies,
            drawn: VoxelBodyDrawings,
        }
        impl Bodies {
            /// A new body of 8 cells a side, drawn as a volume or as a mesh.
            fn show(
                &mut self,
                way: VoxelBodyDrawing,
                in_place_of: Option<InPlaceOf>,
            ) -> (VoxelBodyId, Vec<RenderDiff>) {
                let look = VoxelBodyLook {
                    materials: [(SLOT, "material".to_owned())].into(),
                    corner_occlusion: 1.0,
                    ..VoxelBodyLook::default()
                };
                let dims = ChunkDims::cubic(8).unwrap();
                let body = VoxelBody::new(dims, 0.1, &[VoxelValue::solid_raw(SLOT); 512]);
                let id = self.all.insert(body.unwrap());
                let body = self.all.get(id).unwrap();
                let mut ops = (self.drawn).show(id, body, look, way, in_place_of, |_| true);
                ops.extend(self.drawn.draw(&self.all, |_| None).unwrap().0);
                (id, ops)
            }
        }
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let ways = [VoxelBodyDrawing::Volume, VoxelBodyDrawing::Meshes];
        for (whole, pieces) in [(ways[0], ways[1]), (ways[1], ways[0])] {
            for from_a_scene in [true, false] {
                let case = format!("{pieces:?}, from a scene: {from_a_scene}");
                let mut renderer = Renderer::new(&gpu, RendererOptions::default());
                renderer.name_world_targets();
                let apply = |renderer: &mut Renderer, ops| {
                    let frame = RenderFrameDiff { ops };
                    assert!(renderer.apply(&frame, &NoResources).is_empty(), "{case}");
                };
                let mut bodies = Bodies {
                    all: VoxelBodies::default(),
                    drawn: VoxelBodyDrawings::new("test", 16, SurfaceMeshOptions::default()),
                };
                let opaque = render_model::MaterialAlphaModeDescriptor::Opaque;
                let mut ops = vec![RenderDiff::DefineMaterial {
                    material: material(opaque),
                }];
                let (parent, shown) = bodies.show(whole, None);
                ops.extend(shown);
                apply(&mut renderer, ops);
                assert!(renderer.settle_prepared().is_empty());
                let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
                let one = renderer.render_offscreen(&camera(), &target).instances;
                assert!(one > 0, "{case}");

                let of = match from_a_scene {
                    true => InPlaceOf::Scene,
                    false => InPlaceOf::Node {
                        node: bodies.drawn.handle(parent).unwrap(),
                        offset: [0.0; 3],
                    },
                };
                // Another new body has its variant made by the workers, and the
                // piece does not wait for them.
                let (_, other) = bodies.show(pieces, None);
                apply(&mut renderer, other);
                assert!(renderer.preparation_readout().pending > 0, "{case}");
                let waiting = renderer.render_offscreen(&camera(), &target);
                assert_eq!(waiting.instances, one, "{case}");
                let (_, piece) = bodies.show(pieces, Some(of));
                apply(&mut renderer, piece);
                let broken = renderer.render_offscreen(&camera(), &target);
                assert!(broken.instances >= 2 * one, "{case}");
                assert_eq!(broken.pipelines_created, 0, "{case}");
                assert!(renderer.settle_prepared().is_empty());
                let all = renderer.render_offscreen(&camera(), &target);
                assert_eq!(all.instances, 3 * one, "{case}");
            }
        }
    }

    /// With occlusion culling on, a level's occluder pipelines are made with
    /// its others, before anything has drawn: its first frame makes none, and
    /// what is known and first draws later has its own by then: a creature that
    /// waits out of the picture, the pieces that may break off a voxel volume.
    #[test]
    fn what_may_occlude_has_its_occluder_pipeline_before_it_draws() {
        use crate::batch::Pass;
        use crate::shaders::Features;
        use core_space::ChunkDims;
        use core_voxel::VoxelValue;
        use engine_spatial::{SurfaceMeshOptions, VoxelBodies, VoxelBody};
        use render_projection::{VoxelBodyDrawing, VoxelBodyDrawings, VoxelBodyLook};

        const SIDE: u32 = 12;
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut settings = RendererSettingsDescriptor::DEFAULT;
        settings.occlusion_culling = true;
        let mut renderer = Renderer::new(
            &gpu,
            RendererOptions {
                settings,
                ..RendererOptions::default()
            },
        );
        if !renderer.draws_occluders() {
            return;
        }
        renderer.name_world_targets();

        let mut bodies = VoxelBodies::default();
        let values: Vec<_> = (0..SIDE * SIDE * SIDE)
            .map(|at| VoxelValue::solid_raw(1 + (at % 2) as u16))
            .collect();
        let body = VoxelBody::new(ChunkDims::cubic(SIDE).unwrap(), 0.1, &values);
        let id = bodies.insert(body.unwrap());
        let look = VoxelBodyLook {
            materials: [(1, "material".to_owned()), (2, "glass".to_owned())].into(),
            ..VoxelBodyLook::default()
        };
        let mut drawings = VoxelBodyDrawings::new("test", 4, SurfaceMeshOptions::default());
        let mut ops = level().ops;
        ops.push(RenderDiff::DefineMaterial {
            material: material(render_model::MaterialAlphaModeDescriptor::Opaque),
        });
        ops.push(RenderDiff::DefineMaterial {
            material: render_model::RenderMaterialDescriptor {
                id: "glass".to_owned(),
                ..material(render_model::MaterialAlphaModeDescriptor::Blend)
            },
        });
        let (body, way) = (bodies.get(id).unwrap(), VoxelBodyDrawing::Volume);
        ops.extend(drawings.show(id, body, look, way, None, |_| true));
        assert!(renderer
            .apply(&RenderFrameDiff { ops }, &NoResources)
            .is_empty());
        assert!(renderer.settle_prepared().is_empty());

        let samples = renderer.samples();
        let occluding: Vec<_> = (renderer.layouts.variants.known.iter())
            .filter(|((features, pass), noted)| {
                *pass < Pass::Lines
                    && **noted & ViewLayer::World.bit() != 0
                    && crate::frame::occludes(*features)
            })
            .map(|((features, pass), _)| (features.caster(), *pass, samples))
            .collect();
        let volumes = |(features, ..): &&(Features, Pass, u32)| features.contains(Features::VOLUME);
        let known = occluding.iter().filter(volumes).count();
        assert!(known > 1, "the volume's, and of its pieces with no glass");
        for pipeline in &occluding {
            let made = &renderer.layouts.prepass.pipelines;
            assert!(made.contains_key(pipeline), "{pipeline:?}");
        }
        let target = OffscreenTarget::new(&gpu, 128, 72, samples);
        let first = renderer.render_offscreen(&camera(), &target);
        assert!(first.instances > 0);
        assert_eq!(first.pipelines_created, 0);
    }

    /// The meshes made for a volume at rest come a block a frame, out of sight:
    /// the volume draws until the last, and then they do, with no frame of
    /// neither though no variant of theirs was made before.
    #[test]
    fn a_volume_draws_until_the_meshes_made_for_it_do() {
        use core_space::ChunkDims;
        use core_voxel::VoxelValue;
        use engine_spatial::{SurfaceMeshOptions, VoxelBodies, VoxelBody};
        use render_projection::{
            VoxelBodyConditions, VoxelBodyDrawing, VoxelBodyDrawings, VoxelBodyLook,
            VoxelBodyMeshReadout,
        };

        const SIDE: u32 = 12;
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut renderer = Renderer::new(&gpu, RendererOptions::default());
        renderer.name_world_targets();
        let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
        let mut bodies = VoxelBodies::default();
        let values = vec![VoxelValue::solid_raw(1); (SIDE * SIDE * SIDE) as usize];
        let body = VoxelBody::new(ChunkDims::cubic(SIDE).unwrap(), 0.1, &values);
        let id = bodies.insert(body.unwrap());
        let look = VoxelBodyLook {
            materials: [(1, "material".to_owned())].into(),
            corner_occlusion: 1.0,
            ..VoxelBodyLook::default()
        };
        let mut drawings = VoxelBodyDrawings::new("test", 4, SurfaceMeshOptions::default());
        let (body, way) = (bodies.get(id).unwrap(), VoxelBodyDrawing::Automatic);
        let mut ops = vec![RenderDiff::DefineMaterial {
            material: material(render_model::MaterialAlphaModeDescriptor::Opaque),
        }];
        ops.extend(drawings.show(id, body, look, way, None, |_| true));
        renderer.apply(&RenderFrameDiff { ops }, &NoResources);
        assert!(renderer.settle_prepared().is_empty());
        let mut built = 0;
        while drawings.is_meshed(id) == Some(false) {
            let conditions = VoxelBodyConditions {
                scene: None,
                backdrop: None,
                by_volumes: &|_| true,
                asleep: &|_| true,
                more: &mut |_| false,
            };
            let (mut ops, mut readout) = (Vec::new(), VoxelBodyMeshReadout::default());
            (drawings.choose(&bodies, |_| None, conditions, &mut ops, &mut readout)).unwrap();
            built += readout.published_meshes;
            assert!(renderer
                .apply(&RenderFrameDiff { ops }, &NoResources)
                .is_empty());
            let drawn = renderer.render_offscreen(&camera(), &target);
            assert!(drawn.instances > 0, "after {built} blocks");
            assert_eq!(renderer.preparation_readout().pending, 0);
        }
        // All 27 blocks but the one in the middle.
        assert_eq!(built, 26);
    }

    /// A body drawn as meshes that is moved becomes a volume, whose shaders
    /// nothing drew with before: they are made by the workers, and until then
    /// its meshes are in every picture, where the body is. One cut meanwhile shows the cut at once.
    #[test]
    fn a_moved_bodys_meshes_draw_until_its_volume_does() {
        use core_space::{ChunkDims, LocalVoxelCoord, WorldPos};
        use core_voxel::VoxelValue;
        use engine_spatial::{
            SurfaceMeshOptions, VoxelBodies, VoxelBody, VoxelBodyPlan, VoxelBodyPose,
        };
        use render_projection::{
            VoxelBodyConditions, VoxelBodyDrawing, VoxelBodyDrawings, VoxelBodyLook,
            VoxelBodyMeshReadout,
        };

        const SIDE: u32 = 24;
        let (_turn, gpu) = crate::gpu::test_device::shared();
        for cut in [false, true] {
            let mut settings = RendererSettingsDescriptor::DEFAULT;
            settings.shadows = true;
            let options = RendererOptions {
                settings,
                ..RendererOptions::default()
            };
            let mut renderer = Renderer::new(&gpu, options);
            renderer.name_world_targets();
            let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
            let mut bodies = VoxelBodies::default();
            let values = vec![VoxelValue::solid_raw(1); (SIDE * SIDE * SIDE) as usize];
            let body = VoxelBody::new(ChunkDims::cubic(SIDE).unwrap(), 0.04, &values);
            let id = bodies.insert(body.unwrap());
            let look = VoxelBodyLook {
                materials: [(1, "material".to_owned())].into(),
                ..VoxelBodyLook::default()
            };
            let mut drawings = VoxelBodyDrawings::new("test", 8, SurfaceMeshOptions::default());
            // As one that only meshes show, until volumes are drawn.
            drawings.draw_volumes(false);
            let way = VoxelBodyDrawing::Automatic;
            let mut ops = vec![
                sun(),
                RenderDiff::DefineMaterial {
                    material: material(render_model::MaterialAlphaModeDescriptor::Opaque),
                },
            ];
            ops.extend(drawings.show(id, bodies.get(id).unwrap(), look, way, None, |_| true));
            let call = |renderer: &mut Renderer,
                        drawings: &mut VoxelBodyDrawings,
                        bodies: &VoxelBodies,
                        mut ops: Vec<RenderDiff>| {
                let conditions = VoxelBodyConditions {
                    scene: None,
                    backdrop: None,
                    by_volumes: &|_| true,
                    asleep: &|_| false,
                    more: &mut |_| true,
                };
                let mut readout = VoxelBodyMeshReadout::default();
                (drawings.choose(bodies, |_| None, conditions, &mut ops, &mut readout)).unwrap();
                ops.extend(drawings.draw(bodies, |_| None).unwrap().0);
                assert!(renderer
                    .apply(&RenderFrameDiff { ops }, &NoResources)
                    .is_empty());
                let drawn = renderer.render_offscreen(&camera(), &target);
                assert_eq!(drawn.pipelines_created, 0);
                target.read_rgba(&gpu)
            };
            // Where the body's pixels are: how many, and the middle of them.
            let seen = |picture: &[u8]| {
                let pixels = picture.as_chunks::<4>().0;
                let own = |(_, pixel): &(usize, &[u8; 4])| **pixel != pixels[0];
                let across: Vec<_> = (pixels.iter().enumerate())
                    .filter(own)
                    .map(|(at, _)| at % 128)
                    .collect();
                let count = across.len();
                (
                    count as f32,
                    across.iter().sum::<usize>() as f32 / count.max(1) as f32,
                )
            };
            call(&mut renderer, &mut drawings, &bodies, ops);
            assert!(renderer.settle_prepared().is_empty());
            let still = seen(&call(&mut renderer, &mut drawings, &bodies, Vec::new()));
            assert!(still.0 > 0.0);
            assert_eq!(drawings.is_meshed(id), Some(true));

            drawings.draw_volumes(true);
            let place = |bodies: &mut VoxelBodies, drawings: &mut VoxelBodyDrawings, x| {
                let pose = VoxelBodyPose::at(WorldPos::new(x, 0.0, 0.0));
                bodies.get_mut(id).unwrap().set_pose(pose);
                drawings.place(id, pose).collect::<Vec<_>>()
            };
            let mut waiting = still;
            for x in [0.1, 0.2, 0.3] {
                let ops = place(&mut bodies, &mut drawings, x);
                let moved = seen(&call(&mut renderer, &mut drawings, &bodies, ops));
                assert_eq!(drawings.is_meshed(id), Some(false));
                assert!(renderer.preparation_readout().pending > 0);
                assert!((moved.1 - waiting.1).abs() > 1.0, "{moved:?} {waiting:?}");
                waiting = moved;
            }
            if cut {
                let front = (0..SIDE * SIDE * SIDE / 2)
                    .map(|at| LocalVoxelCoord::new(at % SIDE, at / SIDE % SIDE, at / SIDE / SIDE));
                let plan = VoxelBodyPlan {
                    destroyed: front.collect(),
                    ..VoxelBodyPlan::default()
                };
                let edit = bodies.commit(id, &plan).unwrap();
                let ops = drawings.edit(&edit, &bodies);
                waiting = seen(&call(&mut renderer, &mut drawings, &bodies, ops));
            }
            assert!(renderer.settle_prepared().is_empty());
            let volume = seen(&call(&mut renderer, &mut drawings, &bodies, Vec::new()));
            let near = |a: f32, b: f32| (a - b).abs() < 0.03 * a.max(b);
            assert!(near(volume.0, waiting.0), "{volume:?} {waiting:?}");
            assert!(near(volume.1, waiting.1), "{volume:?} {waiting:?}");
            assert!((renderer.tables.nodes.values()).all(|node| node.stand_in.is_none()));
        }
    }

    /// A moving volume that comes to have a cell of a product's shader shows it
    /// in that picture, where the look had the shader made: as meshes, if only
    /// they do, and as the volume it is otherwise. One new to the renderer is
    /// made by the workers, and until then the body draws without it: all of it
    /// is in every picture, whatever other shaders its cells have.
    #[test]
    fn a_volume_that_comes_to_need_a_product_shader_never_leaves_the_picture() {
        use std::collections::BTreeMap;

        use core_space::{ChunkDims, LocalVoxelCoord};
        use core_voxel::VoxelValue;
        use engine_spatial::{SurfaceMeshOptions, VoxelBodies, VoxelBody, VoxelBodyPlan};
        use render_model::{
            MaterialAlphaModeDescriptor, MaterialShaderDescriptor, RenderMaterialDescriptor,
            ShaderDescriptor,
        };
        use render_projection::{
            VoxelBodyConditions, VoxelBodyDrawing, VoxelBodyDrawings, VoxelBodyLook,
            VoxelBodyMeshReadout,
        };

        const SIDE: u32 = 24;
        let green = |id: &str| MaterialShaderDescriptor {
            shader: id.to_owned(),
            parameters: Default::default(),
            textures: [None, None],
            displacement_bound: 0.0,
            skinned: false,
        };
        let named = |id: &str, shader| RenderMaterialDescriptor {
            id: id.to_owned(),
            shader,
            ..material(MaterialAlphaModeDescriptor::Opaque)
        };
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let cases = [
            "scorched",
            "its shader",
            "a new shader",
            "a second shader",
            "a second shader's glass",
        ];
        for (case, by_volumes) in cases
            .into_iter()
            .flat_map(|case| [(case, false), (case, true)])
        {
            let ashen = case.starts_with("a second shader");
            if ashen && !by_volumes {
                // It is meshes already.
                continue;
            }
            let shown = |materials: &BTreeMap<&str, RenderMaterialDescriptor>, id: &str| {
                materials[id].volumes_show(|_| by_volumes)
            };
            let mut materials = BTreeMap::from([
                ("stone", named("stone", None)),
                ("ash", named("ash", Some(green("shader/one")))),
            ]);
            let mut renderer = Renderer::new(&gpu, RendererOptions::default());
            renderer.name_world_targets();
            let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
            let mut bodies = VoxelBodies::default();
            let values: Vec<_> = (0..SIDE * SIDE * SIDE)
                .map(|at| VoxelValue::solid_raw(if ashen && at % SIDE < SIDE / 2 { 2 } else { 1 }))
                .collect();
            let body = VoxelBody::new(ChunkDims::cubic(SIDE).unwrap(), 0.04, &values);
            let id = bodies.insert(body.unwrap());
            let look = VoxelBodyLook {
                materials: [(1, "stone".to_owned()), (2, "ash".to_owned())].into(),
                ..VoxelBodyLook::default()
            };
            let swatch = bodies.insert(look.swatch().unwrap());
            let mut drawings = VoxelBodyDrawings::new("test", 8, SurfaceMeshOptions::default());
            let define = |id: &str| RenderDiff::DefineShader {
                shader: ShaderDescriptor {
                    id: id.to_owned(),
                    path: format!("{id}.wgsl"),
                    source: "#import rusty::types::Surface
#import rusty::finish::finish

fn shade(surface: Surface) -> vec4<f32> {
    return finish(vec4<f32>(0.0, 1.0, 0.0, 1.0), surface.world_position);
}
"
                    .to_owned(),
                    keywords: Vec::new(),
                },
            };
            let mut ops = ["shader/one", "shader/two"].map(define).to_vec();
            ops.extend(
                materials
                    .values()
                    .map(|material| RenderDiff::DefineMaterial {
                        material: material.clone(),
                    }),
            );
            let swatch_way = match by_volumes {
                true => VoxelBodyDrawing::Volume,
                false => VoxelBodyDrawing::Meshes,
            };
            for (id, way) in [(id, VoxelBodyDrawing::Automatic), (swatch, swatch_way)] {
                let (body, look) = (bodies.get(id).unwrap(), look.clone());
                ops.extend(drawings.show(id, body, look, way, None, |id| shown(&materials, id)));
            }
            ops.extend(drawings.set_visible(swatch, false));
            let call = |renderer: &mut Renderer,
                        drawings: &mut VoxelBodyDrawings,
                        bodies: &VoxelBodies,
                        materials: &BTreeMap<&str, RenderMaterialDescriptor>,
                        mut ops: Vec<RenderDiff>| {
                let conditions = VoxelBodyConditions {
                    scene: None,
                    backdrop: None,
                    by_volumes: &|id| shown(materials, id),
                    asleep: &|_| false,
                    more: &mut |_| false,
                };
                let mut readout = VoxelBodyMeshReadout::default();
                let get = |id: &str| materials.get(id);
                (drawings.choose(bodies, get, conditions, &mut ops, &mut readout)).unwrap();
                ops.extend(drawings.draw(bodies, get).unwrap().0);
                assert!(renderer.take_prepared().is_empty());
                let issues = renderer.apply(&RenderFrameDiff { ops }, &NoResources);
                assert!(issues.is_empty(), "{issues:?}");
                renderer.render_offscreen(&camera(), &target);
                let picture = target.read_rgba(&gpu);
                let pixels = picture.as_chunks::<4>().0;
                let is_green = |pixel: &&[u8; 4]| pixel[1] > 100 && pixel[0] < 50;
                let covered = pixels.iter().filter(|&pixel| *pixel != pixels[0]).count();
                (covered, pixels.iter().filter(is_green).count())
            };
            call(&mut renderer, &mut drawings, &bodies, &materials, ops);
            assert!(renderer.settle_prepared().is_empty());
            let (whole, before) = call(
                &mut renderer,
                &mut drawings,
                &bodies,
                &materials,
                Vec::new(),
            );
            assert!(whole > 0 && (before > 0) == ashen);
            assert_eq!(drawings.is_meshed(id), Some(false));

            let mut ops = Vec::new();
            if case == "scorched" {
                let front = (0..SIDE * SIDE)
                    .map(|at| LocalVoxelCoord::new(at % SIDE, at / SIDE, SIDE - 1))
                    .map(|cell| (cell, VoxelValue::solid_raw(2)));
                let plan = VoxelBodyPlan {
                    repainted: front.collect(),
                    ..VoxelBodyPlan::default()
                };
                let edit = bodies.commit(id, &plan).unwrap();
                ops.extend(drawings.edit(&edit, &bodies));
            } else {
                let shader = match case {
                    "its shader" => "shader/one",
                    _ => "shader/two",
                };
                let mut stone = named("stone", Some(green(shader)));
                if case.ends_with("glass") {
                    stone.alpha_mode = MaterialAlphaModeDescriptor::Blend;
                }
                ops.push(RenderDiff::DefineMaterial {
                    material: stone.clone(),
                });
                materials.insert("stone", stone);
            }
            let mut calls = 0;
            loop {
                let (covered, green_pixels) = call(
                    &mut renderer,
                    &mut drawings,
                    &bodies,
                    &materials,
                    std::mem::take(&mut ops),
                );
                assert_eq!(covered, whole, "{case}, call {calls}");
                assert_eq!(drawings.is_meshed(id), Some(!by_volumes));
                if green_pixels > before {
                    break;
                }
                assert!(case.starts_with("a new") || ashen, "{case}");
                calls += 1;
                assert!(calls < 2000, "its shader is made");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    }

    /// Only a part that may cast has a caster pipeline made for it: one in
    /// the viewmodel, or on a node that casts no shadow, gets the pipelines
    /// it draws with and no caster, whether casters are made with the
    /// level (shadows on), when they first draw, or after.
    #[test]
    fn a_part_that_cannot_cast_has_no_caster_pipeline_made() {
        use crate::shaders::Features;
        use render_model::ShadowCasting;
        let (_turn, gpu) = crate::gpu::test_device::shared();
        // The pipelines of the occluded card's variant: the colour ones on
        // the picture's targets, and its casters.
        let occluded = |renderer: &Renderer| {
            let world: usize = renderer
                .pipelines
                .iter()
                .map(|set| {
                    set.world
                        .keys()
                        .filter(|(features, _)| features.contains(Features::VERTEX_OCCLUSION))
                        .count()
                })
                .sum();
            let casters = renderer
                .layouts
                .shadow
                .pipelines
                .keys()
                .filter(|(features, _)| features.contains(Features::VERTEX_OCCLUSION))
                .count();
            (world > 0, casters > 0)
        };
        let cube = |handle| RenderDiff::Create {
            handle: RenderHandle::new(handle),
            parent: None,
            node: RenderNode::new(Geometry::Cube),
        };
        // A node with the occluded card as its mesh.
        let carded = |handle, layer, shadow_casting| {
            [
                RenderDiff::Create {
                    handle: RenderHandle::new(handle),
                    parent: None,
                    node: RenderNode {
                        layer,
                        shadow_casting,
                        ..RenderNode::new(Geometry::Cube)
                    },
                },
                RenderDiff::ReplaceMeshPayload {
                    handle: RenderHandle::new(handle),
                    payload: card(true),
                },
            ]
        };
        let apply = |renderer: &mut Renderer, ops: Vec<RenderDiff>| {
            let frame = RenderFrameDiff { ops };
            assert!(renderer.apply(&frame, &NoResources).is_empty());
            assert!(renderer.preparation_readout().pending > 0);
            assert!(renderer.settle_prepared().is_empty());
        };
        let draws = |renderer: &mut Renderer| {
            let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
            let drawn = renderer.render_offscreen(&camera(), &target);
            assert_eq!(drawn.pipelines_created, 0);
            drawn.instances
        };
        let cannot_cast = [
            (RenderLayer::Viewmodel, ShadowCasting::Cast),
            (RenderLayer::Scene, ShadowCasting::None),
            (RenderLayer::Debug, ShadowCasting::Cast),
        ];
        for (layer, casting) in cannot_cast {
            let case = format!("{layer:?}, {casting:?}");

            // Shadows on: a level's casters are made with its pipelines.
            let options = RendererOptions {
                settings: RendererSettingsDescriptor {
                    shadows: true,
                    ..RendererSettingsDescriptor::DEFAULT
                },
                ..RendererOptions::default()
            };
            let mut renderer = Renderer::new(&gpu, options);
            renderer.name_world_targets();
            let mut level = vec![cube(1)];
            level.extend(carded(2, layer, casting));
            apply(&mut renderer, level);
            assert!(
                !renderer.layouts.shadow.pipelines.is_empty(),
                "{case}: the cube's caster is made"
            );
            assert_eq!(occluded(&renderer), (true, false), "{case}");
            let both = draws(&mut renderer);
            assert!(both > 0, "{case}");
            // The same mesh on a node that casts brings the caster.
            apply(
                &mut renderer,
                carded(3, RenderLayer::Scene, ShadowCasting::Cast).into(),
            );
            assert_eq!(occluded(&renderer), (true, true), "{case}");
            assert!(draws(&mut renderer) > both, "{case}");

            // Shadows that first draw later make the casters of what may
            // cast, and a part that comes after them has none made either.
            let mut renderer = Renderer::new(&gpu, RendererOptions::default());
            renderer.name_world_targets();
            let mut level = vec![cube(1)];
            level.extend(carded(2, layer, casting));
            apply(&mut renderer, level);
            assert!(renderer.layouts.shadow.pipelines.is_empty(), "{case}");
            assert!(renderer.layouts.start_casters(&gpu.device) > 0, "{case}");
            assert_eq!(occluded(&renderer), (true, false), "{case}");
            apply(
                &mut renderer,
                carded(3, RenderLayer::Scene, ShadowCasting::Cast).into(),
            );
            assert_eq!(occluded(&renderer), (true, true), "{case}");
            assert!(draws(&mut renderer) > 0, "{case}");

            let mut renderer = Renderer::new(&gpu, RendererOptions::default());
            renderer.name_world_targets();
            apply(&mut renderer, vec![cube(1)]);
            assert!(renderer.layouts.start_casters(&gpu.device) > 0, "{case}");
            apply(&mut renderer, carded(2, layer, casting).into());
            assert_eq!(occluded(&renderer), (true, false), "{case}");
            assert!(draws(&mut renderer) > 0, "{case}");
        }
    }

    /// Only a world view draws a depth pre-pass, so nothing makes a
    /// depth-only pipeline for a part that draws elsewhere: a mesh on the
    /// viewmodel or the backdrop gets its colour pipelines alone, whether
    /// the pre-pass drew before the part came (the workers make its
    /// pipelines), starts after it, or the part's variant is noted with no
    /// worker. The same mesh in the world then brings the depth pipeline.
    #[test]
    fn a_part_outside_the_world_has_no_depth_only_pipeline_made() {
        use crate::shaders::Features;
        let (_turn, gpu) = crate::gpu::test_device::shared();
        // The pipelines of the occluded card's variant: the colour ones on
        // the picture's targets, and its depth-only ones.
        let occluded = |renderer: &Renderer| {
            let world: usize = renderer
                .pipelines
                .iter()
                .map(|set| {
                    set.world
                        .keys()
                        .filter(|(features, _)| features.contains(Features::VERTEX_OCCLUSION))
                        .count()
                })
                .sum();
            let depth = renderer
                .layouts
                .prepass
                .pipelines
                .keys()
                .filter(|(features, _, _)| features.contains(Features::VERTEX_OCCLUSION))
                .count();
            (world > 0, depth > 0)
        };
        let cube = |handle| RenderDiff::Create {
            handle: RenderHandle::new(handle),
            parent: None,
            node: RenderNode::new(Geometry::Cube),
        };
        // A node with the occluded card as its mesh.
        let carded = |handle, layer| {
            [
                RenderDiff::Create {
                    handle: RenderHandle::new(handle),
                    parent: None,
                    node: RenderNode {
                        layer,
                        ..RenderNode::new(Geometry::Cube)
                    },
                },
                RenderDiff::ReplaceMeshPayload {
                    handle: RenderHandle::new(handle),
                    payload: card(true),
                },
            ]
        };
        let apply = |renderer: &mut Renderer, ops: Vec<RenderDiff>| {
            let frame = RenderFrameDiff { ops };
            assert!(renderer.apply(&frame, &NoResources).is_empty());
            assert!(renderer.preparation_readout().pending > 0);
            assert!(renderer.settle_prepared().is_empty());
        };
        for layer in [RenderLayer::Viewmodel, RenderLayer::Backdrop] {
            let case = format!("{layer:?}");

            // The pre-pass draws already: the workers make the part's
            // pipelines, and no depth-only one among them.
            let mut renderer = Renderer::new(&gpu, RendererOptions::default());
            renderer.name_world_targets();
            apply(&mut renderer, vec![cube(1)]);
            assert!(renderer.layouts.start_prepass(&gpu.device, 1) > 0, "{case}");
            apply(&mut renderer, carded(2, layer).into());
            assert_eq!(occluded(&renderer), (true, false), "{case}");
            // The same mesh in the world brings the depth pipeline.
            apply(&mut renderer, carded(3, RenderLayer::Scene).into());
            assert_eq!(occluded(&renderer), (true, true), "{case}");
            // Lit, it asks for the held light in the viewmodel and nowhere
            // else.
            for ((features, _), layers) in &renderer.layouts.variants.known {
                if features.contains(Features::VERTEX_OCCLUSION) {
                    assert_eq!(
                        features.contains(Features::HELD),
                        layers & ViewLayer::Viewmodel.bit() != 0,
                        "{case}: {features:?}"
                    );
                }
            }

            // The pre-pass first draws later: it makes the depth pipelines
            // of what the world draws, and the world part that comes after
            // has its own made.
            let mut renderer = Renderer::new(&gpu, RendererOptions::default());
            renderer.name_world_targets();
            let mut level = vec![cube(1)];
            level.extend(carded(2, layer));
            apply(&mut renderer, level);
            assert!(renderer.layouts.prepass.pipelines.is_empty(), "{case}");
            assert!(renderer.layouts.start_prepass(&gpu.device, 1) > 0, "{case}");
            assert_eq!(occluded(&renderer), (true, false), "{case}");
            apply(&mut renderer, carded(3, RenderLayer::Scene).into());
            assert_eq!(occluded(&renderer), (true, true), "{case}");
        }

        // A variant noted with no worker having made it (`note_variant`),
        // outside the world and then in it.
        let mut renderer = Renderer::new(&gpu, RendererOptions::default());
        renderer.name_world_targets();
        renderer.layouts.start_prepass(&gpu.device, 1);
        let features = Features::VERTEX_OCCLUSION;
        let depth = |renderer: &Renderer| renderer.layouts.prepass.pipelines.len();
        let before = depth(&renderer);
        let note = |renderer: &mut Renderer, layer| {
            renderer.layouts.note_variant(
                &gpu.device,
                &mut renderer.pipelines,
                features,
                crate::batch::Pass::Opaque,
                layer,
                false,
            )
        };
        assert!(note(&mut renderer, ViewLayer::Viewmodel) > 0);
        assert_eq!(depth(&renderer), before);
        assert!(note(&mut renderer, ViewLayer::World) > 0);
        assert_eq!(depth(&renderer), before + 1);
    }

    /// The occluder depth draws only what occludes (`frame::occludes`): a
    /// part whose material is cut out by its alpha gets its colour pipelines
    /// and the pre-pass's single-sample one, and none at a sample count the
    /// occluders drew with; an opaque part gets that one too.
    #[test]
    fn a_part_that_cannot_occlude_has_no_occluder_pipeline_made() {
        use crate::shaders::Features;
        use render_model::{
            MaterialAlphaModeDescriptor, MeshCollisionPolicy, MeshMaterialSlot,
            RenderMaterialDescriptor, StaticMeshAsset, StaticMeshInstanceDescriptor, Transform,
        };
        const SAMPLES: u32 = 4;
        const MIRRORED: crate::batch::Pass = crate::batch::Pass::OpaqueMirrored;
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut renderer = Renderer::new(&gpu, RendererOptions::default());
        renderer.name_world_targets();
        let apply = |renderer: &mut Renderer, ops: Vec<RenderDiff>| {
            let frame = RenderFrameDiff { ops };
            assert!(renderer.apply(&frame, &NoResources).is_empty());
            assert!(renderer.preparation_readout().pending > 0);
            assert!(renderer.settle_prepared().is_empty());
        };
        // A world view has drawn its pre-pass, and its occluders at four
        // samples per pixel.
        apply(
            &mut renderer,
            vec![RenderDiff::Create {
                handle: RenderHandle::new(1),
                parent: None,
                node: RenderNode::new(Geometry::Cube),
            }],
        );
        assert!(renderer.layouts.start_prepass(&gpu.device, 1) > 0);
        assert!(renderer.layouts.prepare_occluder(
            &gpu.device,
            Features::default(),
            crate::batch::Pass::Opaque,
            SAMPLES
        ));
        // The samples per pixel of the depth-only pipelines made for
        // cut-out variants.
        let cut_out_depth = |renderer: &Renderer| {
            let mut samples: Vec<u32> = renderer
                .layouts
                .prepass
                .pipelines
                .keys()
                .filter(|(features, _, _)| features.contains(Features::MASK))
                .map(|(_, _, samples)| *samples)
                .collect();
            samples.sort_unstable();
            samples.dedup();
            samples
        };
        // Whether a colour pipeline is made for these features.
        let colour = |renderer: &Renderer, features: Features| {
            renderer
                .pipelines
                .iter()
                .any(|set| set.world.contains_key(&(features, MIRRORED)))
        };
        // Whether the opaque material's mirrored parts have an occluder
        // pipeline at the occluders' sample count: the cube's features
        // differ, and nothing has drawn a mirrored occluder.
        let occluder = |renderer: &Renderer| {
            renderer.layouts.prepass.pipelines.contains_key(&(
                Features::default(),
                MIRRORED,
                SAMPLES,
            ))
        };
        // A card with a material of its own, in the world.
        let carded = |handle, asset: &str, alpha_mode| {
            vec![
                RenderDiff::DefineMaterial {
                    material: RenderMaterialDescriptor {
                        id: asset.to_owned(),
                        ..material(alpha_mode)
                    },
                },
                RenderDiff::DefineStaticMesh {
                    asset: StaticMeshAsset {
                        asset: asset.to_owned(),
                        payload: card(false),
                        material_slots: vec![MeshMaterialSlot {
                            slot: 0,
                            material: asset.to_owned(),
                        }],
                        collision: MeshCollisionPolicy::VisualOnly,
                        deferred: false,
                    },
                },
                RenderDiff::CreateStaticMeshInstance {
                    handle: RenderHandle::new(handle),
                    parent: None,
                    instance: StaticMeshInstanceDescriptor {
                        asset: asset.to_owned(),
                        transform: Transform::IDENTITY,
                        visible: true,
                        material_overrides: Vec::new(),
                        metadata: RenderMetadata::default(),
                        layer: RenderLayer::Scene,
                        shadow_casting: Default::default(),
                    },
                },
            ]
        };
        apply(
            &mut renderer,
            carded(2, "leaf", MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 }),
        );
        assert!(colour(&renderer, Features::MASK));
        assert_eq!(cut_out_depth(&renderer), [1], "the pre-pass's only");
        assert!(!colour(&renderer, Features::default()) && !occluder(&renderer));
        apply(
            &mut renderer,
            carded(3, "trunk", MaterialAlphaModeDescriptor::Opaque),
        );
        assert!(colour(&renderer, Features::default()));
        assert!(occluder(&renderer), "an opaque part's occluder pipeline");
        assert_eq!(cut_out_depth(&renderer), [1]);
    }

    /// A deferred mesh taken in while a later batch's object is having the
    /// same variant made: the mesh's node draws with that variant, so its
    /// own batch is not complete until the node has its parts.
    #[test]
    fn a_batch_whose_mesh_arrives_stays_open_while_a_later_batch_makes_its_variant() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut renderer = Renderer::new(&gpu, RendererOptions::default());
        renderer.name_world_targets();
        let material = material(render_model::MaterialAlphaModeDescriptor::Opaque);
        let mesh = |asset: &str, deferred| static_mesh(asset, card(false), "material", deferred);
        let apply = |renderer: &mut Renderer, ops| {
            let frame = RenderFrameDiff { ops };
            assert!(renderer.apply(&frame, &NoResources).is_empty());
        };
        let draws = |renderer: &Renderer, handle| {
            !renderer.tables.nodes[&RenderHandle::new(handle)]
                .parts
                .is_empty()
        };

        renderer.set_preparation_batch(1);
        apply(
            &mut renderer,
            vec![
                RenderDiff::DefineMaterial { material },
                mesh("deferred", true),
                instance(1, "deferred"),
            ],
        );
        assert_eq!(renderer.preparation_readout().pending, 1, "the mesh");
        // The worker has the card ready long before a pipeline is made, so
        // the first take below takes the mesh in with the variant still
        // being made. Either order holds what is asserted.
        std::thread::sleep(std::time::Duration::from_millis(50));
        renderer.set_preparation_batch(2);
        apply(
            &mut renderer,
            vec![mesh("resident", false), instance(2, "resident")],
        );
        assert_eq!(renderer.preparation_readout().pending, 2);
        loop {
            assert!(renderer.take_prepared().is_empty());
            let readout = renderer.preparation_readout();
            assert!(
                readout.completed_batch == 0 || draws(&renderer, 1),
                "batch 1 is complete while its node draws nothing: {readout:?}"
            );
            if readout.pending == 0 {
                break;
            }
            std::thread::yield_now();
        }
        assert_eq!(renderer.preparation_readout().completed_batch, 2);
        assert!(draws(&renderer, 1) && draws(&renderer, 2));
    }

    /// A product shader, and a material of it.
    fn product_shader(id: &str, source: &str) -> RenderDiff {
        RenderDiff::DefineShader {
            shader: render_model::ShaderDescriptor {
                id: id.to_owned(),
                path: format!("{id}.wgsl"),
                source: source.to_owned(),
                keywords: Vec::new(),
            },
        }
    }

    fn product_material(id: &str, shader: &str) -> RenderDiff {
        RenderDiff::DefineMaterial {
            material: render_model::RenderMaterialDescriptor {
                id: id.to_owned(),
                shader: Some(render_model::MaterialShaderDescriptor {
                    shader: shader.to_owned(),
                    parameters: Default::default(),
                    textures: [None, None],
                    displacement_bound: 0.0,
                    skinned: false,
                }),
                ..material(render_model::MaterialAlphaModeDescriptor::Opaque)
            },
        }
    }

    const PLAIN: &str = "#import rusty::types::Surface

fn shade(surface: Surface) -> vec4<f32> {
    return surface.base;
}
";

    /// A product shader's material has the variants its objects draw and no
    /// other, and they wait for no other (#12660): its call asks for them all.
    /// One that nothing draws has a plain mesh's made ahead.
    #[test]
    fn a_material_has_a_variant_made_ahead_only_while_nothing_draws_it() {
        use crate::shaders::Features;
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut renderer = Renderer::new(&gpu, RendererOptions::default());
        renderer.name_world_targets();
        // Of the shader of a material: what its world pipelines draw.
        let made = |renderer: &Renderer, id: &str| {
            let (_, product) = renderer.tables.shaders[id];
            let sets = renderer.pipelines.iter();
            let made = sets.flat_map(|set| set.world.keys().map(|(features, _)| *features));
            made.filter(|features| features.product() == product)
                .collect::<std::collections::BTreeSet<_>>()
        };

        renderer.set_preparation_batch(1);
        // What draws a call's materials may come after them, as a voxel body's
        // chunks do.
        for ops in [
            vec![
                product_shader("shader/drawn", PLAIN),
                product_shader("shader/ahead", PLAIN),
                product_material("ahead", "shader/ahead"),
                product_material("drawn", "shader/drawn"),
            ],
            vec![
                static_mesh("card", card(true), "drawn", false),
                instance(1, "card"),
            ],
        ] {
            assert!(renderer
                .apply_frame(&RenderFrameDiff { ops }, &NoResources)
                .is_empty());
        }
        renderer.end_call();
        let readout = renderer.preparation_readout();
        assert_eq!((readout.completed_batch, readout.pending), (0, 2));
        assert!(renderer.settle_prepared().is_empty());
        assert_eq!(renderer.preparation_readout().completed_batch, 1);
        let occluded = |features: &Features| features.contains(Features::VERTEX_OCCLUSION);
        let drawn = made(&renderer, "shader/drawn");
        assert!(!drawn.is_empty() && drawn.iter().all(occluded), "{drawn:?}");
        let ahead = made(&renderer, "shader/ahead");
        assert!(ahead.len() == 1 && !ahead.iter().any(occluded), "{ahead:?}");
    }

    /// A shader that does not compose is known by the first variant of it,
    /// what an object waits for or what is made ahead, and named once.
    #[test]
    fn a_shader_that_does_not_compose_is_reported_by_its_first_variant() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut renderer = Renderer::new(&gpu, RendererOptions::default());
        renderer.name_world_targets();
        let broken = PLAIN.replace("surface.base", "missing");
        let object = [
            static_mesh("card", card(false), "drawn", false),
            instance(1, "card"),
        ];
        for (failed, id, objects) in [(1, "ahead", &[][..]), (2, "drawn", &object[..])] {
            let shader = format!("shader/{id}");
            let mut ops = vec![
                product_shader(&shader, &broken),
                product_material(id, &shader),
            ];
            ops.extend_from_slice(objects);
            assert!(renderer
                .apply(&RenderFrameDiff { ops }, &NoResources)
                .is_empty());
            let issues = renderer.settle_prepared();
            assert_eq!(issues.len(), 1, "{issues:?}");
            assert_eq!(issues[0].op, "defineMaterial");
            let place = format!("{shader}.wgsl:4:");
            assert!(issues[0].detail.contains(&place), "{}", issues[0].detail);
            assert_eq!(renderer.preparation_readout().failed, failed);
        }
        let parts = &renderer.tables.nodes[&RenderHandle::new(1)].parts;
        assert_eq!(parts.len(), 1, "drawn with the standard shade stage");
    }

    /// Shadows first chosen in a held world, whose product makes no further
    /// call, draw once their pipelines are made (#12129): for an output that
    /// draws every frame (the window, a browser page) and for one that draws
    /// only what changed (the stream).
    #[test]
    fn a_setting_chosen_in_a_held_world_draws_without_another_call() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        for only_changes in [false, true] {
            let driver = crate::SceneDriver::new(gpu.clone(), RendererOptions::default());
            let call = |frame| crate::SceneCall {
                changes: vec![crate::SceneChange::Frame(frame)],
                entities: Default::default(),
                state: crate::SceneState {
                    elapsed_seconds: 0.0,
                    world_revision: 1,
                    step: 1,
                    held: true,
                    lead: None,
                    preparation_batch: 1,
                    update: 0,
                },
            };
            let draw = || {
                let (drawn, _) = driver.draw(|renderer, _| {
                    let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
                    renderer.render_offscreen(&camera(), &target)
                });
                drawn
            };
            let mut level = level();
            level.ops.push(sun());
            driver.apply(call(level), NoResources);
            driver.settle_prepared();
            assert!(draw().instances > 0, "the level draws");

            let chosen = RendererSettingsDescriptor {
                shadows: true,
                ..RendererOptions::default().settings
            };
            let choose =
                RenderDiff::Environment(EnvironmentOp::SetRendererSettings { settings: chosen });
            driver.apply(call(RenderFrameDiff { ops: vec![choose] }), NoResources);
            // The workers make the pipelines, before this frame or after it.
            let mut drawn = draw();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while drawn.shadow_draws == 0 {
                assert_eq!(drawn.pipelines_created, 0);
                assert!(
                    std::time::Instant::now() < deadline,
                    "still unshadowed, drawing only changes: {only_changes}"
                );
                let wait = std::time::Duration::from_millis(5);
                if only_changes {
                    let changed = |changed: bool| changed.then_some(());
                    if driver.wait_for_change(wait, changed).is_none() {
                        continue;
                    }
                } else {
                    std::thread::sleep(wait);
                }
                drawn = draw();
            }
            assert_eq!(drawn.pipelines_created, 0);
            assert!(driver.settings_readout().effective.shadows);
            driver.settle_prepared();
            draw();
            assert!(!driver.view_state().changed, "and then it rests");
        }
    }

    /// The settings a call sets count for all of it, so what comes with them
    /// asks for no pipelines on the target of those before; and a target only
    /// earlier settings drew into takes no more once they are replaced
    /// (#12660).
    #[test]
    fn a_target_only_earlier_settings_drew_into_takes_no_more_pipelines() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let call = |ops| crate::SceneCall {
            changes: vec![crate::SceneChange::Frame(RenderFrameDiff { ops })],
            entities: Default::default(),
            state: crate::SceneState {
                elapsed_seconds: 0.0,
                world_revision: 1,
                step: 1,
                held: false,
                lead: None,
                preparation_batch: 1,
                update: 0,
            },
        };
        let choose = |antialiasing| {
            let settings = RendererSettingsDescriptor {
                antialiasing,
                ..RendererSettingsDescriptor::DEFAULT
            };
            RenderDiff::Environment(EnvironmentOp::SetRendererSettings { settings })
        };
        // By the samples a target takes: how many there are, and the world
        // pipelines they hold.
        let held = |driver: &crate::SceneDriver, samples| {
            let (held, _) = driver.draw(|renderer, _| {
                let sets = renderer.pipelines.iter();
                let sets = sets.filter(|set| set.target.samples == samples);
                sets.fold((0, 0), |(sets, pipelines), set| {
                    (sets + 1, pipelines + set.world.len())
                })
            });
            held
        };

        let driver = crate::SceneDriver::new(gpu.clone(), RendererOptions::default());
        assert_eq!(
            RendererOptions::default().settings.antialiasing,
            Antialiasing::Msaa4
        );
        let mut start = level().ops;
        start.push(choose(Antialiasing::Off));
        driver.apply(call(start), NoResources);
        driver.settle_prepared();
        assert_eq!(held(&driver, 4), (0, 0), "nothing draws into four samples");
        assert!(held(&driver, 1).1 > 0);

        driver.apply(call(vec![choose(Antialiasing::Msaa4)]), NoResources);
        driver.settle_prepared();
        let single = held(&driver, 1);
        let four = held(&driver, 4);
        assert!(four.1 > 0, "what draws now is made for four samples");
        let occluded = RenderHandle::new(20);
        let part = vec![
            RenderDiff::Create {
                handle: occluded,
                parent: None,
                node: RenderNode::new(Geometry::Cube),
            },
            RenderDiff::ReplaceMeshPayload {
                handle: occluded,
                payload: card(true),
            },
        ];
        driver.apply(call(part), NoResources);
        driver.settle_prepared();
        assert!(held(&driver, 4).1 > four.1, "the new part's are made there");
        assert_eq!(held(&driver, 1), single, "and nowhere else");
    }

    /// A renderer replaced while it draws (`SceneDriver::rebaseline`) shows
    /// the scene whole in its first frame; the first one, which drew
    /// nothing, leaves its level's pipelines to the workers.
    #[test]
    fn a_replaced_renderer_draws_what_the_last_one_drew_in_its_first_frame() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let driver = crate::SceneDriver::new(gpu.clone(), RendererOptions::default());
        let call = |step| crate::SceneCall {
            changes: vec![crate::SceneChange::Frame(level())],
            entities: Default::default(),
            state: crate::SceneState {
                elapsed_seconds: 0.0,
                world_revision: step,
                step,
                held: true,
                lead: None,
                preparation_batch: 1,
                update: 0,
            },
        };
        let draw = || {
            let (drawn, _) = driver.draw(|renderer, _| {
                let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
                renderer.render_offscreen(&camera(), &target)
            });
            drawn
        };
        driver.apply(call(1), NoResources);
        assert_eq!(draw().pipelines_created, 0, "the workers make them");
        driver.settle_prepared();
        let whole = draw().instances;
        assert!(whole > 0);

        driver.rebaseline(call(2), NoResources);
        let first = draw();
        assert_eq!(first.instances, whole, "nothing is missing");
        assert_eq!(driver.preparation_readout().pending, 0);
    }

    /// A scatter patch that draws goes on drawing, with its copies and
    /// levels, while what it draws with after a change is made: a material
    /// given a product shader, under whose copies the mesh is defined again
    /// meanwhile, and a mesh given product data. On the selection's path and
    /// on the CPU lists'.
    #[test]
    fn a_patch_that_draws_goes_on_drawing_while_what_it_changes_to_is_made() {
        use render_model::{
            MaterialAlphaModeDescriptor, MaterialShaderDescriptor, MeshCollisionPolicy,
            MeshMaterialSlot, MeshPayloadDescriptor, MeshPayloadSource, RenderMaterialDescriptor,
            ScatterFade, ScatterInstance, ScatterLod, ScatterPatchDescriptor, ShaderDescriptor,
            ShadowCasting, StaticMeshAsset,
        };
        // Bars side by side, `half` a bar's half height; with product data
        // they draw a product shader's variant of its own.
        fn bars(count: usize, half: f32, product_data: bool) -> MeshPayloadDescriptor {
            let mut mesh = card(false);
            let mut points = Vec::new();
            let mut corners = Vec::new();
            for bar in 0..count {
                let left = bar as f32 / count as f32 - 0.5;
                let right = left + 0.5 / count as f32;
                points.extend([
                    [left, -half, 0.0],
                    [right, -half, 0.0],
                    [right, half, 0.0],
                    [left, half, 0.0],
                ]);
                corners.extend([0, 1, 2, 0, 2, 3].map(|corner| bar as u32 * 4 + corner));
            }
            mesh.layout.vertex_count = points.len() as u32;
            mesh.layout.index_count = corners.len() as u32;
            mesh.groups[0].count = corners.len() as u32;
            mesh.bounds.min = [-0.5, -half, 0.0];
            mesh.bounds.max = [0.5, half, 0.0];
            mesh.source = MeshPayloadSource::Inline {
                positions: points.concat().into(),
                normals: [0.0, 0.0, 1.0].repeat(points.len()).into(),
                uvs: None,
                colors: None,
                indices: corners.into(),
            };
            mesh.product_data = product_data.then(|| vec![0.0; points.len() * 4].into());
            mesh
        }
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let shaded = |shader: Option<&str>| RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                shader: shader.map(|shader| MaterialShaderDescriptor {
                    shader: shader.to_owned(),
                    parameters: Default::default(),
                    textures: [None, None],
                    displacement_bound: 0.0,
                    skinned: false,
                }),
                ..material(MaterialAlphaModeDescriptor::Opaque)
            },
        };
        let mesh = |payload| RenderDiff::DefineStaticMesh {
            asset: StaticMeshAsset {
                asset: "mesh/bars".to_owned(),
                payload,
                material_slots: vec![MeshMaterialSlot {
                    slot: 0,
                    material: "material".to_owned(),
                }],
                collision: MeshCollisionPolicy::VisualOnly,
                deferred: false,
            },
        };
        for (selecting, change) in [
            (true, "material"),
            (true, "mesh"),
            (false, "material"),
            (false, "mesh"),
        ] {
            let case = format!("{change}, selecting {selecting}");
            let mut renderer = Renderer::new(&gpu, RendererOptions::default());
            if selecting && !renderer.tables.parts.selecting {
                continue;
            }
            renderer.tables.parts.selecting = selecting;
            renderer.name_world_targets();
            let apply = |renderer: &mut Renderer, ops| {
                let issues = renderer.apply(&RenderFrameDiff { ops }, &NoResources);
                assert!(issues.is_empty(), "{case}: {issues:?}");
            };
            let first = (change == "mesh").then_some("shader/green");
            let mut behind = RenderNode::new(Geometry::Cube);
            behind.transform.translation = [0.0, 0.0, 50.0];
            apply(
                &mut renderer,
                vec![
                    RenderDiff::DefineShader {
                        shader: ShaderDescriptor {
                            id: "shader/green".to_owned(),
                            path: "shaders/green.wgsl".to_owned(),
                            source: "#import rusty::types::Surface
#import rusty::finish::finish

fn shade(surface: Surface) -> vec4<f32> {
    return finish(vec4<f32>(0.0, 1.0, 0.0, 1.0), surface.world_position);
}
"
                            .to_owned(),
                            keywords: Vec::new(),
                        },
                    },
                    RenderDiff::Create {
                        handle: RenderHandle::new(2),
                        parent: None,
                        node: behind,
                    },
                    shaded(first),
                    mesh(bars(5, 0.4, false)),
                    RenderDiff::CreateScatterPatch {
                        handle: RenderHandle::new(1),
                        parent: None,
                        patch: ScatterPatchDescriptor {
                            asset: "mesh/bars".to_owned(),
                            material_overrides: Vec::new(),
                            instances: [-1.2, 0.0, 1.2]
                                .map(|x| ScatterInstance {
                                    translation: [x, 0.0, 0.0],
                                    rotation: [0.0, 0.0, 0.0, 1.0],
                                    scale: 1.0,
                                    tint: [1.0; 3],
                                    rank: 0.5,
                                })
                                .to_vec(),
                            fade: ScatterFade::default(),
                            shadow_casting: ShadowCasting::Cast,
                            lods: vec![ScatterLod {
                                asset: "mesh/bars".to_owned(),
                                material_overrides: Vec::new(),
                                start: 20.0,
                                size: 0.0,
                                impostor: None,
                            }],
                            lod_band: 0.0,
                            lod_size_band: 0.0,
                            casters: Vec::new(),
                            thinning: Default::default(),
                        },
                    },
                ],
            );
            assert!(renderer.settle_prepared().is_empty());
            let target = OffscreenTarget::new(&gpu, 128, 72, renderer.samples());
            let draw = |renderer: &mut Renderer| {
                renderer.render_offscreen(&camera(), &target);
                target.read_rgba(&gpu)
            };
            let before = draw(&mut renderer);
            let drawn = |frame: &[u8]| {
                let background = &frame[..4];
                (frame.as_chunks::<4>().0.iter())
                    .filter(|pixel| pixel[..] != *background)
                    .count()
            };
            assert!(drawn(&before) > 100, "{case}: the patch draws");

            apply(
                &mut renderer,
                vec![match change {
                    "material" => shaded(Some("shader/green")),
                    _ => mesh(bars(1, 0.2, true)),
                }],
            );
            let mut waited = false;
            while renderer.preparation_readout().pending > 0 {
                if !waited && !renderer.waiting_for_variants.is_empty() {
                    waited = true;
                    // Something else goes, out of view, so the selection is
                    // gathered again, and the mesh is defined again under
                    // the patch waiting for its material.
                    let mut ops = vec![RenderDiff::Destroy {
                        handle: RenderHandle::new(2),
                    }];
                    if change == "material" {
                        ops.push(mesh(bars(1, 0.2, false)));
                    }
                    apply(&mut renderer, ops);
                }
                let frame = draw(&mut renderer);
                assert_eq!(
                    drawn(&frame),
                    drawn(&before),
                    "{case}: the patch as it drew (its variants wait: {waited})"
                );
                assert!(frame == before, "{case}: the patch as it drew");
                std::thread::yield_now();
                assert!(renderer.take_prepared().is_empty());
            }
            assert!(waited, "{case}: a frame between was drawn");
            let after = draw(&mut renderer);
            assert!(drawn(&after) > 100 && after != before, "{case}: it changed");
            assert_eq!(renderer.tables.scatter_runs.len(), 1, "{case}");
            // Its three copies' rows, and two a copy for a part drawn whole.
            let rows = if selecting { 3 } else { 9 };
            assert_eq!(renderer.scatter_copies.held, rows, "{case}: old rows go");
        }
    }

    /// What a ray sent for a reflection meets takes a driver half a minute to
    /// compile: what reflects draws without in its batch, and with it once
    /// that is made, for which no batch waits.
    #[test]
    fn what_reflects_draws_without_its_ray_until_that_is_made() {
        let (_turn, gpu) = crate::gpu::test_device::to_trace();
        if let Some((refusal, _)) = crate::ray_scene::refusal(&gpu) {
            eprintln!("this device traces no rays ({refusal:?}): nothing to wait for");
            return;
        }
        let mut renderer = Renderer::new(
            &gpu,
            RendererOptions {
                settings: RendererSettingsDescriptor {
                    ray_traced_reflections: true,
                    ..RendererSettingsDescriptor::DEFAULT
                },
                ..RendererOptions::default()
            },
        );
        renderer.name_world_targets();
        let glass = render_model::RenderMaterialDescriptor {
            roughness: 0.05,
            screen_reflection: 1.0,
            ..material(render_model::MaterialAlphaModeDescriptor::Blend)
        };
        let ops = vec![
            RenderDiff::DefineMaterial { material: glass },
            static_mesh("card", card(false), "material", false),
            instance(1, "card"),
        ];
        assert!(renderer
            .apply(&RenderFrameDiff { ops }, &NoResources)
            .is_empty());
        renderer.end_call();
        let without = |renderer: &Renderer| -> usize {
            (renderer.pipelines.iter())
                .map(|set| set.unmirrored.len())
                .sum()
        };
        let target = OffscreenTarget::new(&gpu, 64, 64, renderer.samples());
        let draws = |renderer: &mut Renderer| {
            let drawn = renderer.render_offscreen(&camera(), &target);
            assert_eq!(drawn.pipelines_created, 0, "none made in the frame");
            assert!(drawn.draw_calls > 0, "it draws");
        };
        assert!(renderer.settle_batches().is_empty());
        assert!(without(&renderer) > 0, "it draws without");
        draws(&mut renderer);
        assert!(renderer.settle_prepared().is_empty());
        assert_eq!(without(&renderer), 0, "it sends its ray");
        draws(&mut renderer);
        renderer.end_call();
        assert!(
            renderer.preparation_readout().pending == 0,
            "asked for once"
        );
    }
}
