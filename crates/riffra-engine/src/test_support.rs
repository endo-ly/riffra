//! Test-only helpers shared by this crate's unit tests.

/// A Host event sink that records every event for test assertions.
#[derive(Debug, Default)]
pub(crate) struct RecordingHostEventSink {
    events: std::sync::Mutex<Vec<crate::HostEvent>>,
}

impl RecordingHostEventSink {
    /// Returns a snapshot of events observed so far.
    pub(crate) fn events(&self) -> Vec<crate::HostEvent> {
        self.events
            .lock()
            .expect("host event sink lock poisoned")
            .clone()
    }
}

impl crate::HostEventSink for RecordingHostEventSink {
    fn emit(&self, event: crate::HostEvent) {
        self.events
            .lock()
            .expect("host event sink lock poisoned")
            .push(event);
    }
}
