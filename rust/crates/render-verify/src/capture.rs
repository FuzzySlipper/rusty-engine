//! Recapturing the lane's scenes from a pair (`rusty-gpu-lane capture`,
//! docs/verification.md#recapturing-scenes). `captures.json` beside
//! `scenes.json` gives each scene file a recipe: the product that shows it
//! and the live-debug steps that set up its view. A capture stages the
//! product on the pair's SDK, runs it headless on the pair's runtime, takes
//! the steps and writes `engine.renderer.snapshot` over the scene file,
//! keeping the one it replaces beside it as `<file>.previous`.
//!
//! A pair is a directory laid out as the `rusty` CLI installs one:
//! `runtime-pack/bin` (the host, `rusty-live-debug`, `rusty-scene-render`)
//! and `sdk-feed/Rusty.Engine.<version>.nupkg`. `scripts/gpu-lane-pair.sh`
//! builds one from an Engine checkout.

use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const CAPTURES_FILE: &str = "captures.json";
/// The product host's line naming where it serves.
const LISTENING: &str = "listening at ";
/// How long a product may take to stage and start before the capture fails.
const START_TIMEOUT: Duration = Duration::from_secs(180);
/// How long the host takes to finish once asked to stop.
pub(crate) const STOP_TIMEOUT: Duration = Duration::from_secs(20);
/// Seconds a product settles after it serves and before the first step,
/// unless its recipe says otherwise.
const DEFAULT_SETTLE_SECONDS: f64 = 3.0;
/// The longest advance the host takes at once.
pub(crate) const LONGEST_ADVANCE_MS: f64 = 2000.0;

/// An installed (or locally built) Engine SDK/runtime pair.
#[derive(Debug, Clone, PartialEq)]
pub struct Pair {
    pub root: PathBuf,
    pub version: String,
    pub runtime_bin: PathBuf,
    pub feed: PathBuf,
}

impl Pair {
    pub fn open(root: &Path) -> Result<Self, String> {
        let runtime_bin = root.join("runtime-pack").join("bin");
        let feed = root.join("sdk-feed");
        let entries =
            fs::read_dir(&feed).map_err(|error| format!("{}: {error}", feed.display()))?;
        let mut versions: Vec<String> = entries
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                name.strip_prefix("Rusty.Engine.")
                    .and_then(|rest| rest.strip_suffix(".nupkg"))
                    .map(str::to_owned)
            })
            .collect();
        versions.sort();
        let version = match versions.as_slice() {
            [version] => version.clone(),
            [] => {
                return Err(format!(
                    "{}: no Rusty.Engine.<version>.nupkg",
                    feed.display()
                ))
            }
            _ => return Err(format!("{}: more than one SDK package", feed.display())),
        };
        let host = runtime_bin.join(executable("rusty-product-host"));
        if !host.exists() {
            return Err(format!("{}: missing", host.display()));
        }
        Ok(Self {
            root: root.to_owned(),
            version,
            runtime_bin,
            feed,
        })
    }

    /// The pair at a directory, or the installed one of a version
    /// (`rusty demo <name> --pair <version>` installs one).
    pub fn named(name: &str) -> Result<Self, String> {
        if Path::new(name).is_dir() {
            return Self::open(Path::new(name));
        }
        let set = |key: &str| std::env::var_os(key).filter(|value| !value.is_empty());
        let cache = set("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                set("HOME")
                    .or_else(|| set("USERPROFILE"))
                    .map(|home| PathBuf::from(home).join(".cache"))
            })
            .ok_or("set HOME or XDG_CACHE_HOME")?;
        Self::open(&cache.join("rusty-engine").join("pairs").join(name)).map_err(|error| {
            format!("no pair {name}: {error}; `rusty demo voyage --pair {name}` installs a published one")
        })
    }

    pub fn tool(&self, name: &str) -> PathBuf {
        self.runtime_bin.join(executable(name))
    }
}

pub(crate) fn executable(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    }
}

