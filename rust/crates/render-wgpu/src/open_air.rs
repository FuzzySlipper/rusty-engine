//! What a level indoors has no use for. The sun's cascades, the clouds' shade
//! and rain and snow on surfaces are about two fifths of what a driver
//! compiles for a world shader, so the world pipelines leave them out
//! (`Features::INDOORS`) until the scene has any of it.
//!
//! From then on they have it, whatever goes: a scene that has seen a sun or
//! rain will again, and a change of the weather compiles nothing. The one
//! change is made as a setting's is (`Renderer::realize_options`): the
//! workers make what the level draws with while it goes on drawing as it did,
//! dry and without that sun's light, and it is taken in whole, with what came
//! meanwhile. A sun says so before it shines: one that is there, disabled, is
//! enough.

use render_model::{EnvironmentOp, LightDescriptor, LightShadowIntent, RenderDiff};
use render_presentation::SceneChange;

use crate::batch::Pass;
use crate::frame::ViewLayer;
use crate::shaders::Features;
use crate::tables::NodeKind;
use crate::target::ColorTarget;
use crate::Renderer;

/// How far the world pipelines are with it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum OpenAir {
    /// The scene has had none of it.
    #[default]
    Unseen,
    /// It has, and the workers make the pipelines that shade it.
    Coming,
    Drawn,
}

/// Whether `light` is a sun whose shadows draw as cascades.
fn is_sun(light: &LightDescriptor) -> bool {
    matches!(light, LightDescriptor::Directional { .. })
        && light.shadow_intent() == LightShadowIntent::Requested
}

/// Whether `op` brings some of it, by itself.
fn brings(op: &RenderDiff) -> bool {
    match op {
        RenderDiff::CreateLight { light, .. } => is_sun(light),
        RenderDiff::Environment(EnvironmentOp::SetWetness { wetness }) => {
            wetness.is_some_and(|wetness| wetness.wetness > 0.0)
        }
        RenderDiff::Environment(EnvironmentOp::SetSnow { snow }) => {
            snow.is_some_and(|snow| snow.amount > 0.0)
        }
        RenderDiff::Environment(EnvironmentOp::SetClouds { clouds }) => {
            clouds.is_some_and(|clouds| clouds.coverage > 0.0)
        }
        RenderDiff::Environment(EnvironmentOp::SetCloudRegion { .. }) => true,
        _ => false,
    }
}

impl ColorTarget {
    /// This one as a scene with nothing outdoors draws into it. No sun's
    /// shadows are traced in one.
    fn indoors(self) -> Self {
        Self {
            indoors: true,
            ray_shadows: false,
            ..self
        }
    }
}

impl Renderer {
    /// The changes about to be applied: what they bring from outdoors is
    /// known before their parts ask for what they draw with.
    pub(crate) fn expect_open_air(&mut self, changes: &[SceneChange]) {
        let brought = |change: &SceneChange| match change {
            SceneChange::Frame(frame) => frame.ops.iter().any(brings),
            _ => false,
        };
        if self.open_air == OpenAir::Unseen && changes.iter().any(brought) {
            self.open_air = OpenAir::Coming;
        }
    }

    fn has_open_air(&self) -> bool {
        let environment = &self.tables.environment;
        let node = |handle| self.tables.nodes.get(handle);
        let mut lights =
            (self.tables.lights.iter().filter_map(node)).filter_map(|node| match &node.kind {
                NodeKind::Light(light) => Some(light),
                _ => None,
            });
        environment.weather_map.is_some()
            || (environment.wetness).is_some_and(|wetness| wetness.wetness > 0.0)
            || environment.snow.is_some_and(|snow| snow.amount > 0.0)
            // They shade every directional light, the default ones too.
            || crate::frame::drawn_clouds(environment).is_some()
            || lights.any(is_sun)
    }

