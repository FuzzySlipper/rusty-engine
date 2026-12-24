//! A still: a tool's capture that stands alone, because time is held or
//! nobody watches the output. No frames before it brought the renderer up to
//! the scene, and none follow, so it is settled first ([`Renderer::settle`]):
//! the sky's light, the indirect light volume, the cards of scatter copies,
//! the ground's long shadows and the ray scene, which frames build a share at
//! a time, are finished, and a sun's squares (`sun_squares.rs`) are drawn
//! together.
//! The volumetric clouds and fog and powder smoke filter over frames, and the ones they hold
//! may be of the scene as somebody last watched it, so a still draws without.
//!
//! While nobody watches, a still also does what an output frame does to the
//! state later frames go on from: auto exposure adapts over the time since,
//! fog regions move on and the sea's foam ages. Beside a held output that is
//! watched, it leaves those alone, as every reading does.
//!
//! Deferred textures and meshes (`prepare.rs`) are not waited for: workers
//! make them whether or not anything draws.
//!
//! An output that draws only what changed (the stream) goes on drawing a held
//! scene until it has settled too ([`Renderer::frames_to_settle`]), and again
//! when a small change of light has waited long enough to be baked
//! ([`Renderer::settles_again`]).

use crate::camera;
use crate::{Instant, Renderer};

/// The frames' shares a still takes at most: it draws what there is after.
const SETTLE_FRAMES: u32 = 512;

/// The frames after which the slowest filter, which takes a tenth of each,
/// has forgotten what the scene was before.
const FILTER_FRAMES: u32 = 60;

impl Renderer {
    /// How many more frames an unchanged scene still changes over, given that
    /// the frame before the one just drawn answered `left`, or `None` where
    /// that one drew a change.
    pub(crate) fn frames_to_settle(&self, left: Option<u32>) -> u32 {
        let environment = &self.tables.environment;
        let clouds =
            crate::frame::drawn_clouds(environment.clouds, environment.cloud_regions.len());
        let filtered = (clouds.is_some() && self.volumetric_clouds_drawn())
            || self.volumetric_fog_reach().is_some()
            || (environment.powder_smoke.is_some() && self.powder.is_some())
            || (self.upscaled.method).is_some_and(crate::UpscaleMethod::temporal);
        let after = if filtered { FILTER_FRAMES } else { 0 };
        let tracing = (self.ray_scene_readout())
            .is_some_and(|scene| scene.refused.is_none() && scene.waiting > 0);
        let building = self.sky_light_unfinished()
            || self.probes.readout().pending
            || self.impostors.readout().pending > 0
            // A frame without a world view draws none of these maps.
            || (self.horizon_followed && self.terrain_horizon.unfinished())
            || self.squares_wait == Some(true)
            || self.shadows.layers.iter().any(|layer| layer.awaits_rest())
            || self.garments.moving()
            || tracing;
        if building {
            // One more shows what the last share finished.
            after.max(1)
        } else {
            left.map_or(after, |left| left.saturating_sub(1))
        }
    }

    /// When a frame of an unchanged scene next has something to do, once it
    /// has settled: the indirect light volume follows a light that drifted.
    pub(crate) fn settles_again(&self) -> Option<Instant> {
        self.tables.environment.indirect_light?;
        self.probes.drift_due()
    }

    /// Whether no output frame has drawn the last changes, or any at all.
    pub(crate) fn undrawn(&self) -> bool {
        self.undrawn
    }

    /// The output passed changes over without drawing them: nobody watches.
    pub(crate) fn passed_over(&mut self) {
        self.undrawn = true;
    }

    /// Prepare the scene for a still of `size` at `time_seconds`, as often as
    /// frames would have to until nothing is left that they spread. Returns
    /// the rows uploaded.
    pub(crate) fn settle(&mut self, time_seconds: f64, size: (u32, u32)) -> u32 {
        self.advance_impostors(true);
        self.terrain_horizon.finish();
        let mut light = self.sky_light.front();
        let mut uploaded = self.prepare();
        let Some(mut primary) = self.primary_overlay_camera(time_seconds, size) else {
            return uploaded;
        };
        if let Some(observer) = self.observer_pose() {
            primary.pose = observer;
        }
        let id = self.first_primary_camera_id();
        let camera = camera::camera_matrices(primary.pose, &primary.projection, primary.aspect);
        let mut baked = false;
        let mut traced = false;
        for _ in 0..SETTLE_FRAMES {
            let clear = self.environment_clear();
            let captured = self.capture_sky(&camera, id.as_deref(), clear);
            let tracing = self
                .ray_scene_readout()
                .is_some_and(|scene| scene.refused.is_none() && scene.waiting > 0);
            let lit = std::mem::replace(&mut light, self.sky_light.front()) != light;
            let sky = captured || lit || self.sky_light_unfinished();
            if tracing {
                self.gpu.wait();
            }
            // The volume takes the sky's light, so it bakes once that is built.
            if !sky && !baked && self.probes.readout().pending {
                self.probes.recall(&self.gpu);
                self.bake_dirty_bricks();
                baked = true;
            } else if !sky && !tracing && !traced {
                break;
            }
            // Once more after the last build, whose rows the next frame has.
            traced = tracing;
            uploaded += self.prepare();
        }
        uploaded
    }
}
