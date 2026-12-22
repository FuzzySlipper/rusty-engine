//! What an animation controller plays on its instance: its motions as
//! weighted clip times. Direct playback ([`crate::PlaybackState`]) is the
//! other thing an instance can play.

use std::collections::BTreeMap;

use render_model::{wrap, AnimationLoopMode, ClipAction};
use render_presentation::{AnimationControllerState, ResolvedAnimationMotion, BLEND_WEIGHT_SCALE};

/// An animation controller's state as the clips it plays, from `since`.
#[derive(Clone, Debug)]
pub struct ControllerPlayback {
    /// The controller tick the clip times are at.
    tick: u64,
    /// The Engine time the state took effect at.
    since: f64,
    /// Every clip the state plays, by descriptor id.
    clips: BTreeMap<String, ControllerClip>,
}

#[derive(Clone, Debug)]
struct ControllerClip {
    /// The clip's time at `since`, in seconds.
    seconds: f64,
    /// How fast it plays from there.
    speed: f64,
    /// Its share of the state's motion, a transition's two motions mixed.
    weight: f32,
    /// Its index in the instance's clip table.
    index: Option<usize>,
}

impl ControllerPlayback {
    /// What `state` plays, taking effect at `now`. A clip that `prior`, the
    /// same controller's playback before, plays too goes on from its time
    /// there by the ticks between; any other starts at its start.
    pub fn of(
        state: &AnimationControllerState,
        tick_duration_millis: u32,
        prior: Option<&Self>,
        now: f64,
    ) -> Self {
        let elapsed = prior.map_or(0.0, |prior| {
            state.controller_tick.saturating_sub(prior.tick) as f64
                * f64::from(tick_duration_millis)
                / 1_000.0
        });
        let scale = BLEND_WEIGHT_SCALE as f32;
        let mut clips = BTreeMap::<String, ControllerClip>::new();
        let mut lay = |motion: &ResolvedAnimationMotion, share: f32| {
            let blend = motion.blend_weight_milli as f32 / scale;
            let speed = f64::from(motion.speed_milli) / f64::from(scale);
            let first = (&motion.clip_a, 1.0 - blend);
            for (clip, weight) in
                std::iter::once(first).chain(motion.clip_b.as_ref().map(|clip| (clip, blend)))
            {
                let laid = clips.entry(clip.clone()).or_insert_with(|| ControllerClip {
                    seconds: 0.0,
                    speed,
                    weight: 0.0,
                    index: None,
                });
                laid.speed = speed;
                laid.weight += (share * weight).max(0.0);
            }
        };
        match &state.transition {
            None => lay(&state.motion, 1.0),
            Some(transition) => {
                let progress = if transition.duration_ticks == 0 {
                    1.0
                } else {
                    (transition.elapsed_ticks as f32 / transition.duration_ticks as f32)
                        .clamp(0.0, 1.0)
                };
                lay(&state.motion, 1.0 - progress);
                lay(&transition.target_motion, progress);
            }
        }
        for (name, clip) in &mut clips {
            if let Some(before) = prior.and_then(|prior| prior.clips.get(name)) {
                clip.seconds = before.seconds + elapsed * clip.speed;
            }
        }
        Self {
            tick: state.controller_tick,
            since: now,
            clips,
        }
    }

    /// Binds the clips to `index`'s clip table.
    pub fn resolve(&mut self, index: &dyn Fn(&str) -> Option<usize>) {
        for (name, clip) in &mut self.clips {
            clip.index = index(name);
        }
    }

    /// The weighted clip times at `now`, each clip repeating. An unresolved
    /// clip plays nothing.
    pub fn actions(&self, now: f64, duration: &dyn Fn(usize) -> f32) -> Vec<ClipAction> {
        let elapsed = (now - self.since).max(0.0);
        self.clips
            .values()
            .filter(|clip| clip.weight > 0.0)
            .filter_map(|clip| {
                let index = clip.index?;
                let time = wrap(
                    clip.seconds + elapsed * clip.speed,
                    duration(index),
                    AnimationLoopMode::Repeat,
                );
                Some((index, time, clip.weight))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use render_presentation::AnimationTransitionState;

    /// Longer than any time below, so none wraps.
    const LENGTH: f32 = 100.0;
    const CLIPS: [&str; 3] = ["idle", "run", "walk"];
    const TICK_MILLIS: u32 = 1_000;

    fn state(
        tick: u64,
        motion: ResolvedAnimationMotion,
        transition: Option<(u32, ResolvedAnimationMotion)>,
    ) -> AnimationControllerState {
        AnimationControllerState {
            entity: 1,
            graph_id: "locomotion".to_owned(),
            graph_version: 1,
            asset_id: "animated-mesh/hero".to_owned(),
            current_state_id: "state".to_owned(),
            revision: tick,
            controller_tick: tick,
            parameters: BTreeMap::new(),
            motion,
            transition: transition.map(|(elapsed_ticks, target_motion)| AnimationTransitionState {
                transition_id: "idle.move".to_owned(),
                from_state_id: "idle".to_owned(),
                to_state_id: "move".to_owned(),
                elapsed_ticks,
                duration_ticks: 2,
                target_motion,
            }),
            transition_fact: None,
        }
    }

    fn actions(playback: &ControllerPlayback, now: f64) -> Vec<(&'static str, f32, f32)> {
        let mut playback = playback.clone();
        playback.resolve(&|clip| CLIPS.iter().position(|known| *known == clip));
        playback
            .actions(now, &|_| LENGTH)
            .into_iter()
            .map(|(clip, time, weight)| (CLIPS[clip], time, weight))
            .collect()
    }

    /// Each clip keeps its own time through a transition and into the state
    /// it leads to, by the controller's ticks, and between updates by Engine
    /// time.
    #[test]
    fn clip_times_carry_through_a_transition_into_the_next_state() {
        let idle = ResolvedAnimationMotion {
            clip_a: "idle".to_owned(),
            clip_b: None,
            blend_weight_milli: 0,
            speed_milli: 1_000,
        };
        let moving = ResolvedAnimationMotion {
            clip_a: "walk".to_owned(),
            clip_b: Some("run".to_owned()),
            blend_weight_milli: 250,
            speed_milli: 2_000,
        };
        let play = |state: &AnimationControllerState, prior: Option<&ControllerPlayback>, now| {
            ControllerPlayback::of(state, TICK_MILLIS, prior, now)
        };
        let attached = play(&state(0, idle.clone(), None), None, 10.0);
        assert_eq!(actions(&attached, 10.0), [("idle", 0.0, 1.0)]);
        assert_eq!(actions(&attached, 10.5), [("idle", 0.5, 1.0)]);

        // The transition starts: its target's clips are at their start and
        // have no weight yet.
        let started = play(
            &state(1, idle.clone(), Some((0, moving.clone()))),
            Some(&attached),
            11.0,
        );
        assert_eq!(actions(&started, 11.0), [("idle", 1.0, 1.0)]);
        let halfway = play(
            &state(2, idle, Some((1, moving.clone()))),
            Some(&started),
            12.0,
        );
        assert_eq!(
            actions(&halfway, 12.0),
            [
                ("idle", 2.0, 0.5),
                ("run", 2.0, 0.125),
                ("walk", 2.0, 0.375)
            ]
        );
        let completed = play(&state(3, moving, None), Some(&halfway), 13.0);
        assert_eq!(
            actions(&completed, 13.25),
            [("run", 4.5, 0.25), ("walk", 4.5, 0.75)],
            "the target's clips carry their times into the new state"
        );
    }
}
