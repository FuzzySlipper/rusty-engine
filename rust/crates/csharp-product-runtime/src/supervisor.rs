//! Signal-owning supervisor for packaged product launches.
//!
//! This process binds the product listener and keeps terminal signals. The
//! runtime (the selected loader, Engine, product and browser I/O) is one child process in
//! its own process group that serves that listener directly; nothing is
//! relayed. The supervisor owns the `rusty dev` replacement contract, the one
//! automatic restart, the failure pause and headless browser launch.

use std::{
    env,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use product_host_contracts::ProductHostLog;

use crate::{
    browser_url, headless_browser, install_termination_signal_hook,
    platform::{self, RawListener},
    Arguments, ProductLoader, RELOAD_ASSETS_COMMAND, RELOAD_CONTENT_COMMAND,
};

/// A runtime that cannot finish product disposal is terminated.
const RUNTIME_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// The runtime prints this once its product is loaded, then waits for
/// [`SERVE_COMMAND`] on stdin before it accepts from the shared listener.
pub(crate) const RUNTIME_READY_LINE: &str = "RUSTY_RUNTIME ready";
pub(crate) const SERVE_COMMAND: &str = "serve";
/// The exit code of a host that could not bind its port. `rusty dev` reads it
/// as a configuration error: restarting cannot help, so it stops at once.
pub(crate) const BIND_FAILURE_EXIT_CODE: i32 = 78;

/// `rusty dev` writes commands over stdin after each restage: a new Product
/// directory replaces the runtime, restaged UI or bundle content is reloaded
/// into it, and restaged live loose content files (content-root-relative) are
/// re-admitted in it. EOF is a clean stop. Browser input cannot reach it.
#[derive(Debug, serde::Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum SupervisorCommand {
    ReplaceRuntime { product_directory: PathBuf },
    ReloadAssets,
    ReloadContent { paths: Vec<String> },
}

pub(crate) fn run(args: Arguments) -> Result<std::process::ExitCode, String> {
    let termination = install_termination_signal_hook();
    let diagnostics = ProductHostLog::new(args.log_config()).map_err(|error| error.to_string())?;
    let listener = match TcpListener::bind(SocketAddr::from((args.bind_host(), args.port()))) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!(
                "PRODUCT_HOST_BIND: {error}{}",
                ephemeral_port_hint(args.port())
            );
            std::process::exit(BIND_FAILURE_EXIT_CODE);
        }
    };
    let launch = RuntimeLaunch {
        executable: env::current_exe().map_err(|error| error.to_string())?,
        listener: platform::shared_listener(&listener)?,
        product_directory: args.product_path.clone().ok_or(
            "PRODUCT_HOST_SUPERVISOR: a packaged --product directory or container is required",
        )?,
        loader: args.loader,
        next_runtime_instance_id: args
            .runtime_instance_id
            .ok_or("PRODUCT_HOST_SUPERVISOR: the runtime incarnation was not allocated")?
            .value(),
        persistence_root: args.persistence_root.clone(),
        forwarded: args.runtime_forwarded_arguments()?,
    };
    supervise(
        launch,
        &listener,
        &termination,
        &diagnostics,
        args.supervised.then(read_supervisor_commands),
        args.replay.is_some(),
        args.headless.then_some(args.chromium.as_deref()),
    )
}

