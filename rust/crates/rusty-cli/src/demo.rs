//! `rusty demo <name>`: starts one of the Engine repository's rendering demos
//! (`fixtures/demos.json`, docs/demos.md) in a window. The demo's project is
//! the checkout's; the SDK and the runtime are the newest published pair's,
//! whose own `rusty dev` runs it.

use std::{
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

use serde_json::Value;

use crate::{
    arguments::DemoOptions,
    handover::replace_process,
    pair::{self, InstalledPair},
};

/// The demos, relative to the Engine checkout.
const DEMOS_FILE: &str = "fixtures/demos.json";

#[derive(Debug, PartialEq)]
struct Demo {
    name: String,
    shows: String,
    project: PathBuf,
}

pub fn run(options: &DemoOptions) -> Result<ExitCode, String> {
    let directory =
        env::current_dir().map_err(|error| format!("RUSTY_PATH: no current directory: {error}"))?;
    let checkout = checkout(&directory)?;
    let demos = read(&checkout)?;
    let Some(name) = &options.name else {
        list(&demos);
        return Ok(ExitCode::SUCCESS);
    };
    let demo = demos
        .iter()
        .find(|demo| demo.name == *name)
        .ok_or_else(|| {
            let names: Vec<&str> = demos.iter().map(|demo| demo.name.as_str()).collect();
            format!(
                "RUSTY_DEMO: no demo `{name}`; there are {}",
                names.join(", ")
            )
        })?;
    let pair = match &options.pair {
        Some(version) => pair::install_version(version)?.0,
        None => newest_pair()?,
    };
    eprintln!("rusty: {} on Engine pair {}", demo.name, pair.version);
    let cli = pair
        .runtime_pack()
        .join(format!("bin/rusty{}", env::consts::EXE_SUFFIX));
    let error = replace_process(
        Command::new(&cli)
            .args(dev_arguments(&demo.project, &options.dev))
            .env("RustyEngineFixtureSdkVersion", &pair.version)
            .env("RestoreAdditionalProjectSources", pair.sdk_feed()),
    );
    Err(format!(
        "RUSTY_PAIR_CLI: could not run `{}`: {error}",
        cli.display()
    ))
}

/// What the pair's `rusty` is given: a window and live debug, then the
/// caller's own options, whose later value wins.
fn dev_arguments(project: &Path, given: &[String]) -> Vec<OsString> {
    let mut arguments: Vec<OsString> = vec!["dev".into(), "--project".into(), project.into()];
    if !given.iter().any(|option| option == "--output") {
        arguments.extend(["--output".into(), "window".into()]);
    }
    if !given.iter().any(|option| option == "--live-debug") {
        arguments.push("--live-debug".into());
    }
    arguments.extend(given.iter().map(OsString::from));
    arguments
}

/// The newest published pair, installed if it is not yet. Without a network
/// it is the newest one installed here, which is said.
fn newest_pair() -> Result<InstalledPair, String> {
    match pair::latest_release() {
        Ok(latest) => {
            let version = latest["version"]
                .as_str()
                .ok_or("RUSTY_RELEASE_METADATA: the latest pair-release.json names no version")?;
            Ok(pair::install_version(version)?.0)
        }
        Err(error) => {
            let pair = pair::newest_installed()?.ok_or_else(|| error.clone())?;
            eprintln!(
                "rusty: the newest published pair is unknown ({error}); using {}, the newest installed here",
                pair.version
            );
            Ok(pair)
        }
    }
}

/// The nearest directory at or above `start` that holds the demos.
fn checkout(start: &Path) -> Result<PathBuf, String> {
    start
        .ancestors()
        .find(|directory| directory.join(DEMOS_FILE).is_file())
        .map(Path::to_owned)
        .ok_or_else(|| {
            format!(
                "RUSTY_DEMO: no {DEMOS_FILE} at or above `{}`; run this in a rusty-engine checkout",
                start.display()
            )
        })
}

fn read(checkout: &Path) -> Result<Vec<Demo>, String> {
    let path = checkout.join(DEMOS_FILE);
    let failed = |error: String| format!("RUSTY_DEMO: `{}`: {error}", path.display());
    let bytes = fs::read(&path).map_err(|error| failed(error.to_string()))?;
    let file: Value = serde_json::from_slice(&bytes).map_err(|error| failed(error.to_string()))?;
    let entries = file["demos"]
        .as_array()
        .ok_or_else(|| failed("no `demos`".to_owned()))?;
    entries
        .iter()
        .map(|entry| {
            let text = |key: &str| {
                entry[key]
                    .as_str()
                    .ok_or_else(|| failed(format!("a demo without `{key}`")))
            };
            Ok(Demo {
                name: text("name")?.to_owned(),
                shows: text("shows")?.to_owned(),
                project: checkout.join(text("project")?),
            })
        })
        .collect()
}

fn list(demos: &[Demo]) {
    let width = demos.iter().map(|demo| demo.name.len()).max().unwrap_or(0);
    for demo in demos {
        println!("{:width$}  {}", demo.name, demo.shows);
    }
    println!("\nStart one with: rusty demo <name>");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checkout_root() -> PathBuf {
        checkout(Path::new(env!("CARGO_MANIFEST_DIR"))).expect("the Engine checkout has demos")
    }

    #[test]
    fn every_demo_is_named_once_and_its_project_exists() {
        let demos = read(&checkout_root()).unwrap();
        assert!(!demos.is_empty());
        for (index, demo) in demos.iter().enumerate() {
            assert!(demo.project.is_file(), "{}", demo.project.display());
            assert!(!demos[..index].iter().any(|other| other.name == demo.name));
        }
    }

    #[test]
    fn a_demo_opens_in_a_window_unless_the_caller_says_otherwise() {
        let given = |options: &[&str]| -> Vec<String> {
            dev_arguments(
                Path::new("Demo.csproj"),
                &options.iter().map(|&o| o.to_owned()).collect::<Vec<_>>(),
            )
            .into_iter()
            .map(|argument| argument.into_string().unwrap())
            .collect()
        };
        assert_eq!(
            given(&[]),
            [
                "dev",
                "--project",
                "Demo.csproj",
                "--output",
                "window",
                "--live-debug"
            ]
        );
        assert_eq!(
            given(&["--output", "stream", "--headless"]),
            [
                "dev",
                "--project",
                "Demo.csproj",
                "--live-debug",
                "--output",
                "stream",
                "--headless"
            ]
        );
    }
}
