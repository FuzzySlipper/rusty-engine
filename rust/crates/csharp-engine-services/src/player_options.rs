//! The `PlayerOptions` service and what the options menu reads: the game's
//! own options, the Engine's wherever the game uses the part they belong to,
//! and the player's choices, kept for the install.
//!
//! The menu asks from a page while the game may be paused, so the choices are
//! shared (`PlayerOptions`): the host answers the page from them at once, and
//! each product call begins with them as they stand.

mod declared;
mod kept;
mod keys;
mod parts;
mod picture;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use csharp_engine_abi::*;
use render_presentation::{AudioBus, SoundLevels};
use runtime_diagnostics::RuntimeDiagnosticsSink;
use runtime_input::{ControllerButton, KeyboardControl, PointerButton};
use serde_json::{json, Value};

use crate::composition::borrowed_utf8;
use crate::diagnostics::{warn_on_admission, RequestWarnings};
use crate::operation_diagnostics::{serve, BorrowedResult};
use crate::{CsharpEngineServicesError, NativeControl};
use declared::{written, Choice, Declared, Kind};
use kept::Kept;
use keys::{Action, Control, Keys, OnClash, Slots, Switching};
use parts::{
    engine_option, Part, BACKGROUND_FRAME_RATE, BACKGROUND_SOUND, ENGINE_OPTIONS, OF_A_WINDOW,
};
pub use picture::Picture;
use picture::{Entries, Listed};

/// Options the game declared together and lets go of together.
#[derive(Default)]
struct Set {
    options: Vec<Declared>,
    /// The parts the game says it uses, each with its own start if it has
    /// one.
    parts: Vec<(Part, Option<f64>)>,
    actions: Vec<Action>,
}

struct Shared {
    /// None where nothing outlives the session.
    file: Option<PathBuf>,
    sets: BTreeMap<u64, Set>,
    kept: Kept,
    /// The game is shown in a window of its own.
    window: bool,
}

impl Shared {
    /// The option `name` names: the game's latest, or the Engine's.
    fn option(&self, name: &str) -> Option<&Declared> {
        let mut own = self.sets.values().rev().flat_map(|set| &set.options);
        own.find(|option| option.name == name)
            .or_else(|| engine_option(name))
    }

    /// Whether a set uses `part`, and the game's own start for it.
    fn declared(&self, part: Part) -> Option<Option<f64>> {
        let parts = self.sets.values().rev().flat_map(|set| &set.parts);
        parts
            .filter(|(used, _)| *used == part)
            .map(|(_, start)| *start)
            .next()
    }

    /// The game's actions, in the order it declared them, a set made anew in
    /// place of the old one.
    fn actions(&self) -> Vec<&Action> {
        let mut actions: Vec<&Action> = Vec::new();
        for action in self.sets.values().flat_map(|set| &set.actions) {
            actions.retain(|earlier| earlier.name != action.name);
            actions.push(action);
        }
        actions
    }

    fn uses(&self, parts: &[Part]) -> bool {
        parts
            .iter()
            .any(|part| self.kept.used.contains(part) || self.declared(*part).is_some())
    }

    /// The Engine's options that the game has a use for, with its own start
    /// for each; those about its window only in a `window`.
    fn engine_options(&self, window: bool) -> Vec<Declared> {
        let used = ENGINE_OPTIONS.iter().filter(|(parts, option)| {
            (parts.is_empty() || self.uses(parts))
                && (window || !OF_A_WINDOW.contains(&option.name.as_str()))
        });
        used.map(|(parts, option)| {
            let start = parts.iter().find_map(|part| self.declared(*part).flatten());
            Declared {
                start: start.unwrap_or(option.start),
                ..option.clone()
            }
        })
        .collect()
    }

    /// The game's own options, as it declared them.
    fn own_options(&self) -> Vec<Declared> {
        let mut own: Vec<Declared> = Vec::new();
        for option in self.sets.values().flat_map(|set| &set.options) {
            // A set made anew before the old one is let go has it twice.
            own.retain(|earlier| earlier.name != option.name);
            own.push(option.clone());
        }
        own
    }

    /// In the menu's order: the display, what else is the Engine's, the rest
    /// of the picture, and the game's own.
    fn catalogue(&self, picture: Entries) -> Value {
        let entry = |option: &Declared| {
            let chosen = chosen(&self.kept, option);
            option.entry(chosen.unwrap_or(option.start), chosen.is_some())
        };
        let mut options = picture.display;
        options.extend(self.engine_options(self.window).iter().map(entry));
        options.extend(picture.others);
        options.extend(self.own_options().iter().map(entry));
        json!({
            "stored": self.file.is_some(),
            "presets": picture.presets,
            "options": options,
            "actions": self.keys().entries(),
        })
    }

