use super::*;

fn key(name: &str) -> Control {
    Control::parse(name).unwrap_or_else(|| panic!("no control {name}"))
}

fn action(name: &str, sets: &[&str], keys: &[&str], button: Option<&str>) -> Action {
    let mut starts = Slots {
        button: button.map(key),
        ..Slots::default()
    };
    for (slot, name) in starts.keys.iter_mut().zip(keys) {
        *slot = Some(key(name));
    }
    Action {
        name: name.to_owned(),
        label: name.to_owned(),
        group: String::new(),
        sets: sets.iter().map(|set| (*set).to_owned()).collect(),
        follows: String::new(),
        fixed: String::new(),
        switching: Switching::No,
        starts,
    }
}

/// On foot and in a boat; crouching has diving with it.
fn game() -> Vec<Action> {
    vec![
        action("look", &[], &["key-l"], None),
        action("kick", &["foot"], &["key-g"], Some("button-3")),
        action(
            "crouch",
            &["foot"],
            &["key-c", "control-left"],
            Some("button-1"),
        ),
        Action {
            follows: "crouch".to_owned(),
            ..action("dive", &["water"], &[], None)
        },
        action("row", &["boat"], &["key-g"], Some("button-3")),
        action("float", &["water"], &["key-f"], None),
        Action {
            fixed: "The menu has to open whatever else changes.".to_owned(),
            ..action("menu", &[], &["key-m"], None)
        },
    ]
}

struct Player {
    actions: Vec<Action>,
    kept: KeptActions,
}

impl Player {
    fn new() -> Self {
        Self {
            actions: game(),
            kept: KeptActions::new(),
        }
    }

    fn keys(&self) -> Keys<'_> {
        Keys::new(self.actions.iter().collect(), &self.kept)
    }

    fn of(&self, name: &str) -> String {
        let names: Vec<_> = self.keys().of(name).all().map(Control::name).collect();
        names.join(" ")
    }

    fn ask(&mut self, name: &str, control: &str, on_clash: OnClash) -> Result<(), String> {
        let bound = self.keys().bind(name, 0, key(control), on_clash)?;
        match bound {
            Ok(kept) => {
                self.kept = kept;
                Ok(())
            }
            Err(asked) => {
                let holders = asked["holders"].as_array().unwrap().iter();
                let names: Vec<_> = holders
                    .map(|holder| holder["id"].as_str().unwrap())
                    .collect();
                Err(names.join(" "))
            }
        }
    }
}

#[test]
fn a_control_reads_back_from_its_name() {
    for name in [
        "key-a",
        "digit-7",
        "numpad-7",
        "shift-left",
        "mouse-primary",
        "mouse-back",
        "wheel-up",
        "wheel-down",
        "button-15",
    ] {
        assert_eq!(key(name).name(), name);
    }
    assert_eq!(Control::parse("key-7"), None);
    assert_eq!(Control::parse(""), None);
    for (name, label) in [
        ("key-a", "A"),
        ("digit-7", "7"),
        ("numpad-enter", "Num Enter"),
        ("page-up", "Page up"),
        ("f11", "F11"),
        ("bracket-left", "["),
        ("button-6", "LT"),
    ] {
        assert_eq!(key(name).label(), label);
    }
}

#[test]
fn a_taken_key_is_named_and_changes_hands_only_when_the_player_says_so() {
    let mut player = Player::new();
    assert_eq!(
        player.ask("kick", "key-c", OnClash::Ask),
        Err("crouch".to_owned())
    );
    assert_eq!(player.of("kick"), "key-g button-3");
    player.ask("kick", "key-c", OnClash::Take).unwrap();
    assert_eq!(player.of("kick"), "key-c button-3");
    assert_eq!(player.of("crouch"), "control-left button-1");

    let mut player = Player::new();
    player.ask("kick", "key-c", OnClash::Swap).unwrap();
    assert_eq!(player.of("kick"), "key-c button-3");
    assert_eq!(player.of("crouch"), "key-g control-left button-1");
}

