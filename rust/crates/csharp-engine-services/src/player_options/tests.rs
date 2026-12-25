use super::*;
use crate::operation_diagnostics::{empty_receipt, receipt_codes};
use runtime_diagnostics::RuntimeDiagnosticsConfig;

struct Game {
    bridge: Box<RuntimePlayerOptionsBridge>,
    diagnostics: RuntimeDiagnosticsSink,
    set: NativePlayerOptionSetHandle,
}

const DISTANCE: u32 = 0;
const SUBTITLES: u32 = 1;
const DIFFICULTY: u32 = 2;

impl Game {
    fn start(root: Option<&Path>) -> Self {
        let diagnostics = RuntimeDiagnosticsSink::new(RuntimeDiagnosticsConfig::default()).unwrap();
        let mut bridge = Box::new(RuntimePlayerOptionsBridge::new(root, diagnostics.clone()));
        bridge.begin_call();
        let set = bridge.create_set();
        let mut game = Self {
            bridge,
            diagnostics,
            set,
        };
        let range = NativePlayerOptionKind::Range;
        game.declare("viewDistance", range, [768.0, 2048.0, 128.0], 1536.0);
        let toggle = NativePlayerOptionKind::Toggle;
        game.declare("subtitles", toggle, [0.0; 3], 1.0);
        let choice = NativePlayerOptionKind::Choice;
        game.declare("difficulty", choice, [0.0; 3], 1.0);
        for name in ["easy", "normal", "hard"] {
            let request = NativePlayerOptionChoiceRequest {
                set,
                name: slice(name),
                label: slice(name),
            };
            game.bridge.declare_choice(&request).unwrap();
        }
        game
    }

    fn declare(
        &mut self,
        name: &str,
        kind: NativePlayerOptionKind,
        [minimum, maximum, step]: [f64; 3],
        start: f64,
    ) {
        let request = NativePlayerOptionRequest {
            set: self.set,
            kind,
            name: slice(name),
            label: slice(name),
            description: slice(""),
            tab: slice(""),
            group: slice(""),
            unit: slice(""),
            minimum,
            maximum,
            step,
            start,
        };
        self.bridge.declare(&request).unwrap();
    }

    fn value(&mut self, option: u32) -> f64 {
        let request = NativePlayerOptionReadRequest {
            set: self.set,
            option,
        };
        self.bridge.read_option(&request).unwrap().value
    }

    fn type_in(&mut self, name: &str, value: &str) -> Result<(), String> {
        let request = NativePlayerOptionChangeRequest {
            name: slice(name),
            value: slice(value),
        };
        self.bridge
            .change(&request)
            .map_err(|error| error.detail().to_owned())
    }

    fn menu(&self) -> Vec<String> {
        let catalogue = self.bridge.options.catalogue();
        let options = catalogue["options"].as_array().unwrap();
        let id = |option: &Value| option["id"].as_str().unwrap().to_owned();
        options.iter().map(id).collect()
    }
}

#[test]
fn a_change_in_the_menu_reaches_the_next_call_and_the_next_start() {
    let above = tempfile::tempdir().unwrap();
    let root = above.path().join("not yet there");
    let mut game = Game::start(Some(&root));
    assert_eq!(game.value(DISTANCE), 1536.0);
    let options = game.bridge.options();
    for change in [
        json!({"choose": {"id": "viewDistance", "value": 1030}}),
        json!({"choose": {"id": "subtitles", "value": false}}),
        json!({"choose": {"id": "difficulty", "value": "hard"}}),
    ] {
        options.change(&change).unwrap();
    }
    // The call that is running goes on with what it began with.
    assert_eq!(game.value(DISTANCE), 1536.0);
    game.bridge.begin_call();
    // Typed between two steps, it goes to the nearest.
    assert_eq!(game.value(DISTANCE), 1024.0);

    let mut again = Game::start(Some(&root));
    assert_eq!(again.value(DISTANCE), 1024.0);
    assert_eq!(again.value(SUBTITLES), 0.0);
    assert_eq!(again.value(DIFFICULTY), 2.0);
    again
        .bridge
        .options()
        .change(&json!({"forget": ["viewDistance", "difficulty"]}))
        .unwrap();
    again.bridge.begin_call();
    assert_eq!(again.value(DISTANCE), 1536.0);
    assert_eq!(again.value(SUBTITLES), 0.0);
    assert_eq!(again.value(DIFFICULTY), 1.0);
}

