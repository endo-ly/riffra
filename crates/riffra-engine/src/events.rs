use crate::model::{
    AudioMeterFrame, PluginParameterChanged, PluginStateChanged, RecordingFinalized,
    RigPluginStateChanged, RuntimeRestarted, RuntimeStartupFinished, TransportStatus,
};
use riffra_api::output::{
    AudioStatus, AuditionStatus, ProjectActivationResult, ProjectState, RigState,
    RuntimeProjectionStatus, ScoreSyncStatus,
};
use riffra_core::CanonicalState;

/// Typed notifications emitted by a live Host.
#[derive(Clone, Debug)]
pub enum HostEvent {
    /// The canonical state changed after a successful Core commit.
    CanonicalStateChanged(CanonicalState),
    /// The active Project or Project list changed.
    ProjectStateChanged(ProjectState),
    /// A Project activation completed with its canonical and recovery state.
    ProjectActivated(ProjectActivationResult),
    /// The active Project's linked Score synchronization state changed.
    ScoreSyncStatusChanged(ScoreSyncStatus),
    /// The auditioned revision or its preparation state changed.
    AuditionStatusChanged(AuditionStatus),
    /// Startup completed, with the result of the runtime handshake.
    RuntimeStartupFinished(RuntimeStartupFinished),
    /// The latest canonical arrangement projection state.
    RuntimeProjectionStatus(RuntimeProjectionStatus),
    /// Current audio device and safety state.
    AudioStatus(Box<AudioStatus>),
    /// Meters of the Project that owns the active native graph.
    AudioMeters(AudioMeterFrame),
    /// Transport position and state of the native timeline.
    TransportStatus(TransportStatus),
    /// Canonical recording finalization completed after native offline processing.
    RecordingFinalized(RecordingFinalized),
    /// A native runtime generation was replaced.
    RuntimeRestarted(RuntimeRestarted),
    /// Plugin state captured from an open native plugin editor.
    PluginStateChanged(PluginStateChanged),
    /// Final editor snapshot awaiting persistence.
    PluginStateFinal(PluginStateChanged),
    /// Final editor snapshot persisted by the Host.
    PluginStateSaved(PluginStateChanged),
    /// One parameter changed in an open native plugin editor.
    PluginParameterChanged(PluginParameterChanged),
    /// The Host-owned rig list or its playing rig changed.
    RigStateChanged(RigState),
    /// Plugin state captured from a rig's native editor.
    RigPluginStateChanged(RigPluginStateChanged),
    /// Final editor snapshot of a rig awaiting persistence.
    RigPluginStateFinal(RigPluginStateChanged),
}

/// Boundary for turning Host events into a shell-specific event system.
pub trait HostEventSink: Send + Sync + 'static {
    /// Delivers one event. Implementations must not panic when a shell is
    /// already shutting down.
    fn emit(&self, event: HostEvent);
}

/// Event sink for foreground hosts that do not have an event UI.
#[derive(Debug, Default)]
pub struct NoopHostEventSink;

impl HostEventSink for NoopHostEventSink {
    fn emit(&self, _event: HostEvent) {}
}

/// Convenient shared ownership for event sinks supplied to a Host.
pub type SharedHostEventSink = std::sync::Arc<dyn HostEventSink>;
