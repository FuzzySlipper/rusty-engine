//! The `rusty` command: the downstream product workflow for Rusty Engine.
//!
//! It installs and updates the product's pinned SDK/runtime pair, reports what
//! is selected and missing, and builds and runs the product. It holds no
//! Product configuration: the SDK evaluates and stages that truth, and the
//! pinned runtime pack supplies the exact host that `rusty dev` starts.

mod arguments;
mod asset;
mod host;
mod pair;
mod release;
mod session;
mod watch;
mod web;

use std::{
    collections::BTreeSet,
    env, fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode, ExitStatus},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

use serde_json::Value;

use arguments::{
    Arguments, BuildOptions, CommandName, DevOptions, InstallOptions, PackContentOptions,
    StatusOptions, UpdateOptions,
};
use host::{
    product_stopped, CrashBudget, CrashBudgetDecision, SupervisedHost, HOST_BIND_FAILURE_EXIT_CODE,
    MAX_UNEXPECTED_EXITS_PER_ARTIFACT,
};
use pair::{InstalledPair, Pin};
use session::{Registration, Session};
use watch::{
    asset_roots, parse_watch_paths, record_observed_snapshot, route, ContentRoots, FileSnapshot,
    Routing, CONTENT_BUNDLE_ITEM, CONTENT_ROOT_PROPERTY, UI_ROOT_PROPERTY, UI_SOURCE_ROOT_PROPERTY,
    WATCH_PATHS_PROPERTY,
};

const STAGE_TARGET: &str = "StageRustyEngineCoreClrProduct";
const AOT_TARGET: &str = "VerifyRustyEngineAot";
const STAGE_ASSETS_TARGET: &str = "StageRustyEngineProductAssets";
const STAGED_PRODUCT_PROPERTY: &str = "RustyEngineStagedProductDirectory";
const RELEASE_TOOLS_TARGET: &str = "PublishRustyEngineProductTools";
const RELEASE_TOOLS_PROPERTY: &str = "RustyEngineReleaseToolsDirectory";
const LAUNCHER_NAME_PROPERTY: &str = "RustyEngineProductLauncherName";
const WEB_TARGET: &str = "PublishRustyEngineWebModule";
const WEB_PUBLISH_PROPERTY: &str = "RustyEngineWebPublishDirectory";
const REQUIRED_DOTNET_MAJOR: u32 = 10;

#[cfg(not(windows))]
const BOOTSTRAP: &str =
    "curl -fsSL https://raw.githubusercontent.com/FuzzySlipper/rusty-engine/main/scripts/install-rusty.sh | bash";

#[cfg(windows)]
const BOOTSTRAP: &str =
    "irm https://raw.githubusercontent.com/FuzzySlipper/rusty-engine/main/scripts/install-rusty.ps1 | iex";

const POLL_INTERVAL: Duration = Duration::from_millis(250);

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<ExitCode, String> {
    session::prune_quietly();
    match Arguments::parse(env::args().skip(1))?.command {
        CommandName::Help(text) => {
            println!("{text}");
            Ok(ExitCode::SUCCESS)
        }
        CommandName::DevHelp(project) => {
            if let Some(pair_cli) = pinned_pair_cli(project.as_deref()) {
                delegate_help_to_pair_cli(&pair_cli)?;
            }
            println!("{}", arguments::dev_usage());
            Ok(ExitCode::SUCCESS)
        }
        CommandName::Dev(options) => dev(options).map(|()| ExitCode::SUCCESS),
        CommandName::DevStart(options, arguments) => {
            check_port(&options)?;
            if let Ok(Some((_, pair))) = pinned_pair_if_installed(&options.project) {
                hint_newer_pair_cli(&pair);
            }
            session::start(&options.project, options.instance.as_deref(), &arguments)
        }
        CommandName::DevStop(project, instance) => session::stop(&project, instance.as_deref()),
        CommandName::DevStopTarget(target) => session::stop_target(&target),
        CommandName::DevList { json, all } => session::list(json, all),
        CommandName::DevKeep { target, keep } => session::keep(&target, keep),
        CommandName::DevPrune => session::prune(),
        CommandName::DevStatus(project, instance) => session::status(&project, instance.as_deref()),
        CommandName::Build(options) => build(&options),
        CommandName::Install(options) => install(&options),
        CommandName::Update(options) => update(&options),
        CommandName::Status(options) => status(&options),
        CommandName::PackContent(options) => pack_content(&options),
        CommandName::InspectContent(path) => inspect_content(&path),
        CommandName::UnpackContent { container, output } => unpack_content(&container, &output),
        CommandName::AssetCheck(path) => asset_check(&path),
    }
}

#[cfg(unix)]
fn install_termination_signal_hook() -> Result<Arc<AtomicBool>, String> {
    let requested = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        signal_hook::flag::register(signal, Arc::clone(&requested))
            .map_err(|error| format!("RUSTY_DEV_SIGNAL: {error}"))?;
    }
    Ok(requested)
}

#[cfg(not(unix))]
fn install_termination_signal_hook() -> Result<Arc<AtomicBool>, String> {
    Ok(Arc::new(AtomicBool::new(false)))
}

