use riffra_api::output::RuntimeLoadStep;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::error::{NativeAudioError, NativeAudioResult};
use super::wire::{ExpectedResponse, SidecarCommand, SidecarResponse, encode_command};
use super::{AudioSupervisor, SIDECAR_READY_TIMEOUT};

/// One request waiting for its only response.
struct PendingRequest {
    expected: ExpectedResponse,
    result: Option<NativeAudioResult<SidecarResponse>>,
    tracks_load: bool,
    progress: Option<RuntimeLoadStep>,
}

#[derive(Default)]
pub(crate) struct PendingRequests {
    requests: HashMap<u64, PendingRequest>,
}

pub(crate) type SharedPendingRequests = Arc<(Mutex<PendingRequests>, Condvar)>;

enum ResponseWait<'a> {
    Bounded(Duration),
    Load(&'a dyn Fn(RuntimeLoadStep)),
}

/// Owns request ids and response waiters for the sidecar command bus.
/// Process lifecycle and recovery state intentionally live outside this type.
pub(crate) struct CommandBus {
    pub(crate) pending: SharedPendingRequests,
    next_request_id: AtomicU64,
}

impl CommandBus {
    pub(crate) fn new() -> Self {
        Self {
            pending: Arc::new((Mutex::new(PendingRequests::default()), Condvar::new())),
            next_request_id: AtomicU64::new(1),
        }
    }

    fn next_request_id(&self) -> u64 {
        self.next_request_id.fetch_add(1, Ordering::Relaxed)
    }
}

impl AudioSupervisor {
    /// Sends one command and waits for the response its type expects.
    pub(super) fn request(
        &self,
        command: SidecarCommand,
        timeout: Duration,
    ) -> NativeAudioResult<SidecarResponse> {
        self.request_inner(command, ResponseWait::Bounded(timeout), false)
    }

    pub(super) fn request_during_shutdown(
        &self,
        command: SidecarCommand,
        timeout: Duration,
    ) -> NativeAudioResult<SidecarResponse> {
        self.request_inner(command, ResponseWait::Bounded(timeout), true)
    }

    pub(super) fn request_load(
        &self,
        command: SidecarCommand,
        on_progress: &dyn Fn(RuntimeLoadStep),
    ) -> NativeAudioResult<SidecarResponse> {
        self.request_inner(command, ResponseWait::Load(on_progress), false)
    }

