use super::*;
use std::{
    io::{BufRead, BufReader, ErrorKind},
    net::{TcpListener, TcpStream},
};

/// A one-route-per-path HTTP/1.1 server answering each connection once.
fn serve(route: fn(&str, &mut TcpStream)) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let mut request = String::new();
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).unwrap() <= 2 {
                        break;
                    }
                    request.push_str(&header.to_ascii_lowercase());
                }
                let route_path = if path == "/echo" {
                    format!("/echo\n{request}")
                } else {
                    path
                };
                route(&route_path, &mut stream);
            });
        }
    });
    format!("http://{address}")
}

fn respond(stream: &mut TcpStream, status: &str, headers: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n{headers}\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).unwrap();
    let _ = stream.write_all(body);
}

fn routes(path: &str, stream: &mut TcpStream) {
    match path {
        "/index.json" => respond(
            stream,
            "200 OK",
            "etag: \"v1\"\r\nx-ratelimit-remaining: 59\r\n",
            b"{\"releases\":[]}",
        ),
        "/moved" => respond(stream, "302 Found", "location: /asset.bin\r\n", b""),
        "/asset.bin" => respond(stream, "200 OK", "", &[7u8; 300_000]),
        "/cached" => respond(stream, "304 Not Modified", "etag: \"v1\"\r\n", b""),
        "/missing" => respond(stream, "404 Not Found", "", b"no such asset"),
        "/truncated" => {
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\ncontent-length: 1000\r\nconnection: close\r\n\r\nonly a little",
            );
        }
        "/slow" => {
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\ncontent-length: 100000000\r\nconnection: close\r\n\r\n",
            );
            for _ in 0..600 {
                if stream.write_all(&[1u8; 1024]).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        // Headers and a little body, then silence on an open connection.
        "/hang" => {
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\ncontent-length: 100000000\r\nconnection: close\r\n\r\nsome bytes",
            );
            std::thread::sleep(Duration::from_secs(30));
        }
        echo if echo.starts_with("/echo\n") => {
            let body = echo["/echo\n".len()..].to_owned();
            respond(stream, "200 OK", "", body.as_bytes());
        }
        _ => respond(stream, "500 Internal Server Error", "", b""),
    }
}

/// A client that gives up soon, for the tests of the stall limit. The others
/// keep the real one, which a busy machine does not reach.
fn impatient() -> HttpClient {
    HttpClient {
        stall_after: Duration::from_secs(1),
        ..HttpClient::default()
    }
}