fn dev(mut options: DevOptions) -> Result<(), String> {
    use_dotnet_root_for_host();
    let pinned_selection = pinned_selection(&options);
    if options.engine_source.is_none() {
        let pinned = if options.runtime.is_none() {
            pinned_pair(&options.project)?
        } else {
            pinned_pair_if_installed(&options.project)?
        };
        if let Some((pin, pair)) = pinned {
            warn_shape(&pin, &absolute(&options.project)?);
            hint_newer_pair_cli(&pair);
            if options.runtime.is_none() {
                // Window output switches to the pair's desktop pack once the
                // staged manifest says so (see `window_runtime`).
                let runtime = pair.runtime_pack();
                diagnostic(
                    "pin-resolved",
                    serde_json::json!({
                        "pin": pin.version,
                        "pinFile": pin.file,
                        "runtimePack": runtime,
                    }),
                );
                delegate_to_pair_cli(&runtime, &options)?;
                options.runtime = Some(runtime);
            }
        }
    }
    check_port(&options)?;
    let roots = DevelopmentRoots::of(&options.project)?;
    let persistence_root = roots.persistence();
    let session = Session::claim(&Registration {
        project: &options.project,
        persistence_root: &persistence_root,
        instance: options.instance.as_deref(),
        checkout: &roots.checkout,
        background: options.session,
        label: options.label.as_deref(),
        keep: options.keep,
    })?;
    let session = Some(&session);
    let termination = install_termination_signal_hook()?;
    let runtime = RuntimePack::resolve(&options)?;
    runtime.verify()?;
    if let Some(session) = session {
        session.uses_runtime(&runtime.root);
    }

    let initial = stage_product(&options)?;
    let mut staged = initial.directory;
    verify_staged_product(&staged)?;
    let window = window_output(&staged)?;
    let runtime = window_runtime(
        runtime,
        &staged,
        pinned_selection,
        options.window_ui.as_deref(),
        &options.project,
    )?;
    let idle_limit = idle_limit(&options, window);
    if let Some(session) = session {
        session.idle_limit(&idle_limit);
    }
    let mut watches = initial.watches;
    let mut asset_roots = initial.asset_roots;
    let mut content = initial.content;
    // Files an asset stage copied while it ran, after their edits were routed:
    // the staged bytes already match, so only this set says they still need
    // their reload or replacement.
    let mut unrouted = BTreeSet::new();
    let mut snapshot = FileSnapshot::capture(&watches)?;
    let mut last_capture = Duration::ZERO;
    let mut child = Some(SupervisedHost::start(
        &runtime.host,
        &staged,
        &persistence_root,
        &options,
        session,
    )?);
    let mut crash_budget = CrashBudget::new(MAX_UNEXPECTED_EXITS_PER_ARTIFACT);

    diagnostic(
        "started",
        serde_json::json!({
            "project": options.project,
            "productDirectory": staged,
            "persistenceRoot": persistence_root,
            "runtimePack": runtime.root,
            "loader": "coreclr",
            "watchPaths": watches,
            "pid": child.as_ref().expect("initial child is present").child.id(),
            "runtimeInstanceId": child.as_ref().expect("initial child is present").runtime_instance_id,
        }),
    );

    loop {
        let stop_requested = session.is_some_and(|session| session.stop_requested());
        if termination.load(Ordering::Acquire) || stop_requested {
            if let Some(mut active_child) = child.take() {
                active_child.shutdown()?;
            }
            let reason = if stop_requested {
                "stop-requested"
            } else {
                "termination-signal"
            };
            diagnostic("stopped", serde_json::json!({ "reason": reason }));
            return Ok(());
        }
        if let (Ok(limit), Some(session)) = (&idle_limit, session) {
            if !session.kept() && session.idle() >= *limit {
                if let Some(mut active_child) = child.take() {
                    active_child.shutdown()?;
                }
                session.finish("idle-expired");
                diagnostic(
                    "stopped",
                    serde_json::json!({
                        "reason": "idle-expired",
                        "idleTimeoutMinutes": limit.as_secs() / 60,
                    }),
                );
                eprintln!(
                    "rusty: stopped `{}` after {} minutes unused; `--keep` or `rusty dev keep <id>` keeps a session",
                    options.project.display(),
                    limit.as_secs() / 60
                );
                return Ok(());
            }
        }
        if let Some(active_child) = child.as_mut() {
            if let Some(status) = active_child.try_wait()? {
                let exited_child = child.take().expect("observed child is present");
                if product_stopped(status) {
                    return Ok(());
                }
                if status.code() == Some(HOST_BIND_FAILURE_EXIT_CODE) {
                    // Restarting cannot free the port; the host printed why.
                    if let Some(session) = session {
                        session.finish("port-unavailable");
                    }
                    diagnostic(
                        "stopped",
                        serde_json::json!({ "reason": "port-unavailable" }),
                    );
                    return Err(
                        "RUSTY_DEV_PORT: the product host could not bind its port (PRODUCT_HOST_BIND above)"
                            .to_owned(),
                    );
                }
                diagnostic(
                    "child-exited-unexpectedly",
                    serde_json::json!({
                        "pid": exited_child.child.id(),
                        "status": status.code(),
                        "runtimeInstanceId": exited_child.runtime_instance_id,
                    }),
                );
                match crash_budget.record_unexpected_exit() {
                    CrashBudgetDecision::Restart { backoff } => {
                        diagnostic(
                            "restart-backoff",
                            serde_json::json!({
                                "backoffMs": backoff.as_millis(),
                                "unexpectedExitCount": crash_budget.unexpected_exit_count(),
                            }),
                        );
                        thread::sleep(backoff);
                        // A ContentSource edit writes a staged file without
                        // a restage, so the content index can still state the
                        // file's old digest: restage before the host reads
                        // it. A failed stage pauses like an exhausted budget;
                        // the next edit restages the whole product.
                        if let Err(error) = stage_assets(&options) {
                            if let Some(session) = session {
                                session.paused_fault();
                            }
                            diagnostic(
                                "restage-failed",
                                serde_json::json!({ "phase": "restart", "error": error }),
                            );
                            continue;
                        }
                        let restarted = SupervisedHost::start(
                            &runtime.host,
                            &staged,
                            &persistence_root,
                            &options,
                            session,
                        )?;
                        diagnostic(
                            "restarted-after-unexpected-exit",
                            serde_json::json!({
                                "pid": restarted.child.id(),
                                "runtimeInstanceId": restarted.runtime_instance_id,
                                "unexpectedExitCount": crash_budget.unexpected_exit_count(),
                            }),
                        );
                        child = Some(restarted);
                    }
                    CrashBudgetDecision::PausedFault => {
                        if let Some(session) = session {
                            session.paused_fault();
                        }
                        diagnostic(
                            "paused-fault",
                            serde_json::json!({
                                "reason": "unexpected-child-exit-budget-exhausted",
                                "unexpectedExitCount": crash_budget.unexpected_exit_count(),
                                "crashBudget": crash_budget.limit(),
                                "productDirectory": staged,
                            }),
                        );
                    }
                }
            }
        }
        // Rest three times as long as the last look took, so a watch over a
        // network share (a second or more per look) spends at most a quarter
        // of its time walking it; a local tree stays at the poll interval.
        thread::sleep(POLL_INTERVAL.max(last_capture * 3));
        let capture_started = std::time::Instant::now();
        let captured = FileSnapshot::capture(&watches);
        last_capture = capture_started.elapsed();
        let next = match captured {
            Ok(snapshot) => snapshot,
            Err(error) => {
                if !options.project.exists() {
                    // The checkout is gone: nothing can restage or stop this
                    // session through it, so it ends here.
                    if let Some(mut active_child) = child.take() {
                        active_child.shutdown()?;
                    }
                    if let Some(session) = session {
                        session.finish("project-removed");
                    }
                    diagnostic(
                        "stopped",
                        serde_json::json!({ "reason": "project-removed" }),
                    );
                    return Ok(());
                }
                diagnostic(
                    "watch-snapshot-failed",
                    serde_json::json!({
                        "watchPaths": watches,
                        "error": error,
                    }),
                );
                continue;
            }
        };
        let changed = snapshot.changed_paths(&next);
        if let (false, Some(session)) = (changed.is_empty(), session) {
            session.touch_activity();
        }
        if !record_observed_snapshot(&mut snapshot, next) {
            continue;
        }

        let Routing {
            quiet,
            changed,
            live,
            assets,
            assets_only,
        } = route(changed, &unrouted, &content, &staged, &asset_roots);
        for path in quiet.iter().chain(&changed) {
            unrouted.remove(path);
        }
        if changed.is_empty() && quiet.is_empty() {
            continue;
        }
        if changed.is_empty() {
            diagnostic(
                "change-already-staged",
                serde_json::json!({ "changed": quiet }),
            );
            continue;
        }
        diagnostic(
            "change-detected",
            serde_json::json!({
                "watchPaths": watches,
                "changed": changed,
                "assetsOnly": assets_only,
                "liveContent": live,
            }),
        );
        // UI, bundle and live content edits restage only those files and
        // reload them into the running product: no C# build, no replacement.
        if assets_only {
            if let Some(active_child) = child.as_mut() {
                let reloaded = stage_assets(&options)
                    .and_then(|()| content.reread_exclusions())
                    .and_then(|()| {
                        // The stage copies every changed UI and content file,
                        // so one edited while it ran is staged but not yet
                        // routed: the next poll routes it.
                        let after = FileSnapshot::capture(&watches)?;
                        unrouted.extend(snapshot.changed_paths(&after));
                        Ok(())
                    })
                    .and_then(|()| match assets {
                        true => active_child.reload_assets(),
                        false => Ok(()),
                    })
                    .and_then(|()| match live.is_empty() {
                        true => Ok(()),
                        false => active_child.reload_content(live.clone()),
                    });
                match reloaded {
                    // The runtime reports its own reload result.
                    Ok(()) => diagnostic(
                        "assets-restaged",
                        serde_json::json!({
                            "productDirectory": staged,
                            "changed": changed,
                            "liveContent": live,
                        }),
                    ),
                    Err(error) => diagnostic(
                        "restage-failed",
                        serde_json::json!({ "phase": "stage-assets", "error": error }),
                    ),
                }
                continue;
            }
        }
        let StagedProduct {
            directory: next_staged,
            watches: refreshed_watches,
            asset_roots: refreshed_asset_roots,
            content: refreshed_content,
        } = match stage_product(&options) {
            Ok(staged) => staged,
            Err(error) => {
                diagnostic(
                    "restage-failed",
                    serde_json::json!({
                        "phase": "stage-product",
                        "error": error,
                    }),
                );
                continue;
            }
        };
        if let Err(error) = verify_staged_product(&next_staged) {
            diagnostic(
                "restage-failed",
                serde_json::json!({
                    "phase": "verify-staged-product",
                    "productDirectory": next_staged,
                    "error": error,
                }),
            );
            continue;
        }
        // An edit can choose Chromium; a host started later needs it there.
        if window {
            if let Err(error) = chromium_for_window(
                &runtime.root,
                &next_staged,
                options.window_ui.as_deref(),
                &options.project,
            ) {
                diagnostic(
                    "restage-failed",
                    serde_json::json!({ "phase": "chromium", "error": error }),
                );
                continue;
            }
        }
        let refreshed_snapshot = match FileSnapshot::capture(&refreshed_watches) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                diagnostic(
                    "restage-failed",
                    serde_json::json!({
                        "phase": "capture-refreshed-watch-snapshot",
                        "watchPaths": refreshed_watches,
                        "error": error,
                    }),
                );
                continue;
            }
        };
        snapshot = refreshed_snapshot;
        watches = refreshed_watches;
        asset_roots = refreshed_asset_roots;
        content = refreshed_content;
        let mut replacement_failed = false;
        // A host that has exited fails the write (its pipe has no reader),
        // so this one check sees an exit from before or during staging.
        let started_after_restage = if let Some(active_child) = child.as_mut() {
            match active_child.replace_runtime(&next_staged) {
                Ok(()) => false,
                Err(error) => match active_child.try_wait()? {
                    Some(status) => {
                        if product_stopped(status) {
                            return Ok(());
                        }
                        diagnostic(
                            "child-exited-during-restage",
                            serde_json::json!({
                                "pid": active_child.child.id(),
                                "status": status.code(),
                                "runtimeInstanceId": active_child.runtime_instance_id,
                            }),
                        );
                        child.take();
                        true
                    }
                    None => {
                        diagnostic(
                            "restage-failed",
                            serde_json::json!({
                                "phase": "replace-runtime",
                                "productDirectory": next_staged,
                                "error": error,
                            }),
                        );
                        replacement_failed = true;
                        false
                    }
                },
            }
        } else {
            child = Some(SupervisedHost::start(
                &runtime.host,
                &next_staged,
                &persistence_root,
                &options,
                session,
            )?);
            true
        };
        if started_after_restage && child.is_none() {
            child = Some(SupervisedHost::start(
                &runtime.host,
                &next_staged,
                &persistence_root,
                &options,
                session,
            )?);
        }
        if replacement_failed {
            continue;
        }
        crash_budget.reset_after_successful_restage();
        if started_after_restage {
            diagnostic(
                "started-after-restage",
                serde_json::json!({
                    "productDirectory": next_staged,
                    "persistenceRoot": persistence_root,
                    "loader": "coreclr",
                    "watchPaths": watches,
                    "pid": child.as_ref().expect("restaged child is present").child.id(),
                    "shellRuntimeSeedInstanceId": child.as_ref().expect("restaged child is present").runtime_instance_id,
                    "crashBudgetReset": true,
                }),
            );
        } else {
            diagnostic(
                "runtime-replaced",
                serde_json::json!({
                    "productDirectory": next_staged,
                    "persistenceRoot": persistence_root,
                    "loader": "coreclr",
                    "watchPaths": watches,
                    "pid": child.as_ref().expect("restaged child is present").child.id(),
                    "crashBudgetReset": true,
                }),
            );
        }
        staged = next_staged;
    }
}