    /// `{"choose": {"id", "value"}}`, or `{"forget": id}`, a list of ids, or
    /// null for every option. For an action, `{"bind": {"action", "slot",
    /// "control", "clash"}}`, `{"unbind": {"action", "control"}}`,
    /// `{"switch": {"action", "switched"}}` or `{"forgetKeys": action}`, a
    /// list of actions, or null for every one. The answer is who has the
    /// control a bind or an action put back asks for, where that is to be
    /// asked and nothing has changed.
    fn change(&mut self, change: &Value) -> Result<Option<Value>, String> {
        let (verb, argument) = change
            .as_object()
            .filter(|object| object.len() == 1)
            .and_then(|object| object.iter().next())
            .ok_or("a change has one verb, such as choose or bind")?;
        let word = |field: &str| {
            argument[field]
                .as_str()
                .ok_or_else(|| format!("{verb} needs {field}"))
        };
        match verb.as_str() {
            "choose" => {
                let name = word("id")?;
                let option = self.option(name).ok_or_else(|| unknown(name))?;
                let value = option
                    .read_json(&argument["value"])
                    .ok_or_else(|| format!("{name} takes {}", option.takes()))?;
                let value = option.to_json(value);
                self.kept.options.insert(name.to_owned(), value);
            }
            "forget" => match argument {
                Value::Null => self.kept.options.clear(),
                Value::String(name) => {
                    self.option(name).ok_or_else(|| unknown(name))?;
                    self.kept.options.remove(name);
                }
                Value::Array(names) => {
                    for name in names.iter().filter_map(Value::as_str) {
                        self.kept.options.remove(name);
                    }
                }
                _ => return Err("forget takes an id, a list of ids, or null".to_owned()),
            },
            "bind" => {
                let control = control(word("control")?)?;
                let slot = argument["slot"].as_u64().unwrap_or_default() as usize;
                let on_clash = match &argument["clash"] {
                    Value::Null => OnClash::Ask,
                    clash => serde_json::from_value(clash.clone())
                        .map_err(|_| "clash takes ask, take or swap")?,
                };
                match self.keys().bind(word("action")?, slot, control, on_clash)? {
                    Ok(actions) => self.kept.actions = actions,
                    Err(holders) => return Ok(Some(holders)),
                }
            }
            "unbind" => {
                let control = control(word("control")?)?;
                self.kept.actions = self.keys().unbind(word("action")?, control)?;
            }
            "switch" => {
                let switched = argument["switched"].as_bool();
                let switched = switched.ok_or("switch needs switched")?;
                self.kept.actions = self.keys().switch(word("action")?, switched)?;
            }
            "forgetKeys" => {
                let names: Vec<&str> = match argument {
                    Value::Null => {
                        self.kept.actions.clear();
                        return Ok(None);
                    }
                    Value::String(name) => vec![name],
                    Value::Array(names) => names.iter().filter_map(Value::as_str).collect(),
                    _ => return Err("forgetKeys takes an action, a list, or null".to_owned()),
                };
                match self.keys().reset(&names)? {
                    Ok(actions) => self.kept.actions = actions,
                    Err(holders) => return Ok(Some(holders)),
                }
            }
            other => return Err(format!("no change {other}")),
        }
        Ok(None)
    }

    fn keys(&self) -> Keys<'_> {
        Keys::new(self.actions(), &self.kept.actions)
    }

    fn write(&self) -> Result<(), String> {
        match &self.file {
            Some(file) => kept::write(file, &self.kept),
            None => Ok(()),
        }
    }
}

fn control(name: &str) -> Result<Control, String> {
    Control::parse(name).ok_or_else(|| format!("there is no key or button {name}"))
}

fn unknown(name: &str) -> String {
    format!("there is no option {name}")
}

/// What the player chose for `option`, where it is a value it can have.
fn chosen(kept: &Kept, option: &Declared) -> Option<f64> {
    option.read_json(kept.options.get(&option.name)?)
}

/// The player's choices, which the host's page and the product share.
pub struct PlayerOptions {
    shared: Mutex<Shared>,
    /// The renderer's answer; none in a runtime that draws nothing.
    picture: OnceLock<Picture>,
    /// Grows with every change of any choice, for a reader to notice without
    /// the lock.
    revision: AtomicU64,
    /// Another window is in front of the game's.
    behind: AtomicBool,
}

