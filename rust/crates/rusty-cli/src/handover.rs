//! A pinned product is built and run by its pinned pair's own `rusty`, whose
//! staging, supervisor and release and page assembly match that pair's SDK
//! and packs, whichever `rusty` was called. That one gets the arguments as
//! they were given, before anything here parses them.

use std::{
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use crate::{
    arguments::{configured_project, given_value, naming_project},
    not_installed,
    pair::{self, InstalledPair, Pin},
    product_start,
};

/// Runs `rusty dev`, `rusty dev start` or `rusty build` with the pinned
/// pair's `rusty`. Returns when this process is to run the command itself:
/// it is that `rusty`, the command is another, the caller chose a runtime
/// pack or an Engine checkout, or nothing is pinned.
pub fn to_pinned_pair(arguments: &[String]) -> Result<(), String> {
    let words = match arguments {
        [command, start, ..] if command == "dev" && start == "start" => 2,
        [command, subcommand, ..] if command == "dev" && !subcommand.starts_with('-') => {
            return Ok(())
        }
        [command, ..] if command == "dev" || command == "build" => 1,
        _ => return Ok(()),
    };
    let (command, options) = arguments.split_at(words);
    let given = |flag: &str| options.iter().any(|value| value == flag);
    if given("--runtime") || given("--engine-source") {
        return Ok(());
    }
    let PinnedCli {
        project,
        pin,
        pair,
        cli,
    } = match pinned_cli(options) {
        Ok(Some(pinned)) => pinned,
        Ok(None) => return Ok(()),
        // Help needs no installed pair; this command shows its own.
        Err(_) if given("--help") || given("-h") => return Ok(()),
        Err(error) => return Err(error),
    };
    if is_current_exe(&cli) {
        return Ok(());
    }
    // An older pair refuses a newer option itself; this says whose refusal
    // it is.
    eprintln!(
        "rusty: Engine pair {}, pinned in `{}`, runs this command with its own rusty; an option it does not accept is one that pair does not have",
        pin.version,
        pin.file.display()
    );
    let arguments: Vec<OsString> = command
        .iter()
        .map(OsString::from)
        .chain(naming_project(options, project.as_deref()))
        .collect();
    let error = replace_process(Command::new(&cli).args(arguments));
    Err(format!(
        "RUSTY_PAIR_CLI: could not run the pinned pair's `{}`: {error}; if the pair's files are damaged or missing, delete `{}` and run `rusty install` in the product repository",
        cli.display(),
        pair.root.display()
    ))
}

struct PinnedCli {
    /// The project the options name, or the repository's default.
    project: Option<PathBuf>,
    pin: Pin,
    pair: InstalledPair,
    /// The pair's own `rusty`.
    cli: PathBuf,
}

/// What the product pins, if anything; the pair must be installed.
fn pinned_cli(options: &[String]) -> Result<Option<PinnedCli>, String> {
    let project = match given_value(options, "--project") {
        Some(project) => Some(PathBuf::from(project)),
        None => configured_project()?,
    };
    let Some(pin) = Pin::find(&product_start(project.as_deref())?)? else {
        return Ok(None);
    };
    let pair = pair::installed(&pin.version)?.ok_or_else(|| not_installed(&pin))?;
    let cli = pair
        .runtime_pack()
        .join(format!("bin/rusty{}", env::consts::EXE_SUFFIX));
    Ok(Some(PinnedCli {
        project,
        pin,
        pair,
        cli,
    }))
}

fn is_current_exe(path: &Path) -> bool {
    let current = env::current_exe().and_then(fs::canonicalize).ok();
    current.is_some() && current == fs::canonicalize(path).ok()
}

/// Becomes `command`; returns only the failure to start it.
#[cfg(unix)]
pub fn replace_process(command: &mut Command) -> std::io::Error {
    use std::os::unix::process::CommandExt;

    command.exec()
}

/// Windows has no exec: run `command` in this console, which delivers Ctrl+C
/// to both, and exit with its code.
#[cfg(not(unix))]
pub fn replace_process(command: &mut Command) -> std::io::Error {
    match command.status() {
        Ok(status) => std::process::exit(status.code().unwrap_or(1)),
        Err(error) => error,
    }
}
