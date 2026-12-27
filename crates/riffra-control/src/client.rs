use crate::registry::LocalHostRegistration;
use crate::transport::{self, ReadWrite, TransportError};
use crate::{
    ControlRequest, ControlResponse, EndpointDescriptor, ErrorCode, HelloRequest, HelloResponse,
    HostEventFrame, ProtocolError, RequestTimeoutProfile,
};
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Upper bound for the initial hello exchange of one connection.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

/// Maximum number of handshaken command streams kept for reuse.
const MAX_IDLE_COMMAND_CONNECTIONS: usize = 4;

/// Errors raised while connecting to or using one local Host.
#[derive(Debug, thiserror::Error)]
pub enum LocalHostClientError {
    #[error("local Host endpoint could not be discovered: {0}")]
    Discovery(String),
    #[error("local Host request was invalid: {0}")]
    InvalidRequest(String),
    #[error("local Host transport failed: {0}")]
    Transport(#[from] TransportError),
    /// No response arrived before the deadline; the Host may still complete the command.
    #[error("local Host did not answer {command} within {seconds} s; it may still be running")]
    Unanswered { command: String, seconds: u64 },
    #[error("local Host handshake was rejected: {0}")]
    Handshake(String),
    #[error("local Host returned a response for request {actual}, expected {expected}")]
    ResponseMismatch { expected: String, actual: String },
    #[error("local Host reported a protocol error: {0}")]
    Protocol(ProtocolError),
}

/// Client for one verified local Host that reuses handshaken command streams
/// for standard requests while opening a dedicated stream for long operations.
#[derive(Clone)]
pub struct LocalHostClient {
    descriptor: EndpointDescriptor,
    pool: Arc<ConnectionPool>,
}

impl std::fmt::Debug for LocalHostClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LocalHostClient")
            .field("descriptor", &self.descriptor)
            .finish_non_exhaustive()
    }
}

struct ConnectionPool {
    idle: Mutex<Vec<Box<dyn ReadWrite>>>,
}

impl ConnectionPool {
    fn new() -> Self {
        Self {
            idle: Mutex::new(Vec::new()),
        }
    }

    fn pop(&self) -> Option<Box<dyn ReadWrite>> {
        self.idle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop()
    }

    fn push(&self, stream: Box<dyn ReadWrite>) {
        let mut idle = self
            .idle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if idle.len() < MAX_IDLE_COMMAND_CONNECTIONS {
            idle.push(stream);
        }
    }
}

struct CommandConnection {
    stream: Option<Box<dyn ReadWrite>>,
    pool: Option<Arc<ConnectionPool>>,
}

impl CommandConnection {
    fn pooled(stream: Box<dyn ReadWrite>, pool: Arc<ConnectionPool>) -> Self {
        Self {
            stream: Some(stream),
            pool: Some(pool),
        }
    }

    fn dedicated(stream: Box<dyn ReadWrite>) -> Self {
        Self {
            stream: Some(stream),
            pool: None,
        }
    }

    fn stream_mut(&mut self) -> &mut Box<dyn ReadWrite> {
        self.stream
            .as_mut()
            .expect("command connection stream is present until finished")
    }

    fn return_to_pool(mut self) {
        if let Some(pool) = self.pool.take()
            && let Some(stream) = self.stream.take()
        {
            pool.push(stream);
        }
    }
}

impl Drop for CommandConnection {
    fn drop(&mut self) {
        if let Some(stream) = self.stream.take() {
            stream.close_stream();
        }
    }
}

enum CommandExchangeError {
    Transport(TransportError),
    ResponseMismatch { expected: String, actual: String },
}

impl From<TransportError> for CommandExchangeError {
    fn from(error: TransportError) -> Self {
        Self::Transport(error)
    }
}

impl CommandExchangeError {
    fn is_immediate_disconnect(&self) -> bool {
        matches!(
            self,
            Self::Transport(TransportError::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::UnexpectedEof
                        | std::io::ErrorKind::BrokenPipe
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::ConnectionAborted
                )
        )
    }

    fn into_client_error(self, command: &str, timeout: Duration) -> LocalHostClientError {
        match self {
            Self::Transport(TransportError::Io(error)) => {
                if error.kind() == std::io::ErrorKind::TimedOut {
                    LocalHostClientError::Unanswered {
                        command: command.to_owned(),
                        seconds: timeout.as_secs(),
                    }
                } else {
                    LocalHostClientError::Transport(TransportError::Io(error))
                }
            }
            Self::Transport(error) => LocalHostClientError::Transport(error),
            Self::ResponseMismatch { expected, actual } => {
                LocalHostClientError::ResponseMismatch { expected, actual }
            }
        }
    }
}

