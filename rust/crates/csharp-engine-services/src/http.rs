//! Outbound HTTPS for the product: `svc-http` transfers behind the generated
//! table. Workers never reach the product. Each product call begins with a
//! fresh snapshot of every transfer, so a call reads one consistent state.
use std::{collections::BTreeMap, ffi::c_void, path::PathBuf, sync::Arc, time::Duration};

use csharp_engine_abi::*;
use svc_http::{
    Destination, Failure, Headers, HttpClient, Method, Payload, RequestError, Transfer,
    TransferSnapshot, TransferState,
};

use crate::{
    composition::borrowed_utf8,
    operation_diagnostics::{serve, BorrowedResult},
    CsharpEngineServicesError,
};

struct Entry {
    /// None in a replay, which asks nobody: the tape has the answers.
    transfer: Option<Transfer>,
    snapshot: TransferSnapshot,
}

impl Entry {
    fn look(&mut self) {
        if let Some(transfer) = &self.transfer {
            self.snapshot = transfer.snapshot();
        }
        if !runtime_replay::is_held() {
            return;
        }
        let now = &self.snapshot;
        let (state, status, bytes, headers, body, diagnostic) = runtime_replay::value(
            "http",
            (
                now.state,
                now.status,
                [now.received_bytes, now.expected_bytes],
                now.headers.to_vec(),
                now.body.to_vec(),
                now.diagnostic.to_string(),
            ),
        );
        self.snapshot = TransferSnapshot {
            state,
            status,
            received_bytes: bytes[0],
            expected_bytes: bytes[1],
            headers: headers.into(),
            body: body.into(),
            diagnostic: diagnostic.into(),
        };
    }
}

pub(crate) struct RuntimeHttpBridge {
    /// Created on first use, so a product that never fetches starts nothing.
    client: Option<HttpClient>,
    transfers: BTreeMap<u64, Entry>,
    libraries: BTreeMap<u64, PathBuf>,
    next: u64,
    borrowed: BorrowedResult,
}

fn error(message: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new("CSHARP_HTTP", message)
}

impl RuntimeHttpBridge {
    pub(crate) fn new() -> Self {
        Self {
            client: None,
            transfers: BTreeMap::new(),
            libraries: BTreeMap::new(),
            next: 1,
            borrowed: BorrowedResult::default(),
        }
    }

    pub(crate) fn begin_call(&mut self) {
        for entry in self.transfers.values_mut() {
            if entry.snapshot.state == TransferState::Running {
                entry.look();
            }
        }
    }

    fn handle(&mut self) -> u64 {
        let value = self.next;
        self.next += 1;
        value
    }

    fn client(&mut self) -> &HttpClient {
        self.client.get_or_insert_with(HttpClient::default)
    }

    fn start(
        &mut self,
        url: NativeUtf8Slice,
        headers: Headers,
        destination: Destination,
    ) -> Result<NativeHttpTransferHandle, CsharpEngineServicesError> {
        let url = utf8(url, "url")?;
        self.track(|client| client.start(url, headers, destination))
    }

    fn track(
        &mut self,
        start: impl FnOnce(&HttpClient) -> Result<Transfer, RequestError>,
    ) -> Result<NativeHttpTransferHandle, CsharpEngineServicesError> {
        let transfer = if runtime_replay::replays() {
            None
        } else {
            Some(start(self.client()).map_err(|cause| error(cause.0))?)
        };
        let snapshot = TransferSnapshot {
            state: TransferState::Running,
            status: 0,
            received_bytes: 0,
            expected_bytes: 0,
            headers: Arc::default(),
            body: Arc::default(),
            diagnostic: Arc::default(),
        };
        let mut entry = Entry { transfer, snapshot };
        entry.look();
        let value = self.handle();
        self.transfers.insert(value, entry);
        Ok(NativeHttpTransferHandle { value })
    }

    fn get(
        &mut self,
        request: &NativeHttpGetRequest,
    ) -> Result<NativeHttpTransferHandle, CsharpEngineServicesError> {
        let headers = Headers {
            user_agent: utf8(request.user_agent, "user agent")?.to_owned(),
            accept: utf8(request.accept, "accept")?.to_owned(),
            bearer_token: utf8(request.bearer_token, "bearer token")?.to_owned(),
            if_none_match: utf8(request.if_none_match, "if-none-match")?.to_owned(),
        };
        self.start(request.url, headers, Destination::Memory)
    }