/// Runs runtimes from `launch` on `listener` until the host stops.
/// `commands` come from the one who supervises this host, if anyone does.
/// `headless` holds the `--chromium` choice when a headless page is opened.
fn supervise(
    mut launch: RuntimeLaunch,
    listener: &TcpListener,
    termination: &AtomicBool,
    diagnostics: &ProductHostLog,
    commands: Option<mpsc::Receiver<Result<SupervisorCommand, String>>>,
    replay: bool,
    headless: Option<Option<&Path>>,
) -> Result<std::process::ExitCode, String> {
    let address = listener
        .local_addr()
        .map_err(|error| format!("PRODUCT_HOST_ADDRESS: {error}"))?;
    let unavailable = Unavailable::start(
        listener
            .try_clone()
            .map_err(|error| format!("PRODUCT_HOST_BIND: {error}"))?,
    )?;
    let mut runtime = Some(launch.start(&unavailable)?);
    // Until the first runtime serves, a failed start stops the supervisor.
    // Later ones, and any restaged Product, pause for a restage instead.
    let mut initial_start = true;
    let mut headless_browser = None;
    // One automatic recovery attempt is intentionally small. A repeated
    // failure pauses until source restaging supplies a new product; no
    // request is replayed in either case. A recording that ran into its crash
    // would only run into it again.
    let mut automatic_restart_used = replay;
    let mut reported = None;
    let reason = loop {
        // `rusty dev` records the process groups to signal if it must force
        // a stop; they change when the runtime restarts or the browser opens.
        let processes = (
            runtime.as_ref().map(|runtime| runtime.child.id()),
            headless_browser
                .as_ref()
                .map(headless_browser::HeadlessBrowser::id),
        );
        if reported != Some(processes) {
            report_processes(processes);
            reported = Some(processes);
        }
        if termination.load(Ordering::Relaxed) {
            break "termination-signal";
        }
        if let Some(starting) = runtime.as_mut().filter(|runtime| !runtime.serving) {
            // A starting runtime is polled here, so signals, stdin EOF and
            // restages below still reach the supervisor while it loads.
            if let Err(error) = starting.poll_startup(&unavailable) {
                runtime = None;
                if initial_start {
                    return Err(error);
                }
                publish_supervisor_diagnostic(diagnostics, "PRODUCT_HOST_RUNTIME_START", &error);
                pause(
                    diagnostics,
                    &unavailable,
                    "the runtime could not start; waiting for source restage",
                );
                automatic_restart_used = true;
            } else if starting.serving {
                initial_start = false;
                if let Some(chromium) = headless.filter(|_| headless_browser.is_none()) {
                    headless_browser = Some(headless_browser::HeadlessBrowser::launch(
                        &browser_url(address),
                        chromium,
                    )?);
                }
            }
        } else if let Some(status) = runtime.as_mut().and_then(RuntimeProcess::exited) {
            runtime = None;
            // The player closed the window or the product asked to end.
            if status.code() == Some(i32::from(crate::PRODUCT_STOPPED_EXIT_CODE)) {
                break "product-stopped";
            }
            let detail = format!("runtime exited unexpectedly ({status})");
            publish_supervisor_diagnostic(diagnostics, "PRODUCT_HOST_RUNTIME_EXIT", &detail);
            if commands.is_none() {
                unavailable.stop();
                if let Some(browser) = headless_browser {
                    let _ = browser.shutdown();
                }
                return Err(format!(
                    "PRODUCT_HOST_RUNTIME_EXIT: {detail}; stopping the host"
                ));
            }
            if automatic_restart_used {
                pause(
                    diagnostics,
                    &unavailable,
                    "the runtime ended unexpectedly; waiting for source restage",
                );
            } else {
                automatic_restart_used = true;
                runtime = start_or_pause(&mut launch, &unavailable, diagnostics);
            }
        }
        // Nothing reopens the page, so a browser that ends, during startup
        // or later, stops the host like an unsupervised runtime exit.
        if let Some(status) = headless_browser
            .as_mut()
            .and_then(headless_browser::HeadlessBrowser::exited)
        {
            let detail = format!("the headless browser exited ({status})");
            publish_supervisor_diagnostic(diagnostics, "RUSTY_HEADLESS_BROWSER_EXIT", &detail);
            unavailable.stop();
            if let Some(runtime) = runtime {
                let _ = runtime.stop();
            }
            if let Some(browser) = headless_browser {
                let _ = browser.shutdown();
            }
            return Err(format!(
                "RUSTY_HEADLESS_BROWSER_EXIT: {detail}; stopping the host"
            ));
        }
        let Some(commands) = &commands else {
            thread::sleep(POLL_INTERVAL);
            continue;
        };
        match commands.recv_timeout(POLL_INTERVAL) {
            Ok(Ok(SupervisorCommand::ReplaceRuntime { product_directory })) => {
                if !product_directory.is_absolute() {
                    publish_supervisor_diagnostic(
                        diagnostics,
                        "PRODUCT_HOST_SUPERVISOR_REPLACE",
                        "productDirectory must be absolute",
                    );
                    continue;
                }
                automatic_restart_used = replay;
                initial_start = false;
                if let Some(previous) = runtime.take() {
                    if let Err(error) = previous.stop() {
                        publish_supervisor_diagnostic(
                            diagnostics,
                            "PRODUCT_HOST_RUNTIME_STOP",
                            &error,
                        );
                    }
                }
                launch.product_directory = product_directory;
                runtime = start_or_pause(&mut launch, &unavailable, diagnostics);
                if runtime.is_none() {
                    automatic_restart_used = true;
                }
            }
            // A paused or restarting runtime loads the staged assets when it
            // starts, so there is nothing to forward.
            Ok(Ok(SupervisorCommand::ReloadAssets)) => {
                if let Some(Err(error)) = runtime.as_mut().map(RuntimeProcess::reload_assets) {
                    publish_supervisor_diagnostic(diagnostics, "PRODUCT_HOST_ASSET_RELOAD", &error);
                }
            }
            Ok(Ok(SupervisorCommand::ReloadContent { paths })) => {
                if let Some(Err(error)) = runtime
                    .as_mut()
                    .map(|runtime| runtime.reload_content(paths))
                {
                    publish_supervisor_diagnostic(
                        diagnostics,
                        "PRODUCT_HOST_CONTENT_RELOAD",
                        &error,
                    );
                }
            }
            Ok(Err(error)) if error == SUPERVISOR_EOF => break "supervisor-stdin-closed",
            Ok(Err(error)) => {
                publish_supervisor_diagnostic(
                    diagnostics,
                    "PRODUCT_HOST_SUPERVISOR_CONTROL",
                    &error,
                );
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break "supervisor-stdin-closed",
        }
    };
    unavailable.stop();
    let browser_shutdown = headless_browser
        .map(headless_browser::HeadlessBrowser::shutdown)
        .unwrap_or(Ok(()));
    let runtime_shutdown = runtime.map(RuntimeProcess::stop).unwrap_or(Ok(()));
    crate::print_line(&format!("RUSTY_HOST shutdown={{\"reason\":\"{reason}\"}}"));
    diagnostics.flush();
    browser_shutdown?;
    runtime_shutdown?;
    // `rusty dev` reads the same code, so it stops rather than restarting.
    Ok(if reason == "product-stopped" && commands.is_some() {
        std::process::ExitCode::from(crate::PRODUCT_STOPPED_EXIT_CODE)
    } else {
        std::process::ExitCode::SUCCESS
    })
}

/// Why a port can be taken with nothing listening on it: the kernel lends
/// ports in its ephemeral range to outgoing connections.
fn ephemeral_port_hint(port: u16) -> String {
    match ephemeral_port_range() {
        Some((low, high)) if (low..=high).contains(&port) => format!(
            "; port {port} is in this machine's ephemeral range {low}-{high}, which outgoing \
             connections borrow, so it can be taken with nothing listening. Omit --port (any \
             free port) or choose one outside that range"
        ),
        _ => String::new(),
    }
}

fn ephemeral_port_range() -> Option<(u16, u16)> {
    let range = std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range").ok()?;
    let mut bounds = range.split_whitespace().map(str::parse::<u16>);
    Some((bounds.next()?.ok()?, bounds.next()?.ok()?))
}

/// The runtime and browser each lead their own process group, so their pid
/// is the group id. `rusty dev` reads this line.
fn report_processes((runtime, browser): (Option<u32>, Option<u32>)) {
    crate::print_line(&format!(
        "RUSTY_HOST processes={}",
        serde_json::json!({ "runtime": runtime, "browser": browser })
    ));
}

fn start_or_pause(
    launch: &mut RuntimeLaunch,
    unavailable: &Unavailable,
    diagnostics: &ProductHostLog,
) -> Option<RuntimeProcess> {
    match launch.start(unavailable) {
        Ok(runtime) => Some(runtime),
        Err(error) => {
            publish_supervisor_diagnostic(diagnostics, "PRODUCT_HOST_RUNTIME_START", &error);
            pause(
                diagnostics,
                unavailable,
                "the runtime could not start; waiting for source restage",
            );
            None
        }
    }
}

fn pause(diagnostics: &ProductHostLog, unavailable: &Unavailable, reason: &str) {
    publish_supervisor_diagnostic(diagnostics, "PRODUCT_HOST_RUNTIME_PAUSED", reason);
    unavailable.answer(reason);
}

fn publish_supervisor_diagnostic(diagnostics: &ProductHostLog, code: &str, message: &str) {
    crate::publish_host_diagnostic(diagnostics, "supervisor", code, message);
}

const SUPERVISOR_EOF: &str = "PRODUCT_HOST_SUPERVISOR_EOF: supervisor stdin closed";

fn read_supervisor_commands() -> mpsc::Receiver<Result<SupervisorCommand, String>> {
    let (commands, received) = mpsc::sync_channel(4);
    thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        loop {
            let command = read_supervisor_frame(&mut input);
            let stop = command.is_err();
            if commands.send(command).is_err() || stop {
                return;
            }
        }
    });
    received
}