impl LocalHostClient {
    /// Connects to the Host descriptor published below a Data Root.
    pub fn connect_data_root(data_root: &Path) -> Result<Self, LocalHostClientError> {
        let descriptor =
            crate::read_endpoint(data_root).map_err(LocalHostClientError::Discovery)?;
        Ok(Self::from_descriptor(descriptor))
    }

    /// Targets a registry entry and verifies its instance identity per request.
    pub fn connect_registration(registration: &LocalHostRegistration) -> Self {
        Self::from_descriptor(registration.descriptor())
    }

    fn from_descriptor(descriptor: EndpointDescriptor) -> Self {
        Self {
            descriptor,
            pool: Arc::new(ConnectionPool::new()),
        }
    }

    /// Returns the descriptor verified during every command handshake.
    pub fn descriptor(&self) -> &EndpointDescriptor {
        &self.descriptor
    }

    /// Sends one command and waits for its response, reusing pooled streams
    /// for standard requests and using a dedicated stream for long operations.
    ///
    /// # Errors
    /// Fails when the endpoint is unreachable, the handshake identity does not
    /// match, or no response arrives within the request's timeout profile.
    pub fn request(
        &self,
        request: &ControlRequest,
    ) -> Result<ControlResponse, LocalHostClientError> {
        request
            .validate()
            .map_err(|error| LocalHostClientError::InvalidRequest(error.message))?;
        self.request_with_timeout(request, request.timeout_profile.deadline())
    }

    /// Sends one command on its own connection and gives up after `timeout`,
    /// so a Host that stopped answering cannot hold the caller.
    ///
    /// # Errors
    /// Fails like [`Self::request`], with `timeout` bounding the handshake and
    /// the response each.
    pub fn request_within(
        &self,
        request: &ControlRequest,
        timeout: Duration,
    ) -> Result<ControlResponse, LocalHostClientError> {
        request
            .validate()
            .map_err(|error| LocalHostClientError::InvalidRequest(error.message))?;
        let mut connection = CommandConnection::dedicated(self.open_command_stream(timeout)?);
        exchange(&mut connection, request, timeout)
            .map_err(|error| error.into_client_error(&request.command, timeout))
    }

    fn request_with_timeout(
        &self,
        request: &ControlRequest,
        timeout: Duration,
    ) -> Result<ControlResponse, LocalHostClientError> {
        if request.timeout_profile == RequestTimeoutProfile::Standard {
            self.request_pooled(request, timeout)
        } else {
            let mut connection =
                CommandConnection::dedicated(self.open_command_stream(HANDSHAKE_TIMEOUT)?);
            exchange(&mut connection, request, timeout)
                .map_err(|error| error.into_client_error(&request.command, timeout))
        }
    }

    fn request_pooled(
        &self,
        request: &ControlRequest,
        timeout: Duration,
    ) -> Result<ControlResponse, LocalHostClientError> {
        let mut retry_fresh = false;
        loop {
            let pooled = if retry_fresh { None } else { self.pool.pop() };
            let was_reused = pooled.is_some();
            let mut connection = match pooled {
                Some(stream) => CommandConnection::pooled(stream, Arc::clone(&self.pool)),
                None => CommandConnection::pooled(
                    self.open_command_stream(HANDSHAKE_TIMEOUT)?,
                    Arc::clone(&self.pool),
                ),
            };
            match exchange(&mut connection, request, timeout) {
                Ok(response) => {
                    connection.return_to_pool();
                    return Ok(response);
                }
                Err(error) if was_reused && error.is_immediate_disconnect() => {
                    retry_fresh = true;
                }
                Err(error) => {
                    return Err(error.into_client_error(&request.command, timeout));
                }
            }
        }
    }

    /// Opens a separate long-lived event connection so commands and events
    /// cannot race on one request/response stream.
    pub fn open_event_stream(&self) -> Result<LocalHostEventStream, LocalHostClientError> {
        LocalHostEventStream::connect(self.descriptor.clone())
    }