    fn send(
        &mut self,
        request: &NativeHttpSendRequest,
    ) -> Result<NativeHttpTransferHandle, CsharpEngineServicesError> {
        let url = utf8(request.url, "url")?;
        let headers = Headers {
            user_agent: utf8(request.user_agent, "user agent")?.to_owned(),
            accept: utf8(request.accept, "accept")?.to_owned(),
            bearer_token: utf8(request.bearer_token, "bearer token")?.to_owned(),
            if_none_match: String::new(),
        };
        let payload = Payload {
            method: match request.method {
                NativeHttpSendMethod::Post => Method::Post,
                NativeHttpSendMethod::Put => Method::Put,
            },
            content_type: utf8(request.content_type, "content type")?.to_owned(),
            // The one copy: the body leaves the product's memory with the call.
            bytes: unsafe { borrowed_bytes(request.body) }.to_vec(),
        };
        let deadline = (request.timeout_milliseconds != 0)
            .then(|| Duration::from_millis(request.timeout_milliseconds.into()));
        self.track(|client| client.send(url, headers, payload, deadline))
    }

    fn download(
        &mut self,
        request: &NativeHttpDownloadRequest,
    ) -> Result<NativeHttpTransferHandle, CsharpEngineServicesError> {
        let directory = self.library(request.library)?.clone();
        let headers = Headers {
            user_agent: utf8(request.user_agent, "user agent")?.to_owned(),
            accept: utf8(request.accept, "accept")?.to_owned(),
            bearer_token: utf8(request.bearer_token, "bearer token")?.to_owned(),
            if_none_match: String::new(),
        };
        let file_name = utf8(request.file_name, "file name")?.to_owned();
        self.start(
            request.url,
            headers,
            Destination::File {
                directory,
                file_name,
            },
        )
    }

    fn entry(&self, handle: NativeHttpTransferHandle) -> Result<&Entry, CsharpEngineServicesError> {
        self.transfers
            .get(&handle.value)
            .ok_or_else(|| error("unknown transfer"))
    }

    fn read(
        &self,
        handle: NativeHttpTransferHandle,
    ) -> Result<NativeHttpTransferReadout, CsharpEngineServicesError> {
        let snapshot = &self.entry(handle)?.snapshot;
        let (state, failure) = match snapshot.state {
            TransferState::Running => (NativeHttpTransferState::Running, NativeHttpFailure::None),
            TransferState::Completed => {
                (NativeHttpTransferState::Completed, NativeHttpFailure::None)
            }
            TransferState::Cancelled => {
                (NativeHttpTransferState::Cancelled, NativeHttpFailure::None)
            }
            TransferState::Failed(failure) => (
                NativeHttpTransferState::Failed,
                match failure {
                    Failure::Connect => NativeHttpFailure::Connect,
                    Failure::Interrupted => NativeHttpFailure::Interrupted,
                    Failure::Status => NativeHttpFailure::Status,
                    Failure::BodyTooLarge => NativeHttpFailure::BodyTooLarge,
                    Failure::Storage => NativeHttpFailure::Storage,
                    Failure::Protocol => NativeHttpFailure::Protocol,
                },
            ),
        };
        Ok(NativeHttpTransferReadout {
            state,
            failure,
            status: snapshot.status,
            received_bytes: snapshot.received_bytes,
            expected_bytes: snapshot.expected_bytes,
        })
    }

    fn read_headers(
        &mut self,
        handle: NativeHttpTransferHandle,
    ) -> Result<NativeHttpHeaderResult, CsharpEngineServicesError> {
        let headers = Arc::clone(&self.entry(handle)?.snapshot.headers);
        let values: Vec<NativeHttpHeader> = headers
            .iter()
            .map(|(name, value)| NativeHttpHeader {
                name: slice(name.as_bytes()),
                value: slice(value.as_bytes()),
            })
            .collect();
        let result = NativeHttpHeaderResult {
            headers: values.as_ptr(),
            headers_len: values.len(),
        };
        self.borrowed.hold((headers, values));
        Ok(result)
    }

