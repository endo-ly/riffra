//! Commands sent to `riffra-engine --serve` and the request sent to `riffra-engine --render`.

use crate::execution::{OfflineRenderRequest, RigProjection, TimelineSnapshot};
use riffra_api::output::InstrumentPreviewDefinition;
use riffra_core::{DeviceId, TrackId};
use serde::Serialize;

/// One command accepted by the realtime sidecar, grouped by its execution lane.
///
/// `Option` fields serialize as `null`; the sidecar requires every key.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(tag = "lane", content = "payload", rename_all = "camelCase")]
pub(crate) enum SidecarCommand {
    Projection(ProjectionCommand),
    Ephemeral(EphemeralCommand),
    Query(QueryCommand),
    Lifecycle(LifecycleCommand),
}

/// Commands that replace the prepared or active native graph.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum ProjectionCommand {
    PrepareTimelineSnapshot { snapshot: Box<TimelineSnapshot> },
    CommitTimelineSnapshot,
    DiscardTimelineSnapshot,
    WaitForTimelineIdle { timeout_ms: u64 },
    OpenRig { projection: RigProjection },
    CloseRig,
}

/// Non-persistent realtime controls that never change canonical state.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum EphemeralCommand {
    PlayTimeline,
    PauseTimeline,
    SetTransportStarting,
    StopTimeline,
    SeekTimeline {
        tick: u64,
    },
    EnableMidiListening,
    DisableMidiListening,
    SetLiveMidiTarget {
        #[schemars(with = "crate::execution::schema::RequiredNullable<TrackId>")]
        track_id: Option<TrackId>,
    },
    SendTrackMidi {
        track_id: TrackId,
        bytes: Vec<u8>,
    },
    PanicTrackMidi {
        track_id: TrackId,
    },
    PreviewMasterGainDb {
        gain_db: f64,
    },
    PreviewChannelMix {
        owner: riffra_core::EffectOwner,
        #[schemars(with = "crate::execution::schema::RequiredNullable<f64>")]
        gain_db: Option<f64>,
        #[schemars(with = "crate::execution::schema::RequiredNullable<f64>")]
        pan: Option<f64>,
    },
    PreviewSendLevel {
        send_id: String,
        level_db: f64,
    },
    PreviewAutomationValue {
        target: riffra_core::AutomationTarget,
        #[schemars(with = "crate::execution::schema::RequiredNullable<f64>")]
        value: Option<f64>,
        preview_token: u64,
    },
    SetInternalEffectPreviewParams {
        owner: riffra_core::EffectOwner,
        device_id: DeviceId,
        parameter_values: Vec<f64>,
    },
    PreviewDeviceParameter {
        owner: riffra_core::EffectOwner,
        device_id: DeviceId,
        parameter_index: u32,
        value: f32,
    },
    OpenPluginEditor {
        project_id: String,
        owner: riffra_core::EffectOwner,
        device_id: DeviceId,
        #[schemars(
            with = "crate::execution::schema::RequiredNullable<riffra_api::params::EditorWindowAnchor>"
        )]
        window_anchor: Option<riffra_api::params::EditorWindowAnchor>,
    },
    ClosePluginEditor {
        timeout_ms: u64,
    },
    OpenRigEditor {
        device_id: DeviceId,
        #[schemars(
            with = "crate::execution::schema::RequiredNullable<riffra_api::params::EditorWindowAnchor>"
        )]
        window_anchor: Option<riffra_api::params::EditorWindowAnchor>,
    },
    CloseRigEditor {
        timeout_ms: u64,
    },
    PreviewSample {
        path: String,
        start_ms: u64,
        #[schemars(with = "crate::execution::schema::RequiredNullable<u64>")]
        end_ms: Option<u64>,
        gain: f32,
        #[serde(rename = "loop")]
        looped: bool,
    },
    PreviewInstrument {
        definition_json: String,
        definition_base_dir: String,
        preview: InstrumentPreviewDefinition,
    },
    StopPreview,
    StopInstrumentPreview,
    OpenPluginAudition {
        path: String,
        #[schemars(
            with = "crate::execution::schema::RequiredNullable<riffra_api::params::EditorWindowAnchor>"
        )]
        window_anchor: Option<riffra_api::params::EditorWindowAnchor>,
    },
    StartTakeComparison {
        raw_path: String,
        processed_path: String,
        raw_start_frame: u64,
        raw_end_frame: u64,
        processed_start_frame: u64,
        processed_end_frame: u64,
    },
    SwitchTakeComparisonVariant {
        variant: TakeComparisonVariant,
    },
    StopTakeComparison,
    StartArrangeRecording {
        directory: String,
        count_in_beats: u8,
    },
    StopArrangeRecording,
    OpenOutputTap {
        silence_device: bool,
        listener_generation: u64,
    },
    CloseOutputTap,
}

/// Side-effect-free native reads.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum QueryCommand {
    Status,
    GetDeviceStatus {
        owner: riffra_core::EffectOwner,
        device_id: DeviceId,
    },
    GetDeviceParameters {
        owner: riffra_core::EffectOwner,
        device_id: DeviceId,
    },
    GetDeviceParameterValueForText {
        owner: riffra_core::EffectOwner,
        device_id: DeviceId,
        parameter_id: String,
        display: String,
        /// Resolves numeric display text to the closest reachable value.
        nearest: bool,
    },
    GetDeviceParameterDisplayValue {
        owner: riffra_core::EffectOwner,
        device_id: DeviceId,
        parameter_index: u32,
        value: f32,
    },
    GetDevicePrograms {
        owner: riffra_core::EffectOwner,
        device_id: DeviceId,
    },
    GetPluginState {
        owner: riffra_core::EffectOwner,
        device_id: DeviceId,
    },
}