impl PlayerOptions {
    fn open(persistence_root: Option<&Path>, diagnostics: Option<&RuntimeDiagnosticsSink>) -> Self {
        let file = persistence_root.map(|root| root.join(kept::FILE));
        let (kept, problem) = file.as_deref().map(kept::read).unwrap_or_default();
        if let Some(problem) = problem {
            warn_on_admission(
                diagnostics,
                "ENGINE_PLAYER_OPTIONS_FILE",
                format!("the player's options could not be read, so the game's hold: {problem}"),
            );
        }
        Self {
            shared: Mutex::new(Shared {
                file,
                sets: BTreeMap::new(),
                kept,
                window: false,
            }),
            picture: OnceLock::new(),
            revision: AtomicU64::new(1),
            behind: AtomicBool::new(false),
        }
    }

    fn shared(&self) -> MutexGuard<'_, Shared> {
        self.shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Keeps further changes for the session only, where the host keeps
    /// nothing that is written now.
    pub fn for_session(&self) {
        self.shared().file = None;
    }

    /// Every option the menu shows with its value, as JSON.
    pub fn catalogue(&self) -> Value {
        let picture = self.picture_entries();
        self.shared().catalogue(picture)
    }

    /// Has the renderer's settings on the menu too, as `picture` answers for
    /// them.
    pub fn show_picture(&self, picture: Picture) {
        // One renderer draws for as long as the runtime lives.
        let _ = self.picture.set(picture);
    }

    /// Has the options about the game's own window on the menu too.
    pub fn show_window(&self) {
        self.shared().window = true;
    }

    /// Says whether another window is in front of the game's. The answer is
    /// the least time between two of its frames then, if the player has it
    /// limited.
    pub fn behind(&self, behind: bool) -> Option<Duration> {
        self.behind.store(behind, Ordering::Relaxed);
        if !behind {
            return None;
        }
        let option = engine_option(BACKGROUND_FRAME_RATE)?;
        let rate = chosen(&self.shared().kept, option).unwrap_or(option.start);
        let rate: f64 = option.to_text(rate).parse().ok()?;
        Some(Duration::from_secs_f64(1.0 / rate))
    }

    fn picture_entries(&self) -> Entries {
        Entries::of(self.picture.get())
    }

    /// What a page gets: the catalogue, with who has a control that the
    /// player asked for (`clash`), if that is to be asked.
    pub fn answer(&self, asked: Option<Value>) -> Value {
        let mut answer = self.catalogue();
        answer["clash"] = asked.unwrap_or_default();
        answer
    }

    /// Takes the menu's change and keeps it, or says why not. The answer is
    /// who has a control that was asked for, where nothing has changed yet.
    pub fn change(&self, change: &Value) -> Result<Option<Value>, String> {
        let own = match self.picture.get() {
            Some(picture) => self.change_picture(picture, change)?,
            None => true,
        };
        let asked = if own { self.change_own(change)? } else { None };
        if asked.is_none() {
            self.revision.fetch_add(1, Ordering::Release);
        }
        Ok(asked)
    }

    /// Gives the renderer its part of a change. Whether any is left.
    fn change_picture(&self, picture: &Picture, change: &Value) -> Result<bool, String> {
        let entries = self.picture_entries();
        let has = |name: &Value| name.as_str().is_some_and(|name| entries.has(name));
        let verb = change.as_object().and_then(|object| object.iter().next());
        match verb.map(|(verb, argument)| (verb.as_str(), argument)) {
            Some(("preset", _)) => {}
            Some(("choose", choice)) if has(&choice["id"]) => {}
            Some(("forget", name)) if has(name) => {}
            Some(("forget", Value::Null)) => {
                picture(Some(change))?;
                return Ok(true);
            }
            Some(("forget", Value::Array(names))) => {
                for name in names.iter().filter(|name| has(name)) {
                    picture(Some(&json!({ "forget": name })))?;
                }
                return Ok(true);
            }
            _ => return Ok(true),
        }
        picture(Some(change))?;
        Ok(false)
    }

    fn change_own(&self, change: &Value) -> Result<Option<Value>, String> {
        let mut shared = self.shared();
        let before = shared.kept.clone();
        let changed = shared.change(change).and_then(|asked| {
            shared.write()?;
            Ok(asked)
        });
        if changed.is_err() {
            shared.kept = before;
        }
        changed
    }
}

/// The product's side: the choices as of this call, and what they come to
/// for each option it declared.
pub(crate) struct RuntimePlayerOptionsBridge {
    options: Arc<PlayerOptions>,
    kept: Kept,
    revision: u64,
    next: u64,
    levels: SoundLevels,
    background_sound: bool,
    look: NativePlayerLookReadout,
    warnings: RequestWarnings,
    borrowed: BorrowedResult,
}

fn error(code: &'static str, message: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new(code, message)
}

