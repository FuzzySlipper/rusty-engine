use catchlight_core::Puppet;
use catchlight_extension_animations::{AnimationPlayer, LiveInputs, Rig};

use crate::PuppetModel;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PuppetLoopMode {
    Loop,
    /// Plays to the clip's last frame and holds it.
    Once,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PuppetPlaybackState {
    Stopped,
    Playing,
    Paused,
    /// A `Once` clip reached its last frame and holds it.
    Completed,
}

/// One puppet's playback and the product's param values over it.
#[derive(Debug, Clone)]
pub struct PuppetPlayer {
    puppet: Puppet,
    player: AnimationPlayer,
    /// The product's value for each param, in the model's order.
    overrides: Vec<Option<f32>>,
    state: PuppetPlaybackState,
    mode: PuppetLoopMode,
    speed: f64,
    /// Seconds of clip played since it started, after speed.
    time: f64,
    /// Where a `Once` clip ends: its last frame's start.
    end: f64,
    values: Vec<f32>,
}

impl PuppetPlayer {
    /// Nothing plays; the puppet stands in its rest pose.
    #[must_use]
    pub fn new(model: &PuppetModel) -> Self {
        let mut player = Self {
            puppet: Puppet::new(model.model()),
            player: AnimationPlayer::new(model.clips.clone()),
            overrides: vec![None; model.params.len()],
            state: PuppetPlaybackState::Stopped,
            mode: PuppetLoopMode::Loop,
            speed: 1.0,
            time: 0.0,
            end: 0.0,
            values: Vec::new(),
        };
        player.pose(model, 0.0);
        player
    }

    /// Starts `clip` from its first frame. `false` when the model has no clip
    /// of that name; what played before keeps playing.
    pub fn play(
        &mut self,
        model: &PuppetModel,
        clip: &str,
        mode: PuppetLoopMode,
        speed: f64,
    ) -> bool {
        let Some(found) = model.clips.iter().find(|c| c.name == clip) else {
            return false;
        };
        if !self.player.play(clip) {
            return false;
        }
        if mode == PuppetLoopMode::Once {
            self.player.release();
        }
        self.end = f64::from(found.length.saturating_sub(1)) * f64::from(found.timestep);
        self.mode = mode;
        self.speed = speed;
        self.time = 0.0;
        self.state = PuppetPlaybackState::Playing;
        true
    }

    pub fn pause(&mut self) {
        if self.state == PuppetPlaybackState::Playing {
            self.state = PuppetPlaybackState::Paused;
        }
    }

    pub fn resume(&mut self) {
        if self.state == PuppetPlaybackState::Paused {
            self.state = PuppetPlaybackState::Playing;
        }
    }

    /// Stops the clip and returns the puppet to its rest pose under the
    /// product's param values.
    pub fn stop(&mut self, model: &PuppetModel) {
        self.player.stop();
        self.puppet = Puppet::new(model.model());
        self.state = PuppetPlaybackState::Stopped;
        self.time = 0.0;
    }

    pub fn set_speed(&mut self, speed: f64) {
        self.speed = speed;
    }

    /// The product's value for param `index`; a clip that keys the param
    /// plays over it.
    pub fn set_param(&mut self, index: usize, value: f32) {
        if let Some(slot) = self.overrides.get_mut(index) {
            *slot = Some(value);
        }
    }

    /// Plays `dt` seconds (times the speed) and poses the puppet. Returns
    /// whether any param's posed value changed.
    pub fn advance(&mut self, model: &PuppetModel, dt: f64) -> bool {
        let step = if self.state == PuppetPlaybackState::Playing {
            (dt * self.speed).max(0.0)
        } else {
            0.0
        };
        if self.state == PuppetPlaybackState::Playing {
            self.time += step;
            if self.mode == PuppetLoopMode::Once && self.time >= self.end {
                self.time = self.end;
                self.state = PuppetPlaybackState::Completed;
            }
        }
        self.pose(model, step as f32)
    }

    fn pose(&mut self, model: &PuppetModel, step: f32) -> bool {
        for (id, value) in model.params.iter().zip(&self.overrides) {
            if let Some(value) = value {
                self.puppet.set_param_value(id, *value);
            }
        }
        self.player.advance_with(
            &mut self.puppet,
            step,
            Rig::of(model.model()),
            &LiveInputs::default(),
        );
        self.puppet.tick(model.model(), 0.0);
        let mut changed = self.values.len() != model.params.len();
        self.values.resize(model.params.len(), 0.0);
        for ((value, id), default) in self
            .values
            .iter_mut()
            .zip(&model.params)
            .zip(&model.defaults)
        {
            let posed = self.puppet.param_value(id).unwrap_or(*default);
            if posed.to_bits() != value.to_bits() {
                *value = posed;
                changed = true;
            }
        }
        changed
    }

    /// The posed value of every param, in the model's order: what a drawer
    /// draws.
    #[must_use]
    pub fn values(&self) -> &[f32] {
        &self.values
    }

    #[must_use]
    pub const fn state(&self) -> PuppetPlaybackState {
        self.state
    }

    /// The playing clip's name, while one is started (playing, paused or
    /// completed).
    #[must_use]
    pub fn clip(&self) -> Option<&str> {
        self.player.playing()
    }

    /// Seconds into the clip, after speed; a looping clip's time grows past
    /// its length.
    #[must_use]
    pub const fn time(&self) -> f64 {
        self.time
    }
}
