//! Shared live Host runtime used by the Desktop shell and the headless CLI.
//!
//! This crate deliberately contains no Tauri, WebView, or command-line
//! parser dependency. A composition root supplies executable paths and an
//! event sink, then embeds the same [`DawHost`] in either shell.

mod analysis;
mod asset;
mod control;
mod dispatcher;
mod host;
mod jobs;
mod library;
mod missing;
mod projects;
mod recording;
mod render;
mod session;
#[cfg(test)]
pub(crate) mod test_support;

pub use dispatcher::Dispatcher;
pub use host::{DawHost, HostConfig, HostError};
pub use riffra_engine::{
    AudioMeterFrame, HostEvent, HostEventSink, NoopHostEventSink, RecordingFinalized,
    RecordingPhase, RuntimeBinaries, RuntimeRestarted, RuntimeStartupFinished, TrackAudioMeter,
    TransportState, TransportStatus,
};
pub(crate) use riffra_engine::{HostEventSubscription, SharedHostEventSink};
