mod support;

use futures_util::{SinkExt, StreamExt};
use riffra_control::{
    CommandResult, ConnectionRole, ControlRequest, ControlResponse, EndpointDescriptor,
    HelloRequest, HelloResponse, LocalHostRegistration, LocalHostRegistry, transport,
};
use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use support::{RunningHost, attached, discovered_instance_id, success_json};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest, http::HeaderValue};

const ALLOWED_USER: &str = "tester@example.ts.net";
const FORBIDDEN_BODY: &str =
    r#"{"code":"forbidden","message":"request is not allowed","details":null}"#;

struct WebProcess {
    child: Child,
    port: u16,
    host_header: String,
    origin: String,
    log_path: PathBuf,
}

impl WebProcess {
    fn start(instance_id: &str, web_root: &Path, data_root: &Path) -> Self {
        Self::launch(instance_id, web_root, data_root, false)
    }

    fn start_managed(instance_id: &str, web_root: &Path, data_root: &Path) -> Self {
        Self::launch(instance_id, web_root, data_root, true)
    }

    fn launch(
        instance_id: &str,
        web_root: &Path,
        data_root: &Path,
        managed_by_stdin: bool,
    ) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a free port should be found");
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let origin = format!("http://localhost:{port}");
        let log_path = data_root.join("web.stderr.log");
        let stderr = fs::File::create(&log_path).expect("web log should be created");
        let mut command = Command::new(env!("CARGO_BIN_EXE_riffra"));
        command
            .args([
                "web",
                "--origin",
                &origin,
                "--allow-user",
                ALLOWED_USER,
                "--port",
                &port.to_string(),
                "--host",
                instance_id,
            ])
            .env("RIFFRA_WEB_ROOT", web_root)
            .stderr(stderr);
        if managed_by_stdin {
            command
                .arg("--managed-by-stdin")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped());
        } else {
            command.stdout(Stdio::null());
        }
        let child = command.spawn().expect("riffra web should start");
        let mut process = Self {
            child,
            port,
            host_header: format!("localhost:{port}"),
            origin,
            log_path,
        };
        process.wait_until_listening();
        process
    }

    fn wait_for_exit(&mut self, timeout: Duration) -> ExitStatus {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self
                .child
                .try_wait()
                .expect("web process status should be readable")
            {
                return status;
            }
            if Instant::now() >= deadline {
                let log = fs::read_to_string(&self.log_path).unwrap_or_default();
                panic!(
                    "riffra web did not exit within {} seconds: {log}",
                    timeout.as_secs()
                );
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn wait_until_listening(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        let address: SocketAddr = format!("127.0.0.1:{}", self.port).parse().unwrap();
        loop {
            if let Some(status) = self
                .child
                .try_wait()
                .expect("web process status should be readable")
            {
                let log = fs::read_to_string(&self.log_path).unwrap_or_default();
                panic!("riffra web exited before listening ({status}): {log}");
            }
            if TcpStream::connect_timeout(&address, Duration::from_millis(100)).is_ok() {
                return;
            }
            if Instant::now() >= deadline {
                let log = fs::read_to_string(&self.log_path).unwrap_or_default();
                panic!("riffra web did not listen within ten seconds: {log}");
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<&[u8]>,
    ) -> HttpResponse {
        http_request(self.port, method, path, headers, body)
    }

    fn allowed_headers(&self) -> Vec<(&'static str, &str)> {
        vec![
            ("Host", self.host_header.as_str()),
            ("Tailscale-User-Login", ALLOWED_USER),
        ]
    }

    fn command_headers(&self) -> Vec<(&'static str, &str)> {
        let mut headers = self.allowed_headers();
        headers.push(("Origin", self.origin.as_str()));
        headers.push(("Content-Type", "application/json"));
        headers
    }

    fn command(&self, body: Value) -> HttpResponse {
        self.request(
            "POST",
            "/api/commands",
            &self.command_headers(),
            Some(&serde_json::to_vec(&body).unwrap()),
        )
    }
}

impl Drop for WebProcess {
    fn drop(&mut self) {
        if self
            .child
            .try_wait()
            .expect("web process status should be readable")
            .is_none()
        {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

struct HttpResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpResponse {
    fn parse(bytes: &[u8]) -> Self {
        let separator = bytes
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .expect("response should contain a header terminator");
        let head = String::from_utf8_lossy(&bytes[..separator]);
        let mut lines = head.split("\r\n");
        let status_line = lines.next().expect("status line should exist");
        let status = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|value| value.parse().ok())
            .expect("status line should contain a status code");
        let headers = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
            .collect();
        Self {
            status,
            headers,
            body: bytes[separator + 4..].to_vec(),
        }
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header == name)
            .map(|(_, value)| value.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|error| {
            panic!(
                "response body was not JSON ({error}): {}",
                String::from_utf8_lossy(&self.body)
            )
        })
    }
}

fn prepare_web_root(data_root: &Path) -> PathBuf {
    let root = data_root.join("web");
    fs::create_dir_all(root.join("assets")).unwrap();
    fs::write(
        root.join("web.html"),
        b"<!doctype html><title>Riffra Web</title>",
    )
    .unwrap();
    fs::write(root.join("manifest.webmanifest"), br#"{"name":"Riffra"}"#).unwrap();
    fs::write(root.join("icon-192.png"), b"icon-192").unwrap();
    fs::write(root.join("icon-512.png"), b"icon-512").unwrap();
    fs::write(root.join("assets/app.js"), b"console.log('web');").unwrap();
    root
}

fn assert_security_headers(response: &HttpResponse) {
    assert_eq!(
        response.header("content-security-policy"),
        Some("default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:")
    );
    assert_eq!(response.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(response.header("referrer-policy"), Some("no-referrer"));
}

fn assert_forbidden(response: &HttpResponse) {
    assert_eq!(response.status, 403);
    assert_eq!(response.body, FORBIDDEN_BODY.as_bytes());
    assert_security_headers(response);
}

#[test]
fn web_gateway_serves_static_commands_and_events() {
    let mut host = RunningHost::start(true);
    let data_root = host.data_root().to_path_buf();
    let instance_id = discovered_instance_id(&data_root);
    let web_root = prepare_web_root(&data_root);
    let web = WebProcess::start(&instance_id, &web_root, &data_root);

    let static_response = web.request("GET", "/", &web.allowed_headers(), None);
    assert_eq!(static_response.status, 200);
    assert_eq!(
        static_response.body,
        b"<!doctype html><title>Riffra Web</title>"
    );
    assert_eq!(static_response.header("cache-control"), Some("no-cache"));
    assert_security_headers(&static_response);

    for (path, body) in [
        ("/manifest.webmanifest", br#"{"name":"Riffra"}"#.as_slice()),
        ("/icon-192.png", b"icon-192".as_slice()),
        ("/icon-512.png", b"icon-512".as_slice()),
    ] {
        let response = web.request("GET", path, &web.allowed_headers(), None);
        assert_eq!(response.status, 200, "{path}");
        assert_eq!(response.body, body, "{path}");
        assert_eq!(response.header("cache-control"), Some("no-cache"), "{path}");
        assert_security_headers(&response);
    }

    let asset_response = web.request("GET", "/assets/app.js", &web.allowed_headers(), None);
    assert_eq!(asset_response.status, 200);
    assert!(
        asset_response
            .header("cache-control")
            .is_some_and(|value| value.contains("immutable"))
    );
    assert_security_headers(&asset_response);

    let missing_response = web.request("GET", "/assets/missing.js", &web.allowed_headers(), None);
    assert_eq!(missing_response.status, 404);
    assert_eq!(missing_response.header("cache-control"), Some("no-cache"));
    assert_security_headers(&missing_response);

    let hidden_route = web.request(
        "GET",
        "/does-not-exist",
        &[("Host", web.host_header.as_str())],
        None,
    );
    assert_forbidden(&hidden_route);
    let hidden_asset = web.request(
        "GET",
        "/assets/app.js",
        &[("Host", web.host_header.as_str())],
        None,
    );
    assert_forbidden(&hidden_asset);

    let bootstrap = web.command(json!({
        "command": "host.bootstrap",
        "params": {},
        "expectedProjectId": null,
    }));
    assert_eq!(bootstrap.status, 200);
    let bootstrap = bootstrap.json();
    assert_eq!(bootstrap["safeMode"], true);
    let project_id = bootstrap["projectState"]["activeProjectId"]
        .as_str()
        .expect("bootstrap should report the active Project")
        .to_owned();

    let rejected = web.command(json!({
        "command": "render.start",
        "params": {},
        "expectedProjectId": project_id.clone(),
    }));
    assert_eq!(rejected.status, 403);
    let body = rejected.json();
    assert_eq!(body["code"], "forbidden");
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|message| message.contains("computer running Riffra")),
        "{body}"
    );
    assert_security_headers(&rejected);

    let track = success_json(
        attached(
            &instance_id,
            &["track", "add", "--name", "Web Test", "--kind", "instrument"],
        ),
        "track.add",
    );
    let track_id = track["result"]["value"]["createdEntityIds"]["tracks"][0]
        .as_str()
        .expect("track.add should report the new Track")
        .to_owned();

    let runtime = tokio::runtime::Runtime::new().expect("test runtime should start");
    runtime.block_on(async {
        let mut request = format!("ws://127.0.0.1:{}/api/events", web.port)
            .into_client_request()
            .expect("WebSocket request should build");
        request
            .headers_mut()
            .insert("Host", HeaderValue::from_str(&web.host_header).unwrap());
        request
            .headers_mut()
            .insert("Origin", HeaderValue::from_str(&web.origin).unwrap());
        request.headers_mut().insert(
            "Tailscale-User-Login",
            HeaderValue::from_static(ALLOWED_USER),
        );
        let (mut socket, _) = tokio_tungstenite::connect_async(request)
            .await
            .expect("WebSocket should connect");

        let update_port = web.port;
        let update_host = web.host_header.clone();
        let update_origin = web.origin.clone();
        let update_track = track_id.clone();
        let update_project = project_id.clone();
        let update = tokio::task::spawn_blocking(move || {
            let body = serde_json::to_vec(&json!({
                "command": "track.update",
                "params": {"trackId": update_track, "gainDb": -3.0},
                "expectedProjectId": update_project,
            }))
            .unwrap();
            let headers = [
                ("Host", update_host.as_str()),
                ("Origin", update_origin.as_str()),
                ("Tailscale-User-Login", ALLOWED_USER),
                ("Content-Type", "application/json"),
            ];
            http_request(update_port, "POST", "/api/commands", &headers, Some(&body))
        })
        .await
        .unwrap();
        assert_eq!(
            update.status,
            200,
            "{}",
            String::from_utf8_lossy(&update.body)
        );

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .expect("canonical-state-changed did not arrive");
            let message = tokio::time::timeout(remaining, socket.next())
                .await
                .expect("canonical-state-changed timed out")
                .expect("WebSocket closed before canonical-state-changed")
                .expect("WebSocket read failed");
            match message {
                Message::Text(text) => {
                    let frame: Value = serde_json::from_str(text.as_str()).unwrap();
                    if frame["event"] == "canonical-state-changed" {
                        break;
                    }
                }
                Message::Ping(_) => {
                    socket.flush().await.unwrap();
                }
                Message::Close(frame) => {
                    panic!("WebSocket closed before canonical-state-changed: {frame:?}")
                }
                _ => {}
            }
        }

        let shutdown_instance = instance_id.clone();
        let shutdown = tokio::task::spawn_blocking(move || {
            success_json(
                attached(&shutdown_instance, &["host", "shutdown"]),
                "host.shutdown",
            )
        })
        .await
        .unwrap();
        assert_eq!(shutdown["result"]["type"], "ok");

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .expect("WebSocket did not close after Host shutdown");
            let message = tokio::time::timeout(remaining, socket.next())
                .await
                .expect("WebSocket close timed out")
                .expect("WebSocket ended without a close frame")
                .expect("WebSocket read failed");
            match message {
                Message::Close(frame) => {
                    let frame = frame.expect("close frame should carry a code");
                    assert_eq!(u16::from(frame.code), 1012);
                    break;
                }
                Message::Ping(_) => {
                    socket.flush().await.unwrap();
                }
                _ => {}
            }
        }
    });
    host.wait_for_shutdown();
}

#[test]
fn web_process_managed_by_stdin_exits_when_stdin_closes() {
    // Arrange
    let host = RunningHost::start(true);
    let data_root = host.data_root().to_path_buf();
    let instance_id = discovered_instance_id(&data_root);
    let web_root = prepare_web_root(&data_root);
    let mut web = WebProcess::start_managed(&instance_id, &web_root, &data_root);

    // Act
    drop(web.child.stdin.take());
    let status = web.wait_for_exit(Duration::from_secs(10));

    // Assert
    assert!(
        status.success(),
        "riffra web failed ({status}): {}",
        fs::read_to_string(&web.log_path).unwrap_or_default()
    );
    let mut stdout = String::new();
    web.child
        .stdout
        .take()
        .expect("managed web stdout should be piped")
        .read_to_string(&mut stdout)
        .expect("web stdout should be readable");
    assert_eq!(stdout, "riffra web ready\n");
}

struct FakeOutputHost {
    instance_id: String,
    descriptor: EndpointDescriptor,
    registry: LocalHostRegistry,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
    seen: mpsc::Receiver<bool>,
}

impl FakeOutputHost {
    fn start(data_root: &Path, block: Vec<u8>) -> Self {
        let instance_id = format!("web-output-{}", riffra_core::new_instance_id());
        let descriptor = EndpointDescriptor::new(instance_id.clone(), std::process::id());
        let mut listener = transport::LocalControlListener::bind(descriptor.endpoint()).unwrap();
        let registry = LocalHostRegistry::current_user();
        let registration =
            LocalHostRegistration::from_descriptor(data_root, &descriptor, riffra_core::now_ms());
        registry.register(&registration).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let server_descriptor = descriptor.clone();
        let (seen_sender, seen_receiver) = mpsc::channel();
        let thread = thread::spawn(move || {
            while !thread_stop.load(Ordering::Acquire) {
                let Ok(stream) = listener.accept() else {
                    break;
                };
                if thread_stop.load(Ordering::Acquire) {
                    break;
                }
                let descriptor = server_descriptor.clone();
                let stop = Arc::clone(&thread_stop);
                let block = block.clone();
                let seen = seen_sender.clone();
                thread::spawn(move || {
                    serve_fake_output_host(stream, descriptor, block, stop, seen);
                });
            }
        });
        Self {
            instance_id,
            descriptor,
            registry,
            stop,
            thread: Some(thread),
            seen: seen_receiver,
        }
    }
}

impl Drop for FakeOutputHost {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = transport::connect(self.descriptor.endpoint());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = self.registry.unregister(&self.instance_id);
    }
}

fn serve_fake_output_host(
    mut stream: Box<dyn transport::ReadWrite>,
    descriptor: EndpointDescriptor,
    block: Vec<u8>,
    stop: Arc<AtomicBool>,
    seen: mpsc::Sender<bool>,
) {
    let hello: HelloRequest = match transport::read_frame(&mut *stream) {
        Ok(hello) => hello,
        Err(_) => return,
    };
    match hello.role {
        ConnectionRole::Command => {
            if transport::write_frame(
                &mut *stream,
                &HelloResponse::new(descriptor.instance_id.clone(), descriptor.pid),
            )
            .is_err()
            {
                return;
            }
            let request: ControlRequest = match transport::read_frame(&mut *stream) {
                Ok(request) => request,
                Err(_) => return,
            };
            let result = CommandResult {
                result_type: "hostStatus".into(),
                value: json!({
                    "instanceId": descriptor.instance_id,
                    "pid": descriptor.pid,
                    "safeMode": true,
                    "dataRoot": "",
                    "runtimeGeneration": 0,
                    "rendering": false,
                    "recording": false,
                }),
            };
            let response = ControlResponse::success(request.request_id, 0, result);
            let _ = transport::write_frame(&mut *stream, &response);
        }
        ConnectionRole::Output { silence_device } => {
            let _ = seen.send(silence_device);
            if transport::write_frame(
                &mut *stream,
                &HelloResponse::new(descriptor.instance_id.clone(), descriptor.pid),
            )
            .is_err()
            {
                return;
            }
            if transport::write_frame_payload(&mut *stream, &block).is_err() {
                return;
            }
            while !stop.load(Ordering::Acquire) {
                match stream.wait_readable(Duration::from_millis(50)) {
                    Ok(true) => {
                        let mut byte = [0_u8; 1];
                        match Read::read(&mut *stream, &mut byte) {
                            Ok(0) | Err(_) => return,
                            Ok(_) => {}
                        }
                    }
                    Ok(false) => {}
                    Err(_) => return,
                }
            }
        }
        ConnectionRole::Events => {}
    }
}

#[test]
fn web_gateway_relays_host_output_blocks_unchanged() {
    let directory = tempfile::tempdir().unwrap();
    let data_root = directory.path();
    let web_root = prepare_web_root(data_root);
    let mut block = Vec::new();
    block.extend_from_slice(&48_000_u32.to_le_bytes());
    block.extend_from_slice(&7_u32.to_le_bytes());
    block.extend_from_slice(&1_024_u64.to_le_bytes());
    block.extend_from_slice(&[0x34, 0x12, 0x78, 0x56]);
    let host = FakeOutputHost::start(data_root, block.clone());
    let web = WebProcess::start(&host.instance_id, &web_root, data_root);
    let runtime = tokio::runtime::Runtime::new().expect("test runtime should start");
    let received = runtime.block_on(async {
        let mut request = format!("ws://127.0.0.1:{}/api/output?silenceDevice=true", web.port)
            .into_client_request()
            .expect("WebSocket request should build");
        request
            .headers_mut()
            .insert("Host", HeaderValue::from_str(&web.host_header).unwrap());
        request
            .headers_mut()
            .insert("Origin", HeaderValue::from_str(&web.origin).unwrap());
        request.headers_mut().insert(
            "Tailscale-User-Login",
            HeaderValue::from_static(ALLOWED_USER),
        );
        let (mut socket, _) = tokio_tungstenite::connect_async(request)
            .await
            .expect("WebSocket should connect");
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match socket.next().await {
                    Some(Ok(Message::Binary(bytes))) => break bytes.to_vec(),
                    Some(Ok(Message::Ping(_))) => {
                        socket.flush().await.unwrap();
                    }
                    Some(Ok(Message::Close(frame))) => {
                        panic!("WebSocket closed before the output block: {frame:?}")
                    }
                    Some(Ok(_)) => {}
                    Some(Err(error)) => panic!("WebSocket read failed: {error}"),
                    None => panic!("WebSocket ended before the output block"),
                }
            }
        })
        .await
        .expect("output block timed out")
    });

    assert_eq!(received, block);
    assert!(host.seen.recv_timeout(Duration::from_secs(5)).unwrap());
}

fn http_request(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> HttpResponse {
    let mut request = format!("{method} {path} HTTP/1.1\r\n");
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("Connection: close\r\n");
    if let Some(body) = body {
        request.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    request.push_str("\r\n");
    let mut stream =
        TcpStream::connect(("127.0.0.1", port)).expect("web server should accept connections");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    if let Some(body) = body {
        stream.write_all(body).unwrap();
    }
    stream.flush().unwrap();
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).unwrap();
    let _ = stream.shutdown(Shutdown::Both);
    HttpResponse::parse(&bytes)
}
