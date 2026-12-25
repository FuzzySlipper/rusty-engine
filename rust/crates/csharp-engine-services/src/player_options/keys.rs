//! Which keys, mouse buttons and controller buttons do what: the actions a
//! game declares, what the player gave each, and the rules of changing one.
//!
//! Two actions clash on a control only if some set holds them both. A control
//! in use changes hands only when the player says so, and an action that is
//! left with none is named.

use runtime_input::{ControllerButton, KeyboardControl, PointerButton};
use serde::de::value::StrDeserializer;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Keys and mouse buttons an action can have at once.
pub(super) const KEY_SLOTS: usize = 2;

/// A key, a mouse button, a wheel notch or a controller button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Control {
    Key(KeyboardControl),
    Mouse(PointerButton),
    WheelUp,
    WheelDown,
    Button(ControllerButton),
}

/// These open the menu and end the choosing of a key, so no action has them
/// unless the game fixed it there.
const RESERVED: [Control; 2] = [
    Control::Key(KeyboardControl::Escape),
    Control::Button(ControllerButton::Button9),
];

const MOUSE: &str = "mouse-";

fn named<T: DeserializeOwned>(name: &str) -> Option<T> {
    T::deserialize(StrDeserializer::<serde::de::value::Error>::new(name)).ok()
}

fn name_of(control: impl Serialize) -> String {
    match serde_json::to_value(control) {
        Ok(Value::String(name)) => name,
        _ => String::new(),
    }
}

impl Control {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "wheel-up" => return Some(Self::WheelUp),
            "wheel-down" => return Some(Self::WheelDown),
            _ => {}
        }
        if let Some(button) = name.strip_prefix(MOUSE) {
            return named(button).map(Self::Mouse);
        }
        named(name)
            .map(Self::Button)
            .or_else(|| named(name).map(Self::Key))
    }

    /// The name it is kept and typed by.
    pub fn name(self) -> String {
        match self {
            Self::Key(key) => name_of(key),
            Self::Mouse(button) => format!("{MOUSE}{}", name_of(button)),
            Self::WheelUp => "wheel-up".to_owned(),
            Self::WheelDown => "wheel-down".to_owned(),
            Self::Button(button) => name_of(button),
        }
    }

    pub fn is_button(self) -> bool {
        matches!(self, Self::Button(_))
    }

    /// What a player calls it. A key is named by its place on a US keyboard,
    /// a controller button as on an Xbox pad.
    pub fn label(self) -> String {
        let name = self.name();
        let words = match name.as_str() {
            "wheel-up" => "Wheel up",
            "wheel-down" => "Wheel down",
            "mouse-primary" => "Left mouse",
            "mouse-secondary" => "Right mouse",
            "mouse-middle" => "Middle mouse",
            "mouse-back" => "Mouse back",
            "mouse-forward" => "Mouse forward",
            "button-0" => "A",
            "button-1" => "B",
            "button-2" => "X",
            "button-3" => "Y",
            "button-4" => "LB",
            "button-5" => "RB",
            "button-6" => "LT",
            "button-7" => "RT",
            "button-8" => "View",
            "button-9" => "Menu",
            "button-10" => "Left stick click",
            "button-11" => "Right stick click",
            "button-12" => "D-pad up",
            "button-13" => "D-pad down",
            "button-14" => "D-pad left",
            "button-15" => "D-pad right",
            "backquote" => "`",
            "minus" => "-",
            "equal" => "=",
            "bracket-left" => "[",
            "bracket-right" => "]",
            "backslash" | "intl-backslash" => "\\",
            "semicolon" => ";",
            "quote" => "'",
            "comma" => ",",
            "period" => ".",
            "slash" => "/",
            "shift-left" => "Left Shift",
            "shift-right" => "Right Shift",
            "control-left" => "Left Ctrl",
            "control-right" => "Right Ctrl",
            "alt-left" => "Left Alt",
            "alt-right" => "Right Alt",
            "arrow-up" => "Up",
            "arrow-down" => "Down",
            "arrow-left" => "Left",
            "arrow-right" => "Right",
            "escape" => "Esc",
            _ => "",
        };
        if !words.is_empty() {
            return words.to_owned();
        }
        for (prefix, before) in [("key-", ""), ("digit-", ""), ("numpad-", "Num ")] {
            if let Some(rest) = name.strip_prefix(prefix) {
                return format!("{before}{}", capital(rest));
            }
        }
        capital(&name.replace('-', " "))
    }

    fn entry(self) -> Value {
        json!({ "control": self.name(), "label": self.label() })
    }
}