/// One command: a little-endian `u32` length followed by that many JSON bytes.
fn read_supervisor_frame(input: &mut impl Read) -> Result<SupervisorCommand, String> {
    let mut prefix = [0_u8; 4];
    if let Err(error) = input.read_exact(&mut prefix) {
        return Err(if error.kind() == std::io::ErrorKind::UnexpectedEof {
            SUPERVISOR_EOF.to_owned()
        } else {
            format!("PRODUCT_HOST_SUPERVISOR_READ: {error}")
        });
    }
    let mut bytes = vec![0_u8; u32::from_le_bytes(prefix) as usize];
    input
        .read_exact(&mut bytes)
        .map_err(|_| SUPERVISOR_EOF.to_owned())?;
    serde_json::from_slice(&bytes)
        .map_err(|_| "PRODUCT_HOST_SUPERVISOR_DECODE: command is not a closed envelope".to_owned())
}

struct RuntimeLaunch {
    executable: PathBuf,
    listener: RawListener,
    product_directory: PathBuf,
    loader: ProductLoader,
    next_runtime_instance_id: u64,
    persistence_root: Option<PathBuf>,
    /// Launch options the runtime process applies itself (Chromium for the
    /// window, the diagnostics file).
    forwarded: Vec<String>,
}

impl RuntimeLaunch {
    /// Spawns one runtime incarnation. Requests are answered with 503 while
    /// it loads; [`RuntimeProcess::poll_startup`] hands it the listener.
    fn start(&mut self, unavailable: &Unavailable) -> Result<RuntimeProcess, String> {
        unavailable.answer("the runtime is starting");
        let runtime_instance_id = self.next_runtime_instance_id;
        self.next_runtime_instance_id = runtime_instance_id.saturating_add(1).max(1);
        let arguments = self.runtime_arguments(runtime_instance_id)?;
        RuntimeProcess::spawn(&self.executable, &arguments, self.listener)
    }