fn asset_check(path: &Path) -> Result<ExitCode, String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("RUSTY_ASSET_READ: `{}`: {error}", path.display());
            return Ok(ExitCode::from(2));
        }
    };
    let (admitted, diagnostics) = asset::check_glb(&bytes);
    println!("{}", asset::report(path, admitted, &diagnostics));
    Ok(if admitted {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

fn pack_content(options: &PackContentOptions) -> Result<ExitCode, String> {
    let report =
        product_container::pack_content(&options.directory, &options.output, options.compress)
            .map_err(|error| format!("RUSTY_PACK_CONTENT: {error}"))?;
    println!(
        "Packed {} files ({} bytes) into {}",
        report.entries,
        report.bytes,
        options.output.display()
    );
    Ok(ExitCode::SUCCESS)
}

fn inspect_content(path: &Path) -> Result<ExitCode, String> {
    let report = product_container::Container::open(path)
        .and_then(|container| content_inventory(&container))
        .map_err(|error| format!("RUSTY_INSPECT_CONTENT: {error}"))?;
    println!("{report}");
    Ok(ExitCode::SUCCESS)
}

fn content_inventory(
    container: &product_container::Container,
) -> Result<Value, product_container::Error> {
    let identity: String = container
        .identity()?
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let entries: Vec<Value> = container
        .entries()
        .iter()
        .map(|entry| {
            serde_json::json!({
                "path": entry.path,
                "byteLength": entry.byte_length,
                "sha256": entry.sha256,
            })
        })
        .collect();
    Ok(serde_json::json!({
        "path": container.path().display().to_string(),
        "identity": identity,
        "entries": entries,
    }))
}

fn unpack_content(container: &Path, output: &Path) -> Result<ExitCode, String> {
    let report = product_container::unpack_content(container, output)
        .map_err(|error| format!("RUSTY_UNPACK_CONTENT: {error}"))?;
    println!(
        "Unpacked {} files ({} bytes) into {}",
        report.entries,
        report.bytes,
        output.display()
    );
    Ok(ExitCode::SUCCESS)
}

#[derive(Debug)]
struct RuntimePack {
    root: PathBuf,
    host: PathBuf,
}

impl RuntimePack {
    fn resolve(options: &DevOptions) -> Result<Self, String> {
        let root = if let Some(path) = &options.runtime {
            absolute(path)?
        } else if let Some(source) = &options.engine_source {
            absolute(source)?
                .join("target/runtime-pack")
                .join(pair::TARGET)
        } else {
            runtime_beside_current_executable(&options.project)?
        };
        Ok(Self::at(root))
    }

    fn at(root: PathBuf) -> Self {
        let host = root.join(format!("bin/rusty-product-host{}", env::consts::EXE_SUFFIX));
        Self { root, host }
    }

    /// A pack's host and manifest come from one archive or one pack build,
    /// and the product's ABI is compared with the host's at bind; only a
    /// missing host is reported here.
    fn verify(&self) -> Result<(), String> {
        if !self.host.is_file() {
            return Err(format!("RUSTY_DEV_RUNTIME_HOST: matched host `{}` is missing; rebuild or select the exact runtime pack", self.host.display()));
        }
        Ok(())
    }
}

/// An unpinned product run by a runtime pack's own `rusty` uses that pack.
fn runtime_beside_current_executable(project: &Path) -> Result<PathBuf, String> {
    let root = env::current_exe()
        .ok()
        .and_then(|executable| Some(executable.parent()?.parent()?.to_owned()))
        .filter(|root| root.join("runtime-manifest.json").is_file());
    root.ok_or_else(|| {
        format!(
            "{}\nFor Engine contributor work pass --runtime <runtime-pack> or --engine-source <rusty-engine-source>; rusty never searches for an adjacent checkout.",
            require_pin(&product_start(Some(project)).unwrap_or_default())
                .err()
                .unwrap_or_default()
        )
    })
}

/// The directory whose ancestors hold a product's pin: the project's own
/// directory, or the given directory, or the current directory.
fn product_start(project: Option<&Path>) -> Result<PathBuf, String> {
    let path = match project {
        Some(path) => absolute(path)?,
        None => env::current_dir()
            .map_err(|error| format!("RUSTY_PATH: no current directory: {error}"))?,
    };
    if path.is_dir() {
        return Ok(path);
    }
    if path.is_file() {
        return Ok(path.parent().map_or_else(|| path.clone(), Path::to_owned));
    }
    Err(format!("RUSTY_PATH: `{}` does not exist", path.display()))
}

fn require_pin(start: &Path) -> Result<Pin, String> {
    Pin::find(start)?.ok_or_else(|| {
        format!(
            "RUSTY_PIN_MISSING: no <{}> in a {} at or above `{}`. Run from the product repository or pass --project; a product pins its Engine pair with that one element, for example <{}>0.1.0-dev.abc123def456</{}>.",
            pair::PIN_ELEMENT,
            pair::PIN_FILE,
            start.display(),
            pair::PIN_ELEMENT,
            pair::PIN_ELEMENT,
        )
    })
}

/// Tells `build` and `dev` users about project files that let plain dotnet
/// restore a different SDK; the rusty command itself still proceeds.
fn warn_shape(pin: &Pin, project: &Path) {
    match pair::shape_problems(pin, Some(project)) {
        Ok(shape) => shape
            .problems
            .iter()
            .for_each(|problem| eprintln!("RUSTY_PROJECT_SHAPE: {problem}")),
        Err(error) => eprintln!("{error}"),
    }
}

/// An older `rusty` still runs a newer pair (`rusty dev` hands over to the
/// pair's own copy), but it refuses options the pair documents, so say how to
/// refresh it.
fn hint_newer_pair_cli(pair: &InstalledPair) {
    if pair.is_newer_than_this_cli() {
        let this =
            env::current_exe().map_or_else(|_| "rusty".to_owned(), |exe| exe.display().to_string());
        eprintln!(
            "rusty: {this} is older than Engine pair {}, so options that pair documents may be missing. Refresh it with:\n  {BOOTSTRAP}",
            pair.version
        );
    }
}

/// [`hint_newer_pair_cli`] for the pinned pair, when it is installed.
fn hint_newer_pinned_cli(pin: &Pin) {
    if let Ok(Some(pair)) = pair::installed(&pin.version) {
        hint_newer_pair_cli(&pair);
    }
}

fn not_installed(pin: &Pin) -> String {
    format!(
        "RUSTY_PAIR_NOT_INSTALLED: Engine pair {} (pinned in `{}`) is not installed; run `rusty install` in the product repository.",
        pin.version,
        pin.file.display()
    )
}

/// The product's pinned pair, which must be installed when a pin exists.
fn pinned_pair(project: &Path) -> Result<Option<(Pin, InstalledPair)>, String> {
    let Some(pin) = Pin::find(&product_start(Some(project))?)? else {
        return Ok(None);
    };
    let pair = pair::installed(&pin.version)?.ok_or_else(|| not_installed(&pin))?;
    Ok(Some((pin, pair)))
}

/// The pinned pair when the product has a pin and it is installed; products
/// that bring their own runtime or package source have neither.
fn pinned_pair_if_installed(project: &Path) -> Result<Option<(Pin, InstalledPair)>, String> {
    let Some(pin) = Pin::find(&product_start(Some(project))?)? else {
        return Ok(None);
    };
    Ok(pair::installed(&pin.version)?.map(|pair| (pin, pair)))
}

/// The CoreCLR host locates the runtime through DOTNET_ROOT. A per-user SDK
/// install (for example `~/.dotnet`) is not found without it, so derive it
/// from the `dotnet` the build already uses.
fn use_dotnet_root_for_host() {
    if env::var_os("DOTNET_ROOT").is_some() {
        return;
    }
    if let Some(root) = dotnet_root_from_path() {
        env::set_var("DOTNET_ROOT", root);
    }
}

fn dotnet_root_from_path() -> Option<PathBuf> {
    let dotnet = find_on_path("dotnet")?;
    // Resolves a symlinked dotnet; Windows' verbatim `\\?\` prefix is not a
    // DOTNET_ROOT .NET accepts.
    let resolved = fs::canonicalize(dotnet).ok()?;
    let resolved = match resolved
        .to_str()
        .and_then(|path| path.strip_prefix(r"\\?\"))
    {
        Some(plain) => PathBuf::from(plain),
        None => resolved,
    };
    resolved.parent().map(Path::to_owned)
}

/// The executable `name` (`name.exe` on Windows) in a `PATH` directory.
fn find_on_path(name: &str) -> Option<PathBuf> {
    find_in(&env::var_os("PATH")?, name)
}

fn find_in(path: &std::ffi::OsStr, name: &str) -> Option<PathBuf> {
    let file = format!("{name}{}", env::consts::EXE_SUFFIX);
    env::split_paths(path)
        .map(|directory| directory.join(&file))
        .find(|candidate| candidate.is_file())
}

/// `renderer.windowUi`'s name for Chromium; Servo, the default, is in every
/// desktop pack.
const CHROMIUM_UI: &str = "chromium";

fn staged_manifest(staged: &Path) -> Result<Value, String> {
    let manifest = staged.join("product.json");
    let bytes = fs::read(&manifest).map_err(|error| {
        format!(
            "RUSTY_DEV_STAGE: could not read `{}`: {error}",
            manifest.display()
        )
    })?;
    serde_json::from_slice(&bytes).map_err(|error| {
        format!(
            "RUSTY_DEV_STAGE: `{}` is invalid JSON: {error}",
            manifest.display()
        )
    })
}

/// The staged manifest's `renderer.output` is `window`: the runtime presents
/// to a native window.
fn window_output(staged: &Path) -> Result<bool, String> {
    Ok(staged_manifest(staged)?["renderer"]["output"] == "window")
}

/// Whether `rusty dev` selects the pinned pair's pack itself: neither
/// --runtime nor --engine-source was given. Delegation to the pair's own
/// `rusty` passes no --runtime either, so every --runtime is the caller's
/// explicit choice.
fn pinned_selection(options: &DevOptions) -> bool {
    options.runtime.is_none() && options.engine_source.is_none()
}

/// Window output runs a desktop pack: the same host with the desktop shell,
/// and Chromium's runtime when it draws the UI. The pinned pair's pack is
/// swapped for the pair's desktop pack, installed on first use; an explicit
/// runtime pack must already be one.
fn window_runtime(
    runtime: RuntimePack,
    staged: &Path,
    pinned_selection: bool,
    window_ui: Option<&str>,
    project: &Path,
) -> Result<RuntimePack, String> {
    if !window_output(staged)? {
        return Ok(runtime);
    }
    let desktop = match desktop_pair_for(&runtime.root, pinned_selection)? {
        None => runtime,
        Some(pair) => {
            let (root, downloaded) = pair::install_desktop_pack(&pair)?;
            diagnostic(
                "desktop-pack",
                serde_json::json!({ "runtimePack": root, "downloaded": downloaded }),
            );
            let desktop = RuntimePack::at(root);
            desktop.verify()?;
            desktop
        }
    };
    chromium_for_window(&desktop.root, staged, window_ui, project)?;
    Ok(desktop)
}

/// Whether Chromium draws a window for the staged product. `window_ui` is
/// --window-ui, which overrides the manifest.
fn chromium_window(manifest: &Value, window_ui: Option<&str>) -> bool {
    let renderer = &manifest["renderer"];
    renderer["output"] == "window"
        && window_ui.or(renderer["windowUi"].as_str()) == Some(CHROMIUM_UI)
}

/// Puts Chromium's runtime into the desktop pack at `root` when it draws the
/// staged product's window and is not there yet.
fn chromium_for_window(
    root: &Path,
    staged: &Path,
    window_ui: Option<&str>,
    project: &Path,
) -> Result<(), String> {
    if !chromium_window(&staged_manifest(staged)?, window_ui)
        || root.join(pair::CHROMIUM_DIRECTORY).is_dir()
    {
        return Ok(());
    }
    let pair = installed_pair_of(root, "desktop-pack").ok_or_else(|| {
        format!(
            "RUSTY_CHROMIUM_MISSING: the product's window UI is chromium, and the desktop pack `{}` has no {}. Build the pack with scripts/build-runtime-pack.sh --desktop, or omit --runtime to use the pinned pair's",
            root.display(),
            pair::CHROMIUM_DIRECTORY
        )
    })?;
    // Chromium may be this launch's --window-ui rather than the project's.
    let downloaded = pair::install_chromium(&pair).map_err(|error| {
        format!(
            "{}. To fetch it, run the same command again, or `rusty dev --project \"{}\" --output window --window-ui chromium`",
            error.trim_end_matches('.'),
            project.display()
        )
    })?;
    diagnostic(
        "chromium",
        serde_json::json!({ "runtimePack": root, "downloaded": downloaded }),
    );
    Ok(())
}

/// The installed pair whose `name` directory (`runtime-pack`, `desktop-pack`)
/// is `root`.
fn installed_pair_of(root: &Path, name: &str) -> Option<pair::InstalledPair> {
    let pair = root.parent()?;
    (root.file_name() == Some(name.as_ref()) && pair.join("pair-manifest.json").is_file())
        .then_some(pair::InstalledPair {
            version: pair.file_name()?.to_str()?.to_owned(),
            root: pair.to_owned(),
        })
}

/// The pair whose desktop pack replaces `root` in window output, or `None`
/// when `root` already is a desktop pack, as its manifest says. Only the
/// pinned pair's selection is swapped.
fn desktop_pair_for(
    root: &Path,
    pinned_selection: bool,
) -> Result<Option<pair::InstalledPair>, String> {
    let desktop = fs::read(root.join("runtime-manifest.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|manifest| manifest["desktop"] == true);
    if desktop {
        return Ok(None);
    }
    pinned_selection
        .then_some(root)
        .and_then(|root| installed_pair_of(root, "runtime-pack"))
        .map(Some)
        .ok_or_else(|| {
            format!(
                "RUSTY_DEV_WINDOW: window output needs a desktop runtime pack; the manifest of `{}` does not say it is one. Packs older than this `rusty` do not: run that pack's own bin/rusty, or pass a newer desktop pack. Omit --runtime to use the pinned pair's",
                root.display()
            )
        })
}

/// Runs the pinned pair's own `rusty dev`, whose supervisor protocol and
/// staging expectations match that pair's host. Returns when this process is
/// already that command.
#[cfg(unix)]
fn delegate_to_pair_cli(runtime: &Path, options: &DevOptions) -> Result<(), String> {
    use std::os::unix::process::CommandExt;

    let pair_cli = runtime.join(format!("bin/rusty{}", env::consts::EXE_SUFFIX));
    if is_current_exe(&pair_cli) {
        return Ok(());
    }
    let error = Command::new(&pair_cli)
        .args(delegated_arguments(options))
        .exec();
    Err(format!(
        "RUSTY_DEV_RUNTIME: could not run the pinned pair's `{}`: {error}; run `rusty install` again if the cache was edited",
        pair_cli.display()
    ))
}

/// The pinned pair's own `rusty`, when the product at `project` (or the
/// current directory) pins an installed pair. Help that cannot find one is
/// this command's own.
fn pinned_pair_cli(project: Option<&Path>) -> Option<PathBuf> {
    let pin = Pin::find(&product_start(project).ok()?).ok()??;
    let pair = pair::installed(&pin.version).ok()??;
    Some(
        pair.runtime_pack()
            .join(format!("bin/rusty{}", env::consts::EXE_SUFFIX)),
    )
}

/// Shows the pinned pair's `rusty dev --help`: that copy runs `rusty dev`, so
/// an older pair's options, not this command's, are the ones that apply.
/// Returns when this process is already that command.
#[cfg(unix)]
fn delegate_help_to_pair_cli(pair_cli: &Path) -> Result<(), String> {
    use std::os::unix::process::CommandExt;

    if is_current_exe(pair_cli) {
        return Ok(());
    }
    let error = Command::new(pair_cli).args(["dev", "--help"]).exec();
    Err(format!(
        "RUSTY_DEV_RUNTIME: could not run the pinned pair's `{}`: {error}; run `rusty install` again if the cache was edited",
        pair_cli.display()
    ))
}

#[cfg(not(unix))]
fn delegate_help_to_pair_cli(pair_cli: &Path) -> Result<(), String> {
    if is_current_exe(pair_cli) {
        return Ok(());
    }
    let status = Command::new(pair_cli)
        .args(["dev", "--help"])
        .status()
        .map_err(|error| {
            format!(
                "RUSTY_DEV_RUNTIME: could not run the pinned pair's `{}`: {error}; run `rusty install` again if the cache was edited",
                pair_cli.display()
            )
        })?;
    std::process::exit(status.code().unwrap_or(1));
}

fn is_current_exe(path: &Path) -> bool {
    let current = env::current_exe().and_then(fs::canonicalize).ok();
    current.is_some() && current == fs::canonicalize(path).ok()
}

/// The pinned pair's own `rusty dev` arguments: the caller's options without
/// --runtime, so that run resolves the pin itself (a pack's own `rusty` uses
/// its pack) and still counts as the pinned selection.
fn delegated_arguments(options: &DevOptions) -> Vec<std::ffi::OsString> {
    let mut arguments: Vec<std::ffi::OsString> = vec![
        "dev".into(),
        "--project".into(),
        options.project.clone().into(),
    ];
    let mut push = |flag: &str, value: std::ffi::OsString| {
        arguments.push(flag.into());
        arguments.push(value);
    };
    if let Some(bind_host) = &options.bind_host {
        push("--bind-host", bind_host.into());
    }
    if let Some(port) = options.port {
        push("--port", port.to_string().into());
    }
    if let Some(output) = &options.output {
        push("--output", output.into());
    }
    if let Some(audio_output) = &options.audio_output {
        push("--audio-output", audio_output.into());
    }
    if let Some(window_ui) = &options.window_ui {
        push("--window-ui", window_ui.into());
    }
    for switch in &options.cef_switches {
        push("--cef-switch", switch.into());
    }
    for preference in &options.servo_preferences {
        push("--servo-pref", preference.into());
    }
    if let Some(chromium) = &options.chromium {
        push("--chromium", chromium.clone().into());
    }
    if let Some(log) = &options.diagnostics_log {
        push("--diagnostics-log", log.clone().into());
    }
    // The session's identity and lifetime belong to the pair's own session.
    if let Some(instance) = &options.instance {
        push("--instance", instance.into());
    }
    if let Some(label) = &options.label {
        push("--label", label.into());
    }
    if let Some(minutes) = options.idle_timeout {
        push("--idle-timeout", minutes.to_string().into());
    }
    for (enabled, flag) in [
        (options.live_debug, "--live-debug"),
        (options.headless, "--headless"),
        (options.session, "--session"),
        (options.keep, "--keep"),
        (options.allow_ephemeral_port, "--allow-ephemeral-port"),
    ] {
        if enabled {
            arguments.push(flag.into());
        }
    }
    arguments
}

/// Windows has no exec: run the pinned pair's `rusty dev` in this console,
/// which delivers Ctrl+C to both, and exit with its code.
#[cfg(not(unix))]
fn delegate_to_pair_cli(runtime: &Path, options: &DevOptions) -> Result<(), String> {
    let pair_cli = runtime.join(format!("bin/rusty{}", env::consts::EXE_SUFFIX));
    if is_current_exe(&pair_cli) {
        return Ok(());
    }
    let status = Command::new(&pair_cli)
        .args(delegated_arguments(options))
        .status()
        .map_err(|error| {
            format!(
                "RUSTY_DEV_RUNTIME: could not run the pinned pair's `{}`: {error}; run `rusty install` again if the cache was edited",
                pair_cli.display()
            )
        })?;
    std::process::exit(status.code().unwrap_or(1));
}

fn build(options: &BuildOptions) -> Result<ExitCode, String> {
    let project = absolute(&options.project)?;
    if !project.is_file() {
        return Err(format!(
            "RUSTY_BUILD_PROJECT: product project `{}` does not exist",
            project.display()
        ));
    }
    if options.engine_source.is_none() {
        if let Some(pin) = Pin::find(&product_start(Some(&project))?)? {
            pair::installed(&pin.version)?.ok_or_else(|| not_installed(&pin))?;
            warn_shape(&pin, &project);
        }
    }
    // A browser page is built with the pinned pair's web pack.
    let web_pair = match options.web {
        Some(_) => {
            let pin = require_pin(&product_start(Some(&project))?)?;
            let pair = pair::installed(&pin.version)?.ok_or_else(|| not_installed(&pin))?;
            let (pack, _) = pair::install_web_pack(&pair)?;
            Some((pair, pack))
        }
        None => None,
    };
    let stage = if web_pair.is_some() {
        WEB_TARGET
    } else if options.aot {
        AOT_TARGET
    } else {
        STAGE_TARGET
    };
    let mut arguments = vec![
        "msbuild".to_owned(),
        project
            .to_str()
            .ok_or("RUSTY_BUILD_PROJECT: project path must be UTF-8")?
            .to_owned(),
        "-restore".to_owned(),
        "-nologo".to_owned(),
        "-verbosity:minimal".to_owned(),
        if options.release.is_some() {
            format!("-t:{stage};{RELEASE_TOOLS_TARGET}")
        } else {
            format!("-t:{stage}")
        },
    ];
    arguments.extend(source_properties(options.engine_source.as_deref())?);
    arguments.extend(DevelopmentRoots::of(&project)?.msbuild_properties()?);
    if let Some((_, pack)) = &web_pair {
        arguments.push(format!(
            "-p:RustyEngineWebPack={}",
            pack.to_str()
                .ok_or("RUSTY_CACHE: the web pack's path must be UTF-8")?
        ));
    }
    let result_file =
        env::temp_dir().join(format!("rusty-build-stage-{}.json", std::process::id()));
    let properties: &[&str] = if options.release.is_some() {
        &[
            STAGED_PRODUCT_PROPERTY,
            LAUNCHER_NAME_PROPERTY,
            RELEASE_TOOLS_PROPERTY,
            "NetCoreRoot",
            "BundledNETCoreAppPackageVersion",
        ]
    } else if web_pair.is_some() {
        &[STAGED_PRODUCT_PROPERTY, WEB_PUBLISH_PROPERTY]
    } else if options.pack.is_some() {
        &[STAGED_PRODUCT_PROPERTY]
    } else {
        &[]
    };
    if !properties.is_empty() {
        for property in properties {
            arguments.push(format!("-getProperty:{property}"));
        }
        arguments.push(format!(
            "-getResultOutputFile:{}",
            result_file
                .to_str()
                .ok_or("RUSTY_BUILD: temporary result path must be UTF-8")?
        ));
    }
    let status = Command::new("dotnet")
        .args(&arguments)
        .status()
        .map_err(|error| format!("RUSTY_PREREQUISITE: could not start dotnet: {error}; install the .NET {REQUIRED_DOTNET_MAJOR} SDK"))?;
    if status.success() {
        let result = (!properties.is_empty()).then(|| {
            let result = fs::read_to_string(&result_file);
            let _ = fs::remove_file(&result_file);
            result.map_err(|error| {
                format!("RUSTY_BUILD_PACK: staging produced no property result: {error}")
            })
        });
        if let Some(release) = &options.pack {
            // With one -getProperty, MSBuild writes the bare value.
            let result = result.clone().expect("--pack reads a property")?;
            let staged = Some(result.trim())
                .filter(|value| !value.is_empty())
                .ok_or("RUSTY_BUILD_PACK: staging reported no product directory")?;
            let release = absolute(release)?;
            let report =
                product_container::pack_product(Path::new(staged), &release, options.compress)
                    .map_err(|error| format!("RUSTY_BUILD_PACK: {error}"))?;
            println!(
                "Packed {} files ({} bytes) into {}; {} native files beside it",
                report.packed_files,
                report.container_bytes,
                report.container.display(),
                report.loose_files.len()
            );
        }
        if let (Some(page), Some((pair, pack))) = (&options.web, &web_pair) {
            let result: Value =
                serde_json::from_str(&result.clone().expect("--web reads properties")?).map_err(
                    |error| format!("RUSTY_BUILD_WEB: the property result is not JSON: {error}"),
                )?;
            let property = |name: &str| -> Result<PathBuf, String> {
                result["Properties"][name]
                    .as_str()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(PathBuf::from)
                    .ok_or_else(|| {
                        format!("RUSTY_BUILD_WEB: property {name} produced no value; the pinned SDK predates --web")
                    })
            };
            web::assemble(
                &web::Inputs {
                    staged: &property(STAGED_PRODUCT_PROPERTY)?,
                    module: &property(WEB_PUBLISH_PROPERTY)?,
                    web_pack: pack,
                    runtime_pack: &pair.runtime_pack(),
                    pair: &pair.version,
                    project_directory: project.parent().unwrap_or(Path::new(".")),
                    live_debug: options.live_debug,
                },
                &absolute(page)?,
            )?;
        }
        if let Some(release) = &options.release {
            let result: Value = serde_json::from_str(&result.expect("--release reads properties")?)
                .map_err(|error| {
                    format!("RUSTY_BUILD_RELEASE: staging property result is not JSON: {error}")
                })?;
            let property = |name: &str| -> Result<&str, String> {
                result["Properties"][name]
                    .as_str()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        format!("RUSTY_BUILD_RELEASE: property {name} produced no value; the pinned SDK predates --release")
                    })
            };
            let staged = absolute(Path::new(property(STAGED_PRODUCT_PROPERTY)?))?;
            let pack = release_pack(options, &project, &staged)?;
            release::assemble(
                &release::Inputs {
                    staged: &staged,
                    launcher_name: property(LAUNCHER_NAME_PROPERTY)?,
                    tools: Path::new(property(RELEASE_TOOLS_PROPERTY)?),
                    dotnet_root: Path::new(property("NetCoreRoot")?),
                    runtime_version: property("BundledNETCoreAppPackageVersion")?,
                    pack: &pack,
                },
                &absolute(release)?,
                options.compress,
            )?;
        }
        return Ok(ExitCode::SUCCESS);
    }
    eprintln!(
        "RUSTY_BUILD: dotnet {} failed with {status}",
        arguments.join(" ")
    );
    Ok(exit_code(status))
}

/// The runtime pack a release takes its host from: --runtime, the source
/// override's pack, or the pinned pair's, swapped for its desktop pack when
/// the product opens a window.
fn release_pack(options: &BuildOptions, project: &Path, staged: &Path) -> Result<PathBuf, String> {
    let (root, pinned_selection) = if let Some(runtime) = &options.runtime {
        (absolute(runtime)?, false)
    } else if let Some(source) = &options.engine_source {
        (
            absolute(source)?
                .join("target/runtime-pack")
                .join(pair::TARGET),
            false,
        )
    } else if let Some((_, pair)) = pinned_pair(project)? {
        (pair.runtime_pack(), true)
    } else {
        (runtime_beside_current_executable(project)?, false)
    };
    let pack = window_runtime(
        RuntimePack::at(root),
        staged,
        pinned_selection,
        None,
        project,
    )?;
    pack.verify()?;
    Ok(pack.root)
}

fn exit_code(status: ExitStatus) -> ExitCode {
    status
        .code()
        .and_then(|code| u8::try_from(code).ok())
        .filter(|code| *code != 0)
        .map_or(ExitCode::FAILURE, ExitCode::from)
}

fn install(options: &InstallOptions) -> Result<ExitCode, String> {
    if let Some(archive) = &options.archive {
        let pair = pair::install_archive(&absolute(archive)?, options.verified_sha256.as_deref())?;
        hint_newer_pair_cli(&pair);
        println!(
            "Installed Engine pair {} at {}",
            pair.version,
            pair.root.display()
        );
        return Ok(ExitCode::SUCCESS);
    }
    let pin = require_pin(&product_start(options.project.as_deref())?)?;
    let (pair, downloaded) = pair::install_version(&pin.version)?;
    hint_newer_pair_cli(&pair);
    if downloaded {
        println!(
            "Installed Engine pair {} at {}",
            pair.version,
            pair.root.display()
        );
    } else {
        println!(
            "Engine pair {} is already installed at {}",
            pair.version,
            pair.root.display()
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn update(options: &UpdateOptions) -> Result<ExitCode, String> {
    let pin = require_pin(&product_start(options.project.as_deref())?)?;
    let (target_version, target) = match &options.to {
        Some(version) => (version.clone(), pair::release(version)?),
        None => {
            let latest = pair::latest_release()?;
            let version = latest["version"]
                .as_str()
                .ok_or("RUSTY_RELEASE_METADATA: the latest pair-release.json names no version")?
                .to_owned();
            pair::validate_version(&version)?;
            (version, Some(latest))
        }
    };
    println!("pinned   {} ({})", pin.version, pin.file.display());
    println!("target   {target_version}");
    if target_version == pin.version {
        println!("The product is already pinned to {target_version}.");
        hint_newer_pinned_cli(&pin);
        return Ok(ExitCode::SUCCESS);
    }
    let notes = match &target {
        Some(release) => pair::release_notes_chain(release, &pin.version)?,
        None => vec![format!(
            "  {target_version}: published without release information"
        )],
    };
    if options.check {
        println!("An update is available. What changed:");
        notes.iter().for_each(|line| println!("{line}"));
        let to = options
            .to
            .as_ref()
            .map_or_else(String::new, |version| format!(" --to {version}"));
        println!("Apply it with: rusty update{to}");
        hint_newer_pinned_cli(&pin);
        return Ok(ExitCode::SUCCESS);
    }
    let (pair, _) = pair::install_version(&target_version)?;
    hint_newer_pair_cli(&pair);
    pin.write(&target_version)?;
    println!(
        "Pinned {} -> {target_version} in {}; installed at {}",
        pin.version,
        pin.file.display(),
        pair.root.display()
    );
    println!("What changed (read each before building):");
    notes.iter().for_each(|line| println!("{line}"));
    println!(
        "Next: rebuild and run the product (rusty build / rusty dev), then commit {}.",
        pin.file.display()
    );
    Ok(ExitCode::SUCCESS)
}

fn status(options: &StatusOptions) -> Result<ExitCode, String> {
    let start = product_start(options.project.as_deref())?;
    let mut problems = Vec::new();
    let mut needs_download = false;
    match Pin::find(&start)? {
        Some(pin) => {
            println!("pin            {} ({})", pin.version, pin.file.display());
            match pair::installed(&pin.version)? {
                Some(pair) => {
                    println!("installed      yes");
                    hint_newer_pair_cli(&pair);
                    println!("runtime pack   {}", pair.runtime_pack().display());
                    let desktop = pair.desktop_pack();
                    if desktop.join("runtime-manifest.json").is_file() {
                        println!("desktop pack   {}", desktop.display());
                    } else {
                        println!(
                            "desktop pack   not installed (fetched on the first window-output run)"
                        );
                    }
                    let chromium = desktop.join(pair::CHROMIUM_DIRECTORY);
                    if chromium.is_dir() {
                        println!("chromium       {}", chromium.display());
                    } else {
                        println!(
                            "chromium       not installed (fetched on the first window-output run of a product whose window UI is chromium)"
                        );
                    }
                    let web = pair.web_pack();
                    if web.join(pair::WEB_PACK_MANIFEST).is_file() {
                        println!("web pack       {}", web.display());
                    } else {
                        println!("web pack       not installed (fetched on the first build --web)");
                    }
                    println!("sdk feed       {}", pair.sdk_feed().display());
                }
                None => {
                    println!("installed      no");
                    needs_download = true;
                    problems.push(format!(
                        "pair {} is not installed: run `rusty install`",
                        pin.version
                    ));
                }
            }
            let selected = match &options.project {
                Some(project)
                    if project
                        .extension()
                        .is_some_and(|extension| extension == "csproj") =>
                {
                    Some(absolute(project)?)
                }
                _ => None,
            };
            let shape = pair::shape_problems(&pin, selected.as_deref())?;
            println!(
                "project shape  {}",
                if shape.problems.is_empty() {
                    "exact pin, pair feed declared"
                } else {
                    "needs changes"
                }
            );
            for note in &shape.notes {
                println!("               note: {note}");
            }
            problems.extend(shape.problems);
        }
        None => {
            println!("pin            none at or above {}", start.display());
            problems.push(format!(
                "no pin: add <{}> to the product's {}",
                pair::PIN_ELEMENT,
                pair::PIN_FILE
            ));
        }
    }
    match pair::default_project(&start) {
        Ok(Some(project)) => println!("project        {}", project.display()),
        Ok(None) => println!("project        none named; pass --project"),
        Err(error) => problems.push(error),
    }
    // Any file in `start` finds the same checkout as a project there would.
    let roots = DevelopmentRoots::of(&start.join(pair::PIN_FILE))?;
    println!("dev state      {}", roots.runtime.display());
    if let Some((registry, running)) = session::registry_summary() {
        println!(
            "dev sessions   {running} running on this machine; `rusty dev list` ({})",
            registry.display()
        );
    }
    match &roots.artifacts {
        Some(artifacts) => println!("build output   {}", artifacts.display()),
        None => println!("build output   bin/ and obj/ beside each project"),
    }
    let cache = pair::cache_root()?;
    let versions = pair::installed_versions()?;
    println!(
        "cache          {} ({} pairs)",
        cache.display(),
        versions.len()
    );
    for version in &versions {
        println!("               {version}");
    }
    if let Ok(executable) = env::current_exe() {
        println!("this rusty     {}", executable.display());
    }

    match find_on_path("dotnet") {
        None => {
            println!("dotnet         missing");
            problems.push(format!(
                "install the .NET {REQUIRED_DOTNET_MAJOR} SDK and put dotnet on PATH"
            ));
        }
        Some(path) => {
            let version = Command::new(&path)
                .arg("--version")
                .output()
                .ok()
                .filter(|output| output.status.success())
                .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned());
            let major = version
                .as_deref()
                .and_then(|version| version.split('.').next())
                .and_then(|major| major.parse::<u32>().ok());
            println!(
                "dotnet         {} ({})",
                version.as_deref().unwrap_or("unknown version"),
                path.display()
            );
            if major.is_none_or(|major| major < REQUIRED_DOTNET_MAJOR) {
                problems.push(format!(
                    "dotnet SDK {} is older than the required {REQUIRED_DOTNET_MAJOR}",
                    version.as_deref().unwrap_or("of unknown version")
                ));
            }
            // Only a browser page needs it, so its absence is no problem.
            let workloads = Command::new(&path)
                .args(["workload", "list"])
                .output()
                .ok()
                .filter(|output| output.status.success())
                .map(|output| String::from_utf8_lossy(&output.stdout).into_owned());
            println!(
                "wasm-tools     {}",
                match workloads {
                    Some(list)
                        if list
                            .lines()
                            .any(|line| line.trim_start().starts_with("wasm-tools ")) =>
                        "installed",
                    Some(_) =>
                        "not installed (build --web needs it: dotnet workload install wasm-tools)",
                    None => "unknown (dotnet workload list failed)",
                }
            );
        }
    }
    match env::var_os("DOTNET_ROOT") {
        Some(root) => println!("DOTNET_ROOT    {}", PathBuf::from(root).display()),
        None => match dotnet_root_from_path() {
            Some(root) => println!("DOTNET_ROOT    unset; rusty dev uses {}", root.display()),
            None => println!("DOTNET_ROOT    unset"),
        },
    }
    for tool in ["curl", "tar"] {
        let found = find_on_path(tool);
        println!(
            "{tool:<15}{}",
            found.as_ref().map_or_else(
                || "missing (install and update need it)".to_owned(),
                |path| path.display().to_string()
            )
        );
        if found.is_none() && needs_download {
            problems.push(format!("install {tool}, which `rusty install` needs"));
        }
    }

    if problems.is_empty() {
        println!("ready          yes");
        Ok(ExitCode::SUCCESS)
    } else {
        println!("ready          no");
        for problem in &problems {
            println!("  - {problem}");
        }
        Ok(ExitCode::FAILURE)
    }
}

struct StagedProduct {
    directory: PathBuf,
    watches: Vec<PathBuf>,
    /// Edits wholly under these roots take the asset-only path: the UI source
    /// and output roots, and each content bundle root. Loose content is part
    /// of the product's create-time snapshot, so it is not an asset root.
    asset_roots: Vec<PathBuf>,
    content: ContentRoots,
}

/// Restore, build, stage and read the staged directory and watch declaration
/// in one MSBuild invocation. Build output stays on the console; the evaluated
/// properties are written to a result file.
fn stage_product(options: &DevOptions) -> Result<StagedProduct, String> {
    let project = absolute(&options.project)?;
    if !project.is_file() {
        return Err(format!(
            "RUSTY_DEV_PROJECT: ordinary product project `{}` does not exist",
            project.display()
        ));
    }
    let project_argument = project
        .to_str()
        .ok_or("RUSTY_DEV_PROJECT: project path must be UTF-8")?
        .to_owned();
    let result_file = env::temp_dir().join(format!("rusty-dev-stage-{}.json", std::process::id()));
    let result_argument = result_file
        .to_str()
        .ok_or("RUSTY_DEV_STAGE: temporary result path must be UTF-8")?
        .to_owned();
    // `-restore` restores in its own evaluation and re-evaluates before the
    // target, so a fresh or package-changed project imports the SDK's staging
    // targets. Restore is incremental when its inputs are unchanged.
    let mut arguments = vec![
        "msbuild".to_owned(),
        project_argument,
        "-restore".to_owned(),
        "-nologo".to_owned(),
        "-verbosity:minimal".to_owned(),
        format!("-t:{STAGE_TARGET}"),
    ];
    arguments.extend(stage_properties(options)?);
    for property in [
        STAGED_PRODUCT_PROPERTY,
        WATCH_PATHS_PROPERTY,
        UI_SOURCE_ROOT_PROPERTY,
        UI_ROOT_PROPERTY,
        CONTENT_ROOT_PROPERTY,
    ] {
        arguments.push(format!("-getProperty:{property}"));
    }
    arguments.push(format!("-getItem:{CONTENT_BUNDLE_ITEM}"));
    arguments.push(format!("-getResultOutputFile:{result_argument}"));
    let _ = fs::remove_file(&result_file);
    run_dotnet(&arguments)?;
    let result = fs::read(&result_file).map_err(|error| {
        format!("RUSTY_DEV_MSBUILD: staging produced no property result: {error}")
    });
    let _ = fs::remove_file(&result_file);
    let result: Value = serde_json::from_slice(&result?).map_err(|error| {
        format!("RUSTY_DEV_MSBUILD: staging property result is not JSON: {error}")
    })?;
    let property = |name: &str| -> Result<&str, String> {
        result["Properties"][name]
            .as_str()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| format!("RUSTY_DEV_MSBUILD: property {name} produced no value"))
    };
    let directory = absolute(Path::new(property(STAGED_PRODUCT_PROPERTY)?.trim()))?;
    Ok(StagedProduct {
        watches: parse_watch_paths(property(WATCH_PATHS_PROPERTY)?)?,
        asset_roots: asset_roots(&project, &result)?,
        content: ContentRoots::read(&project, &result, &directory)?,
        directory,
    })
}

/// Restage only UI and content through the SDK asset target. The project was
/// restored by the full staging that preceded it.
fn stage_assets(options: &DevOptions) -> Result<(), String> {
    let project = absolute(&options.project)?;
    let mut arguments = vec![
        "msbuild".to_owned(),
        project
            .to_str()
            .ok_or("RUSTY_DEV_PROJECT: project path must be UTF-8")?
            .to_owned(),
        "-nologo".to_owned(),
        "-verbosity:minimal".to_owned(),
        format!("-t:{STAGE_ASSETS_TARGET}"),
    ];
    arguments.extend(stage_properties(options)?);
    run_dotnet(&arguments)
}

fn source_properties(engine_source: Option<&Path>) -> Result<Vec<String>, String> {
    let Some(engine_source) = engine_source else {
        return Ok(Vec::new());
    };
    let engine_source = absolute(engine_source)?;
    let engine_source = engine_source
        .to_str()
        .ok_or("RUSTY_DEV_ENGINE_SOURCE: Engine source path must be UTF-8")?;
    Ok(vec![
        "-p:RustyEngineUseSourceDevelopment=true".to_owned(),
        format!("-p:RustyEngineSourceDevelopmentPath={engine_source}"),
    ])
}

fn stage_properties(options: &DevOptions) -> Result<Vec<String>, String> {
    let mut properties = source_properties(options.engine_source.as_deref())?;
    properties.extend(DevelopmentRoots::of(&options.project)?.msbuild_properties()?);
    // The staged manifest names the source content root, which the runtime's
    // content source service reads and edits; no other staging writes it.
    properties.push("-p:RustyEngineProductContentSource=true".to_owned());
    if let Some(bind_host) = &options.bind_host {
        properties.push(format!("-p:RustyEngineProductBindHost={bind_host}"));
    }
    if let Some(port) = options.port {
        properties.push(format!("-p:RustyEngineProductPort={port}"));
    }
    if options.live_debug {
        properties.push("-p:RustyEngineProductLiveDebug=true".to_owned());
    }
    if let Some(output) = &options.output {
        properties.push(format!("-p:RustyEngineProductRenderOutput={output}"));
    }
    if let Some(audio_output) = &options.audio_output {
        properties.push(format!("-p:RustyEngineProductAudioOutput={audio_output}"));
    }

    Ok(properties)
}

fn run_dotnet(arguments: &[String]) -> Result<(), String> {
    let status = Command::new("dotnet")
        .args(arguments)
        .status()
        .map_err(|error| format!("RUSTY_DEV_DOTNET: could not start dotnet: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "RUSTY_DEV_BUILD: dotnet {} failed with {status}",
            arguments.join(" ")
        ))
    }
}

fn verify_staged_product(staged: &Path) -> Result<(), String> {
    let manifest = staged.join("product.json");
    if manifest.is_file() {
        Ok(())
    } else {
        Err(format!("RUSTY_DEV_STAGE: SDK target {STAGE_TARGET} reported `{}`, but its atomically staged product.json is missing", staged.display()))
    }
}

/// Where a product's development state lives. Ordinarily the runtime state
/// is `.runtime/` in the product's repository and MSBuild writes its usual
/// `bin/` and `obj/`. With `localOutput` set in the CLI's `config.json`, this
/// machine keeps both under `<localOutput>/<checkout>/` instead, so machines
/// sharing one checkout (a network drive) never write each other's files.
struct DevelopmentRoots {
    /// The repository holding the project: the `.git` ancestor, or the
    /// project's own directory.
    checkout: PathBuf,
    /// Session records, logs and persistence.
    runtime: PathBuf,
    /// The MSBuild `ArtifactsPath` for this machine's build output.
    artifacts: Option<PathBuf>,
}

impl DevelopmentRoots {
    fn of(project: &Path) -> Result<Self, String> {
        Self::with_local_output(project, pair::local_output().as_deref())
    }

    fn with_local_output(project: &Path, local_output: Option<&Path>) -> Result<Self, String> {
        let project = absolute(project)?;
        let project_directory = project.parent().ok_or_else(|| {
            format!(
                "RUSTY_DEV_PROJECT: ordinary product project `{}` has no containing directory",
                project.display()
            )
        })?;
        // A loose project still gets a stable root beside its project file.
        let checkout = project_directory
            .ancestors()
            .find(|candidate| candidate.join(".git").exists())
            .unwrap_or(project_directory)
            .to_path_buf();
        Ok(match local_output {
            None => Self {
                runtime: checkout.join(".runtime"),
                artifacts: None,
                checkout,
            },
            Some(local_output) => {
                let local = absolute(local_output)?.join(checkout_key(&checkout));
                Self {
                    runtime: local.join("runtime"),
                    artifacts: Some(local.join("artifacts")),
                    checkout,
                }
            }
        })
    }

    fn persistence(&self) -> PathBuf {
        self.runtime.join("persistence")
    }

    /// `-p:ArtifactsPath=…` when this machine keeps build output locally.
    fn msbuild_properties(&self) -> Result<Vec<String>, String> {
        let Some(artifacts) = &self.artifacts else {
            return Ok(Vec::new());
        };
        let artifacts = artifacts
            .to_str()
            .ok_or("RUSTY_LOCAL_OUTPUT: localOutput must be a UTF-8 path")?;
        Ok(vec![format!("-p:ArtifactsPath={artifacts}")])
    }
}

/// A readable directory name for a checkout path: `P:\dev\game` and
/// `/home/me/dev/game` become `P_dev_game` and `home_me_dev_game`.
fn checkout_key(checkout: &Path) -> String {
    let mut key = String::new();
    for character in checkout.to_string_lossy().chars() {
        if character.is_ascii_alphanumeric() || matches!(character, '-' | '.') {
            key.push(character);
        } else if !key.is_empty() && !key.ends_with('_') {
            key.push('_');
        }
    }
    key.trim_end_matches('_').to_owned()
}

fn absolute(path: &Path) -> Result<PathBuf, String> {
    if path.is_absolute() {
        Ok(path.to_owned())
    } else {
        env::current_dir()
            .map(|root| root.join(path))
            .map_err(|error| {
                format!(
                    "RUSTY_DEV_PATH: could not resolve `{}`: {error}",
                    path.display()
                )
            })
    }
}

fn diagnostic(event: &str, detail: Value) {
    println!(
        "RUSTY_DEV {}",
        serde_json::json!({ "schemaVersion": 1, "event": event, "detail": detail })
    );
}

/// A fixed `--port` inside the machine's ephemeral range can be taken by an
/// outgoing connection's local port with nothing listening, so it is refused
/// unless `--allow-ephemeral-port` says it was chosen on purpose.
fn check_port(options: &DevOptions) -> Result<(), String> {
    match (options.port, ephemeral_port_range()) {
        (Some(port), Some((low, high)))
            if port != 0 && (low..=high).contains(&port) && !options.allow_ephemeral_port =>
        {
            Err(format!(
                "RUSTY_DEV_PORT: --port {port} is in this machine's ephemeral range {low}-{high}, which outgoing connections borrow, so it can be taken with nothing listening. Leave out --port (a free one is chosen and printed), choose one below {low} (30300-30450 is den-serve's range), or pass --allow-ephemeral-port to keep this one"
            ))
        }
        _ => Ok(()),
    }
}

fn ephemeral_port_range() -> Option<(u16, u16)> {
    let range = fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range").ok()?;
    let mut bounds = range.split_whitespace().map(str::parse::<u16>);
    Some((bounds.next()?.ok()?, bounds.next()?.ok()?))
}

/// Minutes a dev session may go unused before it stops itself, unless
/// `config.json` (`devIdleMinutes`) or `--idle-timeout` say otherwise.
const DEFAULT_IDLE_MINUTES: u64 = 30;

/// How long the session may go unused, or why it never expires: a desktop
/// window (someone's screen; its input bypasses the host's routes) or a limit
/// of 0. Keep is separate: `rusty dev keep` sets and clears it while the
/// session runs, so the loop reads it each time.
fn idle_limit(options: &DevOptions, window: bool) -> Result<Duration, &'static str> {
    if window {
        return Err("window-output");
    }
    match options
        .idle_timeout
        .or_else(pair::dev_idle_minutes)
        .unwrap_or(DEFAULT_IDLE_MINUTES)
    {
        0 => Err("disabled"),
        minutes => Ok(Duration::from_secs(minutes.saturating_mul(60))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arguments::{dev_options, parse_dev, parse_unpack_content};

    #[test]
    fn path_lookup_finds_the_platform_executable() {
        let directory = std::env::temp_dir().join(format!("rusty-path-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let file = directory.join(format!("dotnet{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&file, b"").unwrap();
        let path = std::env::join_paths([&directory]).unwrap();
        assert_eq!(super::find_in(&path, "dotnet"), Some(file));
        assert_eq!(super::find_in(&path, "curl"), None);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn inspect_content_reports_the_documented_identity_and_entries() {
        use sha2::{Digest, Sha256};
        let directory = tempfile::tempdir().unwrap();
        let module = directory.path().join("module");
        fs::create_dir_all(module.join("rules")).unwrap();
        fs::write(module.join("module.json"), b"{}").unwrap();
        fs::write(module.join("rules/classes.json"), vec![b' '; 4096]).unwrap();
        let packed = directory.path().join("module.rpak");
        product_container::pack_content(&module, &packed, true).unwrap();
        let container = product_container::Container::open(&packed).unwrap();
        let report = content_inventory(&container).unwrap();

        // SHA-256 over each file's path, a zero byte and its digest, in path order.
        let mut identity = Sha256::new();
        let mut entries = Vec::new();
        for path in ["module.json", "rules/classes.json"] {
            let bytes = fs::read(module.join(path)).unwrap();
            let digest = Sha256::digest(&bytes);
            identity.update(path.as_bytes());
            identity.update([0]);
            identity.update(digest);
            entries.push(serde_json::json!({
                "path": path,
                "byteLength": bytes.len(),
                "sha256": format!("{digest:x}"),
            }));
        }
        assert_eq!(report["identity"], format!("{:x}", identity.finalize()));
        assert_eq!(report["entries"], Value::Array(entries));

        let unpack = |arguments: &[&str]| {
            parse_unpack_content(arguments.iter().map(|value| value.to_string()).collect())
        };
        assert!(matches!(
            unpack(&["module.rpak", "--output", "out"]),
            Ok(CommandName::UnpackContent { container, output })
                if container == Path::new("module.rpak") && output == Path::new("out")
        ));
        assert!(unpack(&["module.rpak"]).unwrap_err().contains("--output"));
    }

    #[test]
    fn a_fixed_port_in_the_ephemeral_range_is_refused_unless_allowed() {
        let Some((low, high)) = ephemeral_port_range() else {
            return;
        };
        let options = |arguments: &[String]| {
            let mut values = vec!["--project".to_owned(), "P.csproj".to_owned()];
            values.extend(arguments.iter().cloned());
            parse_dev(values).unwrap()
        };
        let port = |port: u16| vec!["--port".to_owned(), port.to_string()];
        let refused = check_port(&options(&port(high))).unwrap_err();
        assert!(refused.contains(&format!("{low}-{high}")), "{refused}");
        assert!(check_port(&options(&port(low))).is_err());
        let mut allowed = port(low);
        allowed.push("--allow-ephemeral-port".to_owned());
        assert!(check_port(&options(&allowed)).is_ok());
        assert!(check_port(&options(&[])).is_ok());
        assert!(check_port(&options(&port(0))).is_ok());
        if low > 1 {
            assert!(check_port(&options(&port(low - 1))).is_ok());
        }
    }

    #[test]
    fn a_session_expires_unless_kept_windowed_or_disabled() {
        let options = |arguments: &[&str]| {
            let mut values = vec!["--project".to_owned(), "P.csproj".to_owned()];
            values.extend(arguments.iter().map(|value| (*value).to_owned()));
            parse_dev(values).unwrap()
        };
        assert_eq!(
            idle_limit(&options(&["--idle-timeout", "5"]), false),
            Ok(Duration::from_secs(300))
        );
        // Keep does not remove the limit: clearing it re-enables expiry.
        assert_eq!(
            idle_limit(&options(&["--keep", "--idle-timeout", "5"]), false),
            Ok(Duration::from_secs(300))
        );
        assert_eq!(idle_limit(&options(&[]), true), Err("window-output"));
        assert_eq!(
            idle_limit(&options(&["--idle-timeout", "0"]), false),
            Err("disabled")
        );
        assert!(parse_dev(vec!["--idle-timeout".to_owned(), "soon".to_owned()]).is_err());
    }

    #[test]
    fn engine_source_is_forwarded_to_sdk_build_and_staging() {
        let options = DevOptions {
            project: PathBuf::from("Product.csproj"),
            runtime: None,
            engine_source: Some(PathBuf::from("/engine-source")),
            bind_host: None,
            port: None,
            live_debug: false,
            headless: false,
            output: None,
            audio_output: None,
            window_ui: None,
            cef_switches: Vec::new(),
            servo_preferences: Vec::new(),
            chromium: None,
            diagnostics_log: None,
            session: false,
            label: None,
            keep: false,
            idle_timeout: None,
            instance: None,
            allow_ephemeral_port: false,
        };

        let properties = stage_properties(&options).expect("source properties");
        assert!(properties.contains(&"-p:RustyEngineUseSourceDevelopment=true".to_owned()));
        assert!(
            properties.contains(&"-p:RustyEngineSourceDevelopmentPath=/engine-source".to_owned())
        );
    }

    #[test]
    fn development_runtime_roots_are_repository_local_and_absolute() {
        let persistence_root =
            DevelopmentRoots::with_local_output(Path::new("src/Product.csproj"), None)
                .expect("development roots")
                .persistence();
        let current_directory = env::current_dir().expect("current directory");
        let repository_root = current_directory
            .ancestors()
            .find(|candidate| candidate.join(".git").exists())
            .expect("test runs from the Engine repository");

        assert_eq!(
            persistence_root,
            repository_root.join(".runtime").join("persistence")
        );
        assert!(persistence_root.is_absolute());
    }

    #[test]
    fn development_runtime_roots_for_a_loose_project_do_not_follow_staged_output() {
        let persistence_root = DevelopmentRoots::with_local_output(
            Path::new("/workspace/Product/Product.csproj"),
            None,
        )
        .expect("development roots")
        .persistence();
        let staged_product = Path::new("/workspace/Product/obj/RustyEngineProduct");

        assert_eq!(
            persistence_root,
            PathBuf::from("/workspace/Product/.runtime/persistence")
        );
        assert_ne!(
            persistence_root,
            staged_product.join(".runtime/persistence")
        );
    }

    #[test]
    fn local_output_keeps_each_checkouts_state_and_build_output_apart() {
        let local = Path::new("/local/rusty");
        let roots = |project: &str| {
            DevelopmentRoots::with_local_output(Path::new(project), Some(local)).unwrap()
        };
        let game = roots("/mnt/share/dev/game/Game.csproj");
        assert_eq!(game.checkout, PathBuf::from("/mnt/share/dev/game"));
        assert_eq!(
            game.persistence(),
            local.join("mnt_share_dev_game/runtime/persistence")
        );
        assert_eq!(
            game.msbuild_properties().unwrap(),
            ["-p:ArtifactsPath=/local/rusty/mnt_share_dev_game/artifacts"]
        );
        assert_ne!(
            roots("/mnt/share/dev/other/Game.csproj").runtime,
            game.runtime
        );
        assert_eq!(
            checkout_key(Path::new(r"\\?\P:\dev\rusty-dagger")),
            "P_dev_rusty-dagger"
        );
        assert!(
            DevelopmentRoots::with_local_output(Path::new("/p/Game.csproj"), None)
                .unwrap()
                .msbuild_properties()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn every_runtime_argument_is_explicit_and_delegation_passes_none() {
        assert!(pinned_selection(&dev_options(&[])));
        for explicit in [
            &[
                "--runtime",
                "/cache/pairs/0.1.0-dev.abc123def456/runtime-pack",
            ][..],
            &["--engine-source", "/engine"][..],
        ] {
            assert!(!pinned_selection(&dev_options(explicit)), "{explicit:?}");
        }
        let delegated = delegated_arguments(&dev_options(&[
            "--output",
            "window",
            "--live-debug",
            "--cef-switch",
            "remote-debugging-port=9333",
            "--window-ui",
            "servo",
            "--servo-pref",
            "dom_webgl2_enabled=false",
            "--instance",
            "playtest-2",
            "--label",
            "crew-playtest:abc",
            "--keep",
            "--idle-timeout",
            "45",
            "--port",
            "40000",
            "--allow-ephemeral-port",
        ]));
        assert!(!delegated.iter().any(|argument| argument == "--runtime"));
        let delegated = Arguments::parse(
            delegated
                .iter()
                .map(|argument| argument.to_str().unwrap().to_owned()),
        )
        .expect("the pair's rusty accepts the delegated arguments");
        let CommandName::Dev(delegated) = delegated.command else {
            panic!("dev command");
        };
        assert!(
            pinned_selection(&delegated),
            "the delegated run is the pinned selection"
        );
        assert_eq!(delegated.output.as_deref(), Some("window"));
        assert!(delegated.live_debug);
        assert_eq!(delegated.cef_switches, ["remote-debugging-port=9333"]);
        assert_eq!(delegated.window_ui.as_deref(), Some("servo"));
        assert_eq!(delegated.servo_preferences, ["dom_webgl2_enabled=false"]);
        // Session options survive delegation, so the pair's session has them.
        assert_eq!(delegated.instance.as_deref(), Some("playtest-2"));
        assert_eq!(delegated.label.as_deref(), Some("crew-playtest:abc"));
        assert!(delegated.keep);
        assert_eq!(delegated.idle_timeout, Some(45));
        assert_eq!(delegated.port, Some(40000));
        assert!(delegated.allow_ephemeral_port);
    }

    #[test]
    fn chromium_is_needed_only_when_it_draws_a_window() {
        let staged = |output: &str, ui: &str| serde_json::json!({"renderer": {"output": output, "windowUi": ui}});
        assert!(chromium_window(&staged("window", "chromium"), None));
        assert!(chromium_window(
            &staged("window", "servo"),
            Some("chromium")
        ));
        assert!(!chromium_window(
            &staged("window", "chromium"),
            Some("servo")
        ));
        // A running window's product edited to stream needs no Chromium.
        assert!(!chromium_window(&staged("stream", "chromium"), None));
    }

    #[test]
    fn only_the_pinned_selection_swaps_to_the_desktop_pack() {
        let base = env::temp_dir().join(format!("rusty-window-{}", std::process::id()));
        let pair = base.join("pairs/0.1.0-dev.abc123def456");
        let pack = pair.join("runtime-pack");
        fs::create_dir_all(&pack).unwrap();
        fs::write(pair.join("pair-manifest.json"), "{}").unwrap();

        let swapped = desktop_pair_for(&pack, true).expect("the pinned pack swaps");
        assert_eq!(
            swapped.map(|pair| pair.version).as_deref(),
            Some("0.1.0-dev.abc123def456")
        );
        let explicit = desktop_pair_for(&pack, false).expect_err("an explicit pack is not swapped");
        assert!(explicit.contains("RUSTY_DEV_WINDOW"), "{explicit}");

        let loose = base.join("contributor-pack");
        fs::create_dir_all(&loose).unwrap();
        assert!(desktop_pair_for(&loose, true).is_err(), "no pair beside it");

        fs::write(loose.join("runtime-manifest.json"), r#"{"desktop":true}"#).unwrap();
        assert!(
            desktop_pair_for(&loose, false).unwrap().is_none(),
            "already a desktop pack"
        );
        fs::remove_dir_all(base).unwrap();
    }
}
