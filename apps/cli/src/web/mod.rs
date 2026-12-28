//! `riffra web`: exposes a running Host to browsers on loopback.

mod commands;
mod events;
mod guard;
mod output;
mod socket;

use crate::args::WebArgs;
use crate::resources;
use axum::{
    Router,
    http::{HeaderValue, StatusCode, header},
    middleware,
    routing::{get, post},
};
use guard::WebGuard;
pub(crate) use guard::WebOrigin;
use riffra_api::client::HostSessionClient;
use riffra_control::RequestOrigin;
use std::future::Future;
use std::io::{self, Write};
use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use tower_http::{
    services::{ServeDir, ServeFile},
    set_header::SetResponseHeaderLayer,
};

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub(super) struct AppState {
    pub(super) client: Arc<HostSessionClient>,
    pub(super) cancel: CancellationToken,
    pub(super) connections: TaskTracker,
}

/// Runs the web gateway until it receives Ctrl+C or, with `--managed-by-stdin`, stdin closes.
///
/// # Errors
/// Fails when no Host is available, the web resources are missing, or the
/// listener cannot start or finish.
pub(crate) fn run(args: &WebArgs, host: Option<&str>) -> Result<(), String> {
    crate::init_stderr_logging();
    let session = crate::connect_host(host, RequestOrigin::Person)?;
    let web_root = resources::web_root()?;
    if !web_root.is_dir() {
        return Err(format!(
            "web resources were not found at {}",
            web_root.display()
        ));
    }
    let guard = Arc::new(WebGuard::new(args.origin.clone(), args.allow_user.clone()));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("web runtime could not start: {error}"))?;
    let result = runtime.block_on(serve(
        args.port,
        session,
        guard,
        web_root,
        wait_for_shutdown(args.managed_by_stdin),
        args.managed_by_stdin,
    ));
    // A Host request still in flight must not hold the process past its deadline.
    runtime.shutdown_background();
    result
}

async fn wait_for_shutdown(managed_by_stdin: bool) {
    if managed_by_stdin {
        tokio::select! {
            () = wait_for_ctrl_c() => {}
            () = wait_for_stdin_close() => {}
        }
    } else {
        wait_for_ctrl_c().await;
    }
}

async fn wait_for_ctrl_c() {
    if let Err(error) = tokio::signal::ctrl_c().await {
        tracing::warn!(%error, "Ctrl+C could not be awaited");
        std::future::pending::<()>().await;
    }
}

async fn wait_for_stdin_close() {
    let drained =
        tokio::task::spawn_blocking(|| io::copy(&mut io::stdin().lock(), &mut io::sink())).await;
    match drained {
        Ok(Ok(_)) => {}
        Ok(Err(error)) => tracing::warn!(%error, "web stdin could not be read"),
        Err(error) => tracing::warn!(%error, "web stdin could not be awaited"),
    }
}

fn report_ready() -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "riffra web ready")?;
    stdout.flush()
}

async fn serve<F>(
    port: u16,
    client: Arc<HostSessionClient>,
    guard: Arc<WebGuard>,
    web_root: std::path::PathBuf,
    shutdown: F,
    announce_ready: bool,
) -> Result<(), String>
where
    F: Future<Output = ()> + Send + 'static,
{
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .map_err(|error| format!("web server could not listen on 127.0.0.1:{port}: {error}"))?;
    let address = listener
        .local_addr()
        .map_err(|error| format!("web listener address could not be read: {error}"))?;
    tracing::info!(%address, "Riffra web is listening");
    if announce_ready {
        report_ready().map_err(|error| format!("web readiness could not be reported: {error}"))?;
    }
    let cancellation = CancellationToken::new();
    let connections = TaskTracker::new();
    let state = AppState {
        client,
        cancel: cancellation.clone(),
        connections: connections.clone(),
    };
    let app = router(state, guard, &web_root);
    let graceful_cancellation = cancellation.clone();
    let server = axum::serve(listener, app).with_graceful_shutdown(async move {
        shutdown.await;
        graceful_cancellation.cancel();
    });
    let cleanup = async move {
        let result = server
            .await
            .map_err(|error| format!("web server failed: {error}"));
        connections.close();
        connections.wait().await;
        result
    };
    let deadline = async move {
        cancellation.cancelled().await;
        tokio::time::sleep(SHUTDOWN_TIMEOUT).await;
    };
    tokio::select! {
        result = cleanup => result,
        _ = deadline => {
            tracing::warn!(
                timeout_seconds = SHUTDOWN_TIMEOUT.as_secs(),
                "web server shutdown timed out"
            );
            Ok(())
        }
    }
}

