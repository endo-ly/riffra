use crate::host::HostState;
use crate::host::output::OutputListener;
use riffra_control::{
    ConnectionRole, ControlRequest, EndpointDescriptor, ErrorCode, HelloRequest, HelloResponse,
    HostIdentity, LocalControlEndpoint, LocalHostRegistration, LocalHostRegistry,
    OUTPUT_KEEPALIVE_PAYLOAD, OUTPUT_REPLACED_PAYLOAD, OutputBlock as WireOutputBlock,
    ProtocolError, publish_endpoint, remove_endpoint_if_matches, transport,
};
use riffra_engine::audio::{OutputBlockCloseReason, OutputBlockReceive};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Delay before retrying a transient failure of the blocking accept.
const ACCEPT_RETRY_BACKOFF: Duration = Duration::from_millis(50);

/// Maximum time shutdown waits for the listener thread to observe the stop
/// flag before detaching it.
const THREAD_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// Shared local Host control server.
pub(crate) struct ControlServer {
    stop: Arc<AtomicBool>,
    endpoint: LocalControlEndpoint,
    data_root: std::path::PathBuf,
    instance_id: String,
    registry: LocalHostRegistry,
    thread: Option<JoinHandle<()>>,
}

impl ControlServer {
    pub(crate) fn start(state: Arc<HostState>, identity: HostIdentity) -> Result<Self, String> {
        let instance_id = identity.instance_id.clone();
        let descriptor =
            EndpointDescriptor::for_data_root(&state.data_root, &instance_id, identity.pid);
        let mut listener = transport::LocalControlListener::bind(descriptor.endpoint())
            .map_err(|error| format!("local control endpoint could not bind: {error}"))?;
        publish_endpoint(&state.data_root, &descriptor)?;
        let registry = LocalHostRegistry::current_user();
        let registration = LocalHostRegistration::from_descriptor(
            &state.data_root,
            &descriptor,
            riffra_core::now_ms(),
        );
        if let Err(error) = registry.register(&registration) {
            let _ = remove_endpoint_if_matches(&state.data_root, &instance_id);
            return Err(error);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let thread_instance = instance_id.clone();
        let thread_pid = identity.pid;
        let control_data_root = state.data_root.clone();
        let thread_data_root = control_data_root.clone();
        let thread_registry = registry.clone();
        let weak_state = Arc::downgrade(&state);
        let thread = thread::Builder::new()
            .name("riffra-host-control".into())
            .spawn(move || {
                while !thread_stop.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok(stream) => {
                            if thread_stop.load(Ordering::Acquire) {
                                break;
                            }
                            let client_state = weak_state.clone();
                            let client_instance = thread_instance.clone();
                            let client_pid = thread_pid;
                            let _ = thread::Builder::new()
                                .name("riffra-host-control-client".into())
                                .spawn(move || {
                                    handle_client(client_state, client_instance, client_pid, stream)
                                });
                        }
                        Err(error) => {
                            if thread_stop.load(Ordering::Acquire) {
                                break;
                            }
                            tracing::warn!(error = %error, "local Host control accept failed; retrying");
                            thread::sleep(ACCEPT_RETRY_BACKOFF);
                        }
                    }
                }
                let _ = remove_endpoint_if_matches(&thread_data_root, &thread_instance);
                let _ = thread_registry.unregister(&thread_instance);
            })
            .map_err(|error| {
                let _ = remove_endpoint_if_matches(&control_data_root, &instance_id);
                let _ = registry.unregister(&instance_id);
                format!("local control server could not start: {error}")
            })?;
        tracing::info!(path = %riffra_control::endpoint_path(&control_data_root).display(), "Riffra Host control server is ready");
        Ok(Self {
            stop,
            endpoint: descriptor.endpoint,
            data_root: control_data_root,
            instance_id,
            registry,
            thread: Some(thread),
        })
    }

    /// Stops the listener and registry entry. Returns whether the listener
    /// thread stopped before its shutdown deadline.
    pub(crate) fn shutdown(mut self) -> bool {
        self.stop.store(true, Ordering::Release);
        let _ = transport::connect(&self.endpoint);
        let mut stopped = true;
        if let Some(thread) = self.thread.take() {
            let deadline = Instant::now() + THREAD_SHUTDOWN_TIMEOUT;
            while !thread.is_finished() {
                if Instant::now() >= deadline {
                    tracing::warn!("local Host control listener did not stop before shutdown");
                    stopped = false;
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
        let _ = remove_endpoint_if_matches(&self.data_root, &self.instance_id);
        let _ = self.registry.unregister(&self.instance_id);
        stopped
    }
}

fn handle_client(
    state: Weak<HostState>,
    instance_id: String,
    pid: u32,
    mut stream: Box<dyn transport::ReadWrite>,
) {
    let hello: HelloRequest = match transport::read_frame(&mut stream) {
        Ok(hello) => hello,
        Err(error) => {
            tracing::debug!(error = %error, "Host control client closed during handshake");
            return;
        }
    };
    if hello.message_type != "hello" {
        let _ = transport::write_frame(
            &mut stream,
            &riffra_control::ControlResponse::failure(
                String::new(),
                None,
                ProtocolError::new(
                    ErrorCode::InvalidRequest,
                    "Host control handshake was rejected",
                ),
            ),
        );
        return;
    }
    match hello.role {
        ConnectionRole::Command => {
            if transport::write_frame(&mut stream, &HelloResponse::new(instance_id, pid)).is_err() {
                return;
            }
            handle_command_client(state, &mut stream);
        }
        ConnectionRole::Events => {
            let Some(subscription) = state.upgrade().and_then(|state| state.subscribe_events())
            else {
                return;
            };
            if transport::write_frame(&mut stream, &HelloResponse::new(instance_id, pid)).is_err() {
                return;
            }
            handle_event_client(subscription, &mut stream);
        }
        ConnectionRole::Output { silence_device } => {
            handle_output_client(state, instance_id, pid, silence_device, &mut stream);
        }
    }
}

fn handle_output_client(
    state: Weak<HostState>,
    instance_id: String,
    pid: u32,
    silence_device: bool,
    stream: &mut Box<dyn transport::ReadWrite>,
) {
    let listener = match state.upgrade() {
        Some(host) => host.output_listeners.attach(silence_device),
        None => Err(ProtocolError::new(
            ErrorCode::RuntimeUnavailable,
            "Riffra Host has shut down",
        )),
    };
    let listener = match listener {
        Ok(listener) => listener,
        Err(error) => {
            let _ = transport::write_frame(
                &mut **stream,
                &riffra_control::ControlResponse::failure(String::new(), None, error),
            );
            return;
        }
    };
    if transport::write_frame(&mut **stream, &HelloResponse::new(instance_id, pid)).is_err() {
        return;
    }
    serve_output_client(listener, &mut **stream);
}

const OUTPUT_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(1);

fn serve_output_client(listener: OutputListener, stream: &mut dyn transport::ReadWrite) {
    loop {
        match listener.recv_timeout(OUTPUT_KEEPALIVE_INTERVAL) {
            OutputBlockReceive::Block(block) => {
                let Ok(block) = WireOutputBlock::new(
                    block.sample_rate,
                    block.clock_generation as u32,
                    block.audio_clock_sample,
                    block.samples,
                ) else {
                    return;
                };
                if transport::write_frame_payload(stream, &block.encode_payload()).is_err() {
                    return;
                }
            }
            OutputBlockReceive::Timeout => {
                if transport::write_frame_payload(stream, OUTPUT_KEEPALIVE_PAYLOAD).is_err() {
                    return;
                }
            }
            OutputBlockReceive::Closed(reason) => {
                if reason == OutputBlockCloseReason::Replaced {
                    let _ = transport::write_frame_payload(stream, OUTPUT_REPLACED_PAYLOAD);
                }
                return;
            }
        }
    }
}

fn handle_command_client(state: Weak<HostState>, stream: &mut Box<dyn transport::ReadWrite>) {
    loop {
        let Ok(payload) = transport::read_frame_payload(&mut **stream) else {
            return;
        };
        let response = match serde_json::from_slice::<ControlRequest>(&payload) {
            Ok(request) => match state.upgrade() {
                Some(state) => state.dispatch_request(request),
                None => riffra_control::ControlResponse::failure(
                    request.request_id,
                    None,
                    ProtocolError::new(ErrorCode::HostUnavailable, "Riffra Host has shut down"),
                ),
            },
            Err(error) => riffra_control::ControlResponse::failure(
                request_id_of(&payload),
                None,
                ProtocolError::new(ErrorCode::InvalidRequest, error.to_string()),
            ),
        };
        if write_response(&mut **stream, &response).is_err() {
            return;
        }
    }
}

/// Returns the request ID of a frame that could not be decoded as a request.
fn request_id_of(payload: &[u8]) -> String {
    serde_json::from_slice::<Value>(payload)
        .ok()
        .and_then(|frame| {
            frame
                .get("requestId")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default()
}

/// Writes one command response, replacing a response too large for one frame
/// with an explicit failure so the client is not left with a closed stream.
///
/// The replacement keeps the response sequence: a mutation whose result could
/// not be delivered has still been committed.
fn write_response(
    stream: &mut dyn transport::ReadWrite,
    response: &riffra_control::ControlResponse,
) -> Result<(), transport::TransportError> {
    match transport::write_frame(stream, response) {
        Err(transport::TransportError::FrameTooLarge { size, limit }) => {
            tracing::warn!(
                request_id = %response.request_id,
                size,
                limit,
                "Host control response exceeds the frame limit"
            );
            transport::write_frame(
                stream,
                &riffra_control::ControlResponse::failure(
                    response.request_id.clone(),
                    response.sequence,
                    ProtocolError::new(
                        ErrorCode::CommandFailed,
                        format!(
                            "command finished, but its {size}-byte response exceeds the {limit}-byte control frame limit"
                        ),
                    ),
                ),
            )
        }
        result => result,
    }
}

fn handle_event_client(
    subscription: crate::HostEventSubscription,
    stream: &mut Box<dyn transport::ReadWrite>,
) {
    while let Ok(frame) = subscription.recv() {
        let Err(error) = transport::write_frame(&mut **stream, &*frame) else {
            continue;
        };
        if !matches!(error, transport::TransportError::FrameTooLarge { .. }) {
            return;
        }
        tracing::warn!(event = %frame.event, error = %error, "Host event could not be delivered");
        let resync = riffra_control::HostEventFrame::new(
            "state-resync-required",
            serde_json::json!({"reason": "eventTooLarge", "event": frame.event}),
        );
        if transport::write_frame(&mut **stream, &resync).is_err() {
            return;
        }
    }
}
