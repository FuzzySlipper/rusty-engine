use std::collections::HashMap;

use crate::Chance;

/// One of the two things that touch.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EarSide {
    /// Which thing; zero for the ground, walls and all else that stands.
    pub body: u64,
    /// Kilograms; infinite for what does not move.
    pub mass: f32,
    /// The edge of a cube of its volume, in metres. The ear does not look at
    /// it, nor at `material`: they can be found out for what is heard alone.
    pub size: f32,
    /// Whose sound it has; `None` is silent.
    pub material: Option<u32>,
}

/// A contact of a solver's step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EarContact {
    pub first: EarSide,
    pub second: EarSide,
    pub point: [f32; 3],
    /// Along which they press on each other, of any length and either way.
    pub normal: [f32; 3],
    /// Newton seconds over the step.
    pub impulse: f32,
    /// How fast the surfaces slide over each other, in metres per second.
    pub slip: f32,
    /// How fast one goes along the other's surface: what slides goes as fast
    /// as it slips, and what rolls goes without.
    pub pace: f32,
    /// One of them was only just put there. What it presses with is what lies
    /// on it, not a blow: a wall is built, or a piece of it comes loose.
    pub new: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchKind {
    Blow,
    Slide,
    Roll,
}

/// Something to be heard of one contact.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Touch {
    pub kind: TouchKind,
    pub first: EarSide,
    pub second: EarSide,
    pub point: [f32; 3],
    pub normal: [f32; 3],
    /// When in the step, in seconds from its start.
    pub after: f32,
    /// How fast they met, slide or roll, in metres per second.
    pub speed: f32,
    /// Joules of the blow, or what the slide or the roll loses in the step.
    pub energy: f32,
}

/// What two things have pressed on each other with lately.
#[derive(Debug, Clone, Copy)]
struct Load {
    impulse: f32,
    seen: u64,
    /// Until this step the solver only finds out what lies on them.
    settles: u64,
}

/// Tells blows and slides from what only rests. A thing that lies still
/// presses with its weight, and with that of all that lies on it, in every
/// step: each pair's usual impulse is learnt, and only what goes beyond it is
/// a blow.
#[derive(Debug, Clone)]
pub struct ContactEar {
    loads: HashMap<(u64, u64), Load>,
    step: u64,
    chance: Chance,
}

/// A blow slower than this is not heard, in metres per second.
const SLOWEST_BLOW: f32 = 0.12;
/// The fastest blow that sounds any harder.
const FASTEST_BLOW: f32 = 12.0;
/// A pair's load is a blow only above this many times its usual one.
const BEYOND_REST: f32 = 1.5;
const SLOWEST_SLIDE: f32 = 0.15;
const FRICTION: f32 = 0.5;
/// What slips less than this share of its pace rolls.
const ROLLS: f32 = 0.5;
const SLOWEST_ROLL: f32 = 0.3;
const ROLLING_RESISTANCE: f32 = 0.04;
/// Things that parted this many steps ago are strangers again. A stack that
/// trembles parts and meets all the time.
const REMEMBERED_STEPS: u64 = 15;
/// How often to listen to what lies still, so that it is no stranger, and its
/// load no blow, when it wakes.
const STILL_STEPS: u64 = REMEMBERED_STEPS / 2;
/// How long the solver takes to spread the load through what was just put
/// there.
const SETTLING_STEPS: u64 = 12;

impl Default for ContactEar {
    fn default() -> Self {
        Self {
            loads: HashMap::new(),
            step: 0,
            chance: Chance::new(1),
        }
    }
}

impl ContactEar {
    /// Whether the next step needs the contacts between things that lie still.
    /// They are silent, and most of what touches after a wall came down.
    pub fn wants_still(&self) -> bool {
        (self.step + 1).is_multiple_of(STILL_STEPS)
    }

    /// The touches of one step of `seconds` under `gravity` (metres per second
    /// squared), added to `touches`. The solver says a pair at most once, or
    /// the shares of one pair one after another.
    pub fn listen(
        &mut self,
        contacts: impl IntoIterator<Item = EarContact>,
        seconds: f32,
        gravity: f32,
        touches: &mut Vec<Touch>,
    ) {
        self.step += 1;
        let mut contacts = contacts.into_iter().peekable();
        while let Some(mut contact) = contacts.next() {
            let pair = (contact.first.body, contact.second.body);
            while let Some(more) =
                contacts.next_if(|more| (more.first.body, more.second.body) == pair)
            {
                if more.impulse > contact.impulse {
                    contact.point = more.point;
                    contact.normal = more.normal;
                    contact.slip = more.slip;
                    contact.pace = more.pace;
                }
                contact.impulse += more.impulse;
                contact.new |= more.new;
            }
            self.touch(contact, pair, seconds, gravity, touches);
        }
        if self.step.is_multiple_of(REMEMBERED_STEPS) {
            let oldest = self.step - REMEMBERED_STEPS;
            self.loads.retain(|_, load| load.seen >= oldest);
        }
    }

