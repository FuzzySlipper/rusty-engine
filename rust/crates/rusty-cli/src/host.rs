//! The product host `rusty dev` supervises: starting it, the commands on its
//! stdin, stopping it, and how often it may crash.

use std::{
    io::Write,
    path::Path,
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

use crate::{absolute, arguments::DevOptions, diagnostic, session::Session};

const UNEXPECTED_EXIT_RESTART_BACKOFF: Duration = Duration::from_millis(100);

/// `rusty-product-host` exits with this code when it cannot bind its port
/// (`BIND_FAILURE_EXIT_CODE` in csharp-product-runtime's supervisor; the two
/// ship in one pair).
pub const HOST_BIND_FAILURE_EXIT_CODE: i32 = 78;

/// `rusty-product-host` exits with this code when the player closed its
/// window or the product asked to end (`PRODUCT_STOPPED_EXIT_CODE` in
/// csharp-product-runtime): a stop, not a crash to restart.
const HOST_PRODUCT_STOPPED_EXIT_CODE: i32 = 79;

/// Where a person finds what the host needs of a machine.
pub const HOST_NEEDS: &str = "What a pair needs is under \"What a machine needs\" in https://github.com/FuzzySlipper/rusty-engine/blob/main/docs/csharp-distribution.md";

pub const MAX_UNEXPECTED_EXITS_PER_ARTIFACT: u8 = 2;
static NEXT_SUPERVISED_RUNTIME_INSTANCE_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrashBudgetDecision {
    Restart { backoff: Duration },
    PausedFault,
}

/// Pure, per-staged-artifact crash-loop state. It deliberately does not infer
/// health from process age or an HTTP request: only a successful source
/// restage permits another replacement attempt after the budget is exhausted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CrashBudget {
    limit: u8,
    unexpected_exits: u8,
}

impl CrashBudget {
    pub const fn new(limit: u8) -> Self {
        Self {
            limit,
            unexpected_exits: 0,
        }
    }

    pub fn record_unexpected_exit(&mut self) -> CrashBudgetDecision {
        self.unexpected_exits = self.unexpected_exits.saturating_add(1);
        if self.unexpected_exits >= self.limit {
            CrashBudgetDecision::PausedFault
        } else {
            CrashBudgetDecision::Restart {
                backoff: UNEXPECTED_EXIT_RESTART_BACKOFF,
            }
        }
    }

    pub const fn reset_after_successful_restage(&mut self) {
        self.unexpected_exits = 0;
    }

    pub const fn unexpected_exit_count(self) -> u8 {
        self.unexpected_exits
    }

    pub const fn limit(self) -> u8 {
        self.limit
    }
}

pub struct SupervisedHost {
    pub child: Child,
    stdin: Option<ChildStdin>,
    pub runtime_instance_id: u64,
}