fn capital(words: &str) -> String {
    let mut letters = words.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

/// Whether the player may choose between holding an action's key and
/// pressing it once for on and once for off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Switching {
    /// The game has only one way.
    No,
    Starts {
        switched: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Action {
    pub name: String,
    pub label: String,
    pub group: String,
    /// The sets it is in; in every one if none.
    pub sets: Vec<String>,
    /// The action whose controls it has until the player gives it its own.
    pub follows: String,
    /// Why the player cannot change it; empty where they can.
    pub fixed: String,
    pub switching: Switching,
    pub starts: Slots,
}

/// An action's controls: two of keyboard and mouse, one of the controller.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Slots {
    pub keys: [Option<Control>; KEY_SLOTS],
    pub button: Option<Control>,
}

impl Slots {
    pub fn all(&self) -> impl Iterator<Item = Control> + '_ {
        self.keys.iter().chain([&self.button]).copied().flatten()
    }

    fn slots(&mut self) -> impl Iterator<Item = &mut Option<Control>> {
        self.keys.iter_mut().chain([&mut self.button])
    }

    fn has(&self, control: Control) -> bool {
        self.all().any(|own| own == control)
    }
}

/// What the player gave one action; each part none where they left the
/// game's own.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct KeptAction {
    /// A name for each slot, empty for one without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<Vec<String>>,
    /// Empty for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switched: Option<bool>,
}

impl KeptAction {
    fn keep_keys(&mut self, keys: &[Option<Control>]) {
        let name = |key: &Option<Control>| key.map(Control::name).unwrap_or_default();
        self.keys = Some(keys.iter().map(name).collect());
    }

    fn keep_button(&mut self, button: Option<Control>) {
        self.button = Some(button.map(Control::name).unwrap_or_default());
    }

    fn keep(&mut self, slots: &Slots, buttons: bool) {
        if buttons {
            self.keep_button(slots.button);
        } else {
            self.keep_keys(&slots.keys);
        }
    }
}

pub(super) type KeptActions = BTreeMap<String, KeptAction>;

/// What to do about a control another action has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum OnClash {
    /// Change nothing and say who has it.
    Ask,
    /// The others lose it.
    Take,
    /// The others get what this action had, or nothing changes.
    Swap,
}

/// The actions of a game with what each has now.
pub(super) struct Keys<'a> {
    actions: Vec<&'a Action>,
    kept: &'a KeptActions,
    now: Vec<Slots>,
}

impl<'a> Keys<'a> {
    pub fn new(actions: Vec<&'a Action>, kept: &'a KeptActions) -> Self {
        let mut keys = Self {
            now: vec![Slots::default(); actions.len()],
            actions,
            kept,
        };
        keys.settle();
        keys
    }

