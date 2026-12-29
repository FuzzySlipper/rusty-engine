//! What a frame draws with, beside its objects, that a driver takes seconds
//! to compile the first time: the passes that trace rays, and the sea. NVIDIA's
//! takes ten seconds for the traced lamps and thirteen for what the sea mirrors,
//! and a frame that made them held the window up for as long.
//!
//! On an output the workers make them (`prepare.rs`), as they make what the
//! objects draw with, and a frame draws without until they are in: lamps and
//! the sun with shadow maps, fog and occlusion without rays, no traced light
//! from around, no sea. A batch waits for those its call asks for, and options
//! for those they need (`Renderer::prepare_options`). A renderer that only
//! reads makes them where it first draws with them.
//!
//! The picture's last step and its clouds take part of a second each. The
//! first picture makes its own; those that other settings, clouds or fog
//! draw with are made here, before a frame needs them.

use crate::pipelines::Background;
use crate::prepare::{Definition, Prepared};
use crate::shaders::Shaders;
use crate::target::ColorTarget;
use crate::Renderer;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlowPass {
    /// The sea's surface and what lies under it in this target, and the rays
    /// its surface mirrors by where the target has those.
    Sea(ColorTarget),
    /// The direct light of every lamp that casts (`ray_direct.rs`).
    Lamps,
    /// The sun's shadows (`ray_shadows.rs`).
    SunMask,
    /// Ambient occlusion by rays (`ray_shadows.rs`).
    Occlusion,
    /// The volumetric fog's light, the sun's by rays.
    FogLight,
    /// Global illumination (`ray_gi.rs`).
    Paths,
    /// Its paths where something bows in the wind.
    BowedPaths,
    /// The finish of an image, by its key (`Finish::made`).
    Finish(ColorTarget),
    /// The clouds of a background, flat or marched, in its target.
    Clouds(ColorTarget, Background),
}

/// The pipelines of one.
pub(crate) enum SlowPipelines {
    Sea(Box<crate::ocean::SeaPipelines>),
    Compute(wgpu::ComputePipeline),
    Draw(wgpu::RenderPipeline),
    Paths(Box<crate::ray_gi::Pipelines>),
}

pub(crate) type SlowWork = Box<dyn FnOnce(&wgpu::Device, &mut Shaders) -> SlowPipelines + Send>;

/// Those made, but what the finish and the background keep with their own.
#[derive(Default)]
pub(crate) struct SlowPasses(Vec<(SlowPass, SlowPipelines)>);

impl SlowPasses {
    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.0.len()
    }

    pub fn get(&self, pass: SlowPass) -> Option<&SlowPipelines> {
        (self.0.iter()).find_map(|(made, pipelines)| (*made == pass).then_some(pipelines))
    }

    pub fn compute(&self, pass: SlowPass) -> Option<&wgpu::ComputePipeline> {
        match self.get(pass)? {
            SlowPipelines::Compute(pipeline) => Some(pipeline),
            _ => None,
        }
    }

    pub fn sea(&self, target: ColorTarget) -> Option<&crate::ocean::SeaPipelines> {
        match self.get(SlowPass::Sea(target.for_sea()))? {
            SlowPipelines::Sea(pipelines) => Some(pipelines),
            _ => None,
        }
    }

    pub fn paths(&self) -> Option<&crate::ray_gi::Pipelines> {
        match self.get(SlowPass::Paths)? {
            SlowPipelines::Paths(pipelines) => Some(pipelines),
            _ => None,
        }
    }

    pub fn keep(&mut self, pass: SlowPass, pipelines: SlowPipelines) {
        if self.get(pass).is_none() {
            self.0.push((pass, pipelines));
        }
    }
}

impl Renderer {
    /// Whether `pass` can draw. Asks for it if not, or makes it here where
    /// nothing else would.
    pub(crate) fn slow_pass_ready(&mut self, pass: SlowPass) -> bool {
        if self.slow_pass_made(pass) {
            return true;
        }
        if !self.names_targets {
            let Some(work) = self.slow_work(pass) else {
                return false;
            };
            let made = work(&self.gpu.device, &mut self.layouts.shaders);
            self.keep_slow_pass(pass, made);
            return true;
        }
        let id = format!("{pass:?}");
        if !self.preparation.join(&id) {
            if let Some(work) = self.slow_work(pass) {
                let device = self.gpu.device.clone();
                let make = move || {
                    let made = crate::variants::with_family(|shaders| work(&device, shaders));
                    Ok(Prepared::Slow(pass, made))
                };
                self.preparation.start(id, Definition::Slow, Box::new(make));
            }
        }
        false
    }

