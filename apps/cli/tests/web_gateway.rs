mod support;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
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
    fn start(instance_id: &str, companion_root: &Path, data_root: &Path) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a free port should be found");
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let origin = format!("http://localhost:{port}");
        let log_path = data_root.join("web.stderr.log");
        let stderr = fs::File::create(&log_path).expect("web log should be created");
        let child = Command::new(env!("CARGO_BIN_EXE_riffra"))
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
            .env("RIFFRA_COMPANION_ROOT", companion_root)
            .stdout(Stdio::null())
            .stderr(stderr)
            .spawn()
            .expect("riffra web should start");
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

fn prepare_companion_root(data_root: &Path) -> PathBuf {
    let root = data_root.join("companion");
    fs::create_dir_all(root.join("assets")).unwrap();
    fs::write(
        root.join("companion.html"),
        b"<!doctype html><title>Companion</title>",
    )
    .unwrap();
    fs::write(root.join("assets/app.js"), b"console.log('companion');").unwrap();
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
    let companion_root = prepare_companion_root(&data_root);
    let web = WebProcess::start(&instance_id, &companion_root, &data_root);

    let static_response = web.request("GET", "/", &web.allowed_headers(), None);
    assert_eq!(static_response.status, 200);
    assert_eq!(
        static_response.body,
        b"<!doctype html><title>Companion</title>"
    );
    assert_eq!(static_response.header("cache-control"), Some("no-cache"));
    assert_security_headers(&static_response);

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
                    assert_ne!(frame["event"], "audio-meters");
                    assert_ne!(frame["event"], "transport-status");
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