    fn request_inner(
        &self,
        command: SidecarCommand,
        wait: ResponseWait<'_>,
        shutting_down: bool,
    ) -> NativeAudioResult<SidecarResponse> {
        #[cfg(any(test, feature = "test-support"))]
        if self
            .simulated_commands
            .load(std::sync::atomic::Ordering::Acquire)
        {
            // Status commands read the retained supervisor status after `request`.
            return Ok(SidecarResponse::MidiAck {});
        }
        let request_id = self.command_bus.next_request_id();
        let line = encode_command(request_id, &command).map_err(|error| {
            NativeAudioError::protocol(format!("Audio command could not be encoded: {error}"))
        })?;
        let (pending_lock, response_ready) = &*self.command_bus.pending;
        let mut sent = false;
        let mut expected_generation = self.sidecar_generation();
        for _ in 0..3 {
            expected_generation = self.sidecar_generation();
            if shutting_down {
                if !self.process.is_ready(expected_generation) {
                    return Err(NativeAudioError::ShuttingDown);
                }
            } else {
                self.wait_until_ready(expected_generation, SIDECAR_READY_TIMEOUT)?;
            }
            let _native_command =
                self.process
                    .command_gate
                    .lock()
                    .map_err(|_| NativeAudioError::LockPoisoned {
                        resource: "Audio command gate",
                    })?;
            if self.sidecar_generation() != expected_generation
                || !self.process.is_ready(expected_generation)
            {
                continue;
            }
            pending_lock
                .lock()
                .map_err(|_| NativeAudioError::LockPoisoned {
                    resource: "Audio response",
                })?
                .requests
                .insert(
                    request_id,
                    PendingRequest {
                        expected: command.expected_response(),
                        result: None,
                        tracks_load: matches!(&wait, ResponseWait::Load(_)),
                        progress: None,
                    },
                );
            let write_result = {
                let mut child_slot =
                    self.process
                        .child
                        .lock()
                        .map_err(|_| NativeAudioError::LockPoisoned {
                            resource: "Audio child",
                        })?;
                let child = child_slot.as_mut().ok_or_else(|| {
                    NativeAudioError::transport_lost(
                        "Native audio transport lost: the requested audio command was not sent.",
                    )
                });
                child.and_then(|child| {
                    child
                        .write(format!("{line}\n").as_bytes())
                        .map_err(|error| NativeAudioError::transport_lost(format!(
                            "Native audio transport lost: command could not reach the isolated audio process: {error}"
                        )))
                })
            };
            if let Err(error) = write_result {
                if let Ok(mut pending) = pending_lock.lock() {
                    pending.requests.remove(&request_id);
                }
                return Err(error);
            }
            sent = true;
            break;
        }
        if !sent {
            return Err(NativeAudioError::GenerationChanged {
                expected: expected_generation,
                actual: self.sidecar_generation(),
            });
        }

        let timeout = match wait {
            ResponseWait::Load(on_progress) => {
                return wait_for_load(&self.command_bus.pending, request_id, on_progress);
            }
            ResponseWait::Bounded(timeout) => timeout,
        };
        let pending = pending_lock
            .lock()
            .map_err(|_| NativeAudioError::LockPoisoned {
                resource: "Audio response",
            })?;
        let (mut pending, _) = response_ready
            .wait_timeout_while(pending, timeout, |current| {
                current
                    .requests
                    .get(&request_id)
                    .is_some_and(|request| request.result.is_none())
            })
            .map_err(|_| NativeAudioError::LockPoisoned {
                resource: "Audio response",
            })?;
        match pending.requests.remove(&request_id) {
            Some(PendingRequest {
                result: Some(result),
                ..
            }) => result,
            _ => Err(NativeAudioError::Timeout {
                message: format!(
                    "Native audio command was not acknowledged within {} seconds.",
                    timeout.as_secs()
                ),
            }),
        }
    }
}

/// Retains receipt, progress and completion under one request identity. A load has
/// no elapsed-time deadline; shutdown and transport loss wake this waiter.
fn wait_for_load(
    pending: &SharedPendingRequests,
    id: u64,
    on_progress: &dyn Fn(RuntimeLoadStep),
) -> NativeAudioResult<SidecarResponse> {
    let started = Instant::now();
    let mut last_publish = started;
    let mut stage = RuntimeLoadStep {
        phase: riffra_api::output::RuntimeLoadPhase::Dispatching,
        owner_id: String::new(),
        device_id: String::new(),
        plugin_path: String::new(),
        completed_devices: 0,
        total_devices: 0,
    };
    let mut first = true;
    loop {
        let mut state = pending
            .0
            .lock()
            .map_err(|_| NativeAudioError::LockPoisoned {
                resource: "Audio response",
            })?;
        let request = state
            .requests
            .get_mut(&id)
            .ok_or_else(|| NativeAudioError::transport_lost("load request was removed"))?;
        if let Some(result) = request.result.take() {
            state.requests.remove(&id);
            return result;
        }
        let mut changed = first;
        first = false;
        if let Some(progress) = request.progress.clone()
            && stage != progress
        {
            stage = progress;
            changed = true;
        }
        let now = Instant::now();
        if changed || now.duration_since(last_publish) >= Duration::from_secs(1) {
            let progress = stage.clone();
            drop(state);
            on_progress(progress);
            last_publish = now;
            continue;
        }
        let _guard = pending
            .1
            .wait_timeout(state, Duration::from_millis(100))
            .map_err(|_| NativeAudioError::LockPoisoned {
                resource: "Audio response",
            })?;
    }
}