#[test]
fn without_a_folder_nothing_is_kept_and_changes_still_work() {
    let mut game = Game::start(None);
    game.type_in("difficulty", "easy").unwrap();
    assert_eq!(game.value(DIFFICULTY), 0.0);
    assert_eq!(game.bridge.options.catalogue()["stored"], false);
    assert_eq!(Game::start(None).value(DIFFICULTY), 1.0);
}

#[test]
fn a_typed_change_is_read_at_once_and_refused_in_words() {
    let mut game = Game::start(None);
    game.type_in("viewDistance", "2000").unwrap();
    game.type_in("subtitles", "off").unwrap();
    assert_eq!(game.value(DISTANCE), 2048.0);
    assert_eq!(game.value(SUBTITLES), 0.0);
    assert_eq!(
        game.type_in("difficulty", "nightmare").unwrap_err(),
        "difficulty takes one of easy, normal, hard"
    );
    assert_eq!(
        game.type_in("viewDistance", "far").unwrap_err(),
        "viewDistance takes a number from 768 to 2048"
    );
    assert_eq!(
        game.type_in("weather", "rain").unwrap_err(),
        "there is no option weather"
    );
    let everything = NativePlayerOptionForgetRequest { name: slice("") };
    game.bridge.forget(&everything).unwrap();
    assert_eq!(game.value(DISTANCE), 1536.0);
}

#[test]
fn a_kept_value_that_no_longer_fits_costs_only_itself() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join(kept::FILE);
    let stored = json!({
        "version": 1,
        "options": { "difficulty": "nightmare", "subtitles": false, "weather": "rain" },
        "used": ["music", "smells"],
    });
    std::fs::write(&file, stored.to_string()).unwrap();
    let mut game = Game::start(Some(root.path()));
    assert_eq!(game.value(DIFFICULTY), 1.0);
    game.value(DIFFICULTY);
    assert_eq!(game.value(SUBTITLES), 0.0);
    let warnings = game.diagnostics.snapshot().events;
    assert_eq!(warnings.len(), 1);
    assert_eq!(
        warnings[0].message(),
        "`difficulty` was \"nightmare\", but takes one of easy, normal, hard; \
         it is normal until the player chooses again"
    );
    assert!(game.menu().contains(&"musicVolume".to_owned()));
    // What nobody declares now is kept for whoever does.
    game.type_in("subtitles", "on").unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("\"rain\""), "{text}");
}

#[test]
fn a_file_that_cannot_be_read_leaves_the_games_own() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join(kept::FILE), "{ half").unwrap();
    let mut game = Game::start(Some(root.path()));
    assert_eq!(game.value(DISTANCE), 1536.0);
    assert_eq!(game.diagnostics.snapshot().events.len(), 1);
}

#[test]
fn the_menu_has_the_engines_options_where_the_game_uses_their_part() {
    let root = tempfile::tempdir().unwrap();
    let mut game = Game::start(Some(root.path()));
    assert_eq!(game.menu(), ["viewDistance", "subtitles", "difficulty"]);
    game.bridge.heard([AudioBus::Music]);
    let own = ["viewDistance", "subtitles", "difficulty"];
    assert_eq!(game.menu()[..3], own);
    assert_eq!(game.menu()[3..], ["soundVolume", "musicVolume"]);
    // From the second start it is there before the first sound.
    let again = Game::start(Some(root.path()));
    assert_eq!(again.menu()[3..], ["soundVolume", "musicVolume"]);

    // What a game says it uses is there while its set is.
    let mut other = Game::start(None);
    let part = NativePlayerOptionPartRequest {
        set: other.set,
        part: NativePlayerOptionPart::Effects,
        start: 0.0,
    };
    other.bridge.use_part(&part).unwrap();
    assert_eq!(other.menu()[3..], ["soundVolume", "effectsVolume"]);
    let api = api(&mut other.bridge);
    unsafe { (api.destroy_set)(api.context, other.set, &mut empty_receipt()) };
    assert!(other.menu().is_empty());
}

#[test]
fn the_players_levels_lie_over_the_games_volumes() {
    let mut game = Game::start(None);
    assert_eq!(game.bridge.sound_levels(), SoundLevels::default());
    game.type_in("musicVolume", "50").unwrap();
    game.type_in("soundVolume", "0").unwrap();
    let levels = game.bridge.sound_levels();
    assert_eq!((levels.overall, levels.music, levels.sfx), (0.0, 0.25, 1.0));
}

