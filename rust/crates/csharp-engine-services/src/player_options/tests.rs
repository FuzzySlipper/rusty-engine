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
fn behind_another_window_the_players_frame_rate_and_silence_hold() {
    let mut game = Game::start(None);
    game.bridge.heard([AudioBus::Music]);
    let of_the_window = |game: &Game| {
        let menu = game.menu();
        OF_A_WINDOW.map(|name| menu.iter().any(|option| option == name))
    };
    assert_eq!(of_the_window(&game), [false, false]);
    let options = game.bridge.options();
    options.show_window();
    assert_eq!(of_the_window(&game), [true, true]);

    assert_eq!(options.behind(false), None);
    let rate =
        |options: &PlayerOptions| options.behind(true).map(|least| 1.0 / least.as_secs_f64());
    assert_eq!(rate(&options).map(f64::round), Some(60.0));
    assert_eq!(game.bridge.sound_levels().overall, 1.0);
    game.type_in("backgroundFrameRate", "30").unwrap();
    assert_eq!(rate(&options).map(f64::round), Some(30.0));
    game.type_in("backgroundFrameRate", "full").unwrap();
    assert_eq!(rate(&options), None);

    game.type_in("backgroundSound", "off").unwrap();
    assert_eq!(game.bridge.sound_levels().overall, 0.0);
    options.behind(false);
    assert_eq!(game.bridge.sound_levels().overall, 1.0);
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
    assert_eq!(game.menu()[..2], ["soundVolume", "musicVolume"]);
    assert_eq!(game.menu()[2..], own);
    // From the second start it is there before the first sound.
    let again = Game::start(Some(root.path()));
    assert_eq!(again.menu()[..2], ["soundVolume", "musicVolume"]);

    // What a game says it uses is there while its set is.
    let mut other = Game::start(None);
    let part = NativePlayerOptionPartRequest {
        set: other.set,
        part: NativePlayerOptionPart::Effects,
        start: 0.0,
    };
    other.bridge.use_part(&part).unwrap();
    assert_eq!(other.menu()[..2], ["soundVolume", "effectsVolume"]);
    for part in [
        NativePlayerOptionPart::TextSize,
        NativePlayerOptionPart::StrongerContrast,
    ] {
        let request = NativePlayerOptionPartRequest {
            set: other.set,
            part,
            start: 0.0,
        };
        other.bridge.use_part(&request).unwrap();
    }
    assert_eq!(other.menu()[2..4], ["textSize", "strongerContrast"]);
    other.type_in("textSize", "150").unwrap();
    other.type_in("strongerContrast", "on").unwrap();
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
fn a_range_reads_as_the_game_wrote_it() {
    let mut game = Game::start(None);
    let mut receipt = empty_receipt();
    let request = NativePlayerOptionRequest {
        set: game.set,
        kind: NativePlayerOptionKind::Range,
        name: slice("rest"),
        label: slice("Rest"),
        description: slice(""),
        tab: slice(""),
        group: slice(""),
        unit: slice("s"),
        minimum: f64::from(0.1_f32),
        maximum: 2.0,
        step: f64::from(0.05_f32),
        start: f64::from(0.35_f32),
    };
    let api = api(&mut game.bridge);
    let status = unsafe { (api.declare)(api.context, &request, &mut receipt) };
    assert_eq!(status, 1);
    let menu = game.bridge.options.catalogue();
    let options = menu["options"].as_array().unwrap();
    let rest = options
        .iter()
        .find(|option| option["id"] == "rest")
        .unwrap();
    let numbers = ["min", "step", "value"].map(|field| rest[field].as_f64().unwrap());
    assert_eq!(numbers, [0.1, 0.05, 0.35]);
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
    // After a swap neither goes back alone, for the menu or for the game.
    let asked = options.change(&json!({"forgetKeys": ["kick"]})).unwrap();
    assert_eq!(asked.unwrap()["reset"], json!(["kick", "jump"]));
    let mut forget = NativePlayerActionForgetRequest {
        action: slice("kick"),
        others: false,
    };
    let refused = game.bridge.forget_action(&forget).unwrap_err();
    assert!(refused.to_string().contains("G is already used for jump"));
    assert_eq!(options.shared().kept.actions.len(), 2);
    forget.others = true;
    game.bridge.forget_action(&forget).unwrap();
    assert!(options.shared().kept.actions.is_empty());
    options
        .change(&json!({"switch": {"action": "kick", "switched": true}}))
        .unwrap_err();
    options.change(&json!({"forgetKeys": null})).unwrap();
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

/// A renderer with one setting it draws and one its device refuses.
fn renderer() -> Picture {
    let chosen = Mutex::new(None::<Value>);
    Arc::new(move |change| {
        let mut chosen = chosen.lock().unwrap();
        match change {
            Some(change) if change["choose"]["value"] == "blurred" => {
                return Err("shadows takes one of off, sharp".to_owned())
            }
            Some(change) => *chosen = change.pointer("/choose/value").cloned(),
            None => {}
        }
        let asked = chosen.clone().unwrap_or(json!("sharp"));
        Ok(json!({
            "presets": [{ "id": "low", "label": "Low" }],
            "options": [
                { "id": "shadows", "label": "Shadows", "group": "Quality", "description": "",
                  "kind": "choice", "choices": [{ "value": "off", "label": "Off" },
                                                { "value": "sharp", "label": "Sharp" }],
                  "value": "sharp", "requested": asked, "gameDefault": "sharp",
                  "chosen": chosen.is_some(), "refused": null, "pending": null },
                { "id": "rays", "label": "Rays", "group": "Display", "description": "",
                  "kind": "toggle", "value": false, "requested": true, "gameDefault": true,
                  "chosen": false, "refused": "It cannot.", "pending": null },
            ],
        }))
    })
}

#[test]
fn the_picture_is_on_the_same_menu_and_in_the_same_list() {
    let mut game = Game::start(None);
    let options = game.bridge.options();
    options.show_picture(renderer());
    let ids = |options: &PlayerOptions| -> Vec<String> {
        let catalogue = options.catalogue();
        let entries = catalogue["options"].as_array().unwrap().iter();
        entries
            .map(|entry| entry["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let all = ["rays", "shadows", "viewDistance", "subtitles", "difficulty"];
    assert_eq!(ids(&options), all);
    assert_eq!(options.catalogue()["options"][1]["tab"], "video");
    assert_eq!(options.catalogue()["presets"][0]["id"], "low");

    assert_eq!(game.type_in("shadows", "off"), Ok(()));
    let refusal = game.type_in("shadows", "blurred").unwrap_err();
    assert_eq!(refusal, "shadows takes one of off, sharp");
    let result = game.bridge.read_entries();
    let entries = unsafe { std::slice::from_raw_parts(result.entries, result.entries_len) };
    let read: Vec<_> = entries
        .iter()
        .map(|entry| text(entry.name).unwrap() + " " + &text(entry.value).unwrap())
        .collect();
    let expected = ["rays on", "shadows off", "viewDistance 1536"];
    assert_eq!(read[..3], expected);
    assert_eq!(text(entries[0].note).unwrap(), "It cannot.");
    assert!(entries[1].chosen);

    // A tab put back, or everything, reaches the renderer too.
    options
        .change(&json!({"choose": {"id": "subtitles", "value": false}}))
        .unwrap();
    options
        .change(&json!({"forget": ["shadows", "subtitles"]}))
        .unwrap();
    let catalogue = options.catalogue();
    assert_eq!(catalogue["options"][1]["chosen"], false);
    assert_eq!(catalogue["options"][3]["chosen"], false);
}
