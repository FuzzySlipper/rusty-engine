use std::{
    io::{Read, Write},
    net::{Shutdown, TcpStream},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};

use product_host::{ProductHost, ProductHostBundle, ProductHostBundleEntry, ProductHostConfig};
use product_host_contracts::RuntimePublication;
use product_host_contracts::{
    CanonicalU64, ProductHostDebugCatalog, ProductHostDebugResult, ProductHostInputBatch,
    ProductHostInputResult, ProductHostLifecycleOperation, ProductHostLog,
    ProductHostOperationKind, ProductHostOperationResult, ProductHostRuntime,
    ProductHostRuntimeBinding, ProductHostRuntimeReadout, ProductHostRuntimeReceipt,
    ProductHostRuntimeScheduleState, ProductHostRuntimeState,
};
use runtime_input::RuntimeInputBinding;
use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};

#[derive(Default)]
struct FixtureRuntime {
    recovery_calls: Arc<AtomicUsize>,
    fail_lifecycle: bool,
}

struct ReconnectRuntime {
    started: bool,
    starts: Arc<AtomicUsize>,
    attaches: Arc<AtomicUsize>,
    fail_connect: bool,
    /// How often it is observed once started; without one its time is held.
    interval: Option<Duration>,
    advances: Arc<AtomicUsize>,
}

struct OutputFailureRuntime {
    starts: Arc<AtomicUsize>,
}

struct GatedLifecycleRuntime {
    lifecycle_calls: Arc<AtomicUsize>,
    entered: mpsc::SyncSender<()>,
    release: mpsc::Receiver<()>,
}

impl FixtureRuntime {
    fn binding() -> ProductHostRuntimeBinding {
        ProductHostRuntimeBinding {
            instance_id: CanonicalU64::new(7),
            generation: CanonicalU64::new(1),
            control_revision: CanonicalU64::new(2),
        }
    }

    fn readout() -> ProductHostRuntimeReadout {
        ProductHostRuntimeReadout::new(Self::binding(), ProductHostRuntimeState::Running)
    }

    fn publication_binding() -> RuntimeInputBinding {
        RuntimeInputBinding::new(
            RuntimeInstanceId::new(7),
            RuntimeGeneration::new(1),
            RuntimeControlRevision::new(2),
        )
    }

    fn baseline_publications() -> Vec<RuntimePublication> {
        vec![
            RuntimePublication::binding(Self::publication_binding(), 0),
            RuntimePublication::complete_baseline(Self::publication_binding()),
        ]
    }

    fn operation(
        operation: ProductHostOperationKind,
    ) -> ProductHostRuntimeReceipt<ProductHostOperationResult> {
        ProductHostRuntimeReceipt::new(
            ProductHostOperationResult::accepted(operation, CanonicalU64::new(0), Self::readout()),
            Self::baseline_publications(),
        )
    }
}

impl ReconnectRuntime {
    fn operation(
        &self,
        operation: ProductHostOperationKind,
        baseline: bool,
    ) -> ProductHostRuntimeReceipt<ProductHostOperationResult> {
        let outputs = if baseline {
            FixtureRuntime::baseline_publications()
        } else {
            vec![RuntimePublication::UiProjection(
                runtime_ui::RuntimeUiProjectionEnvelope::new(
                    runtime_ui::RuntimeUiRuntimeBinding::new(
                        RuntimeInstanceId::new(7),
                        RuntimeGeneration::new(1),
                        RuntimeControlRevision::new(2),
                    ),
                    1,
                    1,
                    "hud",
                    "fixture",
                    serde_json::json!({ "tick": true }),
                ),
            )]
        };
        ProductHostRuntimeReceipt::new(
            ProductHostOperationResult::accepted(
                operation,
                CanonicalU64::new(0),
                FixtureRuntime::readout(),
            ),
            outputs,
        )
    }
}

impl ProductHostRuntime for ReconnectRuntime {
    fn realtime_schedule_state(&self) -> ProductHostRuntimeScheduleState {
        match self.interval {
            _ if !self.started => ProductHostRuntimeScheduleState::Created,
            Some(_) => ProductHostRuntimeScheduleState::Running,
            None => ProductHostRuntimeScheduleState::Held,
        }
    }

    fn realtime_schedule_interval(&self) -> Duration {
        self.interval.unwrap_or(Duration::from_millis(1))
    }

    fn connect(
        &mut self,
    ) -> Result<
        ProductHostRuntimeReceipt<ProductHostOperationResult>,
        product_host_contracts::ProductHostRuntimeError,
    > {
        if self.fail_connect {
            return Err(product_host_contracts::ProductHostRuntimeError::new(
                "FIXTURE_CONNECT_TAINTED",
                "fixture start callback escaped after entry",
            ));
        }
        let operation = if self.started {
            self.attaches.fetch_add(1, Ordering::SeqCst);
            ProductHostOperationKind::Connect
        } else {
            self.started = true;
            self.starts.fetch_add(1, Ordering::SeqCst);
            ProductHostOperationKind::Start
        };
        Ok(self.operation(operation, true))
    }

    fn lifecycle(
        &mut self,
        operation: ProductHostLifecycleOperation,
    ) -> Result<
        ProductHostRuntimeReceipt<ProductHostOperationResult>,
        product_host_contracts::ProductHostRuntimeError,
    > {
        Ok(self.operation(operation.operation_kind(), true))
    }

    fn input(
        &mut self,
        batch: ProductHostInputBatch,
    ) -> Result<
        ProductHostRuntimeReceipt<ProductHostInputResult>,
        product_host_contracts::ProductHostRuntimeError,
    > {
        Ok(ProductHostRuntimeReceipt::new(
            ProductHostInputResult::accepted(batch.events().len(), FixtureRuntime::readout()),
            Vec::new(),
        ))
    }

    fn advance_realtime(
        &mut self,
        _observed_time_ns: CanonicalU64,
    ) -> Result<
        ProductHostRuntimeReceipt<ProductHostOperationResult>,
        product_host_contracts::ProductHostRuntimeError,
    > {
        self.advances.fetch_add(1, Ordering::SeqCst);
        Ok(self.operation(ProductHostOperationKind::AdvanceRealtime, false))
    }
}

impl ProductHostRuntime for FixtureRuntime {
    /// Its time is held: a request drives it, and no observation does.
    fn realtime_schedule_state(&self) -> ProductHostRuntimeScheduleState {
        ProductHostRuntimeScheduleState::Held
    }

    fn realtime_schedule_interval(&self) -> Duration {
        Duration::from_millis(1)
    }

    fn lifecycle(
        &mut self,
        operation: ProductHostLifecycleOperation,
    ) -> Result<
        ProductHostRuntimeReceipt<ProductHostOperationResult>,
        product_host_contracts::ProductHostRuntimeError,
    > {
        if self.fail_lifecycle {
            return Err(product_host_contracts::ProductHostRuntimeError::new(
                "FIXTURE_CALLBACK_UNKNOWN",
                "callback effects are unknown",
            ));
        }
        Ok(Self::operation(operation.operation_kind()))
    }

    fn input(
        &mut self,
        batch: ProductHostInputBatch,
    ) -> Result<
        ProductHostRuntimeReceipt<ProductHostInputResult>,
        product_host_contracts::ProductHostRuntimeError,
    > {
        Ok(ProductHostRuntimeReceipt::new(
            ProductHostInputResult::accepted(batch.events().len(), Self::readout()),
            Vec::new(),
        ))
    }

    fn recover_input_overflow(
        &mut self,
    ) -> Result<
        ProductHostRuntimeReceipt<ProductHostOperationResult>,
        product_host_contracts::ProductHostRuntimeError,
    > {
        self.recovery_calls.fetch_add(1, Ordering::SeqCst);
        Ok(Self::operation(ProductHostOperationKind::ReplaceControl))
    }

    fn describe_debug(
        &mut self,
    ) -> Result<
        ProductHostRuntimeReceipt<ProductHostDebugCatalog>,
        product_host_contracts::ProductHostRuntimeError,
    > {
        let catalog = ProductHostDebugCatalog::decode_json(
            br#"{"available":true,"commands":[{"name":"fixture.echo","description":"Echoes a fixture value.","parameters":[{"name":"value","type":"string"}]}]}"#,
        )
        .unwrap();
        Ok(ProductHostRuntimeReceipt::new(catalog, Vec::new()))
    }

