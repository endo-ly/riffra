//! Local Host event delivery and Control frame encoding.

use crate::client_state;
use riffra_control::HostEventFrame;
use riffra_engine::{
    HostEvent, HostEventSink, PluginParameterChanged, PluginStateChanged, RigPluginStateChanged,
    SharedHostEventSink,
};
use riffra_host::PluginStateHasher;
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
#[cfg(test)]
use std::time::Instant;

/// Converts a Runtime event to the client-facing local control frame.
///
/// VST3 state bodies are removed from canonical state and plugin state events
/// and replaced by their short content hashes.
///
/// # Errors
/// Returns a JSON error when the event payload cannot be encoded.
pub(crate) fn host_event_to_client_frame(
    event: &HostEvent,
    hasher: &PluginStateHasher,
) -> Result<HostEventFrame, serde_json::Error> {
    let (event, payload) = match event {
        HostEvent::CanonicalStateChanged(value) => (
            "canonical-state-changed",
            serde_json::to_value(client_state::canonical_state(value, hasher))?,
        ),
        HostEvent::ProjectStateChanged(value) => {
            ("project-state-changed", serde_json::to_value(value)?)
        }
        HostEvent::ProjectActivated(value) => ("project-activated", serde_json::to_value(value)?),
        HostEvent::ScoreSyncStatusChanged(value) => {
            ("score-sync-status-changed", serde_json::to_value(value)?)
        }
        HostEvent::AuditionStatusChanged(value) => {
            ("audition-status-changed", serde_json::to_value(value)?)
        }
        HostEvent::RuntimeStartupFinished(value) => {
            ("runtime-startup-finished", serde_json::to_value(value)?)
        }
        HostEvent::RuntimeProjectionStatus(value) => {
            ("runtime-projection-status", serde_json::to_value(value)?)
        }
        HostEvent::AudioStatus(value) => ("audio-status", serde_json::to_value(value)?),
        HostEvent::AudioMeters(value) => ("audio-meters", serde_json::to_value(value)?),
        HostEvent::TransportStatus(value) => ("transport-status", serde_json::to_value(value)?),
        HostEvent::RecordingFinalized(value) => {
            ("recording-finalized", serde_json::to_value(value)?)
        }
        HostEvent::RuntimeRestarted(value) => ("runtime-restarted", serde_json::to_value(value)?),
        HostEvent::PluginStateChanged(value) => {
            ("plugin-state-changed", plugin_state_payload(value, hasher)?)
        }
        HostEvent::PluginStateFinal(value) => {
            ("plugin-state-final", plugin_state_payload(value, hasher)?)
        }
        HostEvent::PluginStateSaved(value) => {
            ("plugin-state-saved", plugin_state_payload(value, hasher)?)
        }
        HostEvent::PluginParameterChanged(value) => {
            ("plugin-parameter-changed", serde_json::to_value(value)?)
        }
        HostEvent::RigStateChanged(value) => ("rig-state-changed", serde_json::to_value(value)?),
        HostEvent::RigPluginStateChanged(value) => (
            "rig-plugin-state-changed",
            rig_plugin_state_payload(value, hasher)?,
        ),
        HostEvent::RigPluginStateFinal(value) => (
            "rig-plugin-state-final",
            rig_plugin_state_payload(value, hasher)?,
        ),
    };
    Ok(HostEventFrame::new(event, payload))
}

fn plugin_state_payload(
    value: &PluginStateChanged,
    hasher: &PluginStateHasher,
) -> Result<Value, serde_json::Error> {
    let mut payload = serde_json::to_value(value)?;
    replace_state_data(&mut payload, value.state_data.as_deref(), hasher);
    Ok(payload)
}

fn rig_plugin_state_payload(
    value: &RigPluginStateChanged,
    hasher: &PluginStateHasher,
) -> Result<Value, serde_json::Error> {
    let mut payload = serde_json::to_value(value)?;
    replace_state_data(&mut payload, value.state_data.as_deref(), hasher);
    Ok(payload)
}

fn replace_state_data(payload: &mut Value, state_data: Option<&str>, hasher: &PluginStateHasher) {
    let Value::Object(fields) = payload else {
        return;
    };
    fields.remove("stateData");
    if let Some(state_data) = state_data {
        fields.insert(
            "stateHash".into(),
            Value::String(client_state::state_body_hash(hasher, state_data)),
        );
    }
}