#[test]
fn a_name_the_engine_has_is_refused() {
    let mut game = Game::start(None);
    let mut receipt = empty_receipt();
    let request = NativePlayerOptionRequest {
        set: game.set,
        kind: NativePlayerOptionKind::Toggle,
        name: slice("musicVolume"),
        label: slice("Music"),
        description: slice(""),
        tab: slice(""),
        group: slice(""),
        unit: slice(""),
        minimum: 0.0,
        maximum: 0.0,
        step: 0.0,
        start: 0.0,
    };
    let api = api(&mut game.bridge);
    let status = unsafe { (api.declare)(api.context, &request, &mut receipt) };
    assert_eq!(status, 0);
    assert_eq!(receipt_codes(&receipt), ["ENGINE_PLAYER_OPTION_NAME"]);
}

#[test]
fn every_option_can_be_listed_by_name() {
    let mut game = Game::start(None);
    game.type_in("difficulty", "Hard").unwrap();
    let result = game.bridge.read_entries();
    let entries = unsafe { std::slice::from_raw_parts(result.entries, result.entries_len) };
    let read = |value: NativeUtf8Slice| text(value).unwrap();
    let difficulty = &entries[2];
    assert_eq!(read(difficulty.name), "difficulty");
    assert_eq!(read(difficulty.tab), "game");
    assert_eq!(read(difficulty.value), "hard");
    assert_eq!(read(difficulty.start), "normal");
    assert_eq!(read(difficulty.choices), "easy\nnormal\nhard");
    assert!(difficulty.chosen && !entries[0].chosen);
}

#[test]
fn the_menu_changes_a_key_and_asks_first_about_one_in_use() {
    let root = tempfile::tempdir().unwrap();
    let mut game = Game::start(Some(root.path()));
    let mut declare = |name: &str, key: NativeKeyboardControl| {
        let none = native_control(Control::WheelUp);
        let none = NativeActionControl {
            wheel: NativeWheelDirection::None,
            ..none
        };
        let request = NativePlayerActionRequest {
            set: game.set,
            name: slice(name),
            label: slice(name),
            group: slice(""),
            sets: slice(""),
            follows: slice(""),
            fixed_because: slice(""),
            switching: NativePlayerActionSwitching::None,
            first: NativeActionControl {
                keyboard: key,
                ..none
            },
            second: none,
            button: NativeControllerButton::None,
        };
        game.bridge.declare_action(&request).unwrap();
    };
    declare("kick", NativeKeyboardControl::KeyG);
    declare("jump", NativeKeyboardControl::Space);
    let options = game.bridge.options();
    let mut bind = json!({"bind": {"action": "kick", "slot": 0, "control": "space"}});
    let asked = options.change(&bind).unwrap().unwrap();
    assert_eq!(asked["holders"][0]["id"], "jump");
    bind["bind"]["clash"] = json!("swap");
    assert_eq!(options.change(&bind).unwrap(), None);
    options.change(&json!({"forget": null})).unwrap();
    game.bridge.begin_call();
    let request = NativePlayerActionsReadRequest { set: game.set };
    let result = game.bridge.read_bindings(&request).unwrap();
    let bindings = unsafe { std::slice::from_raw_parts(result.bindings, result.bindings_len) };
    let read: Vec<_> = bindings
        .iter()
        .map(|binding| (binding.action, text(binding.label).unwrap()))
        .collect();
    // Putting the options back has left the keys as they are.
    assert_eq!(read, [(0, "Space".to_owned()), (1, "G".to_owned())]);
    let stored = std::fs::read_to_string(root.path().join(kept::FILE)).unwrap();
    assert_eq!(
        kept::read(&root.path().join(kept::FILE)).0,
        game.bridge.kept,
        "{stored}"
    );
    options.change(&json!({"forgetKeys": null})).unwrap();
    assert!(options.shared().kept.actions.is_empty());
}

#[test]
fn a_set_made_anew_holds_before_the_old_one_is_let_go() {
    let mut game = Game::start(None);
    game.set = game.bridge.create_set();
    let range = NativePlayerOptionKind::Range;
    game.declare("viewDistance", range, [100.0, 4000.0, 100.0], 1000.0);
    assert_eq!(game.type_in("viewDistance", "3000"), Ok(()));
    assert_eq!(game.value(DISTANCE), 3000.0);
}