fn wait(transfer: &Transfer) -> TransferSnapshot {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let snapshot = transfer.snapshot();
        if snapshot.state != TransferState::Running || Instant::now() > deadline {
            return snapshot;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn header<'a>(snapshot: &'a TransferSnapshot, name: &str) -> Option<&'a str> {
    snapshot
        .headers
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

#[test]
fn a_get_completes_with_its_body_status_and_headers() {
    let server = serve(routes);
    let client = HttpClient::default();
    let done = wait(
        &client
            .start(
                &format!("{server}/index.json"),
                Headers::default(),
                Destination::Memory,
            )
            .unwrap(),
    );
    assert_eq!(done.state, TransferState::Completed);
    assert_eq!(done.status, 200);
    assert_eq!(&*done.body, b"{\"releases\":[]}");
    assert_eq!(header(&done, "etag"), Some("\"v1\""));
    assert_eq!(header(&done, "x-ratelimit-remaining"), Some("59"));

    let cached = wait(
        &client
            .start(
                &format!("{server}/cached"),
                Headers::default(),
                Destination::Memory,
            )
            .unwrap(),
    );
    assert_eq!(cached.state, TransferState::Completed, "a 304 completes");
    assert_eq!(cached.status, 304);
}

#[test]
fn product_headers_are_sent_and_empty_ones_omitted() {
    let server = serve(routes);
    let done = wait(
        &HttpClient::default()
            .start(
                &format!("{server}/echo"),
                Headers {
                    user_agent: "goldbox/1".to_owned(),
                    accept: "application/vnd.github+json".to_owned(),
                    bearer_token: "secret".to_owned(),
                    if_none_match: String::new(),
                },
                Destination::Memory,
            )
            .unwrap(),
    );
    let echoed = String::from_utf8(done.body.to_vec()).unwrap();
    assert!(echoed.contains("user-agent: goldbox/1"), "{echoed}");
    assert!(echoed.contains("accept: application/vnd.github+json"));
    assert!(echoed.contains("authorization: bearer secret"));
    assert!(!echoed.contains("if-none-match"));
}

#[test]
fn a_download_follows_redirects_and_appears_only_when_complete() {
    let server = serve(routes);
    let library = tempfile::tempdir().unwrap();
    let transfer = HttpClient::default()
        .start(
            &format!("{server}/moved"),
            Headers::default(),
            Destination::File {
                directory: library.path().to_owned(),
                file_name: "module.rpak".to_owned(),
            },
        )
        .unwrap();
    let done = wait(&transfer);
    assert_eq!(done.state, TransferState::Completed, "{}", done.diagnostic);
    assert_eq!(done.received_bytes, 300_000);
    assert_eq!(done.expected_bytes, 300_000);
    assert_eq!(
        library_files(library.path()).unwrap(),
        [("module.rpak".to_owned(), 300_000)]
    );
    assert_eq!(fs::read_dir(library.path()).unwrap().count(), 1);
}

#[test]
fn failed_downloads_leave_no_file() {
    let server = serve(routes);
    let library = tempfile::tempdir().unwrap();
    let client = HttpClient::default();
    let download = |path: &str| {
        wait(
            &client
                .start(
                    &format!("{server}{path}"),
                    Headers::default(),
                    Destination::File {
                        directory: library.path().to_owned(),
                        file_name: "module.rpak".to_owned(),
                    },
                )
                .unwrap(),
        )
    };
    let missing = download("/missing");
    assert_eq!(missing.state, TransferState::Failed(Failure::Status));
    assert_eq!(missing.status, 404);
    let truncated = download("/truncated");
    assert_eq!(
        truncated.state,
        TransferState::Failed(Failure::Interrupted),
        "{}",
        truncated.diagnostic
    );
    // Partial files are removed as their workers finish.
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(fs::read_dir(library.path()).unwrap().count(), 0);
}

#[test]
fn a_cancel_is_final_and_removes_the_partial_file() {
    let server = serve(routes);
    let library = tempfile::tempdir().unwrap();
    let transfer = HttpClient::default()
        .start(
            &format!("{server}/slow"),
            Headers::default(),
            Destination::File {
                directory: library.path().to_owned(),
                file_name: "big.rpak".to_owned(),
            },
        )
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while transfer.snapshot().received_bytes == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        transfer.snapshot().received_bytes > 0,
        "progress is reported"
    );
    assert!(library_files(library.path()).unwrap().is_empty());
    transfer.cancel();
    assert_eq!(transfer.snapshot().state, TransferState::Cancelled);
    let deadline = Instant::now() + Duration::from_secs(10);
    while fs::read_dir(library.path()).unwrap().count() != 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(fs::read_dir(library.path()).unwrap().count(), 0);
    assert_eq!(transfer.snapshot().state, TransferState::Cancelled);
}

/// Where nothing listens: below the ports `bind` hands out, so no test beside
/// takes it, as one takes a port that was just freed.
const CLOSED: &str = "127.0.0.1:1";

/// The system's refusal to connect to [`CLOSED`], in its own words, which
/// follow its language.
fn refusal() -> String {
    let refusal = TcpStream::connect(CLOSED).unwrap_err();
    assert_eq!(refusal.kind(), ErrorKind::ConnectionRefused);
    refusal.to_string()
}

#[test]
fn connection_failures_are_reported() {
    refusal();
    let done = wait(
        &HttpClient::default()
            .start(
                &format!("http://{CLOSED}/index.json"),
                Headers::default(),
                Destination::Memory,
            )
            .unwrap(),
    );
    assert_eq!(done.state, TransferState::Failed(Failure::Connect));
    assert!(!done.diagnostic.is_empty());
}

#[test]
fn requests_name_a_url_and_a_plain_file_name() {
    let client = HttpClient::default();
    assert!(client
        .start("not a url", Headers::default(), Destination::Memory)
        .is_err());
    assert!(client
        .start(
            "ftp://example.com/x",
            Headers::default(),
            Destination::Memory
        )
        .is_err());
    for name in ["", "..", "a/b", "a\\b", ".x.partial"] {
        assert!(check_file_name(name).is_err(), "{name}");
    }
    assert!(check_file_name("module-1.2.rpak").is_ok());
}