    /// Opens a separate connection receiving the engine's final output.
    ///
    /// # Errors
    /// Fails when the Host cannot be reached, rejects the connection, or does
    /// not complete the handshake properly.
    pub fn open_output_stream(
        &self,
        silence_device: bool,
    ) -> Result<LocalHostOutputStream, LocalHostClientError> {
        LocalHostOutputStream::connect(self.descriptor.clone(), silence_device)
    }

    fn open_command_stream(
        &self,
        handshake_timeout: Duration,
    ) -> Result<Box<dyn ReadWrite>, LocalHostClientError> {
        let mut stream = transport::connect(self.descriptor.endpoint())?;
        transport::write_frame(&mut *stream, &HelloRequest::command())?;
        let hello: HelloResponse = transport::read_frame_within(&mut *stream, handshake_timeout)?;
        verify_hello(&self.descriptor, hello)?;
        Ok(stream)
    }
}

fn exchange(
    connection: &mut CommandConnection,
    request: &ControlRequest,
    timeout: Duration,
) -> Result<ControlResponse, CommandExchangeError> {
    let stream = connection.stream_mut();
    transport::write_frame(&mut **stream, request)?;
    let response: ControlResponse = transport::read_frame_within(&mut **stream, timeout)?;
    if response.request_id != request.request_id {
        return Err(CommandExchangeError::ResponseMismatch {
            expected: request.request_id.clone(),
            actual: response.request_id,
        });
    }
    Ok(response)
}

/// Server-to-client event stream for one Host connection.
pub struct LocalHostEventStream {
    descriptor: EndpointDescriptor,
    stream: Box<dyn ReadWrite>,
}

impl std::fmt::Debug for LocalHostEventStream {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LocalHostEventStream")
            .field("descriptor", &self.descriptor)
            .finish_non_exhaustive()
    }
}

impl LocalHostEventStream {
    fn connect(descriptor: EndpointDescriptor) -> Result<Self, LocalHostClientError> {
        let mut stream = transport::connect(descriptor.endpoint())?;
        transport::write_frame(&mut *stream, &HelloRequest::events())?;
        let hello: HelloResponse = transport::read_frame_within(&mut *stream, HANDSHAKE_TIMEOUT)?;
        verify_hello(&descriptor, hello)?;
        Ok(Self { descriptor, stream })
    }

    /// Blocks until the next Host event frame or the event connection closes.
    pub fn recv(&mut self) -> Result<HostEventFrame, LocalHostClientError> {
        Ok(transport::read_frame(&mut *self.stream)?)
    }

    /// Returns the Host descriptor verified during the event handshake.
    pub fn descriptor(&self) -> &EndpointDescriptor {
        &self.descriptor
    }
}

/// One frame received from a Host output stream.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OutputFrame {
    /// A block with a 16-byte little-endian header followed by stereo samples.
    Block(Vec<u8>),
    /// Another listener replaced this connection.
    Replaced,
}

/// Server-to-client engine output stream for one Host connection.
pub struct LocalHostOutputStream {
    descriptor: EndpointDescriptor,
    stream: Box<dyn ReadWrite>,
}

impl std::fmt::Debug for LocalHostOutputStream {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LocalHostOutputStream")
            .field("descriptor", &self.descriptor)
            .finish_non_exhaustive()
    }
}

impl LocalHostOutputStream {
    fn connect(
        descriptor: EndpointDescriptor,
        silence_device: bool,
    ) -> Result<Self, LocalHostClientError> {
        let mut stream = transport::connect(descriptor.endpoint())?;
        transport::write_frame(&mut *stream, &HelloRequest::output(silence_device))?;
        let handshake: serde_json::Value =
            transport::read_frame_within(&mut *stream, HANDSHAKE_TIMEOUT)?;
        if handshake.get("type").and_then(serde_json::Value::as_str) == Some("hello") {
            let hello: HelloResponse = serde_json::from_value(handshake).map_err(|error| {
                LocalHostClientError::Handshake(format!(
                    "Host output handshake was invalid: {error}"
                ))
            })?;
            verify_hello(&descriptor, hello)?;
        } else {
            let response: ControlResponse = serde_json::from_value(handshake).map_err(|error| {
                LocalHostClientError::Handshake(format!(
                    "Host output handshake was invalid: {error}"
                ))
            })?;
            let error = response.error.unwrap_or_else(|| {
                ProtocolError::new(
                    ErrorCode::HostUnavailable,
                    "Host output connection was rejected",
                )
            });
            return Err(LocalHostClientError::Protocol(error));
        }
        Ok(Self { descriptor, stream })
    }