/// Returns the device a load was working on when its process stopped. The
/// request retains the latest progress until it is completed or removed.
pub(super) fn in_flight_load_progress(pending: &SharedPendingRequests) -> Option<RuntimeLoadStep> {
    let pending = pending.0.lock().ok()?;
    pending
        .requests
        .values()
        .filter(|request| request.tracks_load && request.result.is_none())
        .find_map(|request| request.progress.clone())
}

pub(super) fn report_load_progress(
    pending: &SharedPendingRequests,
    id: u64,
    progress: RuntimeLoadStep,
) {
    if let Ok(mut state) = pending.0.lock()
        && let Some(request) = state.requests.get_mut(&id)
        && request.tracks_load
        && request.result.is_none()
    {
        request.progress = Some(progress);
        pending.1.notify_all();
    }
}

/// Reports whether a request is still waiting and expects a response of `kind`.
/// Only such a response may change Host state before completing the request.
pub(super) fn awaits_response(
    pending: &SharedPendingRequests,
    request_id: u64,
    kind: ExpectedResponse,
) -> bool {
    pending.0.lock().is_ok_and(|pending| {
        pending
            .requests
            .get(&request_id)
            .is_some_and(|request| request.result.is_none() && request.expected == kind)
    })
}

/// Completes one pending request. A response of another type than the one
/// its command expects fails the request as a protocol violation.
pub(super) fn complete_request(
    pending: &SharedPendingRequests,
    request_id: u64,
    result: NativeAudioResult<SidecarResponse>,
) {
    let (pending_lock, response_ready) = &**pending;
    let Ok(mut pending) = pending_lock.lock() else {
        return;
    };
    let Some(request) = pending.requests.get_mut(&request_id) else {
        return;
    };
    if request.result.is_some() {
        return;
    }
    request.result = Some(result.and_then(|response| {
        if response.kind() == request.expected {
            Ok(response)
        } else {
            Err(NativeAudioError::protocol(format!(
                "unexpected response {:?} for a request expecting {:?}",
                response.kind(),
                request.expected
            )))
        }
    }));
    response_ready.notify_all();
}