#[test]
fn a_new_download_removes_leftover_partials_of_its_name() {
    let library = tempfile::tempdir().unwrap();
    fs::write(library.path().join(".module.rpak.99-1.partial"), b"stale").unwrap();
    fs::write(library.path().join(".other.rpak.99-1.partial"), b"other").unwrap();
    fs::write(library.path().join("module.rpak"), b"installed").unwrap();
    let partial = Partial::claim(library.path(), "module.rpak");
    assert!(!library.path().join(".module.rpak.99-1.partial").exists());
    assert!(library.path().join(".other.rpak.99-1.partial").exists());
    assert_eq!(
        library_files(library.path()).unwrap(),
        [("module.rpak".to_owned(), 9)]
    );
    partial.release(false);
    assert!(remove_library_file(library.path(), "module.rpak").unwrap());
    assert!(!remove_library_file(library.path(), "module.rpak").unwrap());
}

fn partials(directory: &Path) -> usize {
    fs::read_dir(directory)
        .unwrap()
        .flatten()
        .filter(|entry| is_partial(&entry.file_name().to_string_lossy()))
        .count()
}

/// Waits until the worker has let go of its partial file: it deletes the file
/// first and then takes it off the list.
fn until_no_partials(directory: &Path) -> bool {
    let listed = || {
        let live = live_partials().lock().unwrap();
        live.iter().any(|path| path.starts_with(directory))
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while partials(directory) != 0 || listed() {
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

fn start_hanging_download(client: &HttpClient, server: &str, library: &Path) -> Transfer {
    client
        .start(
            &format!("{server}/hang"),
            Headers::default(),
            Destination::File {
                directory: library.to_owned(),
                file_name: "stuck.rpak".to_owned(),
            },
        )
        .unwrap()
}

fn hanging_download(server: &str, library: &Path) -> Transfer {
    let transfer = start_hanging_download(&HttpClient::default(), server, library);
    let deadline = Instant::now() + Duration::from_secs(5);
    while transfer.snapshot().received_bytes == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(partials(library), 1, "the body prefix is in a partial file");
    transfer
}

#[test]
fn a_cancel_frees_a_read_blocked_on_a_silent_server() {
    let server = serve(routes);
    let library = tempfile::tempdir().unwrap();
    let transfer = hanging_download(&server, library.path());
    transfer.cancel();
    assert!(
        until_no_partials(library.path()),
        "the worker left its partial file"
    );
    assert_eq!(transfer.snapshot().state, TransferState::Cancelled);
}

#[test]
fn a_stall_frees_its_worker_even_unobserved() {
    let server = serve(routes);
    let library = tempfile::tempdir().unwrap();
    let transfer = start_hanging_download(&impatient(), &server, library.path());
    // Nobody takes a snapshot, which would notice the stall too: the worker
    // does so itself.
    let deadline = Instant::now() + Duration::from_secs(20);
    while transfer.shared.lock().state == TransferState::Running && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        until_no_partials(library.path()),
        "the worker left its partial file"
    );
    let snapshot = transfer.snapshot();
    assert_eq!(snapshot.state, TransferState::Failed(Failure::Interrupted));
    assert!(
        snapshot.diagnostic.contains("no data arrived"),
        "{}",
        snapshot.diagnostic
    );
    // A restart of the same name starts clean and leaves one partial at most.
    let again = hanging_download(&server, library.path());
    again.cancel();
    assert!(until_no_partials(library.path()));
}

#[test]
fn the_interruptible_wrapper_keeps_what_its_connection_reports() {
    use ureq::unversioned::transport::LazyBuffers;
    #[derive(Debug)]
    struct Tls(LazyBuffers);
    impl Transport for Tls {
        fn buffers(&mut self) -> &mut dyn Buffers {
            &mut self.0
        }
        fn transmit_output(&mut self, _: usize, _: NextTimeout) -> Result<(), ureq::Error> {
            Ok(())
        }
        fn await_input(&mut self, _: NextTimeout) -> Result<bool, ureq::Error> {
            Ok(true)
        }
        fn is_open(&mut self) -> bool {
            true
        }
        fn is_tls(&self) -> bool {
            true
        }
    }
    let mut wrapped = InterruptibleTransport {
        inner: Box::new(Tls(LazyBuffers::new(64, 64))),
        shared: Arc::new(Shared::new(Some(STALL_TIMEOUT))),
    };
    // ureq refuses an https response from a transport that reports no TLS.
    assert!(wrapped.is_tls());
    assert!(wrapped.is_open());
}

/// Answers each request with `201 Created` and a body naming its method,
/// content type and body, after `delay`. Port zero is never listening.
fn serve_sends(delay: Duration) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let method = line.split_whitespace().next().unwrap_or("").to_owned();
                let (mut length, mut content_type) = (0usize, String::new());
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).unwrap() <= 2 {
                        break;
                    }
                    let (name, value) = header.split_once(':').unwrap();
                    match name.to_ascii_lowercase().as_str() {
                        "content-length" => length = value.trim().parse().unwrap(),
                        "content-type" => content_type = value.trim().to_owned(),
                        _ => {}
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                std::thread::sleep(delay);
                let mut answer = format!("{method} {content_type} ").into_bytes();
                answer.extend_from_slice(&body);
                respond(&mut stream, "201 Created", "", &answer);
            });
        }
    });
    format!("http://{address}")
}