    /// Look whether the scene has come to have some. Nothing without it is
    /// wanted from the workers from then on: what waits for its pipelines
    /// asks anew. Where no pipeline without it is there nothing drew with
    /// one, and it is drawn at once.
    pub(crate) fn look_for_open_air(&mut self) {
        let drew = |set: &crate::pipelines::Pipelines| set.target.indoors && !set.world.is_empty();
        match self.open_air {
            OpenAir::Drawn => return,
            OpenAir::Unseen if !self.has_open_air() => return,
            OpenAir::Coming
                if self
                    .pipelines
                    .iter()
                    .any(|set| !set.target.indoors && set.layers != 0) =>
            {
                return
            }
            OpenAir::Unseen | OpenAir::Coming => self.open_air = OpenAir::Coming,
        }
        self.preparation.drop_variants();
        for set in &mut self.pipelines {
            for asked in set.unmirrored.values_mut() {
                *asked = false;
            }
        }
        if !(self.names_targets && self.pipelines.iter().any(drew)) {
            self.draw_open_air();
        }
        if self.names_targets {
            let named = self.world_targets();
            self.name_targets(named);
        }
        self.expect_shader_materials();
        self.rebuild_waiting();
        self.preparation.taken_in();
    }

    /// Ask again for what the parts that wait for their pipelines draw with.
    pub(crate) fn rebuild_waiting(&mut self) {
        for handle in std::mem::take(&mut self.waiting_for_variants) {
            self.rebuild_parts(handle);
        }
    }

    /// Take it in once the pipelines the scene draws with are there
    /// (`install_prepared`).
    pub(crate) fn advance_open_air(&mut self) {
        if self.open_air == OpenAir::Coming && self.fill_named_targets() {
            self.draw_open_air();
            self.rebuild_waiting();
        }
    }

    /// The targets that what is asked of the workers is made for: not those
    /// without what is outdoors, once it comes.
    pub(crate) fn targets_to_come(&self) -> impl Fn(&ColorTarget) -> bool {
        let unseen = self.open_air == OpenAir::Unseen;
        move |target| unseen || !target.indoors
    }

    /// Whether drawing `features` in `passes` on `layer` compiles nothing
    /// (`Layouts::note_variant`), or its pipelines are asked for. While what
    /// is outdoors comes, that is what draws with the pipelines there are
    /// without it and is noted already, or has those to come too: the rest
    /// waits for the change.
    pub(crate) fn variant_ready(
        &mut self,
        features: Features,
        passes: &[Pass],
        layer: ViewLayer,
        casts: bool,
    ) -> bool {
        let made = self.request_variant(features, passes, layer, casts);
        if self.open_air != OpenAir::Coming {
            return made;
        }
        let variants = &self.layouts.variants;
        (made
            || passes
                .iter()
                .all(|&pass| variants.noted(features, pass, layer, casts)))
            && self
                .variant_work(features, passes, layer, casts, |target| target.indoors)
                .is_none()
    }

    fn draw_open_air(&mut self) {
        self.open_air = OpenAir::Drawn;
        // What only a scene without it drew into takes no more.
        for set in &mut self.pipelines {
            if set.target.indoors {
                set.layers = 0;
            }
        }
        self.tables.lights_dirty = true;
        self.scene_generation += 1;
    }

    /// The world pipelines' target for a view that draws into `target`.
    pub(crate) fn world_target(&self, target: ColorTarget) -> ColorTarget {
        if self.open_air == OpenAir::Drawn || target.reference {
            target
        } else {
            target.indoors()
        }
    }

    /// The targets the world pipelines draw into (`view_targets`), and as
    /// long as they are being made those with what is outdoors too.
    pub(crate) fn world_targets(&self) -> Vec<(ColorTarget, u8)> {
        let views = self.view_targets();
        let drawn = views.iter().map(|&(key, on)| (self.world_target(key), on));
        let coming = (self.open_air == OpenAir::Coming).then_some(&views);
        drawn.chain(coming.into_iter().flatten().copied()).collect()
    }
}
