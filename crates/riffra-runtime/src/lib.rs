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

pub(crate) use audio::{
    AudioDeviceReopenOutcome, AudioSupervisor, NativeAudioError, NativeAudioResult,
};
pub use binaries::RuntimeBinaries;
pub use dispatcher::Dispatcher;
pub use host::{DawHost, HostConfig, HostError, HostEvent, HostEventSink, NoopHostEventSink};
pub(crate) use host::{HostEventSubscription, SharedHostEventSink};
pub(crate) use model::PluginStateChanged;
pub use model::{
    AudioMeterFrame, RecordingFinalized, RecordingPhase, RuntimeRestarted, RuntimeStartupFinished,
    TrackAudioMeter, TransportState, TransportStatus,
};
pub(crate) use preferences::{
    AudioPreferences, AudioPreferencesStore, access_mode_for_driver,
    active_device_matches_preferences, load_or_default,
};
pub(crate) use runtime::RuntimeError;
pub(crate) use runtime::{RuntimeDriver, RuntimeReconciler};