/// Events the plugin persistence worker stores.
#[derive(Clone, Debug)]
pub(crate) enum PluginPersistenceEvent {
    RuntimeRestarted,
    StateChanged(PluginStateChanged),
    StateFinal(PluginStateChanged),
    ParameterChanged(PluginParameterChanged),
    RigStateChanged(RigPluginStateChanged),
    RigStateFinal(RigPluginStateChanged),
}

impl PluginPersistenceEvent {
    pub(crate) fn is_final_state(&self) -> bool {
        matches!(self, Self::StateFinal(_))
    }
}

fn plugin_persistence_event(event: &HostEvent) -> Option<PluginPersistenceEvent> {
    match event {
        HostEvent::CanonicalStateChanged(_) => None,
        HostEvent::ProjectStateChanged(_) => None,
        HostEvent::ProjectActivated(_) => None,
        HostEvent::ScoreSyncStatusChanged(_) => None,
        HostEvent::AuditionStatusChanged(_) => None,
        HostEvent::RuntimeStartupFinished(_) => None,
        HostEvent::RuntimeProjectionStatus(_) => None,
        HostEvent::AudioStatus(_) => None,
        HostEvent::AudioMeters(_) => None,
        HostEvent::TransportStatus(_) => None,
        HostEvent::RecordingFinalized(_) => None,
        HostEvent::RuntimeRestarted(_) => Some(PluginPersistenceEvent::RuntimeRestarted),
        HostEvent::PluginStateChanged(value) => {
            Some(PluginPersistenceEvent::StateChanged(value.clone()))
        }
        HostEvent::PluginStateFinal(value) => {
            Some(PluginPersistenceEvent::StateFinal(value.clone()))
        }
        HostEvent::PluginStateSaved(_) => None,
        HostEvent::PluginParameterChanged(value) => {
            Some(PluginPersistenceEvent::ParameterChanged(value.clone()))
        }
        HostEvent::RigStateChanged(_) => None,
        HostEvent::RigPluginStateChanged(value) => {
            Some(PluginPersistenceEvent::RigStateChanged(value.clone()))
        }
        HostEvent::RigPluginStateFinal(value) => {
            Some(PluginPersistenceEvent::RigStateFinal(value.clone()))
        }
    }
}

const HOST_EVENT_QUEUE_CAPACITY: usize = 256;

fn is_telemetry_frame(event: &str) -> bool {
    matches!(event, "audio-meters" | "transport-status")
}

/// Shared pending-event queue of one local event subscriber.
///
/// Critical Host events are queued in order. Telemetry frames coalesce into a
/// latest-wins slot inside the queue, so a meter flood can never evict or
/// starve critical events. If a subscriber falls behind on critical events,
/// the queue closes so the client can reconnect and bootstrap a complete
/// snapshot instead of silently continuing after a lost event.
#[derive(Clone)]
struct EventQueue {
    state: Arc<EventQueueState>,
}

struct EventQueueState {
    pending: Mutex<PendingEvents>,
    available: Condvar,
}

#[derive(Default)]
struct PendingEvents {
    frames: VecDeque<Arc<HostEventFrame>>,
    /// Set when the hub closes or the subscription is dropped.
    closed: bool,
}

impl EventQueue {
    fn new() -> Self {
        Self {
            state: Arc::new(EventQueueState {
                pending: Mutex::new(PendingEvents::default()),
                available: Condvar::new(),
            }),
        }
    }

    /// Enqueues one frame and reports whether the queue should be kept.
    fn push(&self, frame: Arc<HostEventFrame>, telemetry: bool) -> bool {
        let mut pending = self
            .state
            .pending
            .lock()
            .expect("Host event queue was poisoned");
        if pending.closed {
            return false;
        }
        if telemetry
            && let Some(queued) = pending
                .frames
                .iter_mut()
                .find(|queued| queued.event == frame.event)
        {
            *queued = frame;
            return true;
        }
        if pending.frames.len() >= HOST_EVENT_QUEUE_CAPACITY {
            let victim = pending
                .frames
                .iter()
                .position(|queued| is_telemetry_frame(&queued.event));
            match victim {
                Some(victim) => {
                    pending.frames.remove(victim);
                }
                None if telemetry => return true,
                None => {
                    tracing::warn!(
                        event = %frame.event,
                        "local Host event subscriber fell behind; closing its connection"
                    );
                    drop(pending);
                    self.close();
                    return false;
                }
            }
        }
        pending.frames.push_back(frame);
        drop(pending);
        self.state.available.notify_one();
        true
    }

