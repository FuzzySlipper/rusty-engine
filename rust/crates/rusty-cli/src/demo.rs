//! `rusty demo <name>`: starts one of the Engine repository's rendering demos
//! (`fixtures/demos.json`, docs/demos.md) in a window. The demo's project is
//! the checkout's; the SDK and the runtime are the newest published pair's,
//! whose own `rusty dev` runs it. A demo changed since that pair was built may
//! use what the pair does not have, so it runs as it stood at the pair's
//! commit.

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
    /// Relative to the checkout.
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
    let source = if options.here {
        None
    } else {
        source_at_pair(&checkout, &demo.project, &pair.version)?
    };
    let project = checkout.join(source.as_deref().unwrap_or(&demo.project));
    let cli = pair
        .runtime_pack()
        .join(format!("bin/rusty{}", env::consts::EXE_SUFFIX));
    let error = replace_process(
        Command::new(&cli)
            .args(dev_arguments(&project, &options.dev))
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

/// The demo's directory and those of the demos beside it that its project
/// takes sources or content from (`../csharp-voyage/Coaster.cs`).
fn directories(checkout: &Path, project: &Path) -> Result<Vec<String>, String> {
    let text = fs::read_to_string(checkout.join(project))
        .map_err(|error| format!("RUSTY_DEMO: `{}`: {error}", project.display()))?;
    let own = project.parent().and_then(Path::to_str).unwrap_or_default();
    let beside = own.rsplit_once('/').map_or("", |(beside, _)| beside);
    let mut all = vec![own.to_owned()];
    for named in text.split("../").skip(1) {
        let name = named.split(['/', '"', ';', '*']).next().unwrap_or_default();
        let directory = format!("{beside}/{name}");
        if !name.is_empty() && !all.contains(&directory) {
            all.push(directory);
        }
    }
    Ok(all)
}

/// The demo's project as it stood at the pair's commit, when its directories
/// have a commit the pair lacks and nothing uncommitted; else `None`, for the
/// checkout's own. A pair commit this checkout has not fetched is newer.
fn source_at_pair(
    checkout: &Path,
    project: &Path,
    version: &str,
) -> Result<Option<PathBuf>, String> {
    let git = |arguments: &[&str]| -> Option<String> {
        let output = Command::new("git")
            .current_dir(checkout)
            .args(arguments)
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    let commit = version.rsplit('.').next().unwrap_or_default();
    let directories = directories(checkout, project)?;
    let on = |arguments: &[&str]| {
        git(&[
            arguments,
            &directories.iter().map(String::as_str).collect::<Vec<_>>(),
        ]
        .concat())
    };
    let known = git(&["cat-file", "-e", &format!("{commit}^{{commit}}")]).is_some();
    let edited = on(&["status", "--porcelain", "--"]).is_none_or(|it| !it.is_empty());
    let changed = on(&["log", "-1", "--format=%h", &format!("{commit}..HEAD"), "--"])
        .filter(|change| !change.is_empty());
    let (true, false, Some(change)) = (known, edited, changed) else {
        return Ok(None);
    };
    let at = Path::new("target/demos").join(version);
    let place = checkout.join(&at);
    fs::create_dir_all(&place)
        .map_err(|error| format!("RUSTY_DEMO: `{}`: {error}", place.display()))?;
    // All the fixtures, as the demo may have used others then. Its own index
    // leaves the checkout's alone.
    let output = Command::new("git")
        .current_dir(checkout)
        .env("GIT_INDEX_FILE", place.join("index"))
        .arg("--work-tree")
        .arg(&place)
        .args(["checkout", "--force", commit, "--", "fixtures"])
        .output()
        .map_err(|error| format!("RUSTY_DEMO: git: {error}"))?;
    if !output.status.success() || !place.join(project).is_file() {
        return Err(format!(
            "RUSTY_DEMO: `{}` is newer than pair {version}: wait for the next pair, or try the checkout's with --here",
            directories[0]
        ));
    }
    eprintln!(
        "rusty: the demo changed after that pair was built ({change}): starting it as it stood then; --here starts the checkout's"
    );
    Ok(Some(at.join(project)))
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
                project: text("project")?.into(),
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
            let project = checkout_root().join(&demo.project);
            assert!(project.is_file(), "{}", project.display());
            assert!(!demos[..index].iter().any(|other| other.name == demo.name));
        }
    }

    #[test]
    fn a_demo_counts_the_directories_its_project_takes_from() {
        let of = |project: &str| directories(&checkout_root(), Path::new(project)).unwrap();
        assert_eq!(
            of("fixtures/csharp-townsfolk/CsharpTownsfolk.csproj"),
            ["fixtures/csharp-townsfolk", "fixtures/csharp-city"]
        );
        assert_eq!(
            of("fixtures/csharp-ocean/CsharpOcean.csproj"),
            ["fixtures/csharp-ocean"]
        );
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
