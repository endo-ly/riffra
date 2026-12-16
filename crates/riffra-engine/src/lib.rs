//! Live audio execution: execution projections, native sidecar supervision,
//! and projection reconciliation shared by the live host and offline rendering.

pub mod audio;
mod binaries;
mod events;
pub mod execution;
mod model;
mod preferences;
pub mod runtime;
pub mod startup;
#[cfg(test)]
pub(crate) mod test_support;

pub use audio::{AudioDeviceReopenOutcome, AudioSupervisor, NativeAudioError, NativeAudioResult};
pub use binaries::RuntimeBinaries;
pub use events::{
    HostEvent, HostEventHub, HostEventSink, HostEventSubscription, NoopHostEventSink,
    SharedHostEventSink,
};
pub use model::{
    AudioMeterFrame, BusAudioMeter, PluginParameterChanged, PluginStateChanged, RecordingFinalized,
    RecordingPhase, RigPluginStateChanged, RuntimeRestarted, RuntimeStartupFinished,
    TrackAudioMeter, TransportState, TransportStatus,
};
pub use preferences::{
    AudioPreferences, AudioPreferencesStore, access_mode_for_driver,
    active_device_matches_preferences, load_or_default,
};
pub use runtime::{RuntimeDriver, RuntimeError, RuntimeReconciler};