    /// The player's choices first; then the game's own, except where a
    /// player's choice has the control: an action that is new in the game
    /// takes nothing away.
    fn settle(&mut self) {
        let count = self.actions.len();
        for (place, action) in self.actions.iter().enumerate() {
            let Some(kept) = self.kept_of(action) else {
                continue;
            };
            if let Some(names) = &kept.keys {
                for (slot, name) in self.now[place].keys.iter_mut().zip(names) {
                    *slot = Control::parse(name).filter(|key| !key.is_button());
                }
            }
            if let Some(name) = &kept.button {
                self.now[place].button = Control::parse(name).filter(|key| key.is_button());
            }
        }
        let leaders: Vec<[usize; 2]> = (0..count)
            .map(|place| [self.source(place, false), self.source(place, true)])
            .collect();
        let chosen: Vec<Slots> = (0..count)
            .map(|place| {
                let [keys, button] = leaders[place];
                Slots {
                    keys: self.now[keys].keys,
                    button: self.now[button].button,
                }
            })
            .collect();
        for place in 0..count {
            let [keys, button] = leaders[place];
            let free = |control: &Control| {
                !(0..count).any(|other| {
                    other != place && self.share_a_set(place, other) && chosen[other].has(*control)
                })
            };
            let mut slots = chosen[place];
            if !self.given(keys, false) {
                slots.keys = self.actions[keys].starts.keys.map(|key| key.filter(free));
            }
            if !self.given(button, true) {
                slots.button = self.actions[button].starts.button.filter(free);
            }
            self.now[place] = slots;
        }
    }