impl RuntimePlayerOptionsBridge {
    pub(crate) fn new(
        persistence_root: Option<&Path>,
        diagnostics: RuntimeDiagnosticsSink,
    ) -> Self {
        let options = PlayerOptions::open(persistence_root, Some(&diagnostics));
        let mut warnings = RequestWarnings::default();
        warnings.bind(diagnostics);
        Self {
            options: Arc::new(options),
            kept: Kept::default(),
            revision: 0,
            next: 0,
            levels: SoundLevels::default(),
            background_sound: true,
            look: look(&Kept::default()),
            warnings,
            borrowed: BorrowedResult::default(),
        }
    }

    pub(crate) fn options(&self) -> Arc<PlayerOptions> {
        Arc::clone(&self.options)
    }

    pub(crate) fn begin_call(&mut self) {
        let changed = || self.options.revision.load(Ordering::Acquire) != self.revision;
        if runtime_replay::ready("player options changed", changed) {
            self.take_in();
        }
    }

    /// The choices as they stand now. A replay gets the recorded ones.
    fn take_in(&mut self) {
        let live = {
            let shared = self.options.shared();
            let revision = self.options.revision.load(Ordering::Acquire);
            (revision, shared.kept.clone())
        };
        (self.revision, self.kept) = runtime_replay::value("player options", live);
        self.levels = levels(&self.kept);
        self.background_sound = engine_option(BACKGROUND_SOUND)
            .and_then(|option| chosen(&self.kept, option))
            .is_none_or(|on| on != 0.0);
        self.look = look(&self.kept);
    }

    /// The player's sound levels, over what the game sets: none behind
    /// another window, where the player has it so.
    pub(crate) fn sound_levels(&self) -> SoundLevels {
        let mut levels = self.levels;
        if !self.background_sound && self.options.behind.load(Ordering::Relaxed) {
            levels.overall = 0.0;
        }
        levels
    }

    /// The game has played a sound on each of these buses.
    pub(crate) fn heard(&mut self, buses: impl IntoIterator<Item = AudioBus>) {
        for bus in buses {
            let part = match bus {
                AudioBus::Sfx => Part::Effects,
                AudioBus::Ambient => Part::Ambience,
                AudioBus::Ui => Part::InterfaceSounds,
                AudioBus::Music => Part::Music,
            };
            self.used(part);
        }
    }

    /// The game has used `part` without saying so beforehand.
    fn used(&mut self, part: Part) {
        let mut shared = self.options.shared();
        if shared.kept.used.insert(part) {
            if let Err(problem) = shared.write() {
                self.warnings.warn("ENGINE_PLAYER_OPTIONS_FILE", || {
                    format!("the parts a game uses could not be kept: {problem}")
                });
            }
        }
    }

    fn create_set(&mut self) -> NativePlayerOptionSetHandle {
        self.next += 1;
        self.options.shared().sets.insert(self.next, Set::default());
        NativePlayerOptionSetHandle { value: self.next }
    }

    fn declare(
        &mut self,
        request: &NativePlayerOptionRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let name = text(request.name)?;
        if engine_option(&name).is_some() {
            return Err(error(
                "ENGINE_PLAYER_OPTION_NAME",
                format!(
                    "the Engine has an option `{name}` of its own; name the game's another way"
                ),
            ));
        }
        let tab = text(request.tab)?;
        let mut option = Declared {
            name,
            label: text(request.label)?,
            description: text(request.description)?,
            tab: if tab.is_empty() {
                "game".to_owned()
            } else {
                tab
            },
            group: text(request.group)?,
            kind: match request.kind {
                NativePlayerOptionKind::Range => Kind::Range {
                    minimum: written(request.minimum),
                    maximum: written(request.maximum),
                    step: written(request.step),
                    unit: text(request.unit)?,
                },
                NativePlayerOptionKind::Toggle => Kind::Toggle,
                NativePlayerOptionKind::Choice => Kind::Choice(Vec::new()),
            },
            start: request.start,
        };
        if !matches!(option.kind, Kind::Choice(_)) {
            option.start = option.fit(option.start).unwrap_or_default();
        }
        let mut shared = self.options.shared();
        set(&mut shared, request.set)?.options.push(option);
        Ok(())
    }

    fn declare_choice(
        &mut self,
        request: &NativePlayerOptionChoiceRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let choice = Choice {
            name: text(request.name)?,
            label: text(request.label)?,
        };
        let mut shared = self.options.shared();
        let latest = set(&mut shared, request.set)?.options.last_mut();
        let Some(Declared {
            kind: Kind::Choice(choices),
            ..
        }) = latest
        else {
            return Err(error(
                "ENGINE_PLAYER_OPTION_CHOICE",
                format!("`{}` is no choice of the set's latest option", choice.name),
            ));
        };
        choices.push(choice);
        Ok(())
    }

    fn use_part(
        &mut self,
        request: &NativePlayerOptionPartRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let mut shared = self.options.shared();
        let start = (request.start != 0.0).then_some(request.start);
        set(&mut shared, request.set)?
            .parts
            .push((request.part.into(), start));
        self.options.revision.fetch_add(1, Ordering::Release);
        Ok(())
    }