/// One step of a recipe: a live-debug command line, a pause, the moment to
/// hold the world at, or a command polled until its answer contains one of
/// some texts (a world loading, a dungeon entered).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Step {
    Command(String),
    Wait {
        wait: f64,
    },
    /// Holds time with the world this many seconds after its start, so what
    /// follows the world's time (wind, clouds, a sea) is captured the same
    /// each time.
    HoldAt {
        #[serde(rename = "holdAt")]
        hold_at: f64,
    },
    WaitFor {
        #[serde(rename = "waitFor")]
        wait_for: WaitFor,
    },
    Capture {
        capture: CaptureValue,
    },
}

/// A value read from a command's answer for later steps: the text after
/// `after`, up to the next space. Later command lines name it `{name}`, and
/// its comma-separated parts `{name.0}`, `{name.1}` and so on (a place's
/// x,z).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CaptureValue {
    pub command: String,
    pub after: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WaitFor {
    pub command: String,
    /// The answer contains any of these.
    pub contains: Vec<String>,
    pub timeout_seconds: f64,
    #[serde(default = "default_poll_seconds")]
    pub poll_seconds: f64,
}

fn default_poll_seconds() -> f64 {
    1.0
}

/// A scene made from another one by a command (lights added to a captured
/// corridor): `{from}` and `{out}` in its arguments name the two files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Derive {
    /// The scene file it is made from, relative to the lane directory.
    pub from: String,
    pub command: Vec<String>,
}

/// How one scene file is captured.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Capture {
    /// The scene file, relative to the lane directory.
    pub file: String,
    /// The product's project file. `{engine}` stands for the Engine checkout
    /// (`--checkout`), for its fixtures. Empty for a derived scene.
    #[serde(default)]
    pub project: String,
    /// MSBuild properties the product stages with, beyond the pair's.
    #[serde(default)]
    pub properties: BTreeMap<String, String>,
    /// Seconds after the product serves before the first step.
    #[serde(default)]
    pub settle: Option<f64>,
    #[serde(default)]
    pub steps: Vec<Step>,
    /// Made from another scene instead of captured (it is captured first
    /// when both are selected, as recipes run in order).
    #[serde(default)]
    pub derive: Option<Derive>,
    /// Where the recipe came from and what it shows.
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CaptureManifest {
    pub captures: Vec<Capture>,
}

impl CaptureManifest {
    pub fn read(root: &Path) -> Result<Self, String> {
        let path = root.join(CAPTURES_FILE);
        let text =
            fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))
    }
}

/// What a capture run is asked to do.
pub struct CaptureRequest<'a> {
    pub root: &'a Path,
    pub pair: &'a Pair,
    /// The Engine checkout `{engine}` names.
    pub checkout: Option<&'a Path>,
    /// Only these scene files (by file name or path), when not empty.
    pub only: &'a [String],
    /// Scratch space: staged products, persistence roots, logs.
    pub work: &'a Path,
}

/// How one capture went.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureOutcome {
    pub file: String,
    pub captured: bool,
    pub detail: String,
}

