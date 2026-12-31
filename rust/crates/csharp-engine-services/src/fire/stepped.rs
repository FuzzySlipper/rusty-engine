//! Fires that burn by the product's steps (`FireStepping.Product`): the same
//! steps with the same calls between them come out the same, on any machine and
//! however many of them a call makes.

use std::collections::{BTreeMap, VecDeque};

use csharp_engine_abi::NativeFireStepRequest;
use flow_fire::STEP;

use super::{
    give, refused,
    worker::{Changes, Segment},
    Burns, Frame, RuntimeFireBridge,
};
use crate::{voxel_place::Gift, CsharpEngineServicesError};

/// Seconds by which the product's sums may miss a step of the fire's.
const STEPS_MISS: f64 = 1.0e-6;

/// A fire that burns by the product's steps. Its worker only ever gets whole
/// pieces of time with all that was done before them, and each waits for the
/// one before: so nothing it does depends on when a thread ran.
#[derive(Default)]
pub(super) struct Stepped {
    /// What was changed since the worker was last handed anything.
    pub(super) changes: Changes,
    /// The number of the last change it was handed.
    handed: u64,
    /// Seconds the product gave that the fire has yet to burn.
    left: f64,
    /// How far it is on the way from one of the fire's steps to the next, and
    /// whether it has just begun that way.
    into: f64,
    begun: bool,
    /// Seconds in which it was at rest and the worker had nothing to do.
    pub(super) rested: f64,
    /// What it gave places in its last step.
    gifts: BTreeMap<u64, Vec<Gift>>,
}

impl Burns {
    /// Waits for what the product had it do: what is read of it is then as that
    /// left it.
    pub(super) fn catch_up(&mut self) {
        let Some(stepped) = &self.stepped else { return };
        let handed = stepped.handed;
        if self.latest.revision < handed {
            let did = self.worker.wait_for(handed);
            let gifts = self.take(did);
            give(&mut self.stepped.as_mut().expect("seen above").gifts, gifts);
        }
    }

    /// Hands the worker of a stepped fire all that was changed, and seconds to
    /// burn under it.
    pub(super) fn hand_over(&mut self, seconds: f64) {
        let rests = self.rests() && !self.latest.weathers;
        let Some(stepped) = &mut self.stepped else {
            return;
        };
        if rests {
            stepped.rested += seconds;
            return;
        }
        self.revision += 1;
        stepped.handed = self.revision;
        let mut changes = std::mem::take(&mut stepped.changes);
        changes.revision = Some(self.revision);
        let mut batch = VecDeque::new();
        let rested = std::mem::take(&mut stepped.rested);
        for (changes, seconds) in [(Changes::default(), rested), (changes, seconds)] {
            batch.push_back(Segment { changes, seconds });
            self.admitted += seconds;
        }
        self.worker.lane.hand_batch(batch);
    }
}

impl RuntimeFireBridge {
    /// Has a fire of the product's stepping burn on. It goes from one of the
    /// fire's own steps to the next, however the product cuts its time: only
    /// then does it get the ground it asked for and the air of its places, and
    /// they its heat, so none of that depends on the cut either.
    pub(super) fn step(
        &mut self,
        request: &NativeFireStepRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let session = self.fire(request.fire)?.session;
        if self.fire(request.fire)?.stepped.is_none() {
            return Err(refused(
                "this fire burns by the updates; make it with FireStepping.Product to step it",
            ));
        }
        if !(request.seconds > 0.0 && request.seconds.is_finite()) {
            return Err(refused(format!(
                "a fire is stepped by some seconds above 0, not {}",
                request.seconds
            )));
        }
        let (bodies, places) = (self.bodies()?, self.places()?);
        self.part(bodies);
        bodies.sync_place_bodies();
        let fire = (self.fires.get_mut(&request.fire.value)).expect("found above");
        let mut left = request.seconds + fire.stepped.as_ref().expect("seen above").left;
        while left > STEPS_MISS {
            fire.catch_up();
            let stepped = fire.stepped.as_mut().expect("seen above");
            let begins = !std::mem::replace(&mut stepped.begun, true);
            let rest = STEP - stepped.into;
            let ends = left >= rest - STEPS_MISS;
            let piece = if ends { rest } else { left };
            left -= piece;
            stepped.into += piece;
            if ends {
                (stepped.into, stepped.begun) = (0.0, false);
            }
            let gifts = match ends {
                true => std::mem::take(&mut stepped.gifts),
                false => BTreeMap::new(),
            };
            if let (Ok(scene), Ok(publication)) = (
                self.spatial.scene(session),
                self.spatial.cursor_identity(session),
            ) {
                fire.hand_over_bodies(bodies, &Frame::of(&scene));
                fire.hand_over_ground(&scene, publication, begins);
            }
            fire.hand_over_solids(places);
            if begins {
                places.meet(request.fire.value);
                fire.hand_over_air(places);
            }
            fire.hand_over_weather(places);
            fire.hand_over(piece);
            if ends {
                for (place, gifts) in gifts {
                    places.give(place, &gifts);
                }
                places.run_on(request.fire.value, STEP);
                // To begin another now is to wait for the one just handed over.
                // The fire changes only as one ends, so that is left to the next
                // call, and the worker has the time between.
                if left < STEP - STEPS_MISS {
                    break;
                }
            }
        }
        fire.stepped.as_mut().expect("seen above").left = left;
        Ok(())
    }
}