impl SupervisedHost {
    pub fn start(
        host: &Path,
        product: &Path,
        persistence_root: &Path,
        options: &DevOptions,
        session: Option<&Arc<Session>>,
    ) -> Result<Self, String> {
        let runtime_instance_id = next_supervised_runtime_instance_id();
        let mut arguments =
            supervised_host_arguments(product, persistence_root, runtime_instance_id, options)?;
        if let Some(session) = session {
            arguments.push("--activity-file".to_owned());
            arguments.push(
                session
                    .activity_file()
                    .to_str()
                    .ok_or("RUSTY_DEV_SESSION: the session registry path must be UTF-8")?
                    .to_owned(),
            );
        }
        let mut command = Command::new(host);
        command.args(&arguments).stdin(Stdio::piped());
        // The session learns where the host serves from its output.
        if session.is_some() {
            command.stdout(Stdio::piped());
        }
        let mut child = command.spawn().map_err(|error| {
            format!(
                "RUSTY_DEV_CHILD_START: could not launch `{}`: {error}",
                host.display()
            )
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or("RUSTY_DEV_CHILD_START: supervised child stdin was unavailable")?;
        if let (Some(session), Some(output)) = (session, child.stdout.take()) {
            session.host_started(child.id());
            session.forward_host_output(output, runtime_instance_id);
        }
        Ok(Self {
            child,
            stdin: Some(stdin),
            runtime_instance_id,
        })
    }

    pub fn shutdown(&mut self) -> Result<(), String> {
        // Closing the existing supervision pipe asks the host to drain its
        // runtime and product disposal. Keep inherited output open until reaped.
        self.stdin.take();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = self.try_wait()? {
                return if status.success() {
                    Ok(())
                } else {
                    Err(format!(
                        "RUSTY_DEV_CHILD_SHUTDOWN: host exited with {status}"
                    ))
                };
            }
            if Instant::now() >= deadline {
                // Ask the host to stop its runtime and browser itself before
                // forcing it, so neither outlives it holding the port.
                terminate(&mut self.child, Duration::from_secs(5));
                return Err("RUSTY_DEV_CHILD_SHUTDOWN_TIMEOUT: host did not finish disposal within 30 seconds".into());
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    pub fn try_wait(&mut self) -> Result<Option<ExitStatus>, String> {
        self.child
            .try_wait()
            .map_err(|error| format!("RUSTY_DEV_CHILD_WAIT: {error}"))
    }

    /// Replaces only the disposable runtime inside a live supervised shell.
    /// The browser listener, diagnostics, and persistent Engine roots remain
    /// fixed process configuration for the duration of `rusty dev`.
    pub fn replace_runtime(&mut self, product: &Path) -> Result<(), String> {
        let product_directory = product
            .to_str()
            .ok_or("RUSTY_DEV_STAGE: staged product path must be UTF-8")?
            .to_owned();
        self.send(&SupervisedHostCommand::ReplaceRuntime { product_directory })
    }

    /// Asks the running product to re-read its restaged UI and content.
    pub fn reload_assets(&mut self) -> Result<(), String> {
        self.send(&SupervisedHostCommand::ReloadAssets)
    }

    /// Asks the running product to re-admit restaged live content files.
    pub fn reload_content(&mut self, paths: Vec<String>) -> Result<(), String> {
        self.send(&SupervisedHostCommand::ReloadContent { paths })
    }

    fn send(&mut self, command: &SupervisedHostCommand) -> Result<(), String> {
        let frame = encode_supervisor_command(command)?;
        let stdin = self
            .stdin
            .as_mut()
            .ok_or("RUSTY_DEV_CHILD_COMMAND: supervised child stdin was unavailable")?;
        stdin
            .write_all(&frame)
            .and_then(|_| stdin.flush())
            .map_err(|error| format!("RUSTY_DEV_CHILD_COMMAND: could not send command: {error}"))
    }
}

/// The commands the long-lived `rusty dev` shell accepts after startup. They
/// carry no generic method name, options bag, or compatibility negotiation:
/// successful staging either replaces exactly one C# runtime incarnation with
/// the next staged Product directory, or reloads restaged UI, bundles and
/// live loose content files into the running one.
#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum SupervisedHostCommand {
    #[serde(rename_all = "camelCase")]
    ReplaceRuntime {
        product_directory: String,
    },
    ReloadAssets,
    ReloadContent {
        paths: Vec<String>,
    },
}

fn encode_supervisor_command(command: &SupervisedHostCommand) -> Result<Vec<u8>, String> {
    let payload = serde_json::to_vec(command).map_err(|error| {
        format!("RUSTY_DEV_CHILD_COMMAND: command could not be encoded: {error}")
    })?;
    let length = u32::try_from(payload.len())
        .map_err(|_| "RUSTY_DEV_CHILD_COMMAND: command length cannot be represented".to_owned())?;
    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&length.to_le_bytes());
    frame.extend_from_slice(&payload);
    Ok(frame)
}

fn supervised_host_arguments(
    product: &Path,
    persistence_root: &Path,
    runtime_instance_id: u64,
    options: &DevOptions,
) -> Result<Vec<String>, String> {
    let mut arguments = vec![
        "--product".to_owned(),
        product
            .to_str()
            .ok_or("RUSTY_DEV_STAGE: staged product path must be UTF-8")?
            .to_owned(),
        "--loader".to_owned(),
        "coreclr".to_owned(),
        "--supervised".to_owned(),
        "--runtime-instance-id".to_owned(),
        runtime_instance_id.to_string(),
        "--persistence-root".to_owned(),
        persistence_root
            .to_str()
            .ok_or("RUSTY_DEV_PERSISTENCE: persistence root path must be UTF-8")?
            .to_owned(),
    ];
    if options.headless {
        arguments.push("--headless".to_owned());
    }
    let path = |path: &Path, what: &str| {
        path.to_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("RUSTY_DEV_ARGUMENT: the {what} path must be UTF-8"))
    };
    if let Some(chromium) = &options.chromium {
        arguments.extend(["--chromium".to_owned(), path(chromium, "--chromium")?]);
    }
    for switch in &options.cef_switches {
        arguments.extend(["--cef-switch".to_owned(), switch.clone()]);
    }
    if let Some(window_ui) = &options.window_ui {
        arguments.extend(["--window-ui".to_owned(), window_ui.clone()]);
    }
    for preference in &options.servo_preferences {
        arguments.extend(["--servo-pref".to_owned(), preference.clone()]);
    }
    for (option, folder) in [("--record", &options.record), ("--replay", &options.replay)] {
        if let Some(folder) = folder {
            arguments.extend([option.to_owned(), path(&absolute(folder)?, option)?]);
        }
    }
    if let Some(rate) = &options.replay_rate {
        arguments.extend(["--replay-rate".to_owned(), rate.clone()]);
    }
    if let Some(log) = &options.diagnostics_log {
        let log = absolute(log)?;
        arguments.extend([
            "--diagnostics-log".to_owned(),
            path(&log, "--diagnostics-log")?,
        ]);
    }
    Ok(arguments)
}

/// The process ID (at least 1) plus a per-process ordinal: nonzero, as the
/// host requires.
fn next_supervised_runtime_instance_id() -> u64 {
    let ordinal = NEXT_SUPERVISED_RUNTIME_INSTANCE_ID.fetch_add(1, Ordering::Relaxed);
    u64::from(std::process::id()).max(1) + ordinal
}

/// Whether the host ended because the player closed its window or the product
/// asked to end, and if so reports the stop. It is an ordinary stop: no
/// restart, and like `rusty dev stop` no session record.
pub fn product_stopped(status: ExitStatus) -> bool {
    let stopped = status.code() == Some(HOST_PRODUCT_STOPPED_EXIT_CODE);
    if stopped {
        diagnostic(
            "stopped",
            serde_json::json!({ "reason": "product-stopped" }),
        );
    }
    stopped
}

/// Why this machine cannot load `host`, in the system loader's own words, or
/// `None` when it can. A missing library or a glibc older than the pair's
/// build machine stops every start before `main`, so `--version`, which only
/// prints, fails the same way.
pub fn load_failure(host: &Path) -> Option<String> {
    let output = match Command::new(host)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
    {
        Ok(output) if output.status.success() => return None,
        Ok(output) => output,
        Err(error) => return Some(error.to_string()),
    };
    let said = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    Some(if said.is_empty() {
        format!(
            "`{} --version` ended with {}",
            host.display(),
            output.status
        )
    } else {
        said
    })
}

/// SIGTERM, then SIGKILL after `grace`; reaps `child` either way.
fn terminate(child: &mut Child, grace: Duration) {
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let deadline = Instant::now() + grace;
        while Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(25));
        }
    }
    #[cfg(not(unix))]
    let _ = grace;
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::{
        arguments::{dev_options, Arguments, CommandName},
        stage_properties,
    };

    /// The poll loop and both restage checks stop on the host's
    /// product-stopped code; any other exit is left to them.
    #[cfg(unix)]
    #[test]
    fn only_the_product_stopped_code_is_a_product_stop() {
        use std::os::unix::process::ExitStatusExt;
        let exited = |code: i32| std::process::ExitStatus::from_raw(code << 8);
        assert!(super::product_stopped(exited(
            super::HOST_PRODUCT_STOPPED_EXIT_CODE
        )));
        for code in [0, 1, super::HOST_BIND_FAILURE_EXIT_CODE] {
            assert!(!super::product_stopped(exited(code)), "{code}");
        }
        // Killed by SIGKILL: no code at all.
        assert!(!super::product_stopped(std::process::ExitStatus::from_raw(
            9
        )));
    }

    #[test]
    fn crash_budget_restarts_once_then_pauses_for_the_same_artifact() {
        let mut budget = CrashBudget::new(2);
        assert_eq!(
            budget.record_unexpected_exit(),
            CrashBudgetDecision::Restart {
                backoff: UNEXPECTED_EXIT_RESTART_BACKOFF
            }
        );
        assert_eq!(
            budget.record_unexpected_exit(),
            CrashBudgetDecision::PausedFault
        );
        assert_eq!(budget.unexpected_exit_count(), 2);
    }

    #[test]
    fn successful_restage_resets_a_paused_crash_budget() {
        let mut budget = CrashBudget::new(2);
        let _ = budget.record_unexpected_exit();
        assert_eq!(
            budget.record_unexpected_exit(),
            CrashBudgetDecision::PausedFault
        );
        budget.reset_after_successful_restage();
        assert_eq!(budget.unexpected_exit_count(), 0);
        assert!(matches!(
            budget.record_unexpected_exit(),
            CrashBudgetDecision::Restart { .. }
        ));
    }

    #[test]
    fn headless_option_reaches_the_supervised_host() {
        let arguments = Arguments::parse(
            ["dev", "--project", "Product.csproj", "--headless"].map(str::to_owned),
        )
        .expect("headless options");
        let CommandName::Dev(options) = arguments.command else {
            panic!("dev command");
        };
        assert!(options.headless);
        let host = supervised_host_arguments(
            Path::new("/product"),
            Path::new("/persistence"),
            7,
            &options,
        )
        .expect("host arguments");
        assert!(host.iter().any(|argument| argument == "--headless"));
    }

    #[test]
    fn output_options_stage_and_launch_options_reach_the_host() {
        let options = dev_options(&[
            "--output",
            "window",
            "--audio-output",
            "device-required",
            "--headless",
            "--chromium",
            "/usr/bin/chromium",
            "--cef-switch",
            "remote-debugging-port=9333",
            "--window-ui",
            "servo",
            "--servo-pref",
            "dom_webgl2_enabled=false",
            "--diagnostics-log",
            "/logs/diagnostics.ndjson",
            "--replay",
            "/takes/one",
            "--replay-rate",
            "max",
        ]);
        let properties = stage_properties(&options).expect("staging properties");

        assert!(properties.contains(&"-p:RustyEngineProductContentSource=true".to_owned()));
        assert!(properties.contains(&"-p:RustyEngineProductRenderOutput=window".to_owned()));
        assert!(properties.contains(&"-p:RustyEngineProductAudioOutput=device-required".to_owned()));
        let host = supervised_host_arguments(
            Path::new("/product"),
            Path::new("/persistence"),
            7,
            &options,
        )
        .expect("host arguments");
        for pair in [
            ["--chromium", "/usr/bin/chromium"],
            ["--cef-switch", "remote-debugging-port=9333"],
            ["--window-ui", "servo"],
            ["--servo-pref", "dom_webgl2_enabled=false"],
            ["--diagnostics-log", "/logs/diagnostics.ndjson"],
            ["--replay", "/takes/one"],
            ["--replay-rate", "max"],
        ] {
            assert!(host.windows(2).any(|window| window == pair), "{pair:?}");
        }
        assert!(Arguments::parse(
            ["dev", "--project", "P.csproj", "--output", "tv"].map(str::to_owned)
        )
        .is_err());
        assert!(Arguments::parse(
            ["dev", "--project", "P.csproj", "--window-ui", "gecko"].map(str::to_owned)
        )
        .is_err());
        assert!(Arguments::parse(
            ["dev", "--project", "P.csproj", "--chromium", "/c"].map(str::to_owned)
        )
        .is_err());
    }

    #[test]
    fn supervised_host_arguments_include_distinct_stable_runtime_roots() {
        let arguments = supervised_host_arguments(
            Path::new("/workspace/Product/obj/RustyEngineProduct"),
            Path::new("/workspace/Product/.runtime/persistence"),
            41,
            &dev_options(&[]),
        )
        .expect("supervised host arguments");

        let expected = [
            "--product",
            "/workspace/Product/obj/RustyEngineProduct",
            "--loader",
            "coreclr",
            "--supervised",
            "--runtime-instance-id",
            "41",
            "--persistence-root",
            "/workspace/Product/.runtime/persistence",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
        assert_eq!(arguments, expected);
    }

    #[test]
    fn restage_encodes_the_one_bounded_runtime_replacement_command() {
        let frame = encode_supervisor_command(&SupervisedHostCommand::ReplaceRuntime {
            product_directory: "/workspace/Product/obj/RustyEngineProduct".to_owned(),
        })
        .expect("replacement frame");

        let length = u32::from_le_bytes(frame[..4].try_into().expect("frame prefix")) as usize;
        assert_eq!(length, frame.len() - 4);
        let payload: Value = serde_json::from_slice(&frame[4..]).expect("replacement payload");
        assert_eq!(
            payload,
            serde_json::json!({
                "kind": "replace-runtime",
                "productDirectory": "/workspace/Product/obj/RustyEngineProduct",
            })
        );
    }

    #[test]
    fn asset_reload_encodes_a_bare_command() {
        let frame =
            encode_supervisor_command(&SupervisedHostCommand::ReloadAssets).expect("reload frame");
        let payload: Value = serde_json::from_slice(&frame[4..]).expect("reload payload");
        assert_eq!(payload, serde_json::json!({ "kind": "reload-assets" }));
    }

    #[test]
    fn content_reload_names_its_paths() {
        let frame = encode_supervisor_command(&SupervisedHostCommand::ReloadContent {
            paths: vec!["tuning/a.json".to_owned()],
        })
        .expect("reload frame");
        let payload: Value = serde_json::from_slice(&frame[4..]).expect("reload payload");
        assert_eq!(
            payload,
            serde_json::json!({ "kind": "reload-content", "paths": ["tuning/a.json"] })
        );
    }
}