    fn execute_debug(
        &mut self,
        command: &str,
    ) -> Result<
        ProductHostRuntimeReceipt<ProductHostDebugResult>,
        product_host_contracts::ProductHostRuntimeError,
    > {
        let result = match command {
            "fixture.fail" => {
                ProductHostDebugResult::new(false, "fixture semantic failure".to_owned())
            }
            "fixture.runtime" => {
                return Err(product_host_contracts::ProductHostRuntimeError::new(
                    "FIXTURE_DEBUG_RUNTIME",
                    "fixture runtime failure",
                ))
            }
            "fixture.large" => ProductHostDebugResult::new(true, "x".repeat(100 * 1024)),
            // The product runtime attaches its readout to a successful command.
            "fixture.readout" => {
                ProductHostDebugResult::new(true, "executed fixture.readout".to_owned())
                    .with_readout(Self::readout())
            }
            _ => ProductHostDebugResult::new(true, format!("executed {command}")),
        };
        Ok(ProductHostRuntimeReceipt::new(result, Vec::new()))
    }

    fn advance_realtime(
        &mut self,
        _observed_time_ns: CanonicalU64,
    ) -> Result<
        ProductHostRuntimeReceipt<ProductHostOperationResult>,
        product_host_contracts::ProductHostRuntimeError,
    > {
        Ok(Self::operation(ProductHostOperationKind::AdvanceRealtime))
    }
}

impl ProductHostRuntime for OutputFailureRuntime {
    /// Its time is held: a request drives it, and no observation does.
    fn realtime_schedule_state(&self) -> ProductHostRuntimeScheduleState {
        ProductHostRuntimeScheduleState::Held
    }

    fn realtime_schedule_interval(&self) -> Duration {
        Duration::from_millis(1)
    }

    fn connect(
        &mut self,
    ) -> Result<
        ProductHostRuntimeReceipt<ProductHostOperationResult>,
        product_host_contracts::ProductHostRuntimeError,
    > {
        Ok(FixtureRuntime::operation(ProductHostOperationKind::Connect))
    }

    fn lifecycle(
        &mut self,
        operation: ProductHostLifecycleOperation,
    ) -> Result<
        ProductHostRuntimeReceipt<ProductHostOperationResult>,
        product_host_contracts::ProductHostRuntimeError,
    > {
        let call = self.starts.fetch_add(1, Ordering::SeqCst);
        if call > 0 {
            return Ok(FixtureRuntime::operation(operation.operation_kind()));
        }
        // This receipt is valid, but its baseline never completes, so it
        // cannot be published. It models publication failure after the
        // authoritative call has been made once.
        Ok(ProductHostRuntimeReceipt::new(
            ProductHostOperationResult::accepted(
                operation.operation_kind(),
                CanonicalU64::new(0),
                FixtureRuntime::readout(),
            ),
            vec![RuntimePublication::binding(
                FixtureRuntime::publication_binding(),
                0,
            )],
        ))
    }

    fn input(
        &mut self,
        batch: ProductHostInputBatch,
    ) -> Result<
        ProductHostRuntimeReceipt<ProductHostInputResult>,
        product_host_contracts::ProductHostRuntimeError,
    > {
        Ok(ProductHostRuntimeReceipt::new(
            ProductHostInputResult::accepted(batch.events().len(), FixtureRuntime::readout()),
            Vec::new(),
        ))
    }

    fn advance_realtime(
        &mut self,
        _observed_time_ns: CanonicalU64,
    ) -> Result<
        ProductHostRuntimeReceipt<ProductHostOperationResult>,
        product_host_contracts::ProductHostRuntimeError,
    > {
        Ok(FixtureRuntime::operation(
            ProductHostOperationKind::AdvanceRealtime,
        ))
    }
}

impl ProductHostRuntime for GatedLifecycleRuntime {
    /// Its time is held: a request drives it, and no observation does.
    fn realtime_schedule_state(&self) -> ProductHostRuntimeScheduleState {
        ProductHostRuntimeScheduleState::Held
    }

    fn realtime_schedule_interval(&self) -> Duration {
        Duration::from_millis(1)
    }

    fn connect(
        &mut self,
    ) -> Result<
        ProductHostRuntimeReceipt<ProductHostOperationResult>,
        product_host_contracts::ProductHostRuntimeError,
    > {
        Ok(FixtureRuntime::operation(ProductHostOperationKind::Connect))
    }

    fn lifecycle(
        &mut self,
        operation: ProductHostLifecycleOperation,
    ) -> Result<
        ProductHostRuntimeReceipt<ProductHostOperationResult>,
        product_host_contracts::ProductHostRuntimeError,
    > {
        self.lifecycle_calls.fetch_add(1, Ordering::SeqCst);
        self.entered
            .send(())
            .expect("test waits for lifecycle entry");
        self.release
            .recv_timeout(Duration::from_secs(3))
            .expect("test releases lifecycle receipt");
        Ok(FixtureRuntime::operation(operation.operation_kind()))
    }

    fn input(
        &mut self,
        batch: ProductHostInputBatch,
    ) -> Result<
        ProductHostRuntimeReceipt<ProductHostInputResult>,
        product_host_contracts::ProductHostRuntimeError,
    > {
        Ok(ProductHostRuntimeReceipt::new(
            ProductHostInputResult::accepted(batch.events().len(), FixtureRuntime::readout()),
            Vec::new(),
        ))
    }

    fn advance_realtime(
        &mut self,
        _observed_time_ns: CanonicalU64,
    ) -> Result<
        ProductHostRuntimeReceipt<ProductHostOperationResult>,
        product_host_contracts::ProductHostRuntimeError,
    > {
        Ok(FixtureRuntime::operation(
            ProductHostOperationKind::AdvanceRealtime,
        ))
    }
}

fn start() -> product_host::RunningProductHost {
    let bundle = ProductHostBundle::new(vec![
        ProductHostBundleEntry::new(
            "index.html",
            "text/html; charset=utf-8",
            b"<!doctype html><title>Rusty Product</title>".to_vec(),
        )
        .unwrap(),
        ProductHostBundleEntry::new(
            "main.js",
            "text/javascript; charset=utf-8",
            b"export {};".to_vec(),
        )
        .unwrap(),
    ])
    .unwrap();
    ProductHost::start(FixtureRuntime::default(), ProductHostConfig::new(0, bundle)).unwrap()
}

fn start_debug() -> product_host::RunningProductHost {
    start_debug_with_recovery_calls().0
}

fn start_debug_with_recovery_calls() -> (product_host::RunningProductHost, Arc<AtomicUsize>) {
    let bundle = ProductHostBundle::new(vec![ProductHostBundleEntry::new(
        "index.html",
        "text/html; charset=utf-8",
        b"<!doctype html>".to_vec(),
    )
    .unwrap()])
    .unwrap();
    let recovery_calls = Arc::new(AtomicUsize::new(0));
    let host = ProductHost::start(
        FixtureRuntime {
            recovery_calls: Arc::clone(&recovery_calls),
            ..Default::default()
        },
        ProductHostConfig::new(0, bundle).with_live_debug(true),
    )
    .unwrap();
    (host, recovery_calls)
}

fn start_reconnect(
    starts: Arc<AtomicUsize>,
    attaches: Arc<AtomicUsize>,
) -> product_host::RunningProductHost {
    start_reconnect_runtime(ReconnectRuntime {
        started: false,
        starts,
        attaches,
        fail_connect: false,
        interval: None,
        advances: Arc::default(),
    })
}

fn start_reconnect_runtime(runtime: ReconnectRuntime) -> product_host::RunningProductHost {
    let bundle = ProductHostBundle::new(vec![ProductHostBundleEntry::new(
        "index.html",
        "text/html; charset=utf-8",
        b"<!doctype html>".to_vec(),
    )
    .unwrap()])
    .unwrap();
    ProductHost::start(runtime, ProductHostConfig::new(0, bundle)).unwrap()
}

fn open_sse(address: std::net::SocketAddr, path: &str) -> TcpStream {
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let raw_request = format!(
        "GET {path} HTTP/1.1\r\nHost: {address}\r\nAccept: text/event-stream\r\nConnection: keep-alive\r\n\r\n"
    );
    stream.write_all(raw_request.as_bytes()).unwrap();
    stream
}

fn read_until(stream: &mut TcpStream, marker: &str) -> String {
    let mut bytes = Vec::new();
    while !String::from_utf8_lossy(&bytes).contains(marker) {
        let mut buffer = [0_u8; 1024];
        let count = stream.read(&mut buffer).unwrap();
        assert_ne!(count, 0, "SSE stream closed before {marker}");
        bytes.extend_from_slice(&buffer[..count]);
    }
    String::from_utf8(bytes).unwrap()
}