/// Captures every selected recipe in turn; a failed one leaves its scene as
/// it was. A selection naming no recipe is an error, so nothing passes
/// unnoticed.
pub fn capture(request: &CaptureRequest<'_>) -> Result<Vec<CaptureOutcome>, String> {
    let manifest = CaptureManifest::read(request.root)?;
    let selected = |capture: &Capture| {
        request.only.is_empty()
            || request.only.iter().any(|name| {
                capture.file == *name
                    || Path::new(&capture.file)
                        .file_stem()
                        .is_some_and(|stem| stem.to_string_lossy() == *name)
            })
    };
    let unmatched: Vec<&String> = request
        .only
        .iter()
        .filter(|name| {
            !manifest.captures.iter().any(|capture| {
                capture.file == **name
                    || Path::new(&capture.file)
                        .file_stem()
                        .is_some_and(|stem| stem.to_string_lossy() == name.as_str())
            })
        })
        .collect();
    if !unmatched.is_empty() {
        return Err(format!(
            "no capture recipe for {}",
            unmatched
                .iter()
                .map(|name| name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    fs::create_dir_all(request.work)
        .map_err(|error| format!("{}: {error}", request.work.display()))?;
    let mut outcomes = Vec::new();
    for recipe in manifest.captures.iter().filter(|capture| selected(capture)) {
        eprintln!("rusty-gpu-lane: capturing {}", recipe.file);
        let outcome = match capture_one(request, recipe) {
            Ok(detail) => CaptureOutcome {
                file: recipe.file.clone(),
                captured: true,
                detail,
            },
            Err(error) => CaptureOutcome {
                file: recipe.file.clone(),
                captured: false,
                detail: error,
            },
        };
        eprintln!(
            "rusty-gpu-lane: {} {}: {}",
            outcome.file,
            if outcome.captured {
                "captured"
            } else {
                "FAILED"
            },
            outcome.detail
        );
        outcomes.push(outcome);
    }
    Ok(outcomes)
}

/// The project path with `{engine}` replaced.
pub fn project_path(recipe: &Capture, checkout: Option<&Path>) -> Result<PathBuf, String> {
    if recipe.project.contains("{engine}") {
        let checkout = checkout.ok_or_else(|| {
            format!(
                "{}: the recipe names {{engine}}: pass --checkout",
                recipe.file
            )
        })?;
        return Ok(PathBuf::from(
            recipe
                .project
                .replace("{engine}", &checkout.display().to_string()),
        ));
    }
    Ok(PathBuf::from(&recipe.project))
}

fn capture_one(request: &CaptureRequest<'_>, recipe: &Capture) -> Result<String, String> {
    if let Some(derive) = &recipe.derive {
        return derive_one(request, recipe, derive);
    }
    let pair = request.pair;
    let project = project_path(recipe, request.checkout)?;
    let name = Path::new(&recipe.file)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "scene".to_owned());
    let work = request.work.join(&name);
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).map_err(|error| format!("{}: {error}", work.display()))?;
    let staged = work.join("product");
    stage(pair, &project, &staged, &recipe.properties, request.work)?;

    let persistence = work.join("persist");
    fs::create_dir_all(&persistence)
        .map_err(|error| format!("{}: {error}", persistence.display()))?;
    let mut host = Command::new(pair.tool("rusty-product-host"));
    host.arg("--product")
        .arg(&staged)
        .args(["--loader", "coreclr", "--headless"])
        .arg("--persistence-root")
        .arg(&persistence)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(root) = dotnet_root() {
        host.env("DOTNET_ROOT", root);
    }
    let mut child = host
        .spawn()
        .map_err(|error| format!("{}: {error}", pair.tool("rusty-product-host").display()))?;
    let result = (|| {
        let origin = wait_for_origin(&mut child, &work.join("host.log"))?;
        pause(recipe.settle.unwrap_or(DEFAULT_SETTLE_SECONDS));
        let mut values: BTreeMap<String, String> = BTreeMap::new();
        for step in &recipe.steps {
            match step {
                Step::Wait { wait } => pause(*wait),
                Step::HoldAt { hold_at } => hold_time(
                    |line| live_debug(pair, &origin, line),
                    |step, hz| {
                        let to = (hold_at * hz).round() as u64;
                        if step > to {
                            return Err(format!(
                                "the world is {:.1} s old already, so it cannot be held at {hold_at} s",
                                step as f64 / hz
                            ));
                        }
                        Ok(to)
                    },
                )?,
                Step::Command(line) => {
                    live_debug(pair, &origin, &substitute(line, &values))?;
                }
                Step::Capture { capture } => {
                    let answer = live_debug(pair, &origin, &substitute(&capture.command, &values))?;
                    let value = answer
                        .split_once(capture.after.as_str())
                        .and_then(|(_, rest)| rest.split_whitespace().next())
                        .ok_or_else(|| {
                            format!(
                                "`{}` answered without `{}`: {}",
                                capture.command,
                                capture.after,
                                answer.trim().chars().take(200).collect::<String>()
                            )
                        })?
                        .to_owned();
                    for (index, part) in value.split(',').enumerate() {
                        values.insert(format!("{}.{index}", capture.name), part.to_owned());
                    }
                    values.insert(capture.name.clone(), value);
                }
                Step::WaitFor { wait_for } => wait_until(pair, &origin, wait_for)?,
            }
        }
        let snapshot = work.join("scene.rscene");
        live_debug(
            pair,
            &origin,
            &format!("engine.renderer.snapshot {}", snapshot.display()),
        )?;
        if !snapshot.exists() {
            return Err(format!(
                "{}: the snapshot was not written",
                snapshot.display()
            ));
        }
        Ok(snapshot)
    })();
    stop(&mut child);
    let snapshot = result?;
    replace_scene(request.root, &recipe.file, &snapshot)?;
    let bytes = fs::metadata(request.root.join(&recipe.file))
        .map(|meta| meta.len())
        .unwrap_or(0);
    Ok(format!("{bytes} bytes on pair {}", pair.version))
}

/// `line` with each `{name}` of a captured value replaced.
fn substitute(line: &str, values: &BTreeMap<String, String>) -> String {
    values.iter().fold(line.to_owned(), |line, (name, value)| {
        line.replace(&format!("{{{name}}}"), value)
    })
}

/// Writes `scene` over the lane's `file`, keeping the one it replaces as
/// `<file>.previous`.
fn replace_scene(root: &Path, file: &str, scene: &Path) -> Result<(), String> {
    let target = root.join(file);
    if target.exists() {
        let previous = root.join(format!("{file}.previous"));
        fs::rename(&target, &previous)
            .map_err(|error| format!("{}: {error}", previous.display()))?;
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    fs::copy(scene, &target).map_err(|error| format!("{}: {error}", target.display()))?;
    Ok(())
}

fn derive_one(
    request: &CaptureRequest<'_>,
    recipe: &Capture,
    derive: &Derive,
) -> Result<String, String> {
    let from = request.root.join(&derive.from);
    if !from.exists() {
        return Err(format!("{}: missing", from.display()));
    }
    let out = request.work.join(format!(
        "{}.derived.rscene",
        Path::new(&recipe.file)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default()
    ));
    let arguments: Vec<String> = derive
        .command
        .iter()
        .map(|argument| {
            argument
                .replace("{from}", &from.display().to_string())
                .replace("{out}", &out.display().to_string())
        })
        .collect();
    let (program, rest) = arguments
        .split_first()
        .ok_or_else(|| format!("{}: an empty derive command", recipe.file))?;
    let output = Command::new(program)
        .args(rest)
        .output()
        .map_err(|error| format!("{program}: {error}"))?;
    if !output.status.success() || !out.exists() {
        return Err(format!(
            "deriving from {} exited {}: {}",
            derive.from,
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    replace_scene(request.root, &recipe.file, &out)?;
    Ok(format!("derived from {}", derive.from))
}

/// Polls `wait.command` until its answer contains one of `wait.contains`.
fn wait_until(pair: &Pair, origin: &str, wait: &WaitFor) -> Result<(), String> {
    let started = Instant::now();
    let mut last = String::new();
    while started.elapsed().as_secs_f64() < wait.timeout_seconds {
        if let Ok(answer) = live_debug(pair, origin, &wait.command) {
            if wait
                .contains
                .iter()
                .any(|text| answer.contains(text.as_str()))
            {
                return Ok(());
            }
            last = answer;
        }
        pause(wait.poll_seconds);
    }
    Err(format!(
        "`{}` did not answer with any of {:?} within {} s (last: {})",
        wait.command,
        wait.contains,
        wait.timeout_seconds,
        last.trim().chars().take(200).collect::<String>()
    ))
}

/// Builds and stages `project` on the pair's SDK, live debug admitted, into
/// `staged`. Packages restore into the work directory, so the pair's SDK is
/// the one used.
pub(crate) fn stage(
    pair: &Pair,
    project: &Path,
    staged: &Path,
    properties: &BTreeMap<String, String>,
    work: &Path,
) -> Result<(), String> {
    let mut common = vec![
        format!("-p:RustyEnginePackageVersion={}", pair.version),
        format!("-p:RustyEngineFixtureSdkVersion={}", pair.version),
        format!("-p:RestoreAdditionalProjectSources={}", pair.feed.display()),
        "-p:RustyEngineProductLiveDebug=true".to_owned(),
        format!("-p:RustyEngineCache={}", work.join("cache").display()),
        format!("-p:RustyEngineStagedProductDirectory={}", staged.display()),
    ];
    common.extend(
        properties
            .iter()
            .map(|(key, value)| format!("-p:{key}={value}")),
    );
    // A product that takes its pair from the rusty cache finds this one in a
    // private cache (RUSTY_ENGINE_CACHE), never the shared one.
    let cache = work.join("cache");
    let feed = cache.join("pairs").join(&pair.version).join("sdk-feed");
    fs::create_dir_all(&feed).map_err(|error| format!("{}: {error}", feed.display()))?;
    for entry in fs::read_dir(&pair.feed)
        .map_err(|error| format!("{}: {error}", pair.feed.display()))?
        .flatten()
    {
        let copy = feed.join(entry.file_name());
        if !copy.exists() {
            fs::copy(entry.path(), &copy)
                .map_err(|error| format!("{}: {error}", copy.display()))?;
        }
    }
    for target in [None, Some("StageRustyEngineCoreClrProduct")] {
        let mut command = Command::new("dotnet");
        match target {
            None => command.arg("build"),
            Some(target) => command.arg("msbuild").arg(format!("-t:{target}")),
        };
        command
            .arg(project)
            .args(&common)
            .env("NUGET_PACKAGES", work.join("nuget"))
            .env("RUSTY_ENGINE_CACHE", &cache)
            .env("DOTNET_CLI_HOME", work.join("dotnet"));
        let output = command
            .output()
            .map_err(|error| format!("dotnet: {error}"))?;
        if !output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            // MSBuild ends each error with its project, and repeats them.
            let mut errors: Vec<&str> = text
                .lines()
                .filter(|line| line.contains("error"))
                .map(|line| line.split(" [").next().unwrap_or(line).trim())
                .collect();
            errors.sort_unstable();
            errors.dedup();
            errors.truncate(3);
            return Err(format!(
                "staging {} failed: {}",
                project.display(),
                errors.join(" | ")
            ));
        }
    }
    if !staged.join("product.json").exists() {
        return Err(format!("{}: nothing staged", staged.display()));
    }
    Ok(())
}

/// The directory of the `dotnet` on PATH, for the host's CoreCLR loader.
pub(crate) fn dotnet_root() -> Option<PathBuf> {
    if let Ok(root) = std::env::var("DOTNET_ROOT") {
        return Some(PathBuf::from(root));
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join(executable("dotnet")))
        .find(|candidate| candidate.exists())
        .and_then(|dotnet| fs::canonicalize(dotnet).ok())
        .and_then(|dotnet| dotnet.parent().map(Path::to_path_buf))
}

/// Reads the host's output into `log` until it says where it serves.
pub(crate) fn wait_for_origin(child: &mut Child, log: &Path) -> Result<String, String> {
    let (sender, receiver) = mpsc::channel::<String>();
    for stream in [
        child
            .stdout
            .take()
            .map(|out| Box::new(out) as Box<dyn std::io::Read + Send>),
        child
            .stderr
            .take()
            .map(|err| Box::new(err) as Box<dyn std::io::Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let sender = sender.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
    }
    drop(sender);
    let log_path = log.to_owned();
    let started = Instant::now();
    let mut lines = Vec::new();
    while started.elapsed() < START_TIMEOUT {
        match receiver.recv_timeout(Duration::from_millis(250)) {
            Ok(line) => {
                let origin = line
                    .find(LISTENING)
                    .map(|at| line[at + LISTENING.len()..].trim().to_owned());
                lines.push(line);
                if let Some(origin) = origin {
                    // Keep logging in the background for diagnosis.
                    std::thread::spawn(move || {
                        let mut all = lines;
                        while let Ok(line) = receiver.recv() {
                            all.push(line);
                            let _ = fs::write(&log_path, all.join("\n"));
                        }
                    });
                    return Ok(origin);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            // It closes its output as it exits, having said why.
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let status = child.wait().map_err(|error| error.to_string())?;
                let _ = fs::write(log, lines.join("\n"));
                let last: Vec<&str> = lines.iter().rev().take(4).map(String::as_str).collect();
                return Err(format!(
                    "the host exited {status} before serving: {}",
                    last.join(" | ")
                ));
            }
        }
    }
    let _ = fs::write(log, lines.join("\n"));
    Err(format!("the host did not serve within {START_TIMEOUT:?}"))
}

fn live_debug(pair: &Pair, origin: &str, line: &str) -> Result<String, String> {
    let output = Command::new(pair.tool("rusty-live-debug"))
        .args(["--origin", origin, "--command", line])
        .output()
        .map_err(|error| format!("rusty-live-debug: {error}"))?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    if !output.status.success() {
        return Err(format!(
            "`{line}` exited {}: {}{}",
            output.status,
            text.trim(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(text)
}

/// Holds time and brings the world to the step `stop_at` gives for the one it
/// stands at and the steps in a second.
pub(crate) fn hold_time(
    say: impl Fn(&str) -> Result<String, String>,
    stop_at: impl FnOnce(u64, f64) -> Result<u64, String>,
) -> Result<(), String> {
    say("engine.time.mode manual")?;
    let time: Value = serde_json::from_str(&say("engine.time")?)
        .map_err(|error| format!("`engine.time`: {error}"))?;
    let step: u64 = time["simulationStep"]
        .as_str()
        .and_then(|step| step.parse().ok())
        .ok_or("engine.time names no step")?;
    let hz = time["fixedStepHz"]
        .as_f64()
        .ok_or("engine.time names no rate")?;
    let mut left = stop_at(step, hz)? - step;
    let most = (LONGEST_ADVANCE_MS * hz / 1000.0) as u64;
    while left > 0 {
        let steps = left.min(most);
        // Half a step short, since the host rounds up to whole steps.
        let milliseconds = (steps as f64 - 0.5) * 1000.0 / hz;
        say(&format!("engine.time.advance {milliseconds}"))?;
        left -= steps;
    }
    Ok(())
}

fn pause(seconds: f64) {
    if seconds > 0.0 {
        std::thread::sleep(Duration::from_secs_f64(seconds));
    }
}

/// Asks the host to stop (SIGTERM on Unix, so it stops the runtime and the
/// headless browser it started), and kills it if it does not.
fn stop(child: &mut Child) {
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .status();
        let started = Instant::now();
        while started.elapsed() < STOP_TIMEOUT {
            if let Ok(Some(_)) = child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipes_read_commands_and_waits_and_refuse_unknown_fields() {
        let manifest: CaptureManifest = serde_json::from_str(
            r#"{"captures":[{"file":"scenes/a.rscene","project":"{engine}/fixtures/x/X.csproj","settle":2,"steps":["lighting.sky 0.3",{"wait":4.5},{"holdAt":20},"lighting.backdrop 1000"]}]}"#,
        )
        .unwrap();
        let recipe = &manifest.captures[0];
        assert_eq!(
            recipe.steps,
            [
                Step::Command("lighting.sky 0.3".to_owned()),
                Step::Wait { wait: 4.5 },
                Step::HoldAt { hold_at: 20.0 },
                Step::Command("lighting.backdrop 1000".to_owned()),
            ]
        );
        assert_eq!(
            project_path(recipe, Some(Path::new("/src/engine"))).unwrap(),
            PathBuf::from("/src/engine/fixtures/x/X.csproj")
        );
        assert!(
            project_path(recipe, None).is_err(),
            "{{engine}} needs a checkout"
        );
        assert!(serde_json::from_str::<CaptureManifest>(
            r#"{"captures":[{"file":"a","project":"b","steps":[],"camera":1}]}"#
        )
        .is_err());
        let polled: CaptureManifest = serde_json::from_str(
            r#"{"captures":[{"file":"a","project":"b","steps":[{"waitFor":{"command":"craft.player.readout","contains":["after="],"timeoutSeconds":240}}]},{"file":"c","derive":{"from":"a","command":["add-lights","{from}","{out}"]}}]}"#,
        )
        .unwrap();
        assert_eq!(
            polled.captures[0].steps[0],
            Step::WaitFor {
                wait_for: WaitFor {
                    command: "craft.player.readout".to_owned(),
                    contains: vec!["after=".to_owned()],
                    timeout_seconds: 240.0,
                    poll_seconds: 1.0,
                }
            }
        );
        assert_eq!(
            polled.captures[1]
                .derive
                .as_ref()
                .map(|derive| derive.from.as_str()),
            Some("a")
        );
        let captured: Step = serde_json::from_str(
            r#"{"capture":{"command":"craft.discovery.find DungeonEntrance 3000","after":"@","name":"entrance"}}"#,
        )
        .unwrap();
        assert!(matches!(captured, Step::Capture { .. }));
        let values = BTreeMap::from([
            ("entrance".to_owned(), "1004,605".to_owned()),
            ("entrance.0".to_owned(), "1004".to_owned()),
            ("entrance.1".to_owned(), "605".to_owned()),
        ]);
        assert_eq!(
            substitute(
                "craft.player.teleport {entrance.0} 130 {entrance.1}",
                &values
            ),
            "craft.player.teleport 1004 130 605"
        );
    }

    #[test]
    fn held_time_stops_on_the_step_asked_for() {
        let step = std::cell::Cell::new(431_u64);
        let say = |line: &str| {
            if let Some(milliseconds) = line.strip_prefix("engine.time.advance ") {
                let milliseconds: f64 = milliseconds.parse().unwrap();
                assert!(milliseconds <= LONGEST_ADVANCE_MS);
                // As the host does: up to whole steps.
                step.set(step.get() + (milliseconds * 60.0 / 1000.0).ceil() as u64);
            }
            Ok(format!(
                r#"{{"simulationStep":"{}","fixedStepHz":60}}"#,
                step.get()
            ))
        };
        hold_time(say, |_, hz| Ok((20.0 * hz) as u64)).unwrap();
        assert_eq!(step.get(), 1200);
        hold_time(say, |step, _| Ok(step)).unwrap();
        assert_eq!(step.get(), 1200, "already there");
        assert!(hold_time(say, |_, _| Err("too late".to_owned())).is_err());
    }

    #[test]
    fn a_pair_is_its_runtime_pack_and_one_sdk_package() {
        let root = std::env::temp_dir().join(format!("render-verify-pair-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("runtime-pack/bin")).unwrap();
        fs::create_dir_all(root.join("sdk-feed")).unwrap();
        assert!(Pair::open(&root).is_err(), "no package");
        fs::write(root.join("sdk-feed/Rusty.Engine.0.1.0-dev.abc.nupkg"), b"").unwrap();
        assert!(Pair::open(&root).is_err(), "no host");
        fs::write(
            root.join("runtime-pack/bin")
                .join(executable("rusty-product-host")),
            b"",
        )
        .unwrap();
        let pair = Pair::open(&root).unwrap();
        assert_eq!(pair.version, "0.1.0-dev.abc");
        assert_eq!(pair.feed, root.join("sdk-feed"));
        fs::write(root.join("sdk-feed/Rusty.Engine.0.1.0-dev.def.nupkg"), b"").unwrap();
        assert!(Pair::open(&root).is_err(), "two packages are ambiguous");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_selection_naming_no_recipe_is_refused() {
        let root =
            std::env::temp_dir().join(format!("render-verify-capture-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("pair/runtime-pack/bin")).unwrap();
        fs::create_dir_all(root.join("pair/sdk-feed")).unwrap();
        fs::write(root.join("pair/sdk-feed/Rusty.Engine.1.nupkg"), b"").unwrap();
        fs::write(
            root.join("pair/runtime-pack/bin")
                .join(executable("rusty-product-host")),
            b"",
        )
        .unwrap();
        fs::write(
            root.join(CAPTURES_FILE),
            r#"{"captures":[{"file":"scenes/a.rscene","project":"x","steps":[]}]}"#,
        )
        .unwrap();
        let pair = Pair::open(&root.join("pair")).unwrap();
        let error = capture(&CaptureRequest {
            root: &root,
            pair: &pair,
            checkout: None,
            only: &["b".to_owned()],
            work: &root.join("work"),
        })
        .unwrap_err();
        assert!(error.contains("no capture recipe for b"), "{error}");
        let _ = fs::remove_dir_all(&root);
    }
}
