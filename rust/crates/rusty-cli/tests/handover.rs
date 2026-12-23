//! A pinned product's `rusty dev`, `rusty dev start` and `rusty build` are
//! run by the pinned pair's own `rusty`, with the arguments as given.
#![cfg(unix)]
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const VERSION: &str = "0.1.0-dev.abc123def456";

/// A cache with one installed pair and a product repository pinning it.
struct Pinned {
    root: PathBuf,
}

impl Pinned {
    fn new(name: &str) -> Self {
        // Beside the binary, so that it can be linked in as the pair's.
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("handover-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let pinned = Self { root };
        fs::create_dir_all(pinned.pair().join("runtime-pack/bin")).unwrap();
        fs::write(pinned.pair().join("pair-manifest.json"), "{}").unwrap();
        fs::create_dir_all(pinned.product()).unwrap();
        fs::write(pinned.product().join("Game.csproj"), "<Project/>").unwrap();
        fs::write(
            pinned.product().join("Directory.Build.props"),
            format!(
                "<Project><PropertyGroup><RustyEnginePackageVersion>{VERSION}</RustyEnginePackageVersion>\
                 <RustyEngineProject>Game.csproj</RustyEngineProject></PropertyGroup></Project>"
            ),
        )
        .unwrap();
        pinned
    }

    fn pair(&self) -> PathBuf {
        self.root.join("cache/rusty-engine/pairs").join(VERSION)
    }

    fn pair_cli(&self) -> PathBuf {
        self.pair().join("runtime-pack/bin/rusty")
    }

    fn product(&self) -> PathBuf {
        self.root.join("product")
    }

    /// The pair's `rusty` prints its arguments, one to a line, and refuses.
    fn with_printing_cli(self) -> Self {
        fs::write(
            self.pair_cli(),
            "#!/bin/sh\nprintf '%s\\n' \"$@\"\nexit 3\n",
        )
        .unwrap();
        fs::set_permissions(self.pair_cli(), fs::Permissions::from_mode(0o755)).unwrap();
        self
    }

    fn rusty(&self, arguments: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_rusty"))
            .args(arguments)
            .current_dir(self.product())
            .env("XDG_CACHE_HOME", self.root.join("cache"))
            .output()
            .unwrap()
    }
}

impl Drop for Pinned {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn the_pinned_pairs_rusty_gets_the_arguments_as_given() {
    let pinned = Pinned::new("arguments").with_printing_cli();
    let project = fs::canonicalize(pinned.product())
        .unwrap()
        .join("Game.csproj");
    let project = project.to_str().unwrap();
    // `--from-a-newer-pair` is an option this `rusty` does not know: neither
    // it nor its value needs a mention here.
    for (given, handed) in [
        (
            &["dev", "--from-a-newer-pair", "x", "--port", "0"][..],
            &[
                "dev",
                "--project",
                project,
                "--from-a-newer-pair",
                "x",
                "--port",
                "0",
            ][..],
        ),
        (
            &["dev", "start", "--label", "me", "--from-a-newer-pair"],
            &[
                "dev",
                "start",
                "--project",
                project,
                "--label",
                "me",
                "--from-a-newer-pair",
            ],
        ),
        (
            &["dev", "--project", "Game.csproj", "--help"],
            &["dev", "--project", "Game.csproj", "--help"],
        ),
        (
            &["build", "--web", "page", "--from-a-newer-pair"],
            &[
                "build",
                "--project",
                project,
                "--web",
                "page",
                "--from-a-newer-pair",
            ],
        ),
        (
            &["build", "--release", "out", "--project", "Game.csproj"],
            &["build", "--release", "out", "--project", "Game.csproj"],
        ),
    ] {
        let output = pinned.rusty(given);
        assert_eq!(text(&output.stdout).lines().collect::<Vec<_>>(), handed);
        // The pair's refusal is the command's, under a line naming the pair.
        assert_eq!(output.status.code(), Some(3), "{given:?}");
        let error = text(&output.stderr);
        assert!(
            error.contains(VERSION) && error.contains("does not accept"),
            "{error}"
        );
    }
}

/// The last `--project` is the one a command works on, so its pair's `rusty`
/// is the one that runs it.
#[test]
fn the_last_project_given_says_whose_rusty_runs_the_command() {
    const OTHER: &str = "0.1.0-dev.fed654cba321";
    let pinned = Pinned::new("last-project").with_printing_cli();
    let pair = pinned.pair().with_file_name(OTHER);
    fs::create_dir_all(pair.join("runtime-pack/bin")).unwrap();
    fs::write(pair.join("pair-manifest.json"), "{}").unwrap();
    let cli = pair.join("runtime-pack/bin/rusty");
    fs::write(&cli, "#!/bin/sh\nexit 4\n").unwrap();
    fs::set_permissions(&cli, fs::Permissions::from_mode(0o755)).unwrap();
    let other = pinned.root.join("other");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("Game.csproj"), "<Project/>").unwrap();
    fs::write(
        other.join("Directory.Build.props"),
        format!(
            "<Project><PropertyGroup><RustyEnginePackageVersion>{OTHER}</RustyEnginePackageVersion></PropertyGroup></Project>"
        ),
    )
    .unwrap();
    for command in [&["dev"][..], &["dev", "start"], &["build"]] {
        for (first, last, code) in [
            ("Game.csproj", "../other/Game.csproj", 4),
            ("../other/Game.csproj", "Game.csproj", 3),
        ] {
            let mut given = command.to_vec();
            given.extend(["--project", first, "--project", last]);
            assert_eq!(pinned.rusty(&given).status.code(), Some(code), "{given:?}");
        }
    }
}

#[test]
fn an_explicit_runtime_or_checkout_and_other_commands_stay_with_the_caller() {
    let pinned = Pinned::new("caller").with_printing_cli();
    for given in [
        &["dev", "--runtime", "/pack", "--unknown"][..],
        &["dev", "start", "--engine-source", "/engine", "--unknown"],
        &[
            "build",
            "--release",
            "out",
            "--runtime",
            "/pack",
            "--unknown",
        ],
        &["dev", "stop", "--unknown"],
        &["status", "--unknown"],
    ] {
        let output = pinned.rusty(given);
        assert_eq!(output.status.code(), Some(1), "{given:?}");
        assert!(output.stdout.is_empty(), "{given:?}");
    }
}

#[test]
fn the_pairs_own_rusty_runs_the_command_itself() {
    let pinned = Pinned::new("itself");
    fs::hard_link(env!("CARGO_BIN_EXE_rusty"), pinned.pair_cli()).unwrap();
    // Called through another path it hands over once, and the pair's own
    // parses the arguments.
    for command in ["dev", "build"] {
        let output = pinned.rusty(&[command, "--from-a-newer-pair"]);
        let error = text(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{error}");
        assert!(
            error.contains(&format!(
                "rusty {command} does not accept `--from-a-newer-pair`"
            )),
            "{error}"
        );
    }
}

/// `rusty install` leaves an installed pair alone, so the message names the
/// folder to delete first.
#[test]
fn a_pair_without_its_rusty_names_the_folder_to_delete() {
    let pinned = Pinned::new("damaged");
    let error = text(&pinned.rusty(&["build"]).stderr);
    assert!(
        error.contains(&format!("delete `{}` and run", pinned.pair().display())),
        "{error}"
    );
}

#[test]
fn an_uninstalled_pair_stops_the_command_but_not_its_help() {
    let pinned = Pinned::new("uninstalled");
    fs::remove_dir_all(pinned.pair()).unwrap();
    let output = pinned.rusty(&["build"]);
    assert!(text(&output.stderr).contains("RUSTY_PAIR_NOT_INSTALLED"));
    let output = pinned.rusty(&["build", "--help"]);
    assert!(output.status.success());
    assert!(text(&output.stdout).starts_with("usage: rusty build"));
}