    fn slow_pass_made(&self, pass: SlowPass) -> bool {
        match pass {
            SlowPass::Finish(key) => self.finish.made(key),
            SlowPass::Clouds(target, part) => {
                (self.pipelines.iter()).any(|set| set.target == target && set.background_made(part))
            }
            _ => self.slow_passes.get(pass).is_some(),
        }
    }

    pub(crate) fn keep_slow_pass(&mut self, pass: SlowPass, pipelines: SlowPipelines) {
        match (pass, pipelines) {
            (SlowPass::Finish(key), SlowPipelines::Draw(made)) => self.finish.keep(key, made),
            (SlowPass::Clouds(target, part), SlowPipelines::Draw(made)) => {
                let index = self.pipeline_set(target);
                self.pipelines[index].keep_background(part, made);
            }
            (pass, pipelines) => self.slow_passes.keep(pass, pipelines),
        }
    }

    /// How `pass` is made, from what a worker can take along.
    fn slow_work(&self, pass: SlowPass) -> Option<SlowWork> {
        let frame = self.layouts.frame.clone();
        let rays = self.layouts.ray.clone();
        Some(match pass {
            SlowPass::Sea(target) => self.ocean.as_ref()?.work(target),
            SlowPass::Lamps => crate::ray_direct::work(frame, rays?),
            SlowPass::SunMask => crate::ray_shadows::mask_work(rays?),
            SlowPass::Occlusion => crate::ray_shadows::occlusion_work(rays?),
            SlowPass::FogLight => self.volumetric_fog.traced_work(frame, rays?),
            SlowPass::Paths => crate::ray_gi::work(frame, rays?),
            SlowPass::BowedPaths => crate::ray_gi::bowed_work(frame, rays?),
            SlowPass::Finish(key) => {
                let work = self.finish.work(key);
                Box::new(move |device, _| SlowPipelines::Draw(work(device)))
            }
            SlowPass::Clouds(target, part) => {
                let work = self.layouts.background_work(target, part);
                Box::new(move |device, _| SlowPipelines::Draw(work(device)))
            }
        })
    }

    /// Ask for what the scene draws with under the options in effect, before
    /// a frame does: a call's batch waits for it then. Whether all of it is
    /// there.
    pub(crate) fn ask_slow_passes(&mut self) -> bool {
        let mut wanted = Vec::new();
        let sun = self.ray_shadows_drawn() && self.world_sun_casts();
        let lamps = self.ray_direct_drawn();
        if lamps {
            wanted.push(SlowPass::Lamps);
        } else if sun {
            wanted.push(SlowPass::SunMask);
        }
        if self.ray_occlusion_drawn() {
            wanted.push(SlowPass::Occlusion);
        }
        if sun && self.volumetric_fog_reach().is_some() {
            wanted.push(SlowPass::FogLight);
        }
        self.make_ocean();
        let sea = self.ocean.is_some() && self.tables.environment.ocean.is_some();
        for (target, layers) in self.view_targets() {
            let world = layers & crate::frame::ViewLayer::World.bit() != 0;
            if !world || target.submerged || target.fog_apart {
                continue;
            }
            if target.ray_gi {
                wanted.push(SlowPass::Paths);
            }
            if sea {
                wanted.push(SlowPass::Sea(target.for_sea()));
            }
            // With the fog apart where something blends in the view.
            for format in self.finish.formats() {
                let key = ColorTarget::new(format, target.samples);
                wanted.push(SlowPass::Finish(key));
                if self.fogs_apart() {
                    wanted.push(SlowPass::Finish(key.fog_apart()));
                }
            }
        }
        if crate::frame::drawn_clouds(&self.tables.environment).is_some() {
            let clouds = if self.volumetric_clouds_drawn() {
                Background::MarchedClouds
            } else {
                Background::Clouds
            };
            let drawn = self.pipelines.iter().filter(|set| set.has_background());
            wanted.extend(drawn.map(|set| SlowPass::Clouds(set.target, clouds)));
        }
        let mut ready = true;
        for pass in wanted {
            ready &= self.slow_pass_ready(pass);
        }
        ready
    }
}