    fn read_option(
        &mut self,
        request: &NativePlayerOptionReadRequest,
    ) -> Result<NativePlayerOptionReadout, CsharpEngineServicesError> {
        let shared = self.options.shared();
        let option = shared
            .sets
            .get(&request.set.value)
            .and_then(|set| set.options.get(request.option as usize))
            .ok_or_else(|| error("ENGINE_PLAYER_OPTION", "unknown option"))?;
        let chosen = chosen(&self.kept, option);
        if let (None, Some(kept)) = (chosen, self.kept.options.get(&option.name)) {
            let code = "ENGINE_PLAYER_OPTION_KEPT";
            self.warnings
                .warn_for_part(code, request.set.value, request.option, || {
                    format!(
                        "`{}` was {kept}, but takes {}; it is {} until the player chooses again",
                        option.name,
                        option.takes(),
                        option.to_text(option.start)
                    )
                });
        }
        Ok(NativePlayerOptionReadout {
            value: chosen.unwrap_or(option.start),
            chosen: chosen.is_some(),
        })
    }

    /// The picture's options as the renderer has them now, each with its
    /// value, whether the player chose it and what is to be said about it. A
    /// replay gets the recorded ones.
    fn picture(&self) -> (Vec<Listed>, Vec<Listed>) {
        let live = self.options.picture_entries();
        let (display, others) =
            runtime_replay::value("picture options", (live.display, live.others));
        let listed = |entries: Vec<Value>| entries.iter().filter_map(Listed::of).collect();
        (listed(display), listed(others))
    }

    fn read_entries(&mut self) -> NativePlayerOptionEntriesResult {
        let (mut shown, others) = self.picture();
        let shared = self.options.shared();
        let window = runtime_replay::value("in a window", shared.window);
        let listed = |option: Declared| {
            let chosen = chosen(&self.kept, &option);
            Listed {
                value: chosen.unwrap_or(option.start),
                chosen: chosen.is_some(),
                note: String::new(),
                option,
            }
        };
        shown.extend(shared.engine_options(window).into_iter().map(listed));
        shown.extend(others);
        shown.extend(shared.own_options().into_iter().map(listed));
        drop(shared);
        let mut texts: Vec<[String; 10]> = Vec::new();
        for Listed {
            option,
            value,
            note,
            ..
        } in &shown
        {
            let choices = match &option.kind {
                Kind::Choice(choices) => {
                    let names: Vec<_> = choices.iter().map(|choice| choice.name.as_str()).collect();
                    names.join("\n")
                }
                _ => String::new(),
            };
            let unit = match &option.kind {
                Kind::Range { unit, .. } => unit.clone(),
                _ => String::new(),
            };
            texts.push([
                option.name.clone(),
                option.label.clone(),
                option.description.clone(),
                option.tab.clone(),
                option.group.clone(),
                unit,
                option.to_text(*value),
                option.to_text(option.start),
                choices,
                note.clone(),
            ]);
        }
        let entries: Vec<_> = shown
            .iter()
            .zip(&texts)
            .map(|(Listed { option, chosen, .. }, texts)| {
                let (kind, minimum, maximum, step) = match &option.kind {
                    Kind::Range {
                        minimum,
                        maximum,
                        step,
                        ..
                    } => (NativePlayerOptionKind::Range, *minimum, *maximum, *step),
                    Kind::Toggle => (NativePlayerOptionKind::Toggle, 0.0, 1.0, 1.0),
                    Kind::Choice(choices) => (
                        NativePlayerOptionKind::Choice,
                        0.0,
                        choices.len().saturating_sub(1) as f64,
                        1.0,
                    ),
                };
                NativePlayerOptionEntry {
                    kind,
                    name: slice(&texts[0]),
                    label: slice(&texts[1]),
                    description: slice(&texts[2]),
                    tab: slice(&texts[3]),
                    group: slice(&texts[4]),
                    unit: slice(&texts[5]),
                    minimum,
                    maximum,
                    step,
                    value: slice(&texts[6]),
                    start: slice(&texts[7]),
                    choices: slice(&texts[8]),
                    note: slice(&texts[9]),
                    chosen: *chosen,
                }
            })
            .collect();
        let result = NativePlayerOptionEntriesResult {
            entries: entries.as_ptr(),
            entries_len: entries.len(),
        };
        // Moving the texts and entries leaves their heap buffers in place.
        self.borrowed.hold((texts, entries));
        result
    }

