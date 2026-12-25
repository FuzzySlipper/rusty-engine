//! The `PlayerOptions` service and what the options menu reads: the game's
//! own options, the Engine's wherever the game uses the part they belong to,
//! and the player's choices, kept for the install.
//!
//! The menu asks from a page while the game may be paused, so the choices are
//! shared (`PlayerOptions`): the host answers the page from them at once, and
//! each product call begins with them as they stand.

mod declared;
mod kept;
mod parts;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use csharp_engine_abi::*;
use render_presentation::{AudioBus, SoundLevels};
use runtime_diagnostics::RuntimeDiagnosticsSink;
use serde_json::{json, Value};

use crate::composition::borrowed_utf8;
use crate::diagnostics::{warn_on_admission, RequestWarnings};
use crate::operation_diagnostics::{serve, BorrowedResult};
use crate::CsharpEngineServicesError;
use declared::{Choice, Declared, Kind};
use kept::Kept;
use parts::{engine_option, Part, ENGINE_OPTIONS};

/// Options the game declared together and lets go of together.
#[derive(Default)]
struct Set {
    options: Vec<Declared>,
    parts: Vec<Part>,
}

struct Shared {
    /// None where nothing outlives the session.
    file: Option<PathBuf>,
    sets: BTreeMap<u64, Set>,
    kept: Kept,
}

impl Shared {
    /// The option `name` names: the game's latest, or the Engine's.
    fn option(&self, name: &str) -> Option<&Declared> {
        let own = self.sets.values().rev().flat_map(|set| &set.options);
        own.filter(|option| option.name == name)
            .last()
            .or_else(|| engine_option(name))
    }

    fn uses(&self, parts: &[Part]) -> bool {
        parts.iter().any(|part| {
            self.kept.used.contains(part) || self.sets.values().any(|set| set.parts.contains(part))
        })
    }

    /// What the menu shows, in its order: the game's own options as it
    /// declared them, then the Engine's.
    fn shown(&self) -> Vec<&Declared> {
        let mut shown: Vec<&Declared> = Vec::new();
        for option in self.sets.values().flat_map(|set| &set.options) {
            // A set made anew before the old one is let go has it twice.
            shown.retain(|earlier| earlier.name != option.name);
            shown.push(option);
        }
        let engine = ENGINE_OPTIONS.iter().filter(|(parts, _)| self.uses(parts));
        shown.extend(engine.map(|(_, option)| option));
        shown
    }

    fn catalogue(&self) -> Value {
        let entries: Vec<Value> = self
            .shown()
            .into_iter()
            .map(|option| {
                let chosen = chosen(&self.kept, option);
                option.entry(chosen.unwrap_or(option.start), chosen.is_some())
            })
            .collect();
        json!({ "stored": self.file.is_some(), "options": entries })
    }

    /// `{"choose": {"id", "value"}}`, or `{"forget": id}`, a list of ids, or
    /// null for every option.
    fn change(&mut self, change: &Value) -> Result<(), String> {
        let (verb, argument) = change
            .as_object()
            .filter(|object| object.len() == 1)
            .and_then(|object| object.iter().next())
            .ok_or("a change is {choose} or {forget}")?;
        match verb.as_str() {
            "choose" => {
                let name = argument["id"].as_str().ok_or("choose needs an id")?;
                let option = self.option(name).ok_or_else(|| unknown(name))?;
                let value = option
                    .from_json(&argument["value"])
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
            other => return Err(format!("no change {other}")),
        }
        Ok(())
    }

    fn write(&self) -> Result<(), String> {
        match &self.file {
            Some(file) => kept::write(file, &self.kept),
            None => Ok(()),
        }
    }
}

fn unknown(name: &str) -> String {
    format!("there is no option {name}")
}

/// What the player chose for `option`, where it is a value it can have.
fn chosen(kept: &Kept, option: &Declared) -> Option<f64> {
    option.from_json(kept.options.get(&option.name)?)
}

/// The player's choices, which the host's page and the product share.
pub struct PlayerOptions {
    shared: Mutex<Shared>,
    /// Grows with every change of any choice, for a reader to notice without
    /// the lock.
    revision: AtomicU64,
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
            }),
            revision: AtomicU64::new(1),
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
        self.shared().catalogue()
    }

    /// Takes the menu's change and keeps it, or says why not.
    pub fn change(&self, change: &Value) -> Result<(), String> {
        let mut shared = self.shared();
        let before = shared.kept.clone();
        let changed = shared.change(change).and_then(|()| shared.write());
        if changed.is_err() {
            shared.kept = before;
        } else {
            self.revision.fetch_add(1, Ordering::Release);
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
    }

    /// The player's sound levels, over what the game sets.
    pub(crate) fn sound_levels(&self) -> SoundLevels {
        self.levels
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
                    minimum: request.minimum,
                    maximum: request.maximum,
                    step: request.step,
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
        set(&mut shared, request.set)?
            .parts
            .push(request.part.into());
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

    fn read_entries(&mut self) -> NativePlayerOptionEntriesResult {
        let shared = self.options.shared();
        let mut texts: Vec<String> = Vec::new();
        let shown = shared.shown();
        for option in &shown {
            let value = chosen(&self.kept, option).unwrap_or(option.start);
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
            texts.extend([
                option.name.clone(),
                option.label.clone(),
                option.description.clone(),
                option.tab.clone(),
                option.group.clone(),
                unit,
                option.to_text(value),
                option.to_text(option.start),
                choices,
            ]);
        }
        let entries: Vec<_> = shown
            .iter()
            .zip(texts.chunks_exact(9))
            .map(|(option, texts)| {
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
                    chosen: chosen(&self.kept, option).is_some(),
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

    fn change(
        &mut self,
        request: &NativePlayerOptionChangeRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let name = text(request.name)?;
        let value = text(request.value)?;
        let change = {
            let shared = self.options.shared();
            let option = shared
                .option(&name)
                .ok_or_else(|| refused(unknown(&name)))?;
            let value = option
                .from_text(&value)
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
        self.options.change(change).map_err(refused)?;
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
        read_entries,
        change,
        forget,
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
}

unsafe extern "C" fn read(
    context: *mut c_void,
    result: *mut NativePlayerOptionsReadout,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        receipt,
        |bridge: &mut RuntimePlayerOptionsBridge| {
            Ok::<_, CsharpEngineServicesError>(NativePlayerOptionsReadout {
                revision: bridge.revision,
            })
        },
    )
}

unsafe extern "C" fn read_entries(
    context: *mut c_void,
    result: *mut NativePlayerOptionEntriesResult,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        receipt,
        |bridge: &mut RuntimePlayerOptionsBridge| {
            Ok::<_, CsharpEngineServicesError>(bridge.read_entries())
        },
    )
}