fn router(state: AppState, guard: Arc<WebGuard>, web_root: &Path) -> Router {
    let assets = Router::new()
        .nest_service("/assets", ServeDir::new(web_root.join("assets")))
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            |response: &axum::response::Response| {
                let status = response.status();
                Some(
                    if status.is_success() || status == StatusCode::NOT_MODIFIED {
                        HeaderValue::from_static("public, max-age=31536000, immutable")
                    } else {
                        HeaderValue::from_static("no-cache")
                    },
                )
            },
        ));
    let files = Router::new()
        .route_service("/", ServeFile::new(web_root.join("web.html")))
        .route_service(
            "/manifest.webmanifest",
            ServeFile::new(web_root.join("manifest.webmanifest")),
        )
        .route_service(
            "/icon-192.png",
            ServeFile::new(web_root.join("icon-192.png")),
        )
        .route_service(
            "/icon-512.png",
            ServeFile::new(web_root.join("icon-512.png")),
        )
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache"),
        ));
    guard::with_security_headers(
        Router::new()
            .route("/api/commands", post(commands::execute))
            .route("/api/events", get(events::socket))
            .route("/api/output", get(output::socket))
            .merge(assets)
            .merge(files)
            .layer(middleware::from_fn_with_state(
                guard,
                guard::require_allowed,
            )),
    )
    .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_control::{
        EndpointDescriptor, LocalHostClient, LocalHostDiscovery, LocalHostRegistration,
    };
    use std::io::Read;
    use std::time::Instant;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn shutdown_timeout_returns_after_a_stalled_response() {
        // Arrange
        let directory = tempfile::tempdir().unwrap();
        let web_root = directory.path().join("web");
        std::fs::create_dir_all(web_root.join("assets")).unwrap();
        std::fs::write(web_root.join("web.html"), b"<!doctype html>").unwrap();
        std::fs::write(web_root.join("assets/big.bin"), vec![0u8; 8 * 1024 * 1024]).unwrap();
        let probe = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let guard = Arc::new(WebGuard::new(
            format!("http://localhost:{port}").parse().unwrap(),
            vec!["tester@example.ts.net".into()],
        ));
        let descriptor = EndpointDescriptor::new("web-test", std::process::id());
        let registration = LocalHostRegistration::from_descriptor(
            std::env::temp_dir(),
            &descriptor,
            riffra_core::now_ms(),
        );
        let client = LocalHostClient::connect_registration(&registration);
        let session = Arc::new(HostSessionClient::from_discovery(
            LocalHostDiscovery {
                registration,
                client,
            },
            RequestOrigin::Person,
        ));
        let (shutdown_sender, shutdown_receiver) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(serve(
            port,
            session,
            guard,
            web_root,
            async move {
                let _ = shutdown_receiver.await;
            },
            false,
        ));
        let stream = tokio::task::spawn_blocking(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match std::net::TcpStream::connect(("127.0.0.1", port)) {
                    Ok(stream) => break stream,
                    Err(_) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("test web server did not listen: {error}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let request = format!(
                "GET /assets/big.bin HTTP/1.1\r\nHost: localhost:{port}\r\n\
                 Tailscale-User-Login: tester@example.ts.net\r\n\
                 Connection: keep-alive\r\n\r\n"
            );
            stream.write_all(request.as_bytes()).unwrap();
            let mut prefix = [0u8; 64];
            let read = stream.read(&mut prefix).unwrap();
            assert!(read > 0);
            stream
        })
        .await
        .unwrap();

        // Act
        shutdown_sender.send(()).unwrap();
        let started = Instant::now();
        let result = tokio::time::timeout(Duration::from_secs(8), server)
            .await
            .expect("web server did not stop within the test deadline")
            .expect("web server task panicked");

        // Assert
        assert!(result.is_ok());
        assert!(started.elapsed() >= Duration::from_secs(4));
        drop(stream);
    }
}
