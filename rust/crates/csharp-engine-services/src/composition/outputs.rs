use super::*;
use crate::render_resources::CsharpRenderResource;
use runtime_ui::RuntimeUiProjectionEnvelope;

/// Engine observations from one product call.
#[derive(Default)]
pub struct CsharpEngineCallOutput {
    /// The call's newly settled output jobs, for the runtime's executor.
    pub render_output: Vec<crate::render_output::RenderOutputWork>,
    pub appearance: Vec<CsharpAppearanceCallOutput>,
    pub frames: Vec<render_model::RenderFrameDiff>,
    pub view_composition: Option<render_host_contracts::RendererViewComposition>,
    pub ui: Vec<RuntimeUiProjectionEnvelope>,
    pub presentation: Vec<render_presentation::PresentationFrameDiff>,
}

/// Ordered renderer realization work emitted by the existing Appearance API
/// during one product callback.
pub enum CsharpAppearanceCallOutput {
    Frame(render_model::RenderFrameDiff),
    Presentation(render_presentation::PresentationFrameDiff),
}

impl EngineServiceSet {
    /// The revision of what is shown: it counts the committed changes, so a
    /// baseline built for a new renderer does not move it.
    pub fn presentation_world_revision(&self) -> u64 {
        self.presentation_world.revision()
    }

    /// The number of the latest product call, which the facts it published
    /// for the page carry too.
    pub fn call_number(&self) -> u64 {
        self.ui.call_number()
    }

    /// Committed retained-audio baseline (voices at their Engine cursors and
    /// bus state) for an in-process audio realization.
    pub fn audio_snapshot_frame(&self) -> render_presentation::PresentationFrameDiff {
        self.audio.snapshot_frame()
    }

    /// The committed video playback (its play op, if a clip is playing),
    /// for an in-process video realization.
    pub fn video_snapshot_frame(&self) -> render_presentation::PresentationFrameDiff {
        self.video.snapshot_frame()
    }

    /// The Engine presentation timeline the committed world has reached.
    pub fn presentation_elapsed_seconds(&self) -> f64 {
        self.presentation_world.elapsed_seconds()
    }

    /// The committed presentation world, for readings of the scene.
    pub fn presentation_world(&self) -> &render_presentation::PresentationWorld {
        &self.presentation_world
    }

    /// What each committed animated instance plays, for readings of the scene.
    pub fn animated_scene(&self) -> &::animation_pose::AnimatedScene {
        &self.appearance.call.state.poses
    }

    /// World-space origin of the committed graphics node published for an
    /// entity, for entity-attached audio emitters.
    pub fn entity_world_position(&self, entity: u64) -> Option<[f32; 3]> {
        self.presentation_world.entity_world_position(entity)
    }

    /// The committed camera/view composition, for a realization that needs
    /// the current listener without waiting for the next camera change.
    pub fn view_composition(&self) -> render_host_contracts::RendererViewComposition {
        self.camera_view.snapshot_composition()
    }

    /// Encoded bytes of an admitted audio clip, on the heap: shared without
    /// copying, or copied once from a container map for the realizer to hold.
    pub fn audio_clip_bytes(&self, identity: &str) -> Option<Arc<[u8]>> {
        self.audio
            .clip_by_identity(identity)
            .map(|clip| clip.shared_bytes().shared())
    }

    /// The spatial session the product named as the acoustic space: its
    /// scene, its air graph and its reverb level; `None` while none is
    /// named, or once that session is gone.
    pub fn audio_acoustic_space(&self) -> Option<crate::acoustics::AcousticWorld> {
        let space = self.audio.acoustic_space()?;
        let handle = NativeSpatialSessionHandle {
            value: space.session,
        };
        let source = self.spatial.collision_source();
        Some(crate::acoustics::AcousticWorld {
            scene: source.scene(handle).ok()?,
            air: source.air(handle).ok()?,
            reverb_level: space.reverb_level,
        })
    }

    /// Whether an audio clip is still admitted.
    pub fn has_audio_clip(&self, identity: &str) -> bool {
        self.audio.clip_by_identity(identity).is_some()
    }

    /// A retained renderer resource by identity, borrowed for an in-process
    /// renderer that reads the bytes while it holds the services.
    pub fn borrowed_renderer_resource(&self, identity: &str) -> Option<&CsharpRenderResource> {
        let resources = &self.appearance.call.state.render_resources;
        resources
            .by_identity(identity)
            .or_else(|| {
                resources
                    .recently_released()
                    .find(|resource| resource.resource() == identity)
            })
            .or_else(|| self.audio.clip_by_resource(identity))
            .or_else(|| {
                self.video
                    .render_resources()
                    .find(|resource| resource.resource() == identity)
            })
    }