/// Audio device and safety controls.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum LifecycleCommand {
    SetEmergencyMute {
        muted: bool,
    },
    SetFeedbackProtection {
        active: bool,
    },
    ResetOutputOverload,
    SetEngineTransitionMute {
        active: bool,
    },
    RecoverAudioDevice,
    SetAudioDriver {
        driver: String,
        #[schemars(with = "crate::execution::schema::RequiredNullable<String>")]
        input_device: Option<String>,
        input_channel: u32,
        #[schemars(with = "crate::execution::schema::RequiredNullable<String>")]
        output_device: Option<String>,
        #[schemars(with = "crate::execution::schema::RequiredNullable<u32>")]
        sample_rate: Option<u32>,
        #[schemars(with = "crate::execution::schema::RequiredNullable<u32>")]
        buffer_size: Option<u32>,
    },
}

/// Audition source selected during take comparison.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) enum TakeComparisonVariant {
    Raw,
    Processed,
}

/// Response type that completes one command.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ExpectedResponse {
    AudioStatus,
    TransportAccepted,
    TimelineAck,
    TimelineIdleAck,
    MidiAck,
    MixAck,
    DeviceAck,
    RigAck,
    DeviceStatus,
    DeviceParameters,
    DevicePrograms,
    PluginState,
}

impl SidecarCommand {
    /// Returns the only response type that may complete this command.
    pub(crate) fn expected_response(&self) -> ExpectedResponse {
        match self {
            Self::Projection(command) => command.expected_response(),
            Self::Ephemeral(command) => command.expected_response(),
            Self::Query(command) => command.expected_response(),
            Self::Lifecycle(command) => command.expected_response(),
        }
    }
}

impl ProjectionCommand {
    fn expected_response(&self) -> ExpectedResponse {
        match self {
            Self::PrepareTimelineSnapshot { .. }
            | Self::CommitTimelineSnapshot
            | Self::DiscardTimelineSnapshot => ExpectedResponse::TimelineAck,
            Self::WaitForTimelineIdle { .. } => ExpectedResponse::TimelineIdleAck,
            Self::OpenRig { .. } | Self::CloseRig => ExpectedResponse::RigAck,
        }
    }
}

impl EphemeralCommand {
    fn expected_response(&self) -> ExpectedResponse {
        match self {
            Self::PlayTimeline
            | Self::PauseTimeline
            | Self::SetTransportStarting
            | Self::StopTimeline
            | Self::SeekTimeline { .. } => ExpectedResponse::TransportAccepted,
            Self::EnableMidiListening
            | Self::DisableMidiListening
            | Self::SetLiveMidiTarget { .. }
            | Self::PreviewMasterGainDb { .. }
            | Self::PreviewSample { .. }
            | Self::PreviewInstrument { .. }
            | Self::StopPreview
            | Self::StopInstrumentPreview
            | Self::OpenPluginAudition { .. }
            | Self::StartTakeComparison { .. }
            | Self::SwitchTakeComparisonVariant { .. }
            | Self::StopTakeComparison
            | Self::StartArrangeRecording { .. }
            | Self::StopArrangeRecording
            | Self::OpenOutputTap { .. }
            | Self::CloseOutputTap => ExpectedResponse::AudioStatus,
            Self::SendTrackMidi { .. } | Self::PanicTrackMidi { .. } => ExpectedResponse::MidiAck,
            Self::PreviewChannelMix { .. }
            | Self::PreviewSendLevel { .. }
            | Self::PreviewAutomationValue { .. } => ExpectedResponse::MixAck,
            Self::SetInternalEffectPreviewParams { .. }
            | Self::PreviewDeviceParameter { .. }
            | Self::OpenPluginEditor { .. }
            | Self::ClosePluginEditor { .. } => ExpectedResponse::DeviceAck,
            Self::OpenRigEditor { .. } | Self::CloseRigEditor { .. } => ExpectedResponse::RigAck,
        }
    }
}

impl QueryCommand {
    fn expected_response(&self) -> ExpectedResponse {
        match self {
            Self::Status => ExpectedResponse::AudioStatus,
            Self::GetDeviceStatus { .. } => ExpectedResponse::DeviceStatus,
            Self::GetDeviceParameters { .. }
            | Self::GetDeviceParameterValueForText { .. }
            | Self::GetDeviceParameterDisplayValue { .. } => ExpectedResponse::DeviceParameters,
            Self::GetDevicePrograms { .. } => ExpectedResponse::DevicePrograms,
            Self::GetPluginState { .. } => ExpectedResponse::PluginState,
        }
    }
}

impl LifecycleCommand {
    fn expected_response(&self) -> ExpectedResponse {
        match self {
            Self::SetEmergencyMute { .. }
            | Self::SetFeedbackProtection { .. }
            | Self::ResetOutputOverload
            | Self::SetEngineTransitionMute { .. }
            | Self::RecoverAudioDevice
            | Self::SetAudioDriver { .. } => ExpectedResponse::AudioStatus,
        }
    }
}

/// The one request line accepted by `riffra-engine --render`.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum OfflineRenderEnvelope {
    RenderTimelineOffline {
        protocol_version: u32,
        request: OfflineRenderRequest,
    },
}