    fn read_bytes(
        &mut self,
        handle: NativeHttpTransferHandle,
        diagnostic: bool,
    ) -> Result<NativeByteResult, CsharpEngineServicesError> {
        let snapshot = &self.entry(handle)?.snapshot;
        let bytes: Arc<[u8]> = if diagnostic {
            Arc::from(snapshot.diagnostic.as_bytes())
        } else if snapshot.state == TransferState::Completed {
            Arc::clone(&snapshot.body)
        } else {
            return Err(error("the transfer has not completed"));
        };
        let result = NativeByteResult {
            bytes: bytes.as_ptr(),
            len: bytes.len(),
        };
        self.borrowed.hold(bytes);
        Ok(result)
    }

    fn cancel(
        &mut self,
        handle: NativeHttpTransferHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let entry = self
            .transfers
            .get_mut(&handle.value)
            .ok_or_else(|| error("unknown transfer"))?;
        if let Some(transfer) = &entry.transfer {
            transfer.cancel();
        }
        entry.look();
        Ok(())
    }

    fn library(
        &self,
        handle: NativeHttpLibraryHandle,
    ) -> Result<&PathBuf, CsharpEngineServicesError> {
        self.libraries
            .get(&handle.value)
            .ok_or_else(|| error("unknown library"))
    }

    fn open_library(
        &mut self,
        request: &NativeHttpLibraryOpenRequest,
    ) -> Result<NativeHttpLibraryHandle, CsharpEngineServicesError> {
        let path = PathBuf::from(utf8(request.path, "library path")?);
        svc_http::open_library(&path).map_err(|cause| error(cause.0))?;
        let value = self.handle();
        self.libraries.insert(value, path);
        Ok(NativeHttpLibraryHandle { value })
    }

    fn read_library_files(
        &mut self,
        handle: NativeHttpLibraryHandle,
    ) -> Result<NativeHttpLibraryFileResult, CsharpEngineServicesError> {
        let files =
            svc_http::library_files(self.library(handle)?).map_err(|cause| error(cause.0))?;
        let values: Vec<NativeHttpLibraryFile> = files
            .iter()
            .map(|(name, byte_length)| NativeHttpLibraryFile {
                file_name: slice(name.as_bytes()),
                byte_length: *byte_length,
            })
            .collect();
        let result = NativeHttpLibraryFileResult {
            files: values.as_ptr(),
            files_len: values.len(),
        };
        self.borrowed.hold((files, values));
        Ok(result)
    }

    fn remove_library_file(
        &mut self,
        request: &NativeHttpLibraryFileRequest,
    ) -> Result<NativeHttpRemoveReceipt, CsharpEngineServicesError> {
        let file_name = utf8(request.file_name, "file name")?;
        let removed = svc_http::remove_library_file(self.library(request.library)?, file_name)
            .map_err(|cause| error(cause.0))?;
        Ok(NativeHttpRemoveReceipt { removed })
    }
}

/// The borrowed text, valid only during the ABI call that supplied it.
fn utf8<'call>(
    value: NativeUtf8Slice,
    field: &'static str,
) -> Result<&'call str, CsharpEngineServicesError> {
    unsafe { borrowed_utf8(value.bytes, value.len, field) }
}

/// The borrowed bytes, valid only during the ABI call that supplied them.
unsafe fn borrowed_bytes<'call>(value: NativeByteSlice) -> &'call [u8] {
    if value.len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(value.bytes, value.len) }
    }
}

fn slice(bytes: &[u8]) -> NativeUtf8Slice {
    NativeUtf8Slice {
        bytes: bytes.as_ptr(),
        len: bytes.len(),
    }
}

unsafe extern "C" fn get(
    context: *mut c_void,
    input: *const NativeHttpGetRequest,
    result: *mut NativeHttpTransferHandle,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        receipt,
        |bridge: &mut RuntimeHttpBridge| bridge.get(&*input),
    )
}