    fn kept_of(&self, action: &Action) -> Option<&'a KeptAction> {
        if !action.fixed.is_empty() {
            return None;
        }
        self.kept.get(&action.name)
    }

    /// Whether the player chose the action's own keys, or its button.
    fn given(&self, place: usize, buttons: bool) -> bool {
        self.kept_of(self.actions[place]).is_some_and(|kept| {
            if buttons {
                kept.button.is_some()
            } else {
                kept.keys.is_some()
            }
        })
    }

    /// The action `place` has its controls from: itself, or where the player
    /// chose nothing for it, the one it follows.
    fn source(&self, place: usize, buttons: bool) -> usize {
        let mut at = place;
        for _ in 0..self.actions.len() {
            if self.given(at, buttons) {
                break;
            }
            match self.place(&self.actions[at].follows) {
                Some(next) => at = next,
                None => break,
            }
        }
        at
    }

    fn place(&self, name: &str) -> Option<usize> {
        self.actions.iter().position(|action| action.name == name)
    }

    pub fn of(&self, name: &str) -> Slots {
        self.place(name)
            .map(|place| self.now[place])
            .unwrap_or_default()
    }

    pub fn switched(&self, action: &Action) -> bool {
        match action.switching {
            Switching::No => false,
            Switching::Starts { switched } => self
                .kept
                .get(&action.name)
                .and_then(|kept| kept.switched)
                .unwrap_or(switched),
        }
    }

    fn share_a_set(&self, one: usize, other: usize) -> bool {
        let (one, other) = (&self.actions[one].sets, &self.actions[other].sets);
        one.is_empty() || other.is_empty() || one.iter().any(|set| other.contains(set))
    }

    /// `place` and every action that has its controls from it.
    fn followers(&self, place: usize, buttons: bool) -> Vec<usize> {
        let mut moving = vec![place];
        loop {
            let next = (0..self.actions.len()).find(|other| {
                !moving.contains(other)
                    && !self.given(*other, buttons)
                    && self
                        .place(&self.actions[*other].follows)
                        .is_some_and(|leader| moving.contains(&leader))
            });
            match next {
                Some(follower) => moving.push(follower),
                None => return moving,
            }
        }
    }

    /// The actions that have `control` in a set with one of `moving`.
    fn holders(&self, control: Control, moving: &[usize]) -> Vec<usize> {
        (0..self.actions.len())
            .filter(|place| {
                !moving.contains(place)
                    && self.now[*place].has(control)
                    && moving.iter().any(|moved| self.share_a_set(*moved, *place))
            })
            .collect()
    }

    /// What `holders` get for a control they lose to an action that `had`
    /// this one in its place, where each of them can have it.
    fn exchange(
        &self,
        had: Option<Control>,
        holders: &[usize],
        moving: &[usize],
    ) -> Option<Control> {
        let had = had?;
        let getting: Vec<usize> = holders
            .iter()
            .flat_map(|holder| self.followers(*holder, had.is_button()))
            .filter(|place| !moving.contains(place))
            .collect();
        let others = self.holders(had, &getting);
        let free = getting.iter().all(|place| !self.now[*place].has(had))
            && others.iter().all(|other| moving.contains(other));
        free.then_some(had)
    }

    fn labels(&self, places: &[usize]) -> String {
        let labels = places.iter().map(|place| &*self.actions[*place].label);
        labels.collect::<Vec<_>>().join(" and ")
    }

    fn named(&self, places: &[usize]) -> Vec<Value> {
        let actions = places.iter().map(|place| self.actions[*place]);
        actions
            .map(|action| json!({ "id": action.name, "label": action.label }))
            .collect()
    }

    /// Gives `name` the control in one of its slots. The choices as they are
    /// then, or who has the control now, as the menu asks about it.
    pub fn bind(
        &self,
        name: &str,
        slot: usize,
        control: Control,
        on_clash: OnClash,
    ) -> Result<Result<KeptActions, Value>, String> {
        let place = self.changeable(name)?;
        if RESERVED.contains(&control) {
            return Err(format!(
                "{} opens and closes the menu, so it stays free",
                control.label()
            ));
        }
        let buttons = control.is_button();
        if slot >= if buttons { 1 } else { KEY_SLOTS } {
            return Err(format!(
                "an action has no slot {slot} for {}",
                control.label()
            ));
        }
        let moving = self.followers(place, buttons);
        let holders = self.holders(control, &moving);
        let had = if buttons {
            self.now[place].button
        } else {
            self.now[place].keys[slot]
        };
        if let Some(fixed) = holders
            .iter()
            .map(|holder| self.actions[*holder])
            .find(|holder| !holder.fixed.is_empty())
        {
            return Err(format!(
                "{} is {}: {}",
                control.label(),
                fixed.label,
                fixed.fixed
            ));
        }
        let instead = self.exchange(had, &holders, &moving);
        if !holders.is_empty() && on_clash == OnClash::Ask {
            return Ok(Err(json!({
                "action": name,
                "slot": slot,
                "control": control.name(),
                "label": control.label(),
                "holders": self.named(&holders),
                "swap": instead.map(Control::label),
            })));
        }
        if !holders.is_empty() && on_clash == OnClash::Swap && instead.is_none() {
            let holders = self.labels(&holders);
            return Err(match had {
                Some(had) => format!("{holders} cannot have {} instead", had.label()),
                None => format!(
                    "{} has nothing there to give {holders}",
                    self.actions[place].label
                ),
            });
        }
        let instead = instead.filter(|_| on_clash == OnClash::Swap);
        let mut next = self.kept.clone();
        for holder in &holders {
            let mut slots = self.now[*holder];
            for own in slots.slots().filter(|own| **own == Some(control)) {
                *own = instead;
            }
            let action = self.actions[*holder];
            next.entry(action.name.clone())
                .or_default()
                .keep(&slots, buttons);
        }
        let mut slots = self.now[place];
        for own in slots.slots().filter(|own| **own == Some(control)) {
            *own = None;
        }
        if buttons {
            slots.button = Some(control);
        } else {
            slots.keys[slot] = Some(control);
        }
        next.entry(name.to_owned())
            .or_default()
            .keep(&slots, buttons);
        Ok(Ok(next))
    }

    /// Takes a control from an action.
    pub fn unbind(&self, name: &str, control: Control) -> Result<KeptActions, String> {
        let place = self.changeable(name)?;
        let mut slots = self.now[place];
        for own in slots.slots().filter(|own| **own == Some(control)) {
            *own = None;
        }
        let mut next = self.kept.clone();
        next.entry(name.to_owned())
            .or_default()
            .keep(&slots, control.is_button());
        Ok(next)
    }

    /// Puts actions back to what the game starts them with. The choices as
    /// they are then, or what the menu asks about: the others that the player
    /// gave one of those controls, and that would have to go back as well.
    pub fn reset(&self, names: &[&str]) -> Result<Result<KeptActions, Value>, String> {
        let mut back = Vec::new();
        for name in names {
            back.push(self.place(name).ok_or_else(|| unknown(name))?);
        }
        let asked = back.len();
        let mut controls: Vec<String> = Vec::new();
        loop {
            let mut next = self.kept.clone();
            for place in &back {
                next.remove(&self.actions[*place].name);
            }
            let then = Keys::new(self.actions.clone(), &next);
            if let Some((control, holder)) = then.withheld(&back) {
                back.push(holder);
                if !controls.contains(&control.label()) {
                    controls.push(control.label());
                }
                continue;
            }
            if back.len() == asked {
                return Ok(Ok(next));
            }
            let names: Vec<_> = back.iter().map(|at| &self.actions[*at].name).collect();
            return Ok(Err(json!({
                "reset": names,
                "label": controls.join(" and "),
                "holders": self.named(&back[asked..]),
            })));
        }
    }

    /// A control that stands in the way of `back` and of the actions that
    /// follow one of them, and the player's choice it is from: another's that
    /// has what they are due, or that of the action they follow, where it
    /// would take a third one's own.
    fn withheld(&self, back: &[usize]) -> Option<(Control, usize)> {
        [false, true].into_iter().find_map(|buttons| {
            let mut moving = back.iter().flat_map(|at| self.followers(*at, buttons));
            moving.find_map(|place| {
                let source = self.source(place, buttons);
                let due = if self.given(source, buttons) {
                    self.now[source]
                } else {
                    self.actions[source].starts
                };
                let mut due = due.all().filter(|control| control.is_button() == buttons);
                due.find_map(|control| {
                    if self.given(source, buttons) && self.displaces(place, control, buttons) {
                        return Some((control, source));
                    }
                    let holders = self.holders(control, &[place]);
                    let mut sources = holders.iter().map(|at| self.source(*at, buttons));
                    sources
                        .find(|at| *at != source && self.given(*at, buttons))
                        .map(|holder| (control, holder))
                })
            })
        })
    }

    /// Whether an action that is as the game starts it lacks `control`
    /// because `place` has it.
    fn displaces(&self, place: usize, control: Control, buttons: bool) -> bool {
        (0..self.actions.len()).any(|other| {
            let source = self.source(other, buttons);
            other != place
                && self.share_a_set(place, other)
                && !self.given(source, buttons)
                && self.actions[source].starts.has(control)
        })
    }

    /// Whether `name` is held or switched.
    pub fn switch(&self, name: &str, switched: bool) -> Result<KeptActions, String> {
        let place = self.place(name).ok_or_else(|| unknown(name))?;
        if self.actions[place].switching == Switching::No {
            return Err(format!("{} works one way only", self.actions[place].label));
        }
        let mut next = self.kept.clone();
        next.entry(name.to_owned()).or_default().switched = Some(switched);
        Ok(next)
    }

    fn changeable(&self, name: &str) -> Result<usize, String> {
        let place = self.place(name).ok_or_else(|| unknown(name))?;
        let fixed = &self.actions[place].fixed;
        if fixed.is_empty() {
            Ok(place)
        } else {
            Err(fixed.clone())
        }
    }

    pub fn entries(&self) -> Vec<Value> {
        let slots = |slots: &Slots| {
            json!({
                "keys": slots.keys.map(|key| key.map(Control::entry)),
                "button": slots.button.map(Control::entry),
            })
        };
        let entry = |(action, now): (&&Action, &Slots)| {
            let kept = self.kept_of(action);
            let starts = match self.place(&action.follows) {
                Some(leader) => self.actions[leader].starts,
                None => action.starts,
            };
            json!({
                "id": action.name,
                "label": action.label,
                "group": action.group,
                "sets": action.sets,
                "now": slots(now),
                "gameDefault": slots(&starts),
                "chosen": kept.is_some(),
                "missing": now.all().next().is_none() && starts.all().next().is_some(),
                "fixed": (!action.fixed.is_empty()).then_some(&action.fixed),
                "switched": (action.switching != Switching::No).then(|| self.switched(action)),
            })
        };
        self.actions.iter().zip(&self.now).map(entry).collect()
    }
}

pub(super) fn unknown(name: &str) -> String {
    format!("there is no action {name}")
}

#[cfg(test)]
mod tests;