    fn touch(
        &mut self,
        contact: EarContact,
        pair: (u64, u64),
        seconds: f32,
        gravity: f32,
        touches: &mut Vec<Touch>,
    ) {
        let inverse = contact.first.mass.recip() + contact.second.mass.recip();
        if inverse <= 0.0 || !inverse.is_finite() {
            return;
        }
        let mass = inverse.recip();
        let own = mass * gravity * seconds;
        let load = self.loads.entry(pair).or_insert(Load {
            impulse: own,
            seen: self.step,
            settles: 0,
        });
        if load.seen + REMEMBERED_STEPS < self.step {
            load.impulse = own;
        }
        if contact.new {
            load.settles = self.step + SETTLING_STEPS;
        }
        if self.step < load.settles {
            load.impulse = contact.impulse.max(load.impulse);
        }
        let usual = load.impulse.max(own);
        let learn = if contact.impulse < usual { 0.35 } else { 0.5 };
        load.impulse = usual + learn * (contact.impulse.min(4.0 * usual) - usual);
        load.seen = self.step;
        let speed = ((contact.impulse - BEYOND_REST * usual) / mass).min(FASTEST_BLOW);
        let mut add = |kind, speed: f32, energy| {
            touches.push(Touch {
                kind,
                first: contact.first,
                second: contact.second,
                point: contact.point,
                normal: contact.normal,
                // The solver has only the step: all at its start would beat at
                // the step's own rate.
                after: self.chance.unit() * seconds,
                speed,
                energy,
            });
        };
        if speed > SLOWEST_BLOW {
            add(TouchKind::Blow, speed, 0.5 * mass * speed * speed);
        }
        if contact.impulse <= 0.0 {
            return;
        }
        if contact.pace > SLOWEST_ROLL && contact.slip < ROLLS * contact.pace {
            let lost = ROLLING_RESISTANCE * contact.impulse * contact.pace;
            add(TouchKind::Roll, contact.pace, lost);
        } else if contact.slip > SLOWEST_SLIDE {
            let lost = FRICTION * contact.impulse * contact.slip;
            add(TouchKind::Slide, contact.slip, lost);
        }
    }

    /// Forgets every pair, as when the world is another one.
    pub fn forget(&mut self) {
        self.loads.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: f32 = 1.0 / 60.0;
    const GRAVITY: f32 = 9.81;

    fn side(body: u64, mass: f32) -> EarSide {
        EarSide {
            body,
            mass,
            size: 0.2,
            material: Some(0),
        }
    }

    fn contact(impulse: f32, slip: f32) -> EarContact {
        EarContact {
            first: side(1, 10.0),
            second: side(0, f32::INFINITY),
            point: [0.0; 3],
            normal: [0.0, 1.0, 0.0],
            impulse,
            slip,
            pace: slip,
            new: false,
        }
    }

    fn heard(ear: &mut ContactEar, contact: EarContact) -> Vec<Touch> {
        let mut touches = Vec::new();
        ear.listen([contact], STEP, GRAVITY, &mut touches);
        touches
    }

    #[test]
    fn a_blow_says_how_fast_it_was_and_rest_is_silent() {
        let mut ear = ContactEar::default();
        let weight = 10.0 * GRAVITY * STEP;
        let landed = heard(&mut ear, contact(30.0 + 1.5 * weight, 0.0));
        assert_eq!(landed.len(), 1);
        assert!((landed[0].speed - 3.0).abs() < 1e-3, "{landed:?}");
        assert!((landed[0].energy - 45.0).abs() < 0.1);
        assert!((0.0..STEP).contains(&landed[0].after));
        for _ in 0..100 {
            assert_eq!(heard(&mut ear, contact(weight, 0.0)), []);
        }
    }

    /// The lowest brick of a stack carries far more than its own weight.
    #[test]
    fn a_load_that_stays_is_learnt() {
        let mut ear = ContactEar::default();
        let loaded = 40.0 * 10.0 * GRAVITY * STEP;
        let blows: usize = (0..60)
            .map(|_| heard(&mut ear, contact(loaded, 0.0)).len())
            .sum();
        assert!(blows <= 4, "{blows} blows of a stack that only stands");
        assert_eq!(heard(&mut ear, contact(loaded, 0.0)), []);
        assert_eq!(heard(&mut ear, contact(3.0 * loaded, 0.0)).len(), 1);
    }

    #[test]
    fn a_load_that_lay_still_is_no_blow_as_it_wakes() {
        let mut ear = ContactEar::default();
        let loaded = contact(40.0 * 10.0 * GRAVITY * STEP, 0.0);
        for _ in 0..60 {
            heard(&mut ear, loaded);
        }
        for _ in 0..100 {
            let still = ear.wants_still().then_some(loaded);
            ear.listen(still, STEP, GRAVITY, &mut Vec::new());
        }
        assert_eq!(heard(&mut ear, loaded), []);
    }

    #[test]
    fn what_was_just_put_under_a_load_is_silent() {
        let mut ear = ContactEar::default();
        let loaded = contact(40.0 * 10.0 * GRAVITY * STEP, 0.0);
        let new = EarContact {
            new: true,
            ..loaded
        };
        assert_eq!(heard(&mut ear, new), []);
        assert_eq!(heard(&mut ear, loaded), []);
    }

    #[test]
    fn a_slide_is_heard_while_it_lasts_and_shares_of_a_pair_count_once() {
        let mut ear = ContactEar::default();
        let weight = 10.0 * GRAVITY * STEP;
        let slid = heard(&mut ear, contact(weight, 2.0));
        assert_eq!(slid.len(), 1);
        assert_eq!(slid[0].kind, TouchKind::Slide);
        let mut touches = Vec::new();
        ear.listen(
            [contact(20.0, 0.0), contact(25.0, 0.0)],
            STEP,
            GRAVITY,
            &mut touches,
        );
        assert_eq!(touches.len(), 1);
        assert!(touches[0].speed > 4.0);
    }

    #[test]
    fn what_goes_along_without_slipping_rolls() {
        let mut ear = ContactEar::default();
        let mut barrel = contact(10.0 * GRAVITY * STEP, 0.05);
        barrel.pace = 2.0;
        let rolled = heard(&mut ear, barrel);
        assert_eq!(rolled.len(), 1);
        assert_eq!((rolled[0].kind, rolled[0].speed), (TouchKind::Roll, 2.0));
    }
}