    fn runtime_arguments(&self, runtime_instance_id: u64) -> Result<Vec<String>, String> {
        let product = self
            .product_directory
            .to_str()
            .ok_or("PRODUCT_HOST_SUPERVISOR: the Product directory path must be UTF-8")?;
        let mut arguments = vec![
            "--product".to_owned(),
            product.to_owned(),
            "--loader".to_owned(),
            self.loader.identifier().to_owned(),
            "--runtime-instance-id".to_owned(),
            runtime_instance_id.to_string(),
            "--serve-listener-fd".to_owned(),
            self.listener.to_string(),
        ];
        if let Some(root) = &self.persistence_root {
            arguments.push("--persistence-root".to_owned());
            arguments.push(path_argument(root)?);
        }
        arguments.extend(self.forwarded.iter().cloned());
        Ok(arguments)
    }
}

fn path_argument(path: &Path) -> Result<String, String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("PRODUCT_HOST_SUPERVISOR: `{}` is not UTF-8", path.display()))
}

/// One runtime incarnation. Its stdin is the control pipe: one `serve`
/// line, any number of `reload-assets` and `reload-content <paths>` lines,
/// then EOF as the clean-stop request.
struct RuntimeProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    ready: mpsc::Receiver<()>,
    serving: bool,
    reload_after_serve: bool,
    content_after_serve: Vec<String>,
}

