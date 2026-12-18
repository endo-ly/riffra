//! Shared live Host runtime used by the Desktop shell and the headless CLI.
//!
//! This crate deliberately contains no Tauri, WebView, or command-line
//! parser dependency. A composition root supplies executable paths and an
//! event sink, then embeds the same [`DawHost`] in either shell.

mod analysis;
mod asset;
mod client_state;
mod control;
mod dispatcher;
mod events;
mod host;
mod jobs;
mod library;
mod missing;
mod projects;
mod protocol;
mod recording;
mod render;
mod session;
#[cfg(test)]
pub(crate) mod test_support;

pub use dispatcher::Dispatcher;
pub use host::{DawHost, HostConfig, HostError};
pub use render::instrument_cache;

/// Returns the requested Score YAML specification topic.
pub fn score_spec(
    topic: Option<riffra_api::params::ScoreSpecTopic>,
) -> riffra_api::output::ScoreSpec {
    riffra_score::score::spec::get(topic)
}

pub(crate) use events::HostEventSubscription;
pub(crate) use riffra_engine::SharedHostEventSink;
pub use riffra_engine::{
    AudioMeterFrame, HostEvent, HostEventSink, NoopHostEventSink, RecordingFinalized,
    RecordingPhase, RuntimeBinaries, RuntimeRestarted, RuntimeStartupFinished, TrackAudioMeter,
    TransportState, TransportStatus,
};