fn payload(method: Method, content_type: &str, bytes: &[u8]) -> Payload {
    Payload {
        method,
        content_type: content_type.to_owned(),
        bytes: bytes.to_vec(),
    }
}

#[test]
fn a_post_and_a_put_send_their_body_and_read_the_answer() {
    let server = serve_sends(Duration::ZERO);
    let client = HttpClient::default();
    let post = wait(
        &client
            .send(
                &format!("{server}/wake"),
                Headers::default(),
                payload(Method::Post, "application/json", br#"{"turn":7}"#),
                None,
            )
            .unwrap(),
    );
    assert_eq!(post.state, TransferState::Completed);
    assert_eq!(post.status, 201);
    assert_eq!(&post.body[..], br#"POST application/json {"turn":7}"#);

    let put = wait(
        &client
            .send(
                &format!("{server}/state"),
                Headers::default(),
                payload(Method::Put, "", b"raw"),
                None,
            )
            .unwrap(),
    );
    assert_eq!(put.state, TransferState::Completed);
    assert_eq!(
        &put.body[..],
        b"PUT  raw",
        "an empty content type sends none"
    );
}

#[test]
fn a_send_does_not_follow_a_redirect() {
    let server = serve(routes);
    let done = wait(
        &HttpClient::default()
            .send(
                &format!("{server}/moved"),
                Headers::default(),
                payload(Method::Post, "text/plain", b"x"),
                None,
            )
            .unwrap(),
    );
    assert_eq!(done.state, TransferState::Completed);
    assert_eq!(done.status, 302);
}

/// The system's refusal is the proof: a connect that ran out of time is a
/// connect failure too, but its diagnostic says so. How soon it is read is
/// the machine's load.
#[test]
fn a_send_to_a_closed_port_fails_to_connect_as_refused() {
    let refusal = refusal();
    let done = wait(
        &HttpClient::default()
            .send(
                &format!("http://{CLOSED}/wake"),
                Headers::default(),
                payload(Method::Post, "application/json", b"{}"),
                None,
            )
            .unwrap(),
    );
    assert_eq!(done.state, TransferState::Failed(Failure::Connect));
    assert!(done.diagnostic.contains(&refusal), "{}", done.diagnostic);
}

#[test]
fn a_deadline_bounds_the_whole_send_and_replaces_the_stall_limit() {
    // Answers after twice the stall limit: a deadline beyond that completes.
    let client = impatient();
    let slow = serve_sends(client.stall_after * 2);
    let patient = wait(
        &client
            .send(
                &format!("{slow}/v1/chat/completions"),
                Headers::default(),
                payload(Method::Post, "application/json", b"{}"),
                Some(Duration::from_secs(60)),
            )
            .unwrap(),
    );
    assert_eq!(
        patient.state,
        TransferState::Completed,
        "{}",
        patient.diagnostic
    );

    // A connected request past its deadline reads as interrupted. `wait` gives
    // up long before this server answers or the real stall limit passes.
    let silent = serve_sends(STALL_TIMEOUT);
    let late = wait(
        &HttpClient::default()
            .send(
                &format!("{silent}/v1/chat/completions"),
                Headers::default(),
                payload(Method::Post, "application/json", b"{}"),
                Some(Duration::from_secs(2)),
            )
            .unwrap(),
    );
    assert_eq!(late.state, TransferState::Failed(Failure::Interrupted));
}