unsafe extern "C" fn download(
    context: *mut c_void,
    input: *const NativeHttpDownloadRequest,
    result: *mut NativeHttpTransferHandle,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        receipt,
        |bridge: &mut RuntimeHttpBridge| bridge.download(&*input),
    )
}

unsafe extern "C" fn send(
    context: *mut c_void,
    input: *const NativeHttpSendRequest,
    result: *mut NativeHttpTransferHandle,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        receipt,
        |bridge: &mut RuntimeHttpBridge| bridge.send(&*input),
    )
}

unsafe extern "C" fn read(
    context: *mut c_void,
    handle: NativeHttpTransferHandle,
    result: *mut NativeHttpTransferReadout,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        receipt,
        |bridge: &mut RuntimeHttpBridge| bridge.read(handle),
    )
}

unsafe extern "C" fn read_headers(
    context: *mut c_void,
    handle: NativeHttpTransferHandle,
    result: *mut NativeHttpHeaderResult,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        receipt,
        |bridge: &mut RuntimeHttpBridge| bridge.read_headers(handle),
    )
}

unsafe extern "C" fn read_body(
    context: *mut c_void,
    handle: NativeHttpTransferHandle,
    result: *mut NativeByteResult,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        receipt,
        |bridge: &mut RuntimeHttpBridge| bridge.read_bytes(handle, false),
    )
}

unsafe extern "C" fn read_diagnostic(
    context: *mut c_void,
    handle: NativeHttpTransferHandle,
    result: *mut NativeByteResult,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        receipt,
        |bridge: &mut RuntimeHttpBridge| bridge.read_bytes(handle, true),
    )
}

unsafe extern "C" fn cancel(
    context: *mut c_void,
    handle: NativeHttpTransferHandle,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        receipt,
        |bridge: &mut RuntimeHttpBridge| bridge.cancel(handle),
    )
}

/// Releases a transfer, cancelling it if it is still running.
unsafe extern "C" fn destroy_transfer(
    context: *mut c_void,
    handle: NativeHttpTransferHandle,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        receipt,
        |bridge: &mut RuntimeHttpBridge| {
            bridge
                .transfers
                .remove(&handle.value)
                .map(drop)
                .ok_or_else(|| error("unknown transfer"))
        },
    )
}

unsafe extern "C" fn open_library(
    context: *mut c_void,
    input: *const NativeHttpLibraryOpenRequest,
    result: *mut NativeHttpLibraryHandle,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        receipt,
        |bridge: &mut RuntimeHttpBridge| bridge.open_library(&*input),
    )
}

/// Forgets a library. Its files, and downloads into it, are unaffected.
unsafe extern "C" fn destroy_library(
    context: *mut c_void,
    handle: NativeHttpLibraryHandle,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        receipt,
        |bridge: &mut RuntimeHttpBridge| {
            bridge
                .libraries
                .remove(&handle.value)
                .map(drop)
                .ok_or_else(|| error("unknown library"))
        },
    )
}

unsafe extern "C" fn read_library_files(
    context: *mut c_void,
    handle: NativeHttpLibraryHandle,
    result: *mut NativeHttpLibraryFileResult,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        receipt,
        |bridge: &mut RuntimeHttpBridge| bridge.read_library_files(handle),
    )
}

unsafe extern "C" fn remove_library_file(
    context: *mut c_void,
    input: *const NativeHttpLibraryFileRequest,
    result: *mut NativeHttpRemoveReceipt,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        receipt,
        |bridge: &mut RuntimeHttpBridge| bridge.remove_library_file(&*input),
    )
}