    /// Marks the queue closed so blocked readers finish and the hub drops it.
    fn close(&self) {
        let mut pending = self
            .state
            .pending
            .lock()
            .expect("Host event queue was poisoned");
        pending.closed = true;
        pending.frames.clear();
        self.state.available.notify_all();
    }
}

impl EventQueueState {
    fn recv(&self) -> Result<HostEventFrame, mpsc::RecvError> {
        let mut pending = self.pending.lock().expect("Host event queue was poisoned");
        loop {
            if let Some(frame) = pending.frames.pop_front() {
                return Ok((*frame).clone());
            }
            if pending.closed {
                return Err(mpsc::RecvError);
            }
            pending = self
                .available
                .wait(pending)
                .expect("Host event queue was poisoned");
        }
    }

    #[cfg(test)]
    fn recv_timeout(
        &self,
        timeout: std::time::Duration,
    ) -> Result<HostEventFrame, mpsc::RecvTimeoutError> {
        let deadline = Instant::now() + timeout;
        let mut pending = self.pending.lock().expect("Host event queue was poisoned");
        loop {
            if let Some(frame) = pending.frames.pop_front() {
                return Ok((*frame).clone());
            }
            if pending.closed {
                return Err(mpsc::RecvTimeoutError::Disconnected);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(mpsc::RecvTimeoutError::Timeout);
            }
            let (next, _timeout_result) = self
                .available
                .wait_timeout(pending, remaining)
                .expect("Host event queue was poisoned");
            pending = next;
        }
    }

    #[cfg(test)]
    fn try_recv(&self) -> Result<HostEventFrame, mpsc::TryRecvError> {
        let mut pending = self.pending.lock().expect("Host event queue was poisoned");
        if let Some(frame) = pending.frames.pop_front() {
            return Ok((*frame).clone());
        }
        if pending.closed {
            return Err(mpsc::TryRecvError::Disconnected);
        }
        Err(mpsc::TryRecvError::Empty)
    }
}

enum HostEventSubscriber {
    Events(EventQueue),
    PluginPersistence(Sender<PluginPersistenceEvent>),
}

/// Fans Host events out to the shell, local event clients, and persistence.
pub(crate) struct HostEventHub {
    shell: SharedHostEventSink,
    hasher: PluginStateHasher,
    emit_gate: Mutex<()>,
    subscribers: Mutex<Vec<HostEventSubscriber>>,
    closed: std::sync::atomic::AtomicBool,
}