    fn declare_action(
        &mut self,
        request: &NativePlayerActionRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let action = Action {
            name: text(request.name)?,
            label: text(request.label)?,
            group: text(request.group)?,
            sets: text(request.sets)?.lines().map(str::to_owned).collect(),
            follows: text(request.follows)?,
            fixed: text(request.fixed_because)?,
            switching: match request.switching {
                NativePlayerActionSwitching::None => Switching::No,
                NativePlayerActionSwitching::Hold => Switching::Starts { switched: false },
                NativePlayerActionSwitching::Switch => Switching::Starts { switched: true },
            },
            starts: Slots {
                keys: [request.first, request.second].map(from_native_control),
                button: ControllerButton::from_native(request.button).map(Control::Button),
            },
        };
        let mut shared = self.options.shared();
        set(&mut shared, request.set)?.actions.push(action);
        self.options.revision.fetch_add(1, Ordering::Release);
        Ok(())
    }

    fn read_bindings(
        &mut self,
        request: &NativePlayerActionsReadRequest,
    ) -> Result<NativePlayerBindingsResult, CsharpEngineServicesError> {
        let shared = self.options.shared();
        let own = shared
            .sets
            .get(&request.set.value)
            .ok_or_else(|| error("ENGINE_PLAYER_OPTION_SET", "unknown option set"))?;
        let keys = Keys::new(shared.actions(), &self.kept.actions);
        let bound: Vec<(u32, Control, String)> = own
            .actions
            .iter()
            .zip(0..)
            .flat_map(|(action, place)| {
                let slots = keys.of(&action.name);
                let controls: Vec<_> = slots.all().collect();
                controls
                    .into_iter()
                    .map(move |control| (place, control, control.label()))
            })
            .collect();
        let bindings: Vec<_> = bound
            .iter()
            .map(|(action, control, label)| NativePlayerBinding {
                action: *action,
                control: native_control(*control),
                label: slice(label),
            })
            .collect();
        let result = NativePlayerBindingsResult {
            bindings: bindings.as_ptr(),
            bindings_len: bindings.len(),
        };
        self.borrowed.hold((bound, bindings));
        Ok(result)
    }

    fn read_actions(&mut self) -> NativePlayerActionEntriesResult {
        let shared = self.options.shared();
        let actions = shared.actions();
        let keys = Keys::new(actions.clone(), &self.kept.actions);
        let texts: Vec<[String; 7]> = actions
            .iter()
            .map(|action| {
                let slots = keys.of(&action.name);
                let each = |text: fn(Control) -> String| {
                    let texts: Vec<_> = slots.all().map(text).collect();
                    texts.join("\n")
                };
                [
                    action.name.clone(),
                    action.label.clone(),
                    action.group.clone(),
                    action.sets.join("\n"),
                    each(Control::name),
                    each(Control::label),
                    action.fixed.clone(),
                ]
            })
            .collect();
        let entries: Vec<_> = actions
            .iter()
            .zip(&texts)
            .map(|(action, texts)| NativePlayerActionEntry {
                name: slice(&texts[0]),
                label: slice(&texts[1]),
                group: slice(&texts[2]),
                sets: slice(&texts[3]),
                controls: slice(&texts[4]),
                control_labels: slice(&texts[5]),
                fixed_because: slice(&texts[6]),
                switching: match action.switching {
                    Switching::No => NativePlayerActionSwitching::None,
                    Switching::Starts { .. } if keys.switched(action) => {
                        NativePlayerActionSwitching::Switch
                    }
                    Switching::Starts { .. } => NativePlayerActionSwitching::Hold,
                },
                chosen: self.kept.actions.contains_key(&action.name),
            })
            .collect();
        let result = NativePlayerActionEntriesResult {
            entries: entries.as_ptr(),
            entries_len: entries.len(),
        };
        self.borrowed.hold((texts, entries));
        result
    }

    fn bind(&mut self, request: &NativePlayerBindRequest) -> Result<(), CsharpEngineServicesError> {
        let clash = match request.clash {
            NativePlayerBindingClash::Refuse => "ask",
            NativePlayerBindingClash::Take => "take",
            NativePlayerBindingClash::Swap => "swap",
        };
        self.apply(&json!({ "bind": {
            "action": text(request.action)?,
            "control": text(request.control)?,
            "slot": request.slot,
            "clash": clash,
        } }))
    }

    fn unbind(
        &mut self,
        request: &NativePlayerUnbindRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        self.apply(&json!({ "unbind": {
            "action": text(request.action)?,
            "control": text(request.control)?,
        } }))
    }

    fn switch_action(
        &mut self,
        request: &NativePlayerActionSwitchRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        self.apply(&json!({ "switch": {
            "action": text(request.action)?,
            "switched": request.switched,
        } }))
    }