pub(super) fn fail_pending_requests(pending: &SharedPendingRequests, error: NativeAudioError) {
    let (pending_lock, response_ready) = &**pending;
    if let Ok(mut pending) = pending_lock.lock() {
        for request in pending.requests.values_mut() {
            if request.result.is_none() {
                request.result = Some(Err(error.clone()));
            }
        }
        response_ready.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::RecordingHostEventSink;

    fn pending_with(requests: &[(u64, ExpectedResponse)]) -> SharedPendingRequests {
        let pending = CommandBus::new().pending;
        pending
            .0
            .lock()
            .unwrap()
            .requests
            .extend(requests.iter().map(|(id, expected)| {
                (
                    *id,
                    PendingRequest {
                        expected: *expected,
                        result: None,
                        tracks_load: false,
                        progress: None,
                    },
                )
            }));
        pending
    }

    fn stage() -> RuntimeLoadStep {
        RuntimeLoadStep {
            phase: riffra_api::output::RuntimeLoadPhase::Restoring,
            owner_id: "track-1".into(),
            device_id: "device-1".into(),
            plugin_path: "test.vst3".into(),
            completed_devices: 1,
            total_devices: 26,
        }
    }

    #[test]
    fn load_wait_delivers_receipt_progress_and_completion() {
        let pending = pending_with(&[(1, ExpectedResponse::TimelineAck)]);
        pending
            .0
            .lock()
            .unwrap()
            .requests
            .get_mut(&1)
            .unwrap()
            .tracks_load = true;
        let sender = pending.clone();
        let (observed, next) = std::sync::mpsc::channel();
        let producer = std::thread::spawn(move || {
            next.recv().unwrap();
            report_load_progress(&sender, 1, stage());
            next.recv().unwrap();
            complete_request(&sender, 1, Ok(SidecarResponse::TimelineAck {}));
        });
        let updates = Mutex::new(Vec::new());
        let result = wait_for_load(&pending, 1, &|p| {
            updates.lock().unwrap().push(p);
            observed.send(()).unwrap();
        });
        assert!(matches!(result, Ok(SidecarResponse::TimelineAck {})));
        producer.join().unwrap();
        let updates = updates.into_inner().unwrap();
        assert_eq!(
            updates[0].phase,
            riffra_api::output::RuntimeLoadPhase::Dispatching
        );
        assert!(updates.iter().any(|p| p.completed_devices == 1));
    }

    fn result(pending: &SharedPendingRequests, id: u64) -> NativeAudioResult<ExpectedResponse> {
        pending.0.lock().unwrap().requests[&id]
            .result
            .clone()
            .expect("the request must be complete")
            .map(|response| response.kind())
    }

    #[test]
    fn an_in_flight_load_retains_the_device_it_was_working_on() {
        let pending = pending_with(&[(1, ExpectedResponse::TimelineAck)]);
        pending
            .0
            .lock()
            .unwrap()
            .requests
            .get_mut(&1)
            .unwrap()
            .tracks_load = true;
        report_load_progress(&pending, 1, stage());

        let progress = in_flight_load_progress(&pending).expect("the load must report its device");
        assert_eq!(progress.device_id, "device-1");
        assert_eq!(progress.plugin_path, "test.vst3");

        fail_pending_requests(&pending, NativeAudioError::transport_lost("stopped"));
        assert!(in_flight_load_progress(&pending).is_none());
    }

    #[test]
    fn sidecar_termination_completes_all_pending_commands() {
        let pending = pending_with(&[
            (7, ExpectedResponse::TimelineAck),
            (8, ExpectedResponse::MidiAck),
        ]);

        fail_pending_requests(
            &pending,
            NativeAudioError::transport_lost("plugin process stopped"),
        );

        for id in [7, 8] {
            assert!(matches!(
                result(&pending, id),
                Err(NativeAudioError::TransportLost { message }) if message == "plugin process stopped"
            ));
        }
    }

    #[test]
    fn late_response_cannot_replace_a_completed_failure() {
        let pending = pending_with(&[(42, ExpectedResponse::TimelineAck)]);
        fail_pending_requests(
            &pending,
            NativeAudioError::transport_lost("sidecar restarted"),
        );

        complete_request(&pending, 42, Ok(SidecarResponse::TimelineAck {}));

        assert!(matches!(
            result(&pending, 42),
            Err(NativeAudioError::TransportLost { message }) if message == "sidecar restarted"
        ));
    }

    #[test]
    fn a_response_of_another_type_fails_the_request() {
        let pending = pending_with(&[(5, ExpectedResponse::TimelineAck)]);

        complete_request(&pending, 5, Ok(SidecarResponse::MidiAck {}));

        assert!(matches!(
            result(&pending, 5),
            Err(NativeAudioError::Protocol { message }) if message.contains("unexpected response")
        ));
    }

    #[test]
    fn a_response_of_another_type_does_not_change_host_state() {
        let events = Arc::new(RecordingHostEventSink::default());
        let supervisor = AudioSupervisor::offline_with_events("test", events.clone());
        let before = supervisor.status().unwrap().message;
        supervisor
            .command_bus
            .pending
            .0
            .lock()
            .unwrap()
            .requests
            .insert(
                1,
                PendingRequest {
                    expected: ExpectedResponse::TimelineAck,
                    result: None,
                    tracks_load: false,
                    progress: None,
                },
            );
        let response = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../contracts/sidecar/messages/response.audioStatus.json"),
        )
        .unwrap();

        supervisor.handle_sidecar_line(1, &response);

        assert!(matches!(
            result(&supervisor.command_bus.pending, 1),
            Err(NativeAudioError::Protocol { .. })
        ));
        assert_eq!(supervisor.status().unwrap().message, before);
        assert!(events.events().is_empty());
    }
}