impl HostEventHub {
    /// Creates a hub using the supplied shell sink as its first consumer.
    pub(crate) fn new(shell: SharedHostEventSink, hasher: PluginStateHasher) -> Arc<Self> {
        Arc::new(Self {
            shell,
            hasher,
            emit_gate: Mutex::new(()),
            subscribers: Mutex::new(Vec::new()),
            closed: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// Subscribes one local event consumer.
    pub(crate) fn subscribe(&self) -> Option<HostEventSubscription> {
        if self.closed.load(std::sync::atomic::Ordering::Acquire) {
            return None;
        }
        let queue = EventQueue::new();
        let mut subscribers = self
            .subscribers
            .lock()
            .expect("Host event subscribers lock was poisoned");
        if self.closed.load(std::sync::atomic::Ordering::Acquire) {
            return None;
        }
        subscribers.push(HostEventSubscriber::Events(queue.clone()));
        Some(HostEventSubscription { queue })
    }

    pub(crate) fn subscribe_plugin_persistence(&self) -> Option<PluginPersistenceSubscription> {
        if self.closed.load(std::sync::atomic::Ordering::Acquire) {
            return None;
        }
        let (sender, receiver) = mpsc::channel();
        let mut subscribers = self
            .subscribers
            .lock()
            .expect("Host event subscribers lock was poisoned");
        if self.closed.load(std::sync::atomic::Ordering::Acquire) {
            return None;
        }
        subscribers.push(HostEventSubscriber::PluginPersistence(sender));
        Some(PluginPersistenceSubscription { receiver })
    }

    /// Closes all event subscriptions during orderly Host shutdown.
    pub(crate) fn close(&self) {
        let _emit_gate = self
            .emit_gate
            .lock()
            .expect("Host event emit gate was poisoned");
        self.closed
            .store(true, std::sync::atomic::Ordering::Release);
        self.subscribers
            .lock()
            .expect("Host event subscribers lock was poisoned")
            .drain(..)
            .for_each(|subscriber| {
                if let HostEventSubscriber::Events(queue) = subscriber {
                    queue.close();
                }
            });
    }
}

impl Drop for HostEventHub {
    fn drop(&mut self) {
        self.close();
    }
}

impl HostEventSink for HostEventHub {
    fn emit(&self, event: HostEvent) {
        let _emit_gate = self
            .emit_gate
            .lock()
            .expect("Host event emit gate was poisoned");
        if self.closed.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        let (needs_frame, needs_persistence) = {
            let subscribers = self
                .subscribers
                .lock()
                .expect("Host event subscribers lock was poisoned");
            let needs_frame = subscribers
                .iter()
                .any(|subscriber| matches!(subscriber, HostEventSubscriber::Events(_)));
            let needs_persistence = subscribers
                .iter()
                .any(|subscriber| matches!(subscriber, HostEventSubscriber::PluginPersistence(_)));
            (needs_frame, needs_persistence)
        };
        let frame = if needs_frame {
            match host_event_to_client_frame(&event, &self.hasher) {
                Ok(frame) => Some(Arc::new(frame)),
                Err(error) => {
                    tracing::warn!(error = %error, "local Host event could not be serialized");
                    None
                }
            }
        } else {
            None
        };
        let persistence_event = needs_persistence
            .then(|| plugin_persistence_event(&event))
            .flatten();
        self.shell.emit(event);
        let telemetry = frame
            .as_ref()
            .is_some_and(|frame| is_telemetry_frame(&frame.event));
        let mut subscribers = self
            .subscribers
            .lock()
            .expect("Host event subscribers lock was poisoned");
        subscribers.retain(|subscriber| match subscriber {
            HostEventSubscriber::Events(queue) => frame
                .as_ref()
                .is_none_or(|frame| queue.push(Arc::clone(frame), telemetry)),
            HostEventSubscriber::PluginPersistence(subscriber) => persistence_event
                .as_ref()
                .is_none_or(|event| subscriber.send(event.clone()).is_ok()),
        });
    }
}

/// A sequence of Host event frames delivered to one local consumer.
pub(crate) struct HostEventSubscription {
    queue: EventQueue,
}

impl HostEventSubscription {
    /// Waits for the next event or for the Host to close the subscription.
    pub(crate) fn recv(&self) -> Result<HostEventFrame, mpsc::RecvError> {
        self.queue.state.recv()
    }

    /// Waits for the next event for at most `timeout`.
    #[cfg(test)]
    pub(crate) fn recv_timeout(
        &self,
        timeout: std::time::Duration,
    ) -> Result<HostEventFrame, mpsc::RecvTimeoutError> {
        self.queue.state.recv_timeout(timeout)
    }

    /// Drains one already queued event without waiting.
    #[cfg(test)]
    pub(crate) fn try_recv(&self) -> Result<HostEventFrame, mpsc::TryRecvError> {
        self.queue.state.try_recv()
    }
}

impl Drop for HostEventSubscription {
    fn drop(&mut self) {
        self.queue.close();
    }
}

/// A sequence of persistence events delivered to the plugin persistence worker.
pub(crate) struct PluginPersistenceSubscription {
    receiver: Receiver<PluginPersistenceEvent>,
}

impl PluginPersistenceSubscription {
    /// Waits for the next event for at most `timeout`.
    pub(crate) fn recv_timeout(
        &self,
        timeout: std::time::Duration,
    ) -> Result<PluginPersistenceEvent, mpsc::RecvTimeoutError> {
        self.receiver.recv_timeout(timeout)
    }

    /// Drains one already queued event without waiting.
    pub(crate) fn try_recv(&self) -> Result<PluginPersistenceEvent, mpsc::TryRecvError> {
        self.receiver.try_recv()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::{CreativeSession, DeviceId, EffectDevice, Vst3Plugin};
    use riffra_engine::{
        NoopHostEventSink, RecordingPhase, RuntimeRestarted, TransportState, TransportStatus,
    };

    #[derive(Default)]
    struct RecordingHostEventSink {
        events: Mutex<Vec<HostEvent>>,
    }

    impl RecordingHostEventSink {
        fn events(&self) -> Vec<HostEvent> {
            self.events.lock().expect("event lock poisoned").clone()
        }
    }

    impl HostEventSink for RecordingHostEventSink {
        fn emit(&self, event: HostEvent) {
            self.events.lock().expect("event lock poisoned").push(event);
        }
    }

    fn transport(timeline_tick: u64) -> TransportStatus {
        TransportStatus {
            state: TransportState::Playing,
            revision: Some(1),
            timeline_tick,
            timeline_sample: 0,
            audio_clock_sample: 0,
            sample_rate: Some(48_000.0),
            applied_command_sequence: 0,
            recording_phase: RecordingPhase::Idle,
            recording_start_tick: 0,
            recording_pass_ordinal: 0,
            armed_track_ids: Vec::new(),
            instrument_faults: Vec::new(),
            clock_generation: 0,
            discontinuity: 0,
        }
    }

    #[test]
    fn event_hub_fans_out_shell_and_local_frames() {
        let shell = Arc::new(RecordingHostEventSink::default());
        let hub = HostEventHub::new(shell.clone(), PluginStateHasher::default());
        let subscription = hub.subscribe().unwrap();

        hub.emit(HostEvent::RuntimeRestarted(RuntimeRestarted {
            generation: 4,
        }));

        let frame = subscription.recv().unwrap();
        assert_eq!(frame.event, "runtime-restarted");
        assert_eq!(frame.payload["generation"], 4);
        let shell_events = shell.events();
        assert_eq!(shell_events.len(), 1);
        assert!(matches!(
            &shell_events[0],
            HostEvent::RuntimeRestarted(RuntimeRestarted { generation: 4 })
        ));
    }

    #[test]
    fn client_frames_reference_plugin_state_by_hash_while_persistence_keeps_raw_data() {
        let mut session = CreativeSession::new(1);
        let mut track = riffra_core::Track::audio("track:1".try_into().unwrap(), "Track".into());
        let mut effect = EffectDevice::new(
            "device:1".try_into().unwrap(),
            "Effect".into(),
            "effect.vst3".into(),
        )
        .unwrap();
        let plugin: &mut Vst3Plugin = effect.as_vst3_mut().unwrap();
        plugin.state_data = Some("cHJlc2V0".into());
        track.effects.push(effect);
        session.arrangement.tracks.push(track);
        let work = riffra_core::WorkState::for_song(&session);
        let canonical = riffra_core::CanonicalState {
            project_id: "project-1".into(),
            session,
            work,
            sequence: 3,
            history: riffra_core::HistoryState {
                can_undo: false,
                can_redo: false,
                head: riffra_core::RevisionMeta {
                    number: 1,
                    created_at_ms: 0,
                    origin: riffra_core::Origin::Person,
                    action: "project.create".into(),
                    coalesce: None,
                    project_name: None,
                },
                score_base: None,
                unreflected: false,
            },
        };
        let hasher = PluginStateHasher::default();
        let expected_hash = client_state::state_body_hash(&hasher, "cHJlc2V0");
        let expected_rig_hash = client_state::state_body_hash(&hasher, "cmln");
        let shell = Arc::new(RecordingHostEventSink::default());
        let hub = HostEventHub::new(shell.clone(), hasher);
        let frames = hub.subscribe().unwrap();
        let persistence = hub.subscribe_plugin_persistence().unwrap();

        hub.emit(HostEvent::CanonicalStateChanged(canonical));
        hub.emit(HostEvent::PluginStateChanged(PluginStateChanged {
            project_id: "project-1".into(),
            owner: riffra_core::EffectOwner::Track {
                id: "track:1".try_into().unwrap(),
            },
            device_id: DeviceId::new("device:1").unwrap(),
            parameter_values: vec![0.5],
            state_data: Some("cHJlc2V0".into()),
            bypassed: false,
            arrangement_revision: 0,
            source_plugin_path: Some("effect.vst3".into()),
        }));
        hub.emit(HostEvent::RigPluginStateChanged(RigPluginStateChanged {
            rig_id: "rig:1".into(),
            device_id: DeviceId::new("device:2").unwrap(),
            parameter_values: vec![0.25],
            state_data: Some("cmln".into()),
            revision: 1,
            source_plugin_path: None,
        }));

        let canonical_frame = frames.recv().unwrap();
        let canonical_json = canonical_frame.payload.to_string();
        assert!(!canonical_json.contains("stateData"));
        assert_eq!(
            canonical_frame.payload["pluginStateHashes"]["device:1"],
            expected_hash
        );
        let plugin_frame = frames.recv().unwrap();
        assert_eq!(plugin_frame.event, "plugin-state-changed");
        assert!(plugin_frame.payload.get("stateData").is_none());
        assert_eq!(plugin_frame.payload["stateHash"], expected_hash);
        let rig_frame = frames.recv().unwrap();
        assert_eq!(rig_frame.event, "rig-plugin-state-changed");
        assert!(rig_frame.payload.get("stateData").is_none());
        assert_eq!(rig_frame.payload["stateHash"], expected_rig_hash);

        let raw = persistence.try_recv().unwrap();
        assert!(matches!(
            raw,
            PluginPersistenceEvent::StateChanged(change)
                if change.state_data.as_deref() == Some("cHJlc2V0")
        ));
        let raw_rig = persistence.try_recv().unwrap();
        assert!(matches!(
            raw_rig,
            PluginPersistenceEvent::RigStateChanged(change)
                if change.state_data.as_deref() == Some("cmln")
        ));

        drop(hub);
    }

    #[test]
    fn a_full_critical_queue_drops_incoming_telemetry_without_disconnect() {
        let shell = Arc::new(NoopHostEventSink);
        let hub = HostEventHub::new(shell, PluginStateHasher::default());
        let subscription = hub.subscribe().unwrap();

        for generation in 0..HOST_EVENT_QUEUE_CAPACITY as u64 {
            hub.emit(HostEvent::RuntimeRestarted(RuntimeRestarted { generation }));
        }
        hub.emit(HostEvent::TransportStatus(transport(999)));

        let mut received = Vec::new();
        while let Ok(frame) = subscription.try_recv() {
            received.push(frame.payload["generation"].as_u64().unwrap());
        }
        assert_eq!(received.len(), HOST_EVENT_QUEUE_CAPACITY);
        assert_eq!(received.first().copied(), Some(0));
        assert_eq!(
            received.last().copied(),
            Some(HOST_EVENT_QUEUE_CAPACITY as u64 - 1)
        );

        // Dropping telemetry from a full critical queue does not disconnect
        // the subscriber.
        hub.emit(HostEvent::RuntimeRestarted(RuntimeRestarted {
            generation: 999,
        }));
        assert_eq!(subscription.try_recv().unwrap().payload["generation"], 999);
    }

    #[test]
    fn a_full_critical_queue_closes_on_incoming_critical_event() {
        let shell = Arc::new(NoopHostEventSink);
        let hub = HostEventHub::new(shell, PluginStateHasher::default());
        let subscription = hub.subscribe().unwrap();

        for generation in 0..HOST_EVENT_QUEUE_CAPACITY as u64 {
            hub.emit(HostEvent::RuntimeRestarted(RuntimeRestarted { generation }));
        }
        hub.emit(HostEvent::RuntimeRestarted(RuntimeRestarted {
            generation: HOST_EVENT_QUEUE_CAPACITY as u64,
        }));

        assert!(matches!(
            subscription.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
    }

    #[test]
    fn a_telemetry_flood_coalesces_and_preserves_critical_delivery() {
        let shell = Arc::new(NoopHostEventSink);
        let hub = HostEventHub::new(shell, PluginStateHasher::default());
        let subscription = hub.subscribe().unwrap();

        for tick in 0..(HOST_EVENT_QUEUE_CAPACITY as u64 * 2) {
            hub.emit(HostEvent::TransportStatus(transport(tick)));
        }
        hub.emit(HostEvent::RuntimeRestarted(RuntimeRestarted {
            generation: 7,
        }));
        hub.emit(HostEvent::TransportStatus(transport(10_000)));

        let mut frames = Vec::new();
        while let Ok(frame) = subscription.try_recv() {
            frames.push(frame);
        }
        // Latest-wins telemetry keeps one slot, and the critical event is
        // never dropped by the flood.
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].event, "transport-status");
        assert_eq!(frames[0].payload["timelineTick"], 10_000);
        assert_eq!(frames[1].event, "runtime-restarted");
    }

    #[test]
    fn closing_the_hub_finishes_blocked_readers() {
        let shell = Arc::new(NoopHostEventSink);
        let hub = HostEventHub::new(shell, PluginStateHasher::default());
        let subscription = hub.subscribe().unwrap();
        let reader = std::thread::spawn(move || subscription.recv());

        std::thread::sleep(std::time::Duration::from_millis(50));
        drop(hub);

        assert!(reader.join().unwrap().is_err());
    }
}