    fn forget_action(
        &mut self,
        request: &NativePlayerActionForgetRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let action = text(request.action)?;
        let action = (!action.is_empty()).then_some(action);
        let change = json!({ "forgetKeys": action });
        if request.others {
            let asked = self.options.change(&change).map_err(refused)?;
            if let Some(asked) = asked {
                return self.apply(&json!({ "forgetKeys": asked["reset"] }));
            }
        }
        self.apply(&change)
    }

    fn change(
        &mut self,
        request: &NativePlayerOptionChangeRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let name = text(request.name)?;
        let value = text(request.value)?;
        let change = {
            let own = self.options.shared().option(&name).cloned();
            let option = own.or_else(|| {
                let (display, others) = self.picture();
                let mut listed = display.into_iter().chain(others);
                Some(listed.find(|listed| listed.option.name == name)?.option)
            });
            let option = option.ok_or_else(|| refused(unknown(&name)))?;
            let value = option
                .read_text(&value)
                .ok_or_else(|| refused(format!("{name} takes {}", option.takes())))?;
            json!({ "choose": { "id": name, "value": option.to_json(value) } })
        };
        self.apply(&change)
    }

    fn forget(
        &mut self,
        request: &NativePlayerOptionForgetRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let name = text(request.name)?;
        let name = (!name.is_empty()).then_some(name);
        self.apply(&json!({ "forget": name }))
    }

    /// The product reads its own change in the same call.
    fn apply(&mut self, change: &Value) -> Result<(), CsharpEngineServicesError> {
        let asked = self.options.change(change).map_err(refused)?;
        if let Some(asked) = asked {
            let holders = asked["holders"].as_array().into_iter().flatten();
            let labels: Vec<_> = holders
                .filter_map(|holder| holder["label"].as_str())
                .collect();
            let control = asked["label"].as_str().unwrap_or_default();
            return Err(refused(format!(
                "{control} is already used for {}",
                labels.join(" and ")
            )));
        }
        self.take_in();
        Ok(())
    }
}

fn refused(why: String) -> CsharpEngineServicesError {
    error("ENGINE_PLAYER_OPTION_CHANGE", why)
}

fn set(
    shared: &mut Shared,
    handle: NativePlayerOptionSetHandle,
) -> Result<&mut Set, CsharpEngineServicesError> {
    shared
        .sets
        .get_mut(&handle.value)
        .ok_or_else(|| error("ENGINE_PLAYER_OPTION_SET", "unknown option set"))
}

/// Loudness as an ear takes it: half way along the slider sounds about half
/// as loud.
fn levels(kept: &Kept) -> SoundLevels {
    let level = |name: &str| {
        let option = engine_option(name)?;
        let share = chosen(kept, option)? / 100.0;
        Some((share * share) as f32)
    };
    let level = |name| level(name).unwrap_or(1.0);
    SoundLevels {
        overall: level(parts::OVERALL_VOLUME),
        sfx: level(parts::EFFECTS_VOLUME),
        ambient: level(parts::AMBIENCE_VOLUME),
        ui: level(parts::INTERFACE_VOLUME),
        music: level(parts::MUSIC_VOLUME),
    }
}

fn look(kept: &Kept) -> NativePlayerLookReadout {
    let value = |name: &str| chosen(kept, engine_option(name)?);
    let times = |name| value(name).map_or(1.0, |share| (share / 100.0) as f32);
    let on = |name| value(name) == Some(1.0);
    NativePlayerLookReadout {
        mouse_speed: times(parts::MOUSE_SPEED),
        mouse_inverted: on(parts::MOUSE_INVERTED),
        stick_speed: times(parts::STICK_SPEED),
        stick_inverted: on(parts::STICK_INVERTED),
        sticks_swapped: on(parts::STICKS_SWAPPED),
        stick_dead_zone: value(parts::STICK_DEAD_ZONE).map_or(-1.0, |zone| (zone / 100.0) as f32),
        field_of_view_degrees: value(parts::FIELD_OF_VIEW).unwrap_or_default() as f32,
        camera_motion: times(parts::CAMERA_MOTION),
    }
}

fn native_control(control: Control) -> NativeActionControl {
    let mut native = NativeActionControl {
        keyboard: NativeKeyboardControl::None,
        pointer_button: NativePointerButton::None,
        wheel: NativeWheelDirection::None,
        controller_button: NativeControllerButton::None,
    };
    match control {
        Control::Key(key) => native.keyboard = key.native(),
        Control::Mouse(button) => native.pointer_button = button.native(),
        Control::WheelUp => native.wheel = NativeWheelDirection::Up,
        Control::WheelDown => native.wheel = NativeWheelDirection::Down,
        Control::Button(button) => native.controller_button = button.native(),
    }
    native
}