impl RuntimeProcess {
    fn spawn(
        executable: &Path,
        arguments: &[String],
        listener: RawListener,
    ) -> Result<Self, String> {
        let mut command = Command::new(executable);
        command
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        platform::runtime_command(&mut command, listener);
        let mut child = command
            .spawn()
            .map_err(|error| format!("PRODUCT_HOST_RUNTIME_SPAWN: {error}"))?;
        let stdout = child.stdout.take().expect("piped runtime stdout");
        let (ready, ready_rx) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if line == RUNTIME_READY_LINE {
                    let _ = ready.send(());
                } else {
                    crate::print_line(&line);
                }
            }
        });
        Ok(Self {
            stdin: child.stdin.take(),
            child,
            ready: ready_rx,
            serving: false,
            reload_after_serve: false,
            content_after_serve: Vec::new(),
        })
    }

    /// Checks a starting runtime once. When it reports ready, the supervisor
    /// stops answering before the runtime accepts, so the two processes never
    /// accept from the listener at once.
    fn poll_startup(&mut self, unavailable: &Unavailable) -> Result<(), String> {
        if self.ready.try_recv().is_ok() {
            unavailable.suspend();
            self.serve()?;
            self.serving = true;
            if self.reload_after_serve {
                self.reload_assets()?;
            }
            let content = std::mem::take(&mut self.content_after_serve);
            if !content.is_empty() {
                self.reload_content(content)?;
            }
            return Ok(());
        }
        if let Some(status) = self.exited() {
            return Err(format!(
                "PRODUCT_HOST_RUNTIME_EXIT: the runtime exited during startup ({status})"
            ));
        }
        Ok(())
    }

    fn serve(&mut self) -> Result<(), String> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or("PRODUCT_HOST_RUNTIME_SERVE: runtime stdin is closed")?;
        writeln!(stdin, "{SERVE_COMMAND}")
            .and_then(|_| stdin.flush())
            .map_err(|error| format!("PRODUCT_HOST_RUNTIME_SERVE: {error}"))
    }

    /// A starting runtime reads only `serve` first, and may already have read
    /// the previous assets; it gets the reload right after `serve`.
    fn reload_assets(&mut self) -> Result<(), String> {
        if !self.serving {
            self.reload_after_serve = true;
            return Ok(());
        }
        let stdin = self
            .stdin
            .as_mut()
            .ok_or("PRODUCT_HOST_ASSET_RELOAD: runtime stdin is closed")?;
        writeln!(stdin, "{RELOAD_ASSETS_COMMAND}")
            .and_then(|_| stdin.flush())
            .map_err(|error| format!("PRODUCT_HOST_ASSET_RELOAD: {error}"))
    }

    /// A starting runtime may already have read the previous files; it gets
    /// them right after `serve`.
    fn reload_content(&mut self, paths: Vec<String>) -> Result<(), String> {
        if !self.serving {
            self.content_after_serve.extend(paths);
            return Ok(());
        }
        let stdin = self
            .stdin
            .as_mut()
            .ok_or("PRODUCT_HOST_CONTENT_RELOAD: runtime stdin is closed")?;
        let paths = serde_json::to_string(&paths)
            .map_err(|error| format!("PRODUCT_HOST_CONTENT_RELOAD: {error}"))?;
        writeln!(stdin, "{RELOAD_CONTENT_COMMAND} {paths}")
            .and_then(|_| stdin.flush())
            .map_err(|error| format!("PRODUCT_HOST_CONTENT_RELOAD: {error}"))
    }

    fn exited(&mut self) -> Option<ExitStatus> {
        self.child.try_wait().ok().flatten()
    }

    /// Closes stdin, the clean-stop request, and waits for product disposal.
    fn stop(mut self) -> Result<(), String> {
        drop(self.stdin.take());
        let deadline = Instant::now() + RUNTIME_SHUTDOWN_TIMEOUT;
        loop {
            if let Some(status) = self.exited() {
                return if status.success() {
                    Ok(())
                } else {
                    Err(format!(
                        "PRODUCT_HOST_RUNTIME_EXIT: the runtime exited with {status}"
                    ))
                };
            }
            if Instant::now() >= deadline {
                self.kill();
                return Err(
                    "PRODUCT_HOST_RUNTIME_SHUTDOWN_TIMEOUT: the runtime did not dispose within 10 seconds"
                        .to_owned(),
                );
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn kill(&mut self) {
        if self.exited().is_some() {
            return;
        }
        platform::kill_runtime(&mut self.child);
        let _ = self.child.wait();
    }
}

impl Drop for RuntimeProcess {
    fn drop(&mut self) {
        self.kill();
        platform::runtime_ended(self.child.id());
    }
}

/// Answers requests while no runtime is serving the shared listener, so
/// browsers get a prompt 503 instead of waiting in the listen backlog.
struct Unavailable {
    reason: Arc<Mutex<String>>,
    answering: Arc<AtomicBool>,
    /// Held across one poll and accept; `suspend` takes it to know that no
    /// accept is in progress. The answer path never waits for it.
    accepting: Arc<Mutex<()>>,
    stopped: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Unavailable {
    fn start(listener: TcpListener) -> Result<Self, String> {
        let reason = Arc::new(Mutex::new(String::new()));
        let answering = Arc::new(AtomicBool::new(false));
        let accepting = Arc::new(Mutex::new(()));
        let stopped = Arc::new(AtomicBool::new(false));
        let thread = {
            let reason = Arc::clone(&reason);
            let answering = Arc::clone(&answering);
            let accepting = Arc::clone(&accepting);
            let stopped = Arc::clone(&stopped);
            thread::Builder::new()
                .name("rusty-supervisor-unavailable".to_owned())
                .spawn(move || {
                    while !stopped.load(Ordering::Acquire) {
                        if !answering.load(Ordering::Acquire) {
                            thread::sleep(POLL_INTERVAL);
                            continue;
                        }
                        let _accepting =
                            accepting.lock().unwrap_or_else(|error| error.into_inner());
                        if !answering.load(Ordering::Acquire) {
                            continue;
                        }
                        if platform::wait_readable(&listener, 100) {
                            if let Ok((stream, _)) = listener.accept() {
                                let current = reason
                                    .lock()
                                    .unwrap_or_else(|error| error.into_inner())
                                    .clone();
                                thread::spawn(move || answer_unavailable(stream, &current));
                            }
                        }
                    }
                })
                .map_err(|error| format!("PRODUCT_HOST_SUPERVISOR_THREAD: {error}"))?
        };
        Ok(Self {
            reason,
            answering,
            accepting,
            stopped,
            thread: Some(thread),
        })
    }

    fn answer(&self, reason: &str) {
        *self
            .reason
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = reason.to_owned();
        self.answering.store(true, Ordering::Release);
    }

    /// Returns once no accept is in progress, so a runtime can take over.
    /// With `answering` cleared the thread does not take the lock again, so
    /// this waits at most one poll interval.
    fn suspend(&self) {
        self.answering.store(false, Ordering::Release);
        drop(
            self.accepting
                .lock()
                .unwrap_or_else(|error| error.into_inner()),
        );
    }

    fn stop(&self) {
        self.suspend();
        self.stopped.store(true, Ordering::Release);
    }
}

impl Drop for Unavailable {
    fn drop(&mut self) {
        self.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn answer_unavailable(mut stream: TcpStream, reason: &str) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
    let mut head = Vec::new();
    let mut buffer = [0_u8; 1024];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") && head.len() < 16 * 1024 {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(count) => head.extend_from_slice(&buffer[..count]),
        }
    }
    let navigation = String::from_utf8_lossy(&head)
        .lines()
        .any(|line| line.to_ascii_lowercase().starts_with("accept:") && line.contains("text/html"));
    let (content_type, body) = if navigation {
        (
            "text/html; charset=utf-8",
            format!(
                "<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"refresh\" content=\"1\"><title>Runtime unavailable</title><p>{}</p>",
                escape_html(reason)
            ),
        )
    } else {
        (
            "application/json",
            serde_json::json!({
                "accepted": false,
                "error": { "code": "PRODUCT_HOST_RUNTIME_UNAVAILABLE", "diagnostic": reason },
            })
            .to_string(),
        )
    };
    let response = format!(
        "HTTP/1.1 503 Service Unavailable\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nRetry-After: 1\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supervisor_frames_decode_replacement_and_report_eof() {
        let mut frame = Vec::new();
        for body in [
            br#"{"kind":"replace-runtime","productDirectory":"/tmp/product"}"#.as_slice(),
            br#"{"kind":"reload-assets"}"#.as_slice(),
            br#"{"kind":"reload-content","paths":["tuning/a.json"]}"#.as_slice(),
        ] {
            frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
            frame.extend_from_slice(body);
        }
        let mut input = frame.as_slice();
        let Ok(SupervisorCommand::ReplaceRuntime { product_directory }) =
            read_supervisor_frame(&mut input)
        else {
            panic!("expected a replacement");
        };
        assert_eq!(product_directory, PathBuf::from("/tmp/product"));
        assert!(matches!(
            read_supervisor_frame(&mut input),
            Ok(SupervisorCommand::ReloadAssets)
        ));
        let Ok(SupervisorCommand::ReloadContent { paths }) = read_supervisor_frame(&mut input)
        else {
            panic!("expected a content reload");
        };
        assert_eq!(paths, ["tuning/a.json"]);
        assert_eq!(
            read_supervisor_frame(&mut input).unwrap_err(),
            SUPERVISOR_EOF
        );
    }

    #[test]
    fn a_bind_failure_inside_the_ephemeral_range_says_why() {
        let Some((low, high)) = ephemeral_port_range() else {
            return;
        };
        assert!(ephemeral_port_hint(low).contains("ephemeral range"));
        assert!(ephemeral_port_hint(high).contains("Omit --port"));
        if low > 1 {
            assert_eq!(ephemeral_port_hint(low - 1), "");
        }
    }

    #[test]
    fn runtime_launch_forwards_the_selected_loader_and_launch_options() {
        for loader in [ProductLoader::NativeAot, ProductLoader::CoreClr] {
            let launch = RuntimeLaunch {
                executable: PathBuf::from("/runtime/rusty-product-host"),
                listener: 3,
                product_directory: PathBuf::from("/tmp/product"),
                loader,
                next_runtime_instance_id: 7,
                persistence_root: None,
                forwarded: vec![
                    "--cef-switch".to_owned(),
                    "remote-debugging-port=9333".to_owned(),
                ],
            };
            let arguments = launch.runtime_arguments(7).unwrap();
            let selected = arguments
                .iter()
                .position(|argument| argument == "--loader")
                .map(|index| arguments[index + 1].as_str());
            assert_eq!(selected, Some(loader.identifier()));
            assert!(arguments
                .windows(2)
                .any(|pair| pair == ["--cef-switch", "remote-debugging-port=9333"]));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_headless_browser_that_ends_after_launch_stops_the_host() {
        let scripts = tempfile::tempdir().unwrap();
        let script = |name: &str, body: &str| {
            let path = scripts.path().join(name);
            write_program(&path, &format!("#!/bin/sh\n{body}"));
            path
        };
        let runtime_stopped = scripts.path().join("runtime-stopped");
        let profile_record = scripts.path().join("profile");
        // A runtime that serves at once and stops cleanly when stdin closes.
        let runtime = script(
            "runtime",
            &format!(
                "echo '{RUNTIME_READY_LINE}'\ncat >/dev/null\ntouch '{}'\n",
                runtime_stopped.display()
            ),
        );
        // A browser that ends after the startup window a fixed wait watched.
        let chromium = script(
            "chromium",
            &format!(
                "for a in \"$@\"; do case \"$a\" in --user-data-dir=*) \
                 echo \"${{a#--user-data-dir=}}\" >'{}';; esac; done\nsleep 0.3\nexit 1\n",
                profile_record.display()
            ),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let launch = RuntimeLaunch {
            executable: runtime,
            listener: platform::shared_listener(&listener).unwrap(),
            product_directory: PathBuf::from("/tmp/product"),
            loader: ProductLoader::CoreClr,
            next_runtime_instance_id: 1,
            persistence_root: None,
            forwarded: Vec::new(),
        };
        let termination = Arc::new(AtomicBool::new(false));
        let (done, result) = mpsc::channel();
        let supervisor = {
            let termination = Arc::clone(&termination);
            thread::spawn(move || {
                let diagnostics =
                    ProductHostLog::new(product_host_contracts::ProductHostLogConfig::default())
                        .unwrap();
                let _ = done.send(supervise(
                    launch,
                    &listener,
                    &termination,
                    &diagnostics,
                    None,
                    false,
                    Some(Some(&chromium)),
                ));
            })
        };
        // A host that ignores the exit keeps running; stop it to fail.
        let outcome = result.recv_timeout(Duration::from_secs(10));
        if outcome.is_err() {
            termination.store(true, Ordering::Relaxed);
        }
        supervisor.join().unwrap();
        let error = outcome
            .expect("the host kept running after its browser exited")
            .expect_err("the host stopped cleanly instead of reporting the browser exit");
        assert!(error.starts_with("RUSTY_HEADLESS_BROWSER_EXIT"), "{error}");
        assert!(runtime_stopped.exists(), "the runtime was not stopped");
        let profile = std::fs::read_to_string(&profile_record).unwrap();
        assert!(!Path::new(profile.trim_end()).exists(), "profile kept");
    }

    /// Writes a script that can be started at once. Another process puts it in
    /// its place: a child that another test starts meanwhile would hold a file
    /// this one has open to write, and Linux starts none that is.
    #[cfg(unix)]
    fn write_program(path: &Path, body: &str) {
        let text = path.with_extension("txt");
        std::fs::write(&text, body).unwrap();
        let placed = Command::new("install")
            .args(["-m", "755"])
            .args([&text, path])
            .status()
            .unwrap();
        assert!(placed.success());
    }

    /// How often a runtime that serves and then crashes each time was started:
    /// after the host's start, and after a restage. Waits for `expected`.
    #[cfg(unix)]
    fn starts_of_a_crashing_runtime(replay: bool, expected: [usize; 2]) -> [usize; 2] {
        let folder = tempfile::tempdir().unwrap();
        let runtime = folder.path().join("runtime");
        let starts = folder.path().join("starts");
        let body = format!(
            "#!/bin/sh\necho start >>'{}'\necho '{RUNTIME_READY_LINE}'\nsleep 0.2\nexit 1\n",
            starts.display()
        );
        write_program(&runtime, &body);
        let started = |expected: usize| {
            let until = Instant::now() + Duration::from_secs(10);
            let count = || std::fs::read_to_string(&starts).map_or(0, |text| text.lines().count());
            while count() < expected && Instant::now() < until {
                thread::sleep(Duration::from_millis(10));
            }
            // Time enough to crash and be started once too often.
            thread::sleep(Duration::from_secs(1));
            count()
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let launch = RuntimeLaunch {
            executable: runtime.clone(),
            listener: platform::shared_listener(&listener).unwrap(),
            product_directory: PathBuf::from("/tmp/product"),
            loader: ProductLoader::CoreClr,
            next_runtime_instance_id: 1,
            persistence_root: None,
            forwarded: Vec::new(),
        };
        let (commands, received) = mpsc::channel();
        let supervisor = thread::spawn(move || {
            let diagnostics =
                ProductHostLog::new(product_host_contracts::ProductHostLogConfig::default())
                    .unwrap();
            let termination = AtomicBool::new(false);
            supervise(
                launch,
                &listener,
                &termination,
                &diagnostics,
                Some(received),
                replay,
                None,
            )
        });
        let first = started(expected[0]);
        let product_directory = PathBuf::from("/tmp/product");
        let _ = commands.send(Ok(SupervisorCommand::ReplaceRuntime { product_directory }));
        let restaged = started(expected[1]);
        drop(commands);
        let _ = supervisor.join().unwrap().unwrap();
        [first, restaged]
    }

    #[cfg(unix)]
    #[test]
    fn a_crashed_game_starts_once_more_and_a_crashed_replay_only_when_restaged() {
        assert_eq!(starts_of_a_crashing_runtime(false, [2, 4]), [2, 4]);
        assert_eq!(starts_of_a_crashing_runtime(true, [1, 2]), [1, 2]);
    }

    #[test]
    fn answering_and_suspending_do_not_wait_behind_the_responder() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let unavailable = Unavailable::start(listener).unwrap();
        unavailable.answer("the runtime is starting");
        // The responder now repeatedly polls while holding its accept lock.
        thread::sleep(Duration::from_millis(250));
        for _ in 0..20 {
            let started = Instant::now();
            unavailable.answer("the runtime could not start");
            assert!(started.elapsed() < Duration::from_millis(20));
        }
        let started = Instant::now();
        unavailable.suspend();
        assert!(started.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn unavailable_answers_until_suspended() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let unavailable = Unavailable::start(listener.try_clone().unwrap()).unwrap();
        unavailable.answer("the runtime is starting");
        let request = |accept: &str| {
            let mut stream = TcpStream::connect(address).unwrap();
            write!(
                stream,
                "GET / HTTP/1.1\r\nHost: {address}\r\nAccept: {accept}\r\n\r\n"
            )
            .unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            response
        };
        let page = request("text/html");
        assert!(page.starts_with("HTTP/1.1 503"));
        assert!(page.contains("http-equiv=\"refresh\""));
        let api = request("application/json");
        assert!(api.contains("PRODUCT_HOST_RUNTIME_UNAVAILABLE"));
        assert!(api.contains("the runtime is starting"));
        unavailable.suspend();
        // A suspended supervisor leaves connections to the runtime's accept.
        let _pending = TcpStream::connect(address).unwrap();
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let accepted = loop {
            match listener.accept() {
                Ok(_) => break true,
                Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
                Err(_) => break false,
            }
        };
        assert!(accepted, "the suspended supervisor took the connection");
    }
}
