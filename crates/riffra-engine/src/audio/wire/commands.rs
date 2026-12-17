//! Commands sent to `riffra-engine --serve` and the request sent to `riffra-engine --render`.

use crate::execution::{GraphPluginState, OfflineRenderRequest, RigProjection, TimelineSnapshot};
use riffra_api::output::InstrumentPreviewDefinition;
use riffra_core::{DeviceId, TrackId};
use serde::Serialize;

/// One command accepted by the realtime sidecar.
///
/// `Option` fields serialize as `null`; the sidecar requires every key.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum SidecarCommand {
    Status,
    SetEmergencyMute {
        muted: bool,
    },
    SetFeedbackProtection {
        active: bool,
    },
    SetEngineTransitionMute {
        active: bool,
    },
    PreviewMasterGainDb {
        gain_db: f64,
    },
    PrepareTimelineSnapshot {
        snapshot: Box<TimelineSnapshot>,
    },
    CommitTimelineSnapshot,
    DiscardTimelineSnapshot,
    WaitForTimelineIdle {
        timeout_ms: u64,
    },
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
    SetChannelMix {
        owner: riffra_core::EffectOwner,
        #[schemars(with = "crate::execution::schema::RequiredNullable<f64>")]
        gain_db: Option<f64>,
        #[schemars(with = "crate::execution::schema::RequiredNullable<f64>")]
        pan: Option<f64>,
    },
    SetSendLevel {
        send_id: String,
        level_db: f64,
    },
    PreviewAutomationValue {
        target: riffra_core::AutomationTarget,
        #[schemars(with = "crate::execution::schema::RequiredNullable<f64>")]
        value: Option<f64>,
        preview_token: u64,
    },
    SetDeviceBypassed {
        owner: riffra_core::EffectOwner,
        device_id: DeviceId,
        bypassed: bool,
    },
    SetInternalEffectPreviewParams {
        owner: riffra_core::EffectOwner,
        device_id: DeviceId,
        parameter_values: Vec<f64>,
    },
    SetDeviceParameter {
        owner: riffra_core::EffectOwner,
        device_id: DeviceId,
        parameter_index: u32,
        #[schemars(with = "crate::execution::schema::RequiredNullable<f32>")]
        value: Option<f32>,
        #[schemars(with = "crate::execution::schema::RequiredNullable<String>")]
        display: Option<String>,
        nearest: bool,
    },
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
    SetPluginState {
        owner: riffra_core::EffectOwner,
        device_id: DeviceId,
        state: GraphPluginState,
    },
    SetDeviceProgram {
        owner: riffra_core::EffectOwner,
        device_id: DeviceId,
        program_index: u32,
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
    OpenRig {
        projection: RigProjection,
    },
    CloseRig,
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
    StartArrangeRecording {
        directory: String,
        count_in_beats: u8,
    },
    StopArrangeRecording,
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
    DeviceProgramChanged,
}

impl SidecarCommand {
    /// Returns the only response type that may complete this command.
    pub(crate) fn expected_response(&self) -> ExpectedResponse {
        match self {
            Self::Status
            | Self::SetEmergencyMute { .. }
            | Self::SetFeedbackProtection { .. }
            | Self::SetEngineTransitionMute { .. }
            | Self::PreviewMasterGainDb { .. }
            | Self::EnableMidiListening
            | Self::DisableMidiListening
            | Self::SetLiveMidiTarget { .. }
            | Self::PreviewSample { .. }
            | Self::PreviewInstrument { .. }
            | Self::StopPreview
            | Self::StopInstrumentPreview
            | Self::OpenPluginAudition { .. }
            | Self::StartTakeComparison { .. }
            | Self::SwitchTakeComparisonVariant { .. }
            | Self::StopTakeComparison
            | Self::RecoverAudioDevice
            | Self::SetAudioDriver { .. }
            | Self::StartArrangeRecording { .. }
            | Self::StopArrangeRecording => ExpectedResponse::AudioStatus,
            Self::PlayTimeline
            | Self::PauseTimeline
            | Self::SetTransportStarting
            | Self::StopTimeline
            | Self::SeekTimeline { .. } => ExpectedResponse::TransportAccepted,
            Self::PrepareTimelineSnapshot { .. }
            | Self::CommitTimelineSnapshot
            | Self::DiscardTimelineSnapshot => ExpectedResponse::TimelineAck,
            Self::WaitForTimelineIdle { .. } => ExpectedResponse::TimelineIdleAck,
            Self::SendTrackMidi { .. } | Self::PanicTrackMidi { .. } => ExpectedResponse::MidiAck,
            Self::SetChannelMix { .. }
            | Self::SetSendLevel { .. }
            | Self::PreviewAutomationValue { .. } => ExpectedResponse::MixAck,
            Self::SetDeviceBypassed { .. }
            | Self::SetInternalEffectPreviewParams { .. }
            | Self::SetDeviceParameter { .. }
            | Self::SetPluginState { .. }
            | Self::OpenPluginEditor { .. }
            | Self::ClosePluginEditor { .. } => ExpectedResponse::DeviceAck,
            Self::OpenRig { .. }
            | Self::CloseRig
            | Self::OpenRigEditor { .. }
            | Self::CloseRigEditor { .. } => ExpectedResponse::RigAck,
            Self::GetDeviceStatus { .. } => ExpectedResponse::DeviceStatus,
            Self::GetDeviceParameters { .. }
            | Self::GetDeviceParameterValueForText { .. }
            | Self::GetDeviceParameterDisplayValue { .. } => ExpectedResponse::DeviceParameters,
            Self::GetDevicePrograms { .. } => ExpectedResponse::DevicePrograms,
            Self::GetPluginState { .. } => ExpectedResponse::PluginState,
            Self::SetDeviceProgram { .. } => ExpectedResponse::DeviceProgramChanged,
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