fn from_native_control(native: NativeActionControl) -> Option<Control> {
    let wheel = match native.wheel {
        NativeWheelDirection::None => None,
        NativeWheelDirection::Up => Some(Control::WheelUp),
        NativeWheelDirection::Down => Some(Control::WheelDown),
    };
    KeyboardControl::from_native(native.keyboard)
        .map(Control::Key)
        .or_else(|| PointerButton::from_native(native.pointer_button).map(Control::Mouse))
        .or(wheel)
        .or_else(|| ControllerButton::from_native(native.controller_button).map(Control::Button))
}

fn text(value: NativeUtf8Slice) -> Result<String, CsharpEngineServicesError> {
    unsafe { borrowed_utf8(value.bytes, value.len, "player option") }.map(str::to_owned)
}

fn slice(value: &str) -> NativeUtf8Slice {
    NativeUtf8Slice {
        bytes: value.as_ptr(),
        len: value.len(),
    }
}

pub(crate) fn api(bridge: &mut RuntimePlayerOptionsBridge) -> NativePlayerOptionsApi {
    NativePlayerOptionsApi {
        context: (bridge as *mut RuntimePlayerOptionsBridge).cast(),
        create_set,
        destroy_set,
        declare,
        declare_choice,
        use_part,
        read_option,
        read,
        read_look,
        read_entries,
        change,
        forget,
        declare_action,
        read_bindings,
        read_actions,
        bind,
        unbind,
        switch_action,
        forget_action,
    }
}

unsafe extern "C" fn create_set(
    context: *mut c_void,
    _request: *const NativePlayerOptionSetRequest,
    result: *mut NativePlayerOptionSetHandle,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        receipt,
        |bridge: &mut RuntimePlayerOptionsBridge| {
            Ok::<_, CsharpEngineServicesError>(bridge.create_set())
        },
    )
}

unsafe extern "C" fn destroy_set(
    context: *mut c_void,
    handle: NativePlayerOptionSetHandle,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        receipt,
        |bridge: &mut RuntimePlayerOptionsBridge| {
            bridge.options.shared().sets.remove(&handle.value);
            Ok::<_, CsharpEngineServicesError>(())
        },
    )
}

macro_rules! served {
    ($($name:ident($request:ty) $(-> $result:ty)?;)*) => {
        $(served!(@one $name($request) $(-> $result)?);)*
    };
    (@one $name:ident($request:ty)) => {
        unsafe extern "C" fn $name(
            context: *mut c_void,
            request: *const $request,
            receipt: *mut NativeOperationErrorReceipt,
        ) -> i32 {
            serve(context, &mut (), receipt, |bridge: &mut RuntimePlayerOptionsBridge| {
                bridge.$name(&*request)
            })
        }
    };
    (@one $name:ident($request:ty) -> $result:ty) => {
        unsafe extern "C" fn $name(
            context: *mut c_void,
            request: *const $request,
            result: *mut $result,
            receipt: *mut NativeOperationErrorReceipt,
        ) -> i32 {
            serve(context, result, receipt, |bridge: &mut RuntimePlayerOptionsBridge| {
                bridge.$name(&*request)
            })
        }
    };
}

served! {
    declare(NativePlayerOptionRequest);
    declare_choice(NativePlayerOptionChoiceRequest);
    use_part(NativePlayerOptionPartRequest);
    read_option(NativePlayerOptionReadRequest) -> NativePlayerOptionReadout;
    change(NativePlayerOptionChangeRequest);
    forget(NativePlayerOptionForgetRequest);
    declare_action(NativePlayerActionRequest);
    read_bindings(NativePlayerActionsReadRequest) -> NativePlayerBindingsResult;
    bind(NativePlayerBindRequest);
    unbind(NativePlayerUnbindRequest);
    switch_action(NativePlayerActionSwitchRequest);
    forget_action(NativePlayerActionForgetRequest);
}

macro_rules! read_whole {
    ($($name:ident -> $result:ty = $read:expr;)*) => {
        $(unsafe extern "C" fn $name(
            context: *mut c_void,
            result: *mut $result,
            receipt: *mut NativeOperationErrorReceipt,
        ) -> i32 {
            serve(context, result, receipt, |bridge: &mut RuntimePlayerOptionsBridge| {
                let read: fn(&mut RuntimePlayerOptionsBridge) -> $result = $read;
                Ok::<_, CsharpEngineServicesError>(read(bridge))
            })
        })*
    };
}

read_whole! {
    read -> NativePlayerOptionsReadout = |bridge| NativePlayerOptionsReadout {
        revision: bridge.revision,
    };
    read_look -> NativePlayerLookReadout = |bridge| bridge.look;
    read_entries -> NativePlayerOptionEntriesResult = |bridge| bridge.read_entries();
    read_actions -> NativePlayerActionEntriesResult = |bridge| bridge.read_actions();
}
