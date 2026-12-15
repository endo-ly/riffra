//! Shared live Host runtime used by the Desktop shell and the headless CLI.
//!
//! This crate deliberately contains no Tauri, WebView, or command-line
//! parser dependency. A composition root supplies executable paths and an
//! event sink, then embeds the same [`DawHost`] in either shell.

mod analysis;
mod asset;
mod audio;
mod binaries;
mod control;
mod dispatcher;
mod execution;
mod host;
pub(crate) use riffra_catalog::instrument;
mod jobs;
mod library;
mod missing;
mod model;
pub(crate) use riffra_catalog::plugins;
mod preferences;
mod projects;
mod recording;
mod render;
mod runtime;
pub(crate) use riffra_score::score;
pub(crate) use riffra_score::score_yaml;
mod session;
mod startup;
#[cfg(test)]
pub(crate) mod test_support;

pub use audio::{
    AudioDeviceReopenOutcome, AudioSupervisor, NativeAudioError, NativeAudioResult,
    RuntimeRestartHandler,
};
pub use binaries::RuntimeBinaries;
pub use dispatcher::{DispatchError, DispatchResult, Dispatcher};
pub use host::{
    DawHost, HostConfig, HostError, HostEvent, HostEventHub, HostEventSink, HostEventSubscription,
    NoopHostEventSink, RecordingHostEventSink, SharedHostEventSink,
};
pub use model::{
    AudioMeterFrame, PluginParameterChanged, PluginStateChanged, RecordingFinalized,
    RecordingPhase, RuntimeRestarted, RuntimeStartupFinished, TrackAudioMeter, TransportState,
    TransportStatus,
};
pub use preferences::{
    AudioPreferences, AudioPreferencesStore, access_mode_for_driver,
    active_device_matches_preferences, load_or_default,
};
pub use runtime::RuntimeError;
pub(crate) use runtime::{RuntimeDriver, RuntimeReconciler};
pub use score_yaml::locate::{ScoreLocation, ScorePosition};