#[test]
fn a_key_is_free_where_no_set_has_both_actions() {
    let mut player = Player::new();
    // Rowing has G and Y too, and is never done on foot.
    player.ask("row", "key-c", OnClash::Ask).unwrap();
    assert_eq!(player.of("row"), "key-c button-3");
    // What is always live clashes with every set.
    assert_eq!(
        player.ask("row", "key-l", OnClash::Ask),
        Err("look".to_owned())
    );
}

#[test]
fn the_last_key_of_an_action_can_be_taken_and_the_menu_says_so() {
    let mut player = Player::new();
    player.ask("kick", "key-l", OnClash::Take).unwrap();
    assert_eq!(player.of("look"), "");
    let entries = player.keys().entries();
    let missing: Vec<_> = entries
        .iter()
        .filter(|entry| entry["missing"] == true)
        .map(|entry| entry["id"].as_str().unwrap())
        .collect();
    assert_eq!(missing, ["look"]);
}

#[test]
fn the_menus_own_keys_stay_free_and_a_fixed_action_keeps_its_key() {
    let mut player = Player::new();
    for control in ["escape", "button-9"] {
        let refusal = player.ask("kick", control, OnClash::Take).unwrap_err();
        assert!(refusal.ends_with("so it stays free"), "{refusal}");
    }
    assert_eq!(
        player.ask("kick", "key-m", OnClash::Take).unwrap_err(),
        "M is menu: The menu has to open whatever else changes."
    );
    assert_eq!(
        player.ask("menu", "key-n", OnClash::Take).unwrap_err(),
        "The menu has to open whatever else changes."
    );
}

#[test]
fn an_action_that_follows_another_moves_with_it_until_it_has_a_key_of_its_own() {
    let mut player = Player::new();
    assert_eq!(player.of("dive"), "key-c control-left button-1");
    player.ask("crouch", "key-x", OnClash::Ask).unwrap();
    assert_eq!(player.of("dive"), "key-x control-left button-1");
    // Crouching on F would dive on F, which floats in the water.
    assert_eq!(
        player.ask("crouch", "key-f", OnClash::Ask),
        Err("float".to_owned())
    );
    player.ask("dive", "key-v", OnClash::Ask).unwrap();
    player.ask("crouch", "key-f", OnClash::Ask).unwrap();
    assert_eq!(player.of("dive"), "key-v control-left button-1");
    assert_eq!(player.of("crouch"), "key-f control-left button-1");
}

#[test]
fn a_key_given_twice_to_one_action_moves_to_the_other_slot() {
    let mut player = Player::new();
    let bound = player.keys().bind("crouch", 1, key("key-c"), OnClash::Ask);
    player.kept = bound.unwrap().unwrap();
    assert_eq!(player.of("crouch"), "key-c button-1");
    assert_eq!(player.keys().of("crouch").keys, [None, Some(key("key-c"))]);
}

#[test]
fn an_action_new_in_the_game_takes_no_key_the_player_has_given_away() {
    let mut player = Player::new();
    player.ask("kick", "key-t", OnClash::Ask).unwrap();
    let throw = action("throw", &["foot"], &["key-t"], Some("button-2"));
    player.actions.push(throw);
    assert_eq!(player.of("throw"), "button-2");
    // Kicking on its own key again, throwing has its key.
    player.kept.remove("kick");
    assert_eq!(player.of("throw"), "key-t button-2");
}

#[test]
fn a_kept_line_that_cannot_be_read_costs_only_itself() {
    let mut player = Player::new();
    let kept = KeptAction {
        keys: Some(vec!["key-hyper".to_owned(), "key-h".to_owned()]),
        ..KeptAction::default()
    };
    player.kept.insert("kick".to_owned(), kept);
    assert_eq!(player.of("kick"), "key-h button-3");
}

#[test]
fn an_action_works_the_way_the_player_chose_where_the_game_has_two() {
    let mut player = Player::new();
    assert_eq!(
        player.keys().switch("crouch", true).unwrap_err(),
        "crouch works one way only"
    );
    player.actions[2].switching = Switching::Starts { switched: false };
    assert!(!player.keys().switched(&player.actions[2]));
    player.kept = player.keys().switch("crouch", true).unwrap();
    assert!(player.keys().switched(&player.actions[2]));
    assert_eq!(player.of("crouch"), "key-c control-left button-1");
}