pub(crate) fn api(bridge: &mut RuntimeHttpBridge) -> NativeHttpApi {
    NativeHttpApi {
        context: (bridge as *mut RuntimeHttpBridge).cast(),
        get,
        download,
        send,
        read,
        read_headers,
        read_body,
        read_diagnostic,
        cancel,
        destroy_transfer,
        open_library,
        destroy_library,
        read_library_files,
        remove_library_file,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composition::ABI_OK;
    use crate::operation_diagnostics::{empty_receipt, receipt_codes};
    use std::{
        io::{BufRead, BufReader, ErrorKind, Write},
        net::{TcpListener, TcpStream},
        time::{Duration, Instant},
    };

    fn text(value: &str) -> NativeUtf8Slice {
        slice(value.as_bytes())
    }

    fn serve_once(body: &'static [u8]) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 2 {
                line.clear();
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\netag: \"v7\"\r\nconnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(body).unwrap();
        });
        format!("http://{address}/module.rpak")
    }

    fn settle(
        bridge: &mut RuntimeHttpBridge,
        handle: NativeHttpTransferHandle,
    ) -> NativeHttpTransferReadout {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            bridge.begin_call();
            let readout = bridge.read(handle).unwrap();
            if readout.state != NativeHttpTransferState::Running || Instant::now() > deadline {
                return readout;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn observations_change_only_when_a_call_begins() {
        let mut bridge = RuntimeHttpBridge::new();
        let api = api(&mut bridge);
        let url = serve_once(b"hello");
        let request = NativeHttpGetRequest {
            url: text(&url),
            user_agent: text(""),
            accept: text(""),
            bearer_token: text(""),
            if_none_match: text(""),
        };
        let mut handle = NativeHttpTransferHandle::default();
        let mut receipt = empty_receipt();
        assert_eq!(
            unsafe { (api.get)(api.context, &request, &mut handle, &mut receipt) },
            ABI_OK
        );
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            bridge.read(handle).unwrap().state,
            NativeHttpTransferState::Running,
            "a call sees the snapshot taken when it began"
        );
        let done = settle(&mut bridge, handle);
        assert_eq!(done.state, NativeHttpTransferState::Completed);
        assert_eq!(
            (done.status, done.received_bytes, done.expected_bytes),
            (200, 5, 5)
        );

        let body = bridge.read_bytes(handle, false).unwrap();
        assert_eq!(
            unsafe { std::slice::from_raw_parts(body.bytes, body.len) },
            b"hello"
        );
        let headers = bridge.read_headers(handle).unwrap();
        let headers = unsafe { std::slice::from_raw_parts(headers.headers, headers.headers_len) };
        let etag = headers
            .iter()
            .find(|header| unsafe { std::slice::from_raw_parts(header.name.bytes, header.name.len) } == b"etag")
            .map(|header| unsafe { std::slice::from_raw_parts(header.value.bytes, header.value.len) }.to_vec());
        assert_eq!(etag.as_deref(), Some(&b"\"v7\""[..]));

        assert_eq!(
            unsafe { destroy_transfer(api.context, handle, std::ptr::null_mut()) },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                (api.read)(
                    api.context,
                    handle,
                    &mut NativeHttpTransferReadout {
                        state: NativeHttpTransferState::Running,
                        failure: NativeHttpFailure::None,
                        status: 0,
                        received_bytes: 0,
                        expected_bytes: 0,
                    },
                    &mut receipt,
                )
            },
            0
        );
        assert_eq!(receipt_codes(&receipt), ["CSHARP_HTTP"]);
    }

    #[test]
    fn a_library_receives_downloads_and_lists_and_removes_files() {
        let mut bridge = RuntimeHttpBridge::new();
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("modules");
        let library = bridge
            .open_library(&NativeHttpLibraryOpenRequest {
                path: text(path.to_str().unwrap()),
            })
            .unwrap();
        let url = serve_once(b"container bytes");
        let handle = bridge
            .download(&NativeHttpDownloadRequest {
                library,
                file_name: text("castle-1.0.rpak"),
                url: text(&url),
                user_agent: text(""),
                accept: text(""),
                bearer_token: text(""),
            })
            .unwrap();
        assert_eq!(
            settle(&mut bridge, handle).state,
            NativeHttpTransferState::Completed
        );
        let files = bridge.read_library_files(library).unwrap();
        let files = unsafe { std::slice::from_raw_parts(files.files, files.files_len) };
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].byte_length, 15);
        assert!(
            bridge.read_bytes(handle, false).unwrap().len == 0,
            "a download keeps no body"
        );
        let file = |name| NativeHttpLibraryFileRequest {
            library,
            file_name: text(name),
        };
        assert!(
            bridge
                .remove_library_file(&file("castle-1.0.rpak"))
                .unwrap()
                .removed
        );
        assert!(
            !bridge
                .remove_library_file(&file("castle-1.0.rpak"))
                .unwrap()
                .removed
        );
        assert!(bridge.remove_library_file(&file("../escape")).is_err());
    }

    fn send_request(url: &str, body: &[u8], timeout_milliseconds: u32) -> NativeHttpSendRequest {
        NativeHttpSendRequest {
            method: NativeHttpSendMethod::Post,
            url: text(url),
            content_type: text("application/json"),
            body: NativeByteSlice {
                bytes: body.as_ptr(),
                len: body.len(),
            },
            user_agent: text(""),
            accept: text("application/json"),
            bearer_token: text(""),
            timeout_milliseconds,
        }
    }

    #[test]
    fn a_json_post_round_trips_through_the_table() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/wake", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = Vec::new();
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                head.push(line.trim_end().to_owned());
            }
            let mut body = vec![0; length];
            std::io::Read::read_exact(&mut reader, &mut body).unwrap();
            let answer = br#"{"woken":true}"#;
            write!(
                stream,
                "HTTP/1.1 202 Accepted\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                answer.len()
            )
            .unwrap();
            stream.write_all(answer).unwrap();
            (head, body)
        });

        let mut bridge = RuntimeHttpBridge::new();
        let api = api(&mut bridge);
        let mut body = br#"{"instance":"tales","turnId":7}"#.to_vec();
        let request = send_request(&url, &body, 0);
        let mut handle = NativeHttpTransferHandle::default();
        let mut receipt = empty_receipt();
        assert_eq!(
            unsafe { (api.send)(api.context, &request, &mut handle, &mut receipt) },
            ABI_OK
        );
        // The body was copied during the call; the caller may reuse it.
        body.fill(b'#');

        let done = settle(&mut bridge, handle);
        assert_eq!(done.state, NativeHttpTransferState::Completed);
        assert_eq!(done.status, 202);
        let answer = bridge.read_bytes(handle, false).unwrap();
        assert_eq!(
            unsafe { std::slice::from_raw_parts(answer.bytes, answer.len) },
            br#"{"woken":true}"#
        );
        let (head, sent) = server.join().unwrap();
        assert_eq!(head[0], "POST /wake HTTP/1.1");
        let head: Vec<String> = head.iter().map(|line| line.to_ascii_lowercase()).collect();
        assert!(
            head.contains(&"content-type: application/json".to_owned()),
            "{head:?}"
        );
        assert!(
            head.contains(&"accept: application/json".to_owned()),
            "{head:?}"
        );
        assert_eq!(sent, br#"{"instance":"tales","turnId":7}"#);
    }

    /// The system's refusal is the proof: a connect that ran out of time is
    /// a connect failure too, but its diagnostic says so. How soon it is read
    /// is the machine's load.
    #[test]
    fn a_post_to_a_closed_port_fails_to_connect_as_refused() {
        // Below the range `bind` hands out, so nothing else takes it.
        let address = "127.0.0.1:1";
        // In the system's own words, which follow its language.
        let refusal = TcpStream::connect(address).unwrap_err();
        assert_eq!(refusal.kind(), ErrorKind::ConnectionRefused);
        let url = format!("http://{address}/wake");
        let mut bridge = RuntimeHttpBridge::new();
        let handle = bridge.send(&send_request(&url, b"{}", 0)).unwrap();
        let done = settle(&mut bridge, handle);
        let diagnostic = &bridge.entry(handle).unwrap().snapshot.diagnostic;
        assert_eq!(
            (done.state, done.failure),
            (NativeHttpTransferState::Failed, NativeHttpFailure::Connect),
            "{diagnostic}"
        );
        assert!(diagnostic.contains(&refusal.to_string()), "{diagnostic}");
    }

    #[test]
    fn a_bad_url_is_refused_at_the_call() {
        let mut bridge = RuntimeHttpBridge::new();
        let refused = bridge.get(&NativeHttpGetRequest {
            url: text("github.com/owner/repo"),
            user_agent: text(""),
            accept: text(""),
            bearer_token: text(""),
            if_none_match: text(""),
        });
        assert!(refused.is_err());
        assert!(bridge.transfers.is_empty());
    }
}