    /// Blocks until the next output block, replacement, or connection close.
    pub fn recv(&mut self) -> Result<OutputFrame, LocalHostClientError> {
        loop {
            let payload = transport::read_frame_payload(&mut *self.stream)?;
            match payload.len() {
                0 => continue,
                1 if payload[0] == 1 => return Ok(OutputFrame::Replaced),
                1 => {
                    return Err(LocalHostClientError::Protocol(ProtocolError::new(
                        ErrorCode::CommandFailed,
                        format!(
                            "Host output stream ended with unknown reason {}",
                            payload[0]
                        ),
                    )));
                }
                _ => return Ok(OutputFrame::Block(payload)),
            }
        }
    }
}

mod sealed {
    pub trait Sealed {}
}

/// A server-to-client Host stream that [`StreamReader`] can read.
pub trait HostStream: sealed::Sealed + Send + 'static {
    /// One item read from the stream.
    type Item: Send + 'static;

    /// Blocks until the next item arrives or the stream ends.
    fn recv(&mut self) -> Result<Self::Item, LocalHostClientError>;

    /// Duplicates the stream handle so a blocked reader can be interrupted.
    fn close_handle(&self) -> Result<Box<dyn ReadWrite>, LocalHostClientError>;
}

impl sealed::Sealed for LocalHostEventStream {}

impl HostStream for LocalHostEventStream {
    type Item = HostEventFrame;

    fn recv(&mut self) -> Result<Self::Item, LocalHostClientError> {
        LocalHostEventStream::recv(self)
    }

    fn close_handle(&self) -> Result<Box<dyn ReadWrite>, LocalHostClientError> {
        self.stream
            .try_clone_stream()
            .map_err(|error| LocalHostClientError::Transport(TransportError::Io(error)))
    }
}

impl sealed::Sealed for LocalHostOutputStream {}

impl HostStream for LocalHostOutputStream {
    type Item = OutputFrame;

    fn recv(&mut self) -> Result<Self::Item, LocalHostClientError> {
        LocalHostOutputStream::recv(self)
    }

    fn close_handle(&self) -> Result<Box<dyn ReadWrite>, LocalHostClientError> {
        self.stream
            .try_clone_stream()
            .map_err(|error| LocalHostClientError::Transport(TransportError::Io(error)))
    }
}

/// Reads one Host stream on a background thread until it ends or is dropped.
pub struct StreamReader {
    stop: Arc<AtomicBool>,
    closer: Box<dyn ReadWrite>,
    reader: Option<std::thread::JoinHandle<()>>,
}

impl StreamReader {
    /// Spawns a thread that reads `stream` and delivers each item or failure to `on_item`.
    ///
    /// # Errors
    /// Fails when a close handle for `stream` cannot be created or the reader thread cannot start.
    pub fn spawn<S: HostStream>(
        name: &str,
        mut stream: S,
        mut on_item: impl FnMut(Result<S::Item, LocalHostClientError>) -> ControlFlow<()>
        + Send
        + 'static,
    ) -> Result<Self, LocalHostClientError> {
        let closer = stream.close_handle()?;
        let stop = Arc::new(AtomicBool::new(false));
        let reader_stop = Arc::clone(&stop);
        let reader = std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                loop {
                    let next = HostStream::recv(&mut stream);
                    if reader_stop.load(Ordering::Acquire) {
                        break;
                    }
                    let stream_ended = next.is_err();
                    if on_item(next).is_break() || stream_ended {
                        break;
                    }
                }
            })
            .map_err(|error| LocalHostClientError::Transport(TransportError::Io(error)))?;
        Ok(Self {
            stop,
            closer,
            reader: Some(reader),
        })
    }
}