    /// Every resource a renderer may read for this call's output, held for a
    /// renderer that applies it later on its own thread. The renderer reads
    /// no audio clip.
    pub fn held_renderer_resources(&self) -> crate::HeldRendererResources {
        let resources = &self.appearance.call.state.render_resources;
        crate::HeldRendererResources::new(
            resources.output_resources(),
            resources
                .recently_released()
                .chain(self.video.render_resources())
                .map(|resource| (resource.resource().to_owned(), resource.shared_bytes()))
                .collect(),
        )
    }

    /// Where the entities are that a label or emitter is attached to: a
    /// retained one, or one `changes` name (a burst, or one gone again).
    pub fn followed_entity_positions<'a>(
        &self,
        changes: impl IntoIterator<Item = &'a render_presentation::PresentationFrameDiff>,
    ) -> std::collections::HashMap<u64, [f32; 3]> {
        self.presentation_world.entity_world_positions(
            self.appearance.call.state.followed_entities().chain(
                changes
                    .into_iter()
                    .flat_map(render_presentation::PresentationFrameDiff::followed_entities),
            ),
        )
    }

    /// Every resource a renderer of the committed scene may ask for.
    pub fn renderer_resources(&self) -> impl Iterator<Item = &CsharpRenderResource> {
        self.appearance
            .call
            .state
            .render_resources
            .iter()
            .chain(
                self.appearance
                    .call
                    .state
                    .render_resources
                    .recently_released(),
            )
            .chain(self.audio.render_resources())
            .chain(self.video.render_resources())
    }

    /// Latest projection of every UI stream, bound to `binding`. A browser
    /// clears UI projections when its runtime binding changes, so a control
    /// fence republishes these without rebuilding the rest of the world.
    pub fn snapshot_ui_projections(
        &self,
        binding: RuntimeUiRuntimeBinding,
    ) -> Vec<runtime_ui::RuntimeUiProjectionEnvelope> {
        self.ui.snapshot_projections(binding)
    }

    /// Complete committed state for a fresh renderer. No product callback,
    /// projector reset, resource admission, or active publication occurs.
    pub fn snapshot_outputs(&self, binding: RuntimeUiRuntimeBinding) -> CsharpEngineCallOutput {
        let snapshot = self.presentation_world.snapshot();
        // Retained effect and media baselines are built from committed state
        // only here, for the fresh renderer that needs them.
        let mut presentation = self.appearance.snapshot_presentation();
        let audio = self.audio.snapshot_frame();
        if !audio.ops.is_empty() {
            presentation.push(audio);
        }
        let video = self.video.snapshot_frame();
        if !video.ops.is_empty() {
            presentation.push(video);
        }
        CsharpEngineCallOutput {
            render_output: Vec::new(),
            appearance: vec![CsharpAppearanceCallOutput::Frame(snapshot.frame)],
            frames: Vec::new(),
            view_composition: Some(self.camera_view.snapshot_composition()),
            ui: self.ui.snapshot_projections(binding),
            presentation,
        }
    }

    pub(super) fn take_raw_outputs(
        &mut self,
        environment: Vec<render_model::RenderDiff>,
    ) -> CsharpEngineCallOutput {
        let appearance = std::mem::take(&mut self.appearance.call.outputs)
            .into_iter()
            .map(|output| match output {
                crate::appearance::RuntimeAppearanceCallOutput::Frame(frame) => {
                    CsharpAppearanceCallOutput::Frame(frame)
                }
                crate::appearance::RuntimeAppearanceCallOutput::Presentation(frame) => {
                    CsharpAppearanceCallOutput::Presentation(frame)
                }
            })
            .collect::<Vec<_>>();
        // Heightfield nodes made before this call go ahead of its Graphics
        // work, which may release a material they drew with.
        let mut early = std::mem::take(&mut self.heightfield.early);
        early.append(&mut self.vegetation.early);
        let appearance = if early.is_empty() {
            appearance
        } else {
            std::iter::once(CsharpAppearanceCallOutput::Frame(
                render_model::RenderFrameDiff::from_ops(early),
            ))
            .chain(appearance)
            .collect()
        };
        let mut frames = Vec::new();
        if !environment.is_empty() {
            frames.push(render_model::RenderFrameDiff::from_ops(environment));
        }
        frames.append(&mut self.voxel_scene_presentation.frames);
        frames.append(&mut self.heightfield.frames);
        frames.append(&mut self.vegetation.frames);
        CsharpEngineCallOutput {
            render_output: Vec::new(),
            appearance,
            frames,
            view_composition: self.camera_view.take_composition(),
            ui: self.ui.finish_call(),
            presentation: self
                .audio
                .frame
                .take()
                .into_iter()
                .chain(self.video.frame.take())
                .collect(),
        }
    }
}