fn read_through_marker(stream: &mut TcpStream, marker: &str) -> String {
    let mut bytes = Vec::new();
    while !String::from_utf8_lossy(&bytes).ends_with(marker) {
        let mut byte = [0_u8; 1];
        let count = stream.read(&mut byte).unwrap();
        assert_ne!(count, 0, "SSE stream closed before {marker}");
        bytes.push(byte[0]);
    }
    String::from_utf8(bytes).unwrap()
}

fn output_batch(event: &str) -> serde_json::Value {
    let data = event
        .lines()
        .find_map(|line| line.strip_prefix("data: "))
        .expect("SSE data");
    let batch: serde_json::Value = serde_json::from_str(data).expect("JSON output batch");
    assert!(batch.is_array(), "an output event is an array of outputs");
    batch
}

fn request(origin: &str, raw: &str) -> String {
    request_bytes(origin, raw.as_bytes())
}

fn request_bytes(origin: &str, raw: &[u8]) -> String {
    let address = origin.trim_start_matches("http://");
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let marker = b"Host: 127.0.0.1";
    let mut request = raw.to_vec();
    if let Some(position) = raw
        .windows(marker.len())
        .position(|window| window == marker)
    {
        request.splice(
            position..position + marker.len(),
            format!("Host: {address}").bytes(),
        );
    }
    stream.write_all(&request).unwrap();
    stream.shutdown(Shutdown::Write).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

#[test]
fn retries_one_injected_listener_accept_error_then_serves_the_next_connection() {
    let diagnostics = ProductHostLog::new(Default::default()).unwrap();
    let decisions = Arc::new(AtomicUsize::new(0));
    let hook_decisions = Arc::clone(&decisions);
    let bundle = ProductHostBundle::new(vec![ProductHostBundleEntry::new(
        "index.html",
        "text/html; charset=utf-8",
        b"<!doctype html>".to_vec(),
    )
    .unwrap()])
    .unwrap();
    let host = ProductHost::start(
        FixtureRuntime::default(),
        ProductHostConfig::new(0, bundle)
            .with_diagnostics(diagnostics.clone())
            .with_test_accept_decision_hook(move || {
                (hook_decisions.fetch_add(1, Ordering::SeqCst) == 0)
                    .then_some(std::io::ErrorKind::Interrupted)
            }),
    )
    .unwrap();
    let response = request(
        &host.origin(),
        "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(decisions.load(Ordering::SeqCst) >= 2);
    let snapshot = diagnostics.snapshot();
    assert!(snapshot
        .events
        .iter()
        .any(|event| event.code() == "PRODUCT_HOST_LISTENER_ACCEPT_RETRY"));
    assert!(format!("{:?}", snapshot.events).contains("RejectedRecoverable"));
    host.shutdown().unwrap();
}

#[test]
fn output_publication_failure_returns_the_consumed_receipt_for_resync_without_replay() {
    let starts = Arc::new(AtomicUsize::new(0));
    let bundle = ProductHostBundle::new(vec![ProductHostBundleEntry::new(
        "index.html",
        "text/html; charset=utf-8",
        b"<!doctype html>".to_vec(),
    )
    .unwrap()])
    .unwrap();
    let host = ProductHost::start(
        OutputFailureRuntime {
            starts: Arc::clone(&starts),
        },
        ProductHostConfig::new(0, bundle),
    )
    .unwrap();
    let origin = host.origin();
    let start = "POST /__rusty/product/runtime/lifecycle/start HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}";
    let first = request(&origin, start);
    assert!(first.starts_with("HTTP/1.1 200 OK\r\n"), "{first}");
    assert!(first.contains("X-Rusty-Commit-Disposition: resync-required\r\n"));
    assert!(first.contains("X-Rusty-Resync-Outputs: fresh\r\n"));
    assert!(first.contains("\"accepted\":true"));
    assert!(first.contains("\"binding\":{\"instanceId\":\"7\""));
    assert!(first.contains("\"readout\":{\"runtime\":{"));
    assert_eq!(starts.load(Ordering::SeqCst), 1);

    let mut fresh = open_sse(host.address(), "/__rusty/product/runtime/outputs/fresh");
    let baseline = read_until(&mut fresh, "event: rusty-output-baseline");
    assert!(baseline.contains("\"operation\":\"connect\""));

    let second = request(&origin, start);
    assert!(second.starts_with("HTTP/1.1 200 OK\r\n"), "{second}");
    assert!(second.contains("X-Rusty-Commit-Disposition: committed\r\n"));
    assert_eq!(
        starts.load(Ordering::SeqCst),
        2,
        "resync readout did not replay the already-made call",
    );
    host.shutdown().unwrap();
}

#[test]
fn closed_response_socket_records_the_exact_settled_attachment_before_fresh_baseline() {
    let bundle = ProductHostBundle::new(vec![ProductHostBundleEntry::new(
        "index.html",
        "text/html; charset=utf-8",
        b"<!doctype html>".to_vec(),
    )
    .unwrap()])
    .unwrap();
    let lifecycle_calls = Arc::new(AtomicUsize::new(0));
    let (entered_sender, entered_receiver) = mpsc::sync_channel(1);
    let (release_sender, release_receiver) = mpsc::sync_channel(1);
    let host = ProductHost::start(
        GatedLifecycleRuntime {
            lifecycle_calls: Arc::clone(&lifecycle_calls),
            entered: entered_sender,
            release: release_receiver,
        },
        ProductHostConfig::new(0, bundle).with_live_debug(true),
    )
    .unwrap();
    let address = host.address();
    let origin = host.origin();
    let mut request_stream = TcpStream::connect(address).unwrap();
    request_stream.set_nodelay(true).unwrap();
    let raw_request = format!(
        "POST /__rusty/product/runtime/lifecycle/start HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nContent-Type: application/json\r\nX-Rusty-Browser-Attachment: attachment-original\r\nContent-Length: 2\r\n\r\n{{}}"
    );
    request_stream.write_all(raw_request.as_bytes()).unwrap();
    entered_receiver
        .recv_timeout(Duration::from_secs(1))
        .expect("runtime operation entered before client closes");

    // Close both directions before the runtime is released. On the real
    // loopback socket this leaves the host's later response writes with a
    // reset/broken-pipe delivery failure rather than a synthetic diagnostic.
    request_stream.shutdown(Shutdown::Both).unwrap();
    drop(request_stream);
    thread::sleep(Duration::from_millis(50));
    release_sender.send(()).unwrap();

    let diagnostic_request = "POST /__rusty/product/runtime/diagnostics/read HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}";
    let deadline = Instant::now() + Duration::from_secs(2);
    let response_write_warning = loop {
        let read = request(&origin, diagnostic_request);
        if read.contains("PRODUCT_HOST_RESPONSE_WRITE_RESYNC") {
            break read;
        }
        assert!(
            Instant::now() < deadline,
            "closed socket did not produce a response-write warning: {read}"
        );
        thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(lifecycle_calls.load(Ordering::SeqCst), 1);
    assert!(
        response_write_warning.contains("\"attachment-id\",\"value\":\"attachment-original\""),
        "{response_write_warning}"
    );
    assert!(
        response_write_warning
            .contains("\"request-path\",\"value\":\"/__rusty/product/runtime/lifecycle/start\""),
        "{response_write_warning}"
    );
    assert!(
        response_write_warning.contains("\"response-certainty\",\"value\":\"settled\""),
        "{response_write_warning}"
    );
    assert!(
        response_write_warning.contains("\"error-kind\",\"value\":\"BrokenPipe\"")
            || response_write_warning.contains("\"error-kind\",\"value\":\"ConnectionReset\""),
        "expected a real socket close error: {response_write_warning}"
    );

    let mut fresh = open_sse(host.address(), "/__rusty/product/runtime/outputs/fresh");
    let baseline = read_until(&mut fresh, "\"operation\":\"connect\"");
    assert!(
        baseline.contains("event: rusty-output-baseline"),
        "{baseline}"
    );
    drop(fresh);

    let replacement_report = r#"{"hostState":"ready","transportState":"open","outputState":"open","pageEvents":[],"attachment":{"id":"attachment-replacement","replaces":"attachment-original","baseline":{"runtime":{"instanceId":"7","generation":"1","controlRevision":"2"},"nextInputSequence":"0"}}}"#;
    let replacement = request(
        &origin,
        &format!(
            "POST /__rusty/product/runtime/browser-diagnostics HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nX-Rusty-Browser-Attachment: attachment-replacement\r\nContent-Length: {}\r\n\r\n{replacement_report}",
            replacement_report.len(),
        ),
    );
    assert!(
        replacement.starts_with("HTTP/1.1 200 OK\r\n"),
        "{replacement}"
    );

    let final_diagnostics = request(&origin, diagnostic_request);
    assert_eq!(
        final_diagnostics
            .matches("PRODUCT_HOST_RESPONSE_WRITE_RESYNC")
            .count(),
        1,
        "the settled operation must not be replayed: {final_diagnostics}"
    );
    assert!(
        final_diagnostics.contains("\"attachment-id\",\"value\":\"attachment-replacement\""),
        "{final_diagnostics}"
    );
    assert!(
        final_diagnostics.contains("\"baseline-established\",\"value\":\"true\""),
        "{final_diagnostics}"
    );
    host.shutdown().unwrap();
}

#[test]
fn serves_only_admitted_bundle_and_fixed_runtime_routes() {
    let host = start();
    let origin = host.origin();
    let index = request(
        &origin,
        "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    assert!(index.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(index.contains("Content-Type: text/html; charset=utf-8\r\n"));
    assert!(index.contains("Cache-Control: no-store\r\n"));
    assert!(index.ends_with("<!doctype html><title>Rusty Product</title>"));

    let start = request(
        &origin,
        "POST /__rusty/product/runtime/lifecycle/start HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}",
    );
    assert!(start.starts_with("HTTP/1.1 200 OK\r\n"));
    // The start's baseline, then its first readout.
    assert!(start.contains("X-Rusty-Output-Through: 2\r\n"));
    assert!(start.contains("\"operation\":\"start\""));
    assert!(start.contains("\"instanceId\":\"7\""));
    assert!(start.contains("\"nextInputSequence\":\"0\""));

    let missing = request(
        &origin,
        "GET /not-admitted.js HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    assert!(missing.starts_with("HTTP/1.1 404 Not Found\r\n"));
    host.shutdown().unwrap();
}

/// A window whose latest picture shows call 7.
struct Window;

impl product_host::ProductHostWindowPage for Window {
    fn evaluate(&self, _: String, _: Duration) -> Result<String, String> {
        Err("no page".to_owned())
    }

    fn engine(&self) -> Option<String> {
        None
    }

    fn shows(&self, update: u64, _: Duration) -> bool {
        update <= 7
    }
}

#[test]
fn a_page_asks_whether_the_window_shows_a_picture_of_an_update() {
    let bundle = ProductHostBundle::new(vec![ProductHostBundleEntry::new(
        "index.html",
        "text/html; charset=utf-8",
        b"<!doctype html>".to_vec(),
    )
    .unwrap()])
    .unwrap();
    let host = ProductHost::start(
        FixtureRuntime::default(),
        ProductHostConfig::new(0, bundle).with_window_page(Arc::new(Window)),
    )
    .unwrap();
    let ask = |query: &str| {
        request(
            &host.origin(),
            &format!("GET /__rusty/product/runtime/frames/shown{query} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"),
        )
    };
    assert!(ask("?update=7").ends_with("\r\n\r\ntrue"));
    assert!(ask("?update=8").ends_with("\r\n\r\nfalse"));
    assert!(ask("").starts_with("HTTP/1.1 400 "));
    host.shutdown().unwrap();
}

#[test]
fn a_capture_draws_through_the_runtime_hook_and_is_never_a_viewer() {
    let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = Arc::clone(&requests);
    let capture: product_host::ProductHostFrameCapture = Arc::new(move |request| {
        seen.lock().unwrap().push(request.clone());
        Ok(product_host::ProductHostCapture {
            sequence: 3,
            adapter: "Vulkan on llvmpipe (LLVM 20.1.8, 256 bits) (software)".to_owned(),
            frame: product_host::ProductHostFrame {
                width: 2,
                height: 1,
                format: request.format,
                held: true,
                video: false,
                step: 41,
                update: 6,
                payload: b"rgbargba".to_vec(),
            },
            cameras: serde_json::json!([{ "id": "main", "observer": false }]),
            overlays: None,
            view: None,
        })
    });
    let bundle = ProductHostBundle::new(vec![ProductHostBundleEntry::new(
        "index.html",
        "text/html; charset=utf-8",
        b"<!doctype html>".to_vec(),
    )
    .unwrap()])
    .unwrap();
    let host = ProductHost::start(
        FixtureRuntime::default(),
        ProductHostConfig::new(0, bundle).with_frame_capture(capture),
    )
    .unwrap();
    let origin = host.origin();
    let captured = request(
        &origin,
        "GET /__rusty/product/runtime/frames/capture?format=rgba&width=2&height=1 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    assert!(captured.starts_with("HTTP/1.1 200 OK\r\n"), "{captured}");
    assert!(captured.contains("Content-Type: application/x-rusty-frame\r\n"));
    assert!(captured.contains(
        "X-Rusty-Frame-Adapter: Vulkan on llvmpipe (LLVM 20.1.8, 256 bits) (software)\r\n"
    ));
    assert!(captured.contains("X-Rusty-Frame-Cameras: [{\"id\":\"main\",\"observer\":false}]\r\n"));
    let body = captured.split_once("\r\n\r\n").unwrap().1.as_bytes();
    assert_eq!(&body[..4], b"RSF1");
    assert_eq!(
        u64::from_le_bytes(body[8..16].try_into().unwrap()),
        3,
        "the capture's sequence"
    );
    assert_eq!(
        u64::from_le_bytes(body[16..24].try_into().unwrap()),
        41,
        "the step it drew"
    );
    assert_eq!(body[32], 2, "raw RGBA");
    assert_eq!(body[33] & 1, 1, "held");
    assert_eq!(&body[48..], b"rgbargba");

    // PNG is the default format; no size asks for the output's.
    request(
        &origin,
        "GET /__rusty/product/runtime/frames/capture HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    let malformed = request(
        &origin,
        "GET /__rusty/product/runtime/frames/capture?width=2 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    assert!(malformed.starts_with("HTTP/1.1 400 "), "{malformed}");
    let seen = requests.lock().unwrap().clone();
    assert_eq!(
        seen,
        [
            product_host::ProductHostCaptureRequest {
                size: Some((2, 1)),
                format: product_host::ProductHostFrameFormat::Rgba8,
                overlays: false,
                view: None,
            },
            product_host::ProductHostCaptureRequest {
                size: None,
                format: product_host::ProductHostFrameFormat::Png,
                overlays: false,
                view: None,
            },
        ]
    );
    host.shutdown().unwrap();

    // A runtime that renders nothing has no capture route.
    let host = start();
    let missing = request(
        &host.origin(),
        "GET /__rusty/product/runtime/frames/capture HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    assert!(missing.starts_with("HTTP/1.1 404 "), "{missing}");
    host.shutdown().unwrap();
}

#[test]
fn a_control_claim_reaches_the_runtime_or_is_refused_as_unsupported() {
    let host = start();
    let origin = host.origin();
    let body = r#"{"runtime":{"instanceId":"7","generation":"1","controlRevision":"1"},"label":"crew-agent","leaseMs":"30000"}"#;
    let claim = request(
        &origin,
        &format!(
            "POST /__rusty/product/runtime/control/claim HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    );
    // The fixture runtime has no claim path: the route decodes the request
    // and answers the runtime's typed refusal.
    assert!(claim.contains("\"operation\":\"claim-control\""), "{claim}");
    assert!(
        claim.contains("PRODUCT_HOST_CONTROL_UNSUPPORTED"),
        "{claim}"
    );
    let malformed = request(
        &origin,
        "POST /__rusty/product/runtime/control/claim HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}",
    );
    assert!(malformed.starts_with("HTTP/1.1 400 "), "{malformed}");
    host.shutdown().unwrap();
}

#[test]
fn malformed_pointer_batch_resynchronizes_without_closing_the_host() {
    let (host, recovery_calls) = start_debug_with_recovery_calls();
    let origin = host.origin();
    let malformed_body = r#"{"batch":[{"runtime":{"instanceId":"7","generation":"1","controlRevision":"2"},"sequence":"0","context":"gameplay.default","fact":{"kind":"pointer-button","button":"primary","edge":"held"}}]}"#;
    let malformed = request(
        &origin,
        &format!(
            "POST /__rusty/product/runtime/input HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{malformed_body}",
            malformed_body.len(),
        ),
    );
    assert!(malformed.starts_with("HTTP/1.1 200 OK\r\n"), "{malformed}");
    assert!(malformed.contains("\"code\":\"PRODUCT_HOST_INPUT_DECODE\""));
    assert!(malformed.contains("\"disposition\":\"resync-required\""));
    assert!(malformed.contains("\"droppedCount\":1"));
    assert_eq!(recovery_calls.load(Ordering::SeqCst), 1);

    // A body that is not an input request at all is an ordinary malformed
    // request and leaves the runtime input binding alone.
    let not_a_batch = r#"{"batch":{}}"#;
    let not_a_batch = request(
        &origin,
        &format!(
            "POST /__rusty/product/runtime/input HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{not_a_batch}",
            not_a_batch.len(),
        ),
    );
    assert!(not_a_batch.starts_with("HTTP/1.1 400 "), "{not_a_batch}");
    assert!(not_a_batch.contains("\"code\":\"PRODUCT_HOST_JSON\""));
    assert_eq!(recovery_calls.load(Ordering::SeqCst), 1);

    let pointer_body = r#"{"batch":[{"runtime":{"instanceId":"7","generation":"1","controlRevision":"2"},"sequence":"0","context":"gameplay.default","fact":{"kind":"pointer-button","button":"primary","edge":"pressed"}},{"runtime":{"instanceId":"7","generation":"1","controlRevision":"2"},"sequence":"1","context":"gameplay.default","fact":{"kind":"pointer-button","button":"secondary","edge":"pressed"}}]}"#;
    let pointer = request(
        &origin,
        &format!(
            "POST /__rusty/product/runtime/input HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{pointer_body}",
            pointer_body.len(),
        ),
    );
    assert!(pointer.starts_with("HTTP/1.1 200 OK\r\n"), "{pointer}");
    assert!(pointer.contains("\"accepted\":true"));
    assert!(pointer.contains("\"count\":2"));

    let diagnostics = request(
        &origin,
        "POST /__rusty/product/runtime/diagnostics/read HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}",
    );
    assert!(
        diagnostics.contains("\"PRODUCT_HOST_INPUT_DECODE\""),
        "{diagnostics}"
    );
    assert!(diagnostics.contains("\"resync-required\""), "{diagnostics}");
    host.shutdown().unwrap();
}

#[test]
fn a_large_batch_with_saturating_axes_is_admitted_and_a_malformed_one_resynchronizes_once() {
    let (host, recovery_calls) = start_debug_with_recovery_calls();
    let origin = host.origin();
    // More events than the page's own queue holds, each a stick just past
    // full deflection: admitted as one batch, with no input recovery.
    let batch = (0..2_000)
        .map(|sequence| {
            format!(
                r#"{{"runtime":{{"instanceId":"7","generation":"1","controlRevision":"2"}},"sequence":"{sequence}","context":"gameplay.default","fact":{{"kind":"controller-axis","axis":"axis-0","value":1.0000001}}}}"#
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let large_body = format!(r#"{{"batch":[{batch}]}}"#);
    let large = request(
        &origin,
        &format!(
            "POST /__rusty/product/runtime/input HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{large_body}",
            large_body.len(),
        ),
    );
    assert!(large.starts_with("HTTP/1.1 200 OK\r\n"), "{large}");
    assert!(large.contains("\"accepted\":true"), "{large}");
    assert!(large.contains("\"count\":2000"), "{large}");
    assert_eq!(recovery_calls.load(Ordering::SeqCst), 0);

    let batch = vec!["{}"; 2_000].join(",");
    let malformed_body = format!(r#"{{"batch":[{batch}]}}"#);
    let malformed = request(
        &origin,
        &format!(
            "POST /__rusty/product/runtime/input HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{malformed_body}",
            malformed_body.len(),
        ),
    );

    assert!(malformed.starts_with("HTTP/1.1 200 OK\r\n"), "{malformed}");
    assert!(malformed.contains("\"code\":\"PRODUCT_HOST_INPUT_DECODE\""));
    assert!(malformed.contains("\"disposition\":\"resync-required\""));
    assert!(malformed.contains("\"count\":2000"));
    assert!(malformed.contains("\"droppedCount\":2000"));
    assert!(!malformed.contains("\"disposition\":\"terminal\""));
    assert_eq!(recovery_calls.load(Ordering::SeqCst), 1);
    host.shutdown().unwrap();
}

#[test]
fn browser_diagnostics_readback_preserves_closed_terminal_facts() {
    let host = start_debug();
    let origin = host.origin();
    let report_body = r#"{"hostState":"failed","transportState":"closed","outputState":"closed","firstTerminal":{"code":"BROWSER_HOST_TRANSPORT_FAILED","message":"transport closed"},"recoverableEvent":{"code":"BROWSER_LOCAL_REQUEST_UNAVAILABLE","message":"a request had no answer"},"pageEvents":[]}"#;
    let reported = request(
        &origin,
        &format!(
            "POST /__rusty/product/runtime/browser-diagnostics HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{report_body}",
            report_body.len(),
        ),
    );
    assert!(reported.starts_with("HTTP/1.1 200 OK\r\n"), "{reported}");
    let read = request(
        &origin,
        "POST /__rusty/product/runtime/diagnostics/read HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}",
    );
    assert!(read.starts_with("HTTP/1.1 200 OK\r\n"), "{read}");
    assert!(read.contains("\"BROWSER_HOST_TRANSPORT_FAILED\""), "{read}");
    assert!(
        read.contains("\"BROWSER_LOCAL_REQUEST_UNAVAILABLE\""),
        "{read}"
    );
    assert!(read.contains("\"rejected-recoverable\""), "{read}");
    assert!(
        read.contains("\"transport\",\"value\":\"closed\""),
        "{read}"
    );
    assert!(
        read.contains("\"message\":\"Product Browser Host transition snapshot\""),
        "{read}"
    );
    assert!(
        read.contains("\"attachment-id\",\"value\":\"none\""),
        "{read}"
    );
    assert!(
        read.contains("\"baseline-established\",\"value\":\"false\""),
        "{read}"
    );
    assert!(read.contains("\"nextCursor\":\"3\""), "{read}");
    assert!(read.contains("\"telemetry\":{"), "{read}");
    assert!(
        read.contains("\"runtimeProgressRateMillihertz\":null"),
        "{read}"
    );
    host.shutdown().unwrap();
}

#[test]
fn browser_diagnostics_establishes_a_typed_attachment_baseline() {
    let host = start_debug();
    let origin = host.origin();
    let report_body = r#"{"hostState":"ready","transportState":"open","outputState":"open","pageEvents":[],"attachment":{"id":"attachment-2","replaces":"attachment-1","baseline":{"runtime":{"instanceId":"7","generation":"3","controlRevision":"12"},"nextInputSequence":"14"}}}"#;
    let reported = request(
        &origin,
        &format!(
            "POST /__rusty/product/runtime/browser-diagnostics HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nX-Rusty-Browser-Attachment: attachment-2\r\nContent-Length: {}\r\n\r\n{report_body}",
            report_body.len(),
        ),
    );
    assert!(reported.starts_with("HTTP/1.1 200 OK\r\n"), "{reported}");
    assert!(
        reported.contains("X-Rusty-Commit-Disposition: committed\r\n"),
        "{reported}"
    );
    let read = request(
        &origin,
        "POST /__rusty/product/runtime/diagnostics/read HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}",
    );
    assert!(read.starts_with("HTTP/1.1 200 OK\r\n"), "{read}");
    assert!(
        read.contains("\"attachment-id\",\"value\":\"attachment-2\""),
        "{read}"
    );
    assert!(
        read.contains("\"replaces-attachment-id\",\"value\":\"attachment-1\""),
        "{read}"
    );
    assert!(
        read.contains("\"baseline-established\",\"value\":\"true\""),
        "{read}"
    );
    assert!(read.contains("runtime=7/3/12;next-input=14"), "{read}");

    host.shutdown().unwrap();
}

#[test]
fn browser_diagnostics_keeps_a_large_report_whole() {
    let host = start_debug();
    let origin = host.origin();
    let stack = "TypeError: broken\n".to_owned() + &"    at frame (ui.js:1:2)\n".repeat(200);
    let page_events: Vec<_> = (0..12)
        .map(|index| {
            serde_json::json!({
                "kind": "error",
                "code": format!("BROWSER_PAGE_ERROR {index}"),
                "message": if index == 0 { stack.clone() } else { format!("page error {index}") },
            })
        })
        .collect();
    let report_body = serde_json::json!({
        "hostState": "degraded",
        "transportState": "open",
        "outputState": "open",
        "recoverableEvent": { "code": "BROWSER_NEW_RECOVERABLE", "message": "a later shell code" },
        "pageEvents": page_events,
        "attachment": { "id": "attachment has a space" },
    })
    .to_string();
    let reported = request(
        &origin,
        &format!(
            "POST /__rusty/product/runtime/browser-diagnostics HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nX-Rusty-Browser-Attachment: attachment has a space\r\nContent-Length: {}\r\n\r\n{report_body}",
            report_body.len(),
        ),
    );
    assert!(reported.starts_with("HTTP/1.1 200 OK\r\n"), "{reported}");
    // The status, the recoverable event and every page event.
    assert!(reported.contains("\"reported\":14"), "{reported}");
    let read = request(
        &origin,
        "POST /__rusty/product/runtime/diagnostics/read HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}",
    );
    let body: serde_json::Value =
        serde_json::from_str(read.split_once("\r\n\r\n").unwrap().1).unwrap();
    let events = body["events"].as_array().unwrap();
    let message = |code: &str| {
        events
            .iter()
            .find(|event| event["code"] == code)
            .map(|event| event["message"].as_str().unwrap().to_owned())
    };
    assert_eq!(
        message("BROWSER_PAGE_ERROR 0").as_deref(),
        Some(stack.as_str())
    );
    assert_eq!(
        message("BROWSER_PAGE_ERROR 11").as_deref(),
        Some("page error 11")
    );
    assert_eq!(
        message("BROWSER_NEW_RECOVERABLE").as_deref(),
        Some("a later shell code")
    );
    assert!(
        read.contains("\"attachment-id\",\"value\":\"attachment has a space\""),
        "{read}"
    );
    host.shutdown().unwrap();
}

#[test]
fn browser_diagnostics_preserves_a_degraded_local_request_observation() {
    let host = start_debug();
    let origin = host.origin();
    let report_body = r#"{"hostState":"degraded","transportState":"open","outputState":"open","recoverableEvent":{"code":"BROWSER_LOCAL_REQUEST_UNAVAILABLE","message":"Product Browser local runtime request failed for input: Failed to fetch"},"pageEvents":[]}"#;
    let reported = request(
        &origin,
        &format!(
            "POST /__rusty/product/runtime/browser-diagnostics HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{report_body}",
            report_body.len(),
        ),
    );
    assert!(reported.starts_with("HTTP/1.1 200 OK\r\n"), "{reported}");
    let read = request(
        &origin,
        "POST /__rusty/product/runtime/diagnostics/read HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}",
    );
    assert!(
        read.contains("\"host-state\",\"value\":\"degraded\""),
        "{read}"
    );
    assert!(
        read.contains("\"BROWSER_LOCAL_REQUEST_UNAVAILABLE\""),
        "{read}"
    );
    assert!(read.contains("\"rejected-recoverable\""), "{read}");
    host.shutdown().unwrap();
}

#[test]
fn rejects_nonclosed_routes_headers_bodies_and_canonical_integers() {
    let host = start();
    let origin = host.origin();
    let generic = request(&origin, "POST /__rusty/product/runtime/call HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}");
    assert!(generic.starts_with("HTTP/1.1 404 Not Found\r\n"));
    let clock = request(&origin, "POST /__rusty/product/runtime/advance-realtime HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: 22\r\n\r\n{\"observedTimeNs\":\"1\"}");
    assert!(
        clock.starts_with("HTTP/1.1 404 Not Found\r\n"),
        "no page advances the product's clock: {clock}"
    );
    let bad_lease = request(&origin, "POST /__rusty/product/runtime/control/claim HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: 99\r\n\r\n{\"runtime\":{\"instanceId\":\"7\",\"generation\":\"1\",\"controlRevision\":\"1\"},\"label\":\"crew\",\"leaseMs\":\"01\"}");
    assert!(
        bad_lease.starts_with("HTTP/1.1 400 Bad Request\r\n"),
        "{bad_lease}"
    );
    let oversized = request(&origin, "POST /__rusty/product/runtime/input HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: 999999999\r\n\r\n");
    assert!(oversized.starts_with("HTTP/1.1 413 Payload Too Large\r\n"));
    host.shutdown().unwrap();
}

#[test]
fn sse_receives_runtime_receipt_outputs_without_blocking_post() {
    let host = start();
    let origin = host.origin();
    let address = origin.trim_start_matches("http://");
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let sse = format!("GET /__rusty/product/runtime/outputs/fresh HTTP/1.1\r\nHost: {address}\r\nAccept: text/event-stream\r\nConnection: keep-alive\r\n\r\n");
    stream.write_all(sse.as_bytes()).unwrap();
    let headers = read_through_marker(&mut stream, "\r\n\r\n");
    assert!(headers.contains("HTTP/1.1 200 OK\r\n"));
    assert!(headers.contains("Content-Type: text/event-stream\r\n"));
    read_through_marker(&mut stream, "event: rusty-output-baseline");
    read_through_marker(&mut stream, "\n\n");
    let response = request(&origin, "POST /__rusty/product/runtime/lifecycle/start HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}");
    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"));
    let event = read_through_marker(&mut stream, "\n\n");
    let batch = output_batch(&event);
    assert_eq!(batch[0]["kind"], "binding");
    assert_eq!(batch[0]["nextInputSequence"], "0");
    host.shutdown().unwrap();
}

#[test]
fn sse_delivers_realtime_publications_at_publication_cadence() {
    let host = start_reconnect_runtime(ReconnectRuntime {
        started: false,
        starts: Arc::default(),
        attaches: Arc::default(),
        fail_connect: false,
        interval: Some(Duration::from_nanos(16_666_667)),
        advances: Arc::default(),
    });
    let mut stream = open_sse(host.address(), "/__rusty/product/runtime/outputs/fresh");
    let baseline = read_until(&mut stream, "\"operation\":\"start\"");
    assert!(baseline.contains("HTTP/1.1 200 OK\r\n"), "{baseline}");

    stream
        .set_read_timeout(Some(Duration::from_millis(250)))
        .unwrap();
    let mut pending = String::new();
    let mut arrivals = Vec::new();
    while arrivals.len() < 7 {
        let mut bytes = [0_u8; 2_048];
        let count = stream.read(&mut bytes).unwrap();
        assert_ne!(count, 0, "SSE stream closed during cadence observation");
        pending.push_str(std::str::from_utf8(&bytes[..count]).unwrap());
        while let Some(end) = pending.find("\n\n") {
            let record = pending[..end].to_owned();
            pending.drain(..end + 2);
            if record.contains("\"kind\":\"ui-projection\"") {
                arrivals.push(Instant::now());
            }
        }
    }

    let mut intervals = arrivals
        .windows(2)
        .map(|pair| pair[1].duration_since(pair[0]))
        .collect::<Vec<_>>();
    intervals.sort_unstable();
    let median = intervals[intervals.len() / 2];
    assert!(
        median < Duration::from_millis(22),
        "60 Hz publications were still delivered in poll-sized bursts: {intervals:?}"
    );
    drop(stream);
    host.shutdown().unwrap();
}

#[test]
fn fresh_sse_connects_once_then_attaches_after_retained_outputs_are_evicted() {
    let starts = Arc::new(AtomicUsize::new(0));
    let attaches = Arc::new(AtomicUsize::new(0));
    let advances = Arc::new(AtomicUsize::new(0));
    let host = start_reconnect_runtime(ReconnectRuntime {
        started: false,
        starts: Arc::clone(&starts),
        attaches: Arc::clone(&attaches),
        fail_connect: false,
        interval: Some(Duration::from_micros(100)),
        advances: Arc::clone(&advances),
    });

    let mut first = open_sse(host.address(), "/__rusty/product/runtime/outputs/fresh");
    let first_baseline = read_until(&mut first, "\"operation\":\"start\"");
    assert!(first_baseline.contains("\"operation\":\"start\""));
    drop(first);

    let deadline = Instant::now() + Duration::from_secs(10);
    while advances.load(Ordering::SeqCst) <= product_host::MAX_SUBSCRIBER_QUEUE_EVENTS {
        assert!(Instant::now() < deadline, "the product stopped advancing");
        thread::sleep(Duration::from_millis(5));
    }

    let mut second = open_sse(host.address(), "/__rusty/product/runtime/outputs/fresh");
    let second_baseline = read_until(&mut second, "\"operation\":\"connect\"");
    assert!(second_baseline.contains("\"operation\":\"connect\""));
    assert!(!second_baseline.contains("event: rusty-output-lag"));

    let mut simultaneous = open_sse(host.address(), "/__rusty/product/runtime/outputs/fresh");
    let simultaneous_baseline = read_until(&mut simultaneous, "\"operation\":\"connect\"");
    assert!(simultaneous_baseline.contains("\"operation\":\"connect\""));
    assert_eq!(starts.load(Ordering::SeqCst), 1);
    assert_eq!(attaches.load(Ordering::SeqCst), 2);
    drop(second);
    drop(simultaneous);
    host.shutdown().unwrap();
}

#[test]
fn partial_fresh_baseline_reconnects_without_a_cursor_or_second_start() {
    let starts = Arc::new(AtomicUsize::new(0));
    let attaches = Arc::new(AtomicUsize::new(0));
    let host = start_reconnect(Arc::clone(&starts), Arc::clone(&attaches));

    let mut interrupted = open_sse(host.address(), "/__rusty/product/runtime/outputs/fresh");
    let headers = read_through_marker(&mut interrupted, "\r\n\r\n");
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"), "{headers}");
    let first_private_event = read_through_marker(&mut interrupted, "\n\n");
    assert_eq!(output_batch(&first_private_event)[0]["kind"], "binding");
    assert!(!first_private_event.contains("id: "));
    drop(interrupted);

    let mut retry = open_sse(host.address(), "/__rusty/product/runtime/outputs/fresh");
    let completed = read_until(&mut retry, "\"operation\":\"connect\"");
    assert!(completed.contains("event: rusty-output-baseline"));
    assert_eq!(starts.load(Ordering::SeqCst), 1);
    assert_eq!(attaches.load(Ordering::SeqCst), 1);
    drop(retry);
    host.shutdown().unwrap();
}

#[test]
fn fresh_sse_connect_runtime_error_is_reported_and_the_host_keeps_serving() {
    let host = start_reconnect_runtime(ReconnectRuntime {
        started: false,
        starts: Arc::default(),
        attaches: Arc::default(),
        fail_connect: true,
        interval: None,
        advances: Arc::default(),
    });
    let origin = host.origin();
    let response = request(
        &origin,
        "GET /__rusty/product/runtime/outputs/fresh HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/event-stream\r\nConnection: close\r\n\r\n",
    );
    assert!(response.starts_with("HTTP/1.1 500"), "{response}");
    assert!(
        !host.termination_requested(),
        "a runtime error is reported; it never ends the host"
    );
    host.shutdown().unwrap();
}

#[test]
fn interrupted_baseline_completion_has_no_cursor_and_reattaches_without_reset() {
    let starts = Arc::new(AtomicUsize::new(0));
    let attaches = Arc::new(AtomicUsize::new(0));
    let host = start_reconnect(Arc::clone(&starts), Arc::clone(&attaches));

    let mut interrupted = open_sse(host.address(), "/__rusty/product/runtime/outputs/fresh");
    let through_event = read_through_marker(&mut interrupted, "event: rusty-output-baseline\n");
    assert!(through_event.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(!through_event.contains("id: "));
    let incomplete_completion = read_through_marker(&mut interrupted, "\n");
    assert!(incomplete_completion.contains("\"operation\":\"start\""));
    assert!(!incomplete_completion.ends_with("\n\n"));
    drop(interrupted);

    let mut retry = open_sse(host.address(), "/__rusty/product/runtime/outputs/fresh");
    let completed = read_until(&mut retry, "\"operation\":\"connect\"");
    assert!(completed.contains("event: rusty-output-baseline"));
    assert!(!completed.contains("id: "));
    assert_eq!(starts.load(Ordering::SeqCst), 1);
    assert_eq!(attaches.load(Ordering::SeqCst), 1);
    drop(retry);
    host.shutdown().unwrap();
}

#[test]
fn idle_sse_disconnects_release_subscriber_slots() {
    let host = start();
    for _ in 0..product_host::MAX_SSE_SUBSCRIBERS {
        let mut stream = open_sse(host.address(), "/__rusty/product/runtime/outputs/fresh");
        let response = read_until(&mut stream, "\r\n\r\n");
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
        drop(stream);
    }
    // With output-driven delivery an idle subscriber is intentionally observed
    // through failed heartbeat writes instead of a 25 ms socket poll. A TCP
    // stack may accept the first write after the peer closes, so allow two
    // heartbeat intervals for bounded reclamation.
    thread::sleep(Duration::from_millis(2_200));
    let mut final_stream = open_sse(host.address(), "/__rusty/product/runtime/outputs/fresh");
    let response = read_until(&mut final_stream, "\r\n\r\n");
    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
    assert!(!response.contains("PRODUCT_HOST_SSE_BOUNDS"));
    drop(final_stream);
    host.shutdown().unwrap();
}

#[test]
fn loopback_port_zero_relocates_and_shutdown_releases_the_listener() {
    let first = start();
    let second = start();
    assert!(first.address().ip().is_loopback());
    assert!(second.address().ip().is_loopback());
    assert_ne!(first.address().port(), second.address().port());
    let old = first.address();
    first.shutdown().unwrap();
    assert!(TcpStream::connect_timeout(&old, Duration::from_millis(100)).is_err());
    second.shutdown().unwrap();
}

#[test]
fn slow_header_times_out_with_explicit_close_response() {
    let host = start();
    let address = host.address();
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1")
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 408 Request Timeout\r\n"));
    assert!(response.contains("Connection: close\r\n"));
    host.shutdown().unwrap();
}

#[test]
fn slow_body_fails_closed_and_a_resume_cursor_gets_a_fresh_baseline() {
    let host = start();
    let origin = host.origin();
    let address = host.address();
    let mut slow = TcpStream::connect(address).unwrap();
    slow.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    slow.write_all(b"POST /__rusty/product/runtime/lifecycle/start HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{").unwrap();
    let mut slow_response = String::new();
    slow.read_to_string(&mut slow_response).unwrap();
    assert!(slow_response.starts_with("HTTP/1.1 408 Request Timeout\r\n"));

    // There is no resume: an EventSource reconnect carrying Last-Event-ID
    // gets the same fresh baseline as a first connection.
    let mut resumed = TcpStream::connect(address).unwrap();
    resumed
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    resumed
        .write_all(format!("GET /__rusty/product/runtime/outputs/fresh HTTP/1.1\r\nHost: {address}\r\nAccept: text/event-stream\r\nLast-Event-ID: 999\r\n\r\n").as_bytes())
        .unwrap();
    let baseline = read_through_marker(&mut resumed, "event: rusty-output-baseline");
    assert!(baseline.contains("\"kind\":\"binding\""));
    let _ = &origin;
    host.shutdown().unwrap();
}

#[test]
fn exact_loopback_host_and_origin_are_required() {
    let host = start();
    let origin = host.origin();
    let hostile_host = request(
        &origin,
        "GET / HTTP/1.1\r\nHost: other.local\r\nConnection: keep-alive\r\n\r\n",
    );
    assert!(hostile_host.starts_with("HTTP/1.1 400 Bad Request\r\n"));
    let hostile_origin = request(&origin, "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: http://other.local\r\nConnection: keep-alive\r\n\r\n");
    assert!(hostile_origin.starts_with("HTTP/1.1 400 Bad Request\r\n"));
    let same_origin = request(&origin, &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: {origin}\r\nConnection: keep-alive\r\n\r\n"));
    assert!(same_origin.starts_with("HTTP/1.1 200 OK\r\n"));
    host.shutdown().unwrap();
}

#[test]
fn an_asset_reload_tells_each_attached_page_to_reload() {
    let host = start();
    let mut page = open_sse(host.address(), "/__rusty/product/runtime/outputs/fresh");
    let baseline = read_until(&mut page, "event: rusty-output-baseline");
    assert!(baseline.contains("\"kind\":\"binding\""));
    let bundle = ProductHostBundle::new(vec![ProductHostBundleEntry::new(
        "index.html",
        "text/html; charset=utf-8",
        b"<!doctype html><title>Reloaded</title>".to_vec(),
    )
    .unwrap()])
    .unwrap();
    host.asset_reload().reload(bundle).unwrap();
    let reloaded = read_until(&mut page, "event: rusty-ui-reloaded\ndata: {}\n\n");
    assert!(
        !reloaded.contains("\nid: "),
        "the reload event carries no output id"
    );
    drop(page);
    host.shutdown().unwrap();
}

#[test]
fn the_product_ends_with_its_host_while_a_reload_handle_is_kept() {
    let held = Arc::new(AtomicUsize::new(0));
    let runtime = FixtureRuntime {
        recovery_calls: Arc::clone(&held),
        fail_lifecycle: false,
    };
    let page = b"<!doctype html>".to_vec();
    let page = ProductHostBundleEntry::new("index.html", "text/html", page).unwrap();
    let bundle = ProductHostBundle::new(vec![page]).unwrap();
    let host = ProductHost::start(runtime, ProductHostConfig::new(0, bundle)).unwrap();
    let reload = host.asset_reload();
    host.shutdown().unwrap();
    assert_eq!(Arc::strong_count(&held), 1, "the product was dropped");
    reload.reload_content_files(&[]).unwrap();
}

#[test]
fn a_debug_command_can_be_the_first_operation_without_a_subscriber() {
    // No browser has attached, so there is no output binding. The command's
    // readout has no subscriber to reach; it must not fail the command.
    let host = start_debug();
    let origin = host.origin();
    let body = "fixture.readout";
    let execute = format!("POST /__rusty/product/runtime/debug/execute HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n\r\n{body}", body.len());
    let first = request(&origin, &execute);
    assert!(first.starts_with("HTTP/1.1 200 OK\r\n"), "{first}");
    assert!(first.ends_with("executed fixture.readout"));
    let second = request(&origin, &execute);
    assert!(second.starts_with("HTTP/1.1 200 OK\r\n"), "{second}");

    // A later subscriber still starts from a complete baseline.
    let address = origin.trim_start_matches("http://");
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    stream
        .write_all(format!("GET /__rusty/product/runtime/outputs/fresh HTTP/1.1\r\nHost: {address}\r\nAccept: text/event-stream\r\n\r\n").as_bytes())
        .unwrap();
    let baseline = read_through_marker(&mut stream, "event: rusty-output-baseline");
    assert!(baseline.contains("\"kind\":\"binding\""));
    drop(stream);
    host.shutdown().unwrap();
}

#[test]
fn live_debug_routes_are_opt_in_serialized_and_keep_semantic_failure_typed() {
    let disabled = start();
    let disabled_body = "fixture";
    let disabled_response = request(
        &disabled.origin(),
        &format!("POST /__rusty/product/runtime/debug/execute HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n\r\n{disabled_body}", disabled_body.len()),
    );
    assert!(disabled_response.starts_with("HTTP/1.1 404 Not Found\r\n"));
    disabled.shutdown().unwrap();

    let host = start_debug();
    let origin = host.origin();
    let catalog = request(
        &origin,
        "GET /__rusty/product/runtime/debug/catalog HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    assert!(catalog.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(catalog.contains("\"fixture.echo\""));
    let failed_body = "fixture.fail";
    let failed = request(
        &origin,
        &format!("POST /__rusty/product/runtime/debug/execute HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n\r\n{failed_body}", failed_body.len()),
    );
    assert!(failed.starts_with("HTTP/1.1 422 Unprocessable Content\r\n"));
    assert!(failed.ends_with("fixture semantic failure"));
    assert!(!host.termination_requested());
    let mut invalid_utf8_request = b"POST /__rusty/product/runtime/debug/execute HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: 1\r\n\r\n".to_vec();
    invalid_utf8_request.push(0xff);
    let invalid_utf8 = request_bytes(&origin, &invalid_utf8_request);
    assert!(invalid_utf8.starts_with("HTTP/1.1 400 Bad Request\r\n"));
    // Pre-entry rejection, semantic failure and a runtime fault all leave this
    // owner serving.
    let runtime_body = "fixture.runtime";
    let runtime = request(
        &origin,
        &format!("POST /__rusty/product/runtime/debug/execute HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n\r\n{runtime_body}", runtime_body.len()),
    );
    assert!(runtime.starts_with("HTTP/1.1 500 Internal Server Error\r\n"));
    assert!(runtime.contains("FIXTURE_DEBUG_RUNTIME"));
    // A result past the former 64 KiB bound arrives whole.
    let large_body = "fixture.large";
    let large = request(
        &origin,
        &format!("POST /__rusty/product/runtime/debug/execute HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n\r\n{large_body}", large_body.len()),
    );
    assert!(large.starts_with("HTTP/1.1 200 OK\r\n"));
    let (_, body) = large.split_once("\r\n\r\n").unwrap();
    assert_eq!(body.len(), 100 * 1024);
    assert!(
        !host.termination_requested(),
        "a runtime error is reported; it never ends the host"
    );
    host.shutdown().unwrap();
}

#[test]
fn typed_runtime_rejections_set_known_and_unknown_commit_headers() {
    let bundle = || {
        ProductHostBundle::new(vec![ProductHostBundleEntry::new(
            "index.html",
            "text/html; charset=utf-8",
            b"<!doctype html>".to_vec(),
        )
        .unwrap()])
        .unwrap()
    };
    let host = ProductHost::start(
        FixtureRuntime::default(),
        ProductHostConfig::new(0, bundle()),
    )
    .unwrap();
    let body = r#"{"runtime":{"instanceId":"7","generation":"1","controlRevision":"2"}}"#;
    let rejected = request(&host.origin(), &format!(
        "POST /__rusty/product/runtime/control/release HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}", body.len(), body,
    ));
    assert!(rejected.starts_with("HTTP/1.1 200 OK"), "{rejected}");
    assert!(
        rejected.contains("X-Rusty-Commit-Disposition: not-applied\r\n"),
        "{rejected}"
    );
    assert!(rejected.contains("PRODUCT_HOST_CONTROL_UNSUPPORTED"));
    assert!(rejected.contains("\"disposition\":\"rejected-recoverable\""));
    assert!(!rejected.contains("\"recovery\""));
    assert!(!rejected.contains("X-Rusty-Output-Through:"));
    assert!(!host.termination_requested());
    let accepted = request(&host.origin(), "POST /__rusty/product/runtime/lifecycle/start HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}");
    assert!(accepted.contains("X-Rusty-Commit-Disposition: committed\r\n"));
    host.shutdown().unwrap();

    let host = ProductHost::start(
        FixtureRuntime {
            fail_lifecycle: true,
            ..Default::default()
        },
        ProductHostConfig::new(0, bundle()),
    )
    .unwrap();
    let rejected = request(&host.origin(), "POST /__rusty/product/runtime/lifecycle/start HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}");
    assert!(
        rejected.contains("X-Rusty-Commit-Disposition: unknown\r\n"),
        "{rejected}"
    );
    assert!(rejected.contains("FIXTURE_CALLBACK_UNKNOWN"));
    assert!(rejected.contains("\"disposition\":\"terminal\""));
    assert!(
        !host.termination_requested(),
        "a runtime error is reported; it never ends the host"
    );
    host.shutdown().unwrap();
}

#[test]
fn granted_ui_files_are_served_with_their_content_type_until_released() {
    let granted = Arc::new(std::sync::Mutex::new(vec![
        (7, "image/png", Arc::<[u8]>::from(&b"png body"[..])),
        (9, "font/woff2", Arc::<[u8]>::from(&b"font body"[..])),
    ]));
    let files = Arc::clone(&granted);
    let bundle = ProductHostBundle::new(vec![ProductHostBundleEntry::new(
        "index.html",
        "text/html; charset=utf-8",
        b"<!doctype html>".to_vec(),
    )
    .unwrap()])
    .unwrap();
    let host = ProductHost::start(
        FixtureRuntime::default(),
        ProductHostConfig::new(0, bundle).with_ui_files(Arc::new(move |id| {
            files
                .lock()
                .unwrap()
                .iter()
                .find(|(granted, _, _)| *granted == id)
                .map(|(_, content_type, bytes)| (*content_type, Arc::clone(bytes)))
        })),
    )
    .unwrap();
    let origin = host.origin();
    let get = |path: &str| {
        request(
            &origin,
            &format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"),
        )
    };
    let image = get("/__rusty/product/runtime/ui-images/7");
    assert!(image.starts_with("HTTP/1.1 200 OK\r\n"), "{image}");
    assert!(image.contains("Content-Type: image/png\r\n"));
    assert!(image.ends_with("png body"));
    let font = get("/__rusty/product/runtime/ui-fonts/9");
    assert!(font.starts_with("HTTP/1.1 200 OK\r\n"), "{font}");
    assert!(font.contains("Content-Type: font/woff2\r\n"));
    assert!(font.ends_with("font body"));
    for path in [
        "/__rusty/product/runtime/ui-images/8",
        "/__rusty/product/runtime/ui-images/x",
        "/__rusty/product/runtime/ui-fonts/8",
    ] {
        assert!(get(path).starts_with("HTTP/1.1 404"), "{path}");
    }
    granted.lock().unwrap().clear();
    assert!(get("/__rusty/product/runtime/ui-images/7").starts_with("HTTP/1.1 404"));
    assert!(get("/__rusty/product/runtime/ui-fonts/9").starts_with("HTTP/1.1 404"));
}