impl Drop for StreamReader {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let Some(handle) = self.reader.take() else {
            return;
        };
        for _ in 0..100 {
            self.closer.close_stream();
            #[cfg(windows)]
            transport::cancel_synchronous_io(&handle);
            if handle.is_finished() {
                let _ = handle.join();
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // A reader stuck in a driver read cannot be joined without blocking the
        // caller; detach it so the bounded shutdown path returns.
        drop(handle);
    }
}

fn verify_hello(
    descriptor: &EndpointDescriptor,
    hello: HelloResponse,
) -> Result<(), LocalHostClientError> {
    if hello.message_type != "hello" {
        return Err(LocalHostClientError::Handshake(
            "Host control handshake returned an invalid message type".into(),
        ));
    }
    if hello.instance_id != descriptor.instance_id {
        return Err(LocalHostClientError::Handshake(
            "Host control handshake did not match the endpoint instance".into(),
        ));
    }
    if hello.pid != descriptor.pid {
        return Err(LocalHostClientError::Handshake(
            "Host control handshake did not match the endpoint process".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        CommandResult, ConnectionRole, RequestOrigin, new_instance_id,
        transport::LocalControlListener,
    };
    use std::sync::Barrier;
    use std::thread;
    use std::time::Instant;

    fn handshake(stream: &mut dyn ReadWrite, descriptor: &EndpointDescriptor) {
        let hello: HelloRequest = transport::read_frame(stream).unwrap();
        assert_eq!(hello.role, ConnectionRole::Command);
        transport::write_frame(
            stream,
            &HelloResponse::new(descriptor.instance_id.clone(), descriptor.pid),
        )
        .unwrap();
    }

    fn command_stream(
        listener: &mut LocalControlListener,
        descriptor: &EndpointDescriptor,
    ) -> Box<dyn ReadWrite> {
        let mut stream = listener.accept().unwrap();
        handshake(&mut *stream, descriptor);
        stream
    }

    fn test_request(id: &str) -> ControlRequest {
        ControlRequest::new(
            id,
            RequestOrigin::Agent,
            "session.get",
            serde_json::json!({}),
        )
    }

    fn test_response(request_id: &str) -> ControlResponse {
        ControlResponse::success(
            request_id,
            1,
            CommandResult {
                result_type: "test".into(),
                value: serde_json::json!({}),
            },
        )
    }

    fn serve_one_request(stream: &mut dyn ReadWrite, expected_id: &str) {
        let request: ControlRequest = transport::read_frame(stream).unwrap();
        assert_eq!(request.request_id, expected_id);
        transport::write_frame(stream, &test_response(expected_id)).unwrap();
    }

    #[test]
    fn pooled_requests_reuse_connections_and_retry_after_server_restart() {
        // Arrange
        let descriptor = EndpointDescriptor::new(new_instance_id(), std::process::id());
        let mut listener = LocalControlListener::bind(descriptor.endpoint()).unwrap();
        let server_descriptor = descriptor.clone();
        let first_server = thread::spawn(move || {
            let mut stream = command_stream(&mut listener, &server_descriptor);
            serve_one_request(&mut *stream, "request-1");
            serve_one_request(&mut *stream, "request-2");
        });
        let client = LocalHostClient::from_descriptor(descriptor.clone());

        // Act
        let first = client.request(&test_request("request-1")).unwrap();
        let second = client.request(&test_request("request-2")).unwrap();
        first_server.join().unwrap();

        // Assert
        assert_eq!(first.request_id, "request-1");
        assert_eq!(second.request_id, "request-2");

        // Arrange a restarted server on the same endpoint.
        let mut listener = LocalControlListener::bind(descriptor.endpoint()).unwrap();
        let server_descriptor = descriptor.clone();
        let second_server = thread::spawn(move || {
            let mut stream = command_stream(&mut listener, &server_descriptor);
            serve_one_request(&mut *stream, "request-3");
        });

        // Act
        let third = client.request(&test_request("request-3")).unwrap();

        // Assert
        assert_eq!(third.request_id, "request-3");
        second_server.join().unwrap();
    }

    #[test]
    fn timed_out_connection_is_discarded_instead_of_reused() {
        // Arrange
        let descriptor = EndpointDescriptor::new(new_instance_id(), std::process::id());
        let mut listener = LocalControlListener::bind(descriptor.endpoint()).unwrap();
        let server_descriptor = descriptor.clone();
        let server = thread::spawn(move || {
            let mut stalled = command_stream(&mut listener, &server_descriptor);
            let stalled_request: ControlRequest = transport::read_frame(&mut *stalled).unwrap();
            assert_eq!(stalled_request.request_id, "stalled");
            let delayed = thread::spawn(move || {
                thread::sleep(Duration::from_millis(300));
                let _ = transport::write_frame(&mut *stalled, &test_response("stalled"));
            });
            let mut next = command_stream(&mut listener, &server_descriptor);
            serve_one_request(&mut *next, "next");
            delayed.join().unwrap();
        });
        let client = LocalHostClient::from_descriptor(descriptor);

        // Act
        let timeout =
            client.request_with_timeout(&test_request("stalled"), Duration::from_millis(100));
        let response = client.request_with_timeout(&test_request("next"), Duration::from_secs(2));

        // Assert
        assert!(matches!(
            timeout,
            Err(LocalHostClientError::Unanswered { ref command, .. }) if command == "session.get"
        ));
        assert_eq!(response.unwrap().request_id, "next");
        server.join().unwrap();
    }

    #[test]
    fn parallel_pooled_requests_keep_responses_matched_to_request_ids() {
        // Arrange
        const WORKERS: usize = 4;
        const REQUESTS_PER_WORKER: usize = 4;
        let descriptor = EndpointDescriptor::new(new_instance_id(), std::process::id());
        let mut listener = LocalControlListener::bind(descriptor.endpoint()).unwrap();
        let server_descriptor = descriptor.clone();
        let first_wave = Arc::new(Barrier::new(WORKERS));
        let server = thread::spawn(move || {
            let streams = (0..WORKERS)
                .map(|_| listener.accept().unwrap())
                .collect::<Vec<_>>();
            let handlers = streams
                .into_iter()
                .map(|mut stream| {
                    let descriptor = server_descriptor.clone();
                    let first_wave = Arc::clone(&first_wave);
                    thread::spawn(move || {
                        handshake(&mut *stream, &descriptor);
                        let first: ControlRequest = transport::read_frame(&mut *stream).unwrap();
                        first_wave.wait();
                        transport::write_frame(&mut *stream, &test_response(&first.request_id))
                            .unwrap();
                        while let Ok(request) =
                            transport::read_frame::<_, ControlRequest>(&mut *stream)
                        {
                            transport::write_frame(
                                &mut *stream,
                                &test_response(&request.request_id),
                            )
                            .unwrap();
                        }
                    })
                })
                .collect::<Vec<_>>();
            for handler in handlers {
                handler.join().unwrap();
            }
        });
        let client = LocalHostClient::from_descriptor(descriptor);
        let start = Arc::new(Barrier::new(WORKERS));
        let workers = (0..WORKERS)
            .map(|worker| {
                let client = client.clone();
                let start = Arc::clone(&start);
                thread::spawn(move || {
                    start.wait();
                    for offset in 0..REQUESTS_PER_WORKER {
                        let id = format!("parallel-{worker}-{offset}");
                        let response = client.request(&test_request(&id)).unwrap();
                        assert_eq!(response.request_id, id);
                    }
                })
            })
            .collect::<Vec<_>>();

        // Act
        for worker in workers {
            worker.join().unwrap();
        }
        drop(client);

        // Assert
        server.join().unwrap();
    }

    #[test]
    fn dropping_the_event_reader_stops_a_blocked_reader() {
        struct ReaderExited(Arc<AtomicBool>);
        impl Drop for ReaderExited {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        let descriptor = EndpointDescriptor::new(new_instance_id(), std::process::id());
        let mut listener = LocalControlListener::bind(descriptor.endpoint()).unwrap();
        let server_descriptor = descriptor.clone();
        let release_server = Arc::new(AtomicBool::new(false));
        let server_release = Arc::clone(&release_server);
        let server = thread::spawn(move || {
            let mut stream = listener.accept().unwrap();
            let hello: HelloRequest = transport::read_frame(&mut stream).unwrap();
            assert_eq!(hello.role, ConnectionRole::Events);
            transport::write_frame(
                &mut stream,
                &HelloResponse::new(server_descriptor.instance_id, server_descriptor.pid),
            )
            .unwrap();
            // Hold the connection open without ever sending an event.
            while !server_release.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(20));
            }
        });

        let events = LocalHostEventStream::connect(descriptor).unwrap();
        let exited = Arc::new(AtomicBool::new(false));
        let reader_exited = ReaderExited(Arc::clone(&exited));
        let reader = StreamReader::spawn("riffra-test-event-reader", events, move |_| {
            let _ = &reader_exited;
            ControlFlow::Continue(())
        })
        .unwrap();
        // Give the reader time to enter its blocking read before dropping it.
        thread::sleep(Duration::from_millis(200));

        let started = Instant::now();
        drop(reader);

        assert!(
            exited.load(Ordering::Acquire),
            "the reader thread is still running"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "dropping the reader took too long"
        );
        release_server.store(true, Ordering::Release);
        server.join().unwrap();
    }
}
