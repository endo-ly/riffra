//! TypeScript boundary-type generation.
//!
//! Every Rust struct or enum that crosses the Tauri IPC boundary derives
//! `ts_rs::TS`. This module regenerates the TypeScript declaration files under
//! `src/model/generated/` from those types. Run `npm run gen:types` after changing
//! a boundary type and keep the generated files synchronized with the Rust
//! definitions.

use crate::browser_access::{BrowserAccessMode, BrowserAccessState};
use crate::host_connection::{
    HostConnectionBootstrap, HostConnectionChangedEvent, HostConnectionState, NativeCommandError,
};
use crate::model::BootstrapState;
use riffra_api::output::VisualSnapshot;
use riffra_api::output::{
    ArrangementMutationResult, ArrangementProjectionOutcome, AudioAccessMode, AudioChannelInfo,
    AudioDevicePairing, AudioDeviceProbe, AudioDiagnostics, AudioDiagnosticsDevice,
    AudioDiagnosticsMute, AudioDiagnosticsOutput, AudioDiagnosticsRealtime, AudioDiagnosticsReport,
    AudioDriverInfo, AudioInstrumentFault, AudioInternalEffectMeter, AudioState, AudioStatus,
    AuditionState, AuditionStatus, ClientCanonicalState, DeviceCapabilities, DeviceChannels,
    DeviceInspection, DeviceParameterChoice, DeviceParameterInfo, DeviceSidechainCapability,
    InstrumentCollection, InstrumentLibraryItem, InstrumentOrigin, MidiDeviceInfo,
    PluginPresetInfo, PluginStateSnapshot, ProjectActivationResult, ProjectState,
    ProjectionDiagnostics, RecordingFinalizationOutcome, RecordingStatus, RecordingStopResult,
    RigState, RuntimeProjectionState, RuntimeProjectionStatus, ScoreChordInspection,
    ScoreDiagnostic, ScoreInspection, ScoreInstrumentInspection, ScoreLaneInspection, ScoreRebuild,
    ScoreSectionInspection, ScoreSummary, ScoreSyncState, ScoreSyncStatus, ScoreValidation,
    TrackEffectSummary, TrackEffectSummarySource, TrackSummary,
};
use riffra_api::output::{
    AudioAnalysis, BackgroundJobStatus, DropoutInformation, JobKind, JobState, LibraryAsset,
    MissingDependency, PluginEntry, PluginFormat, PluginRole, PluginScanState, ProjectExport,
    RecordingAsset, RecordingCapture, RecordingCaptureStatus, RenderResult, RenderStem,
    RenderStemsResult, ScanIssue, ScanReport,
};
use riffra_api::params::{
    AudioDriverConfig, DeviceParameterPreviewParams, InternalEffectPreviewParams,
    InternalEffectSetParams, NativeEffectAddSpec, RenderOptions, RenderRange, RenderStemsParams,
};
use riffra_api::{ControlCommand, ControlOutput, typescript_result_map, typescript_web_access_map};
use riffra_core::{
    Arrangement, AssetId, AudioClip, AudioClipMove, AudioClipPatch, AudioInputRoute,
    AudioTakeVariant, AutomationInterpolation, AutomationLane, AutomationPoint, AutomationTarget,
    CompressorMode, CreativeSession, EffectDevice, EffectDeviceSource, FrameDuration, FrameRange,
    HarmonyChord, HarmonyEvent, HistoryState, InternalEffect, InternalEffectType,
    InternalParamValue, Marker, MidiClip, MidiClipMove, MidiClipPatch, MidiInputRoute, MidiNote,
    MonitoringState, MusicalNoteName, ParameterUnit, ProjectTimebase, RecordingPassRecord,
    RecordingSessionRecord, RecordingSessionTrackSlot, RecordingTakeRecord, ReverbMode, Rig,
    SaturatorMode, SessionSettings, TimelineLoopRange, TimelineRegion, Track, TrackKind,
    Vst3Plugin,
};
use riffra_engine::{
    AudioMeterFrame, RecordingFinalized, RecordingPhase, RuntimeRestarted, RuntimeStartupFinished,
    TrackAudioMeter, TransportState, TransportStatus,
};
use ts_rs::{Config, TS};

#[test]
fn export_types() {
    let cfg = Config::new()
        .with_out_dir("../src/model/generated")
        .with_large_int("number");
    AssetId::export_all(&cfg).expect("AssetId bindings");
    BackgroundJobStatus::export_all(&cfg).expect("BackgroundJobStatus bindings");
    JobKind::export_all(&cfg).expect("JobKind bindings");
    JobState::export_all(&cfg).expect("JobState bindings");
    FrameRange::export_all(&cfg).expect("FrameRange bindings");
    FrameDuration::export_all(&cfg).expect("FrameDuration bindings");
    Marker::export_all(&cfg).expect("Marker bindings");
    Vst3Plugin::export_all(&cfg).expect("Vst3Plugin bindings");
    CompressorMode::export_all(&cfg).expect("CompressorMode bindings");
    SaturatorMode::export_all(&cfg).expect("SaturatorMode bindings");
    ReverbMode::export_all(&cfg).expect("ReverbMode bindings");
    InternalEffectType::export_all(&cfg).expect("InternalEffectType bindings");
    InternalParamValue::export_all(&cfg).expect("InternalParamValue bindings");
    InternalEffect::export_all(&cfg).expect("InternalEffect bindings");
    EffectDeviceSource::export_all(&cfg).expect("EffectDeviceSource bindings");
    EffectDevice::export_all(&cfg).expect("EffectDevice bindings");
    ParameterUnit::export_all(&cfg).expect("ParameterUnit bindings");
    NativeEffectAddSpec::export_all(&cfg).expect("NativeEffectAddSpec bindings");
    InternalEffectSetParams::export_all(&cfg).expect("InternalEffectSetParams bindings");
    InternalEffectPreviewParams::export_all(&cfg).expect("InternalEffectPreviewParams bindings");
    DeviceParameterPreviewParams::export_all(&cfg).expect("DeviceParameterPreviewParams bindings");
    ProjectTimebase::export_all(&cfg).expect("ProjectTimebase bindings");
    TimelineLoopRange::export_all(&cfg).expect("TimelineLoopRange bindings");
    TimelineRegion::export_all(&cfg).expect("TimelineRegion bindings");
    MusicalNoteName::export_all(&cfg).expect("MusicalNoteName bindings");
    HarmonyChord::export_all(&cfg).expect("HarmonyChord bindings");
    HarmonyEvent::export_all(&cfg).expect("HarmonyEvent bindings");
    TrackKind::export_all(&cfg).expect("TrackKind bindings");
    MonitoringState::export_all(&cfg).expect("MonitoringState bindings");
    AudioInputRoute::export_all(&cfg).expect("AudioInputRoute bindings");
    MidiInputRoute::export_all(&cfg).expect("MidiInputRoute bindings");
    Rig::export_all(&cfg).expect("Rig bindings");
    Track::export_all(&cfg).expect("Track bindings");
    AutomationTarget::export_all(&cfg).expect("AutomationTarget bindings");
    AutomationInterpolation::export_all(&cfg).expect("AutomationInterpolation bindings");
    AutomationPoint::export_all(&cfg).expect("AutomationPoint bindings");
    AutomationLane::export_all(&cfg).expect("AutomationLane bindings");
    MidiNote::export_all(&cfg).expect("MidiNote bindings");
    MidiClip::export_all(&cfg).expect("MidiClip bindings");
    AudioTakeVariant::export_all(&cfg).expect("AudioTakeVariant bindings");
    RecordingSessionTrackSlot::export_all(&cfg).expect("RecordingSessionTrackSlot bindings");
    RecordingSessionRecord::export_all(&cfg).expect("RecordingSessionRecord bindings");
    RecordingPassRecord::export_all(&cfg).expect("RecordingPassRecord bindings");
    RecordingTakeRecord::export_all(&cfg).expect("RecordingTakeRecord bindings");
    AudioClip::export_all(&cfg).expect("AudioClip bindings");
    AudioClipPatch::export_all(&cfg).expect("AudioClipPatch bindings");
    AudioClipMove::export_all(&cfg).expect("AudioClipMove bindings");
    MidiClipMove::export_all(&cfg).expect("MidiClipMove bindings");
    MidiClipPatch::export_all(&cfg).expect("MidiClipPatch bindings");
    Arrangement::export_all(&cfg).expect("Arrangement bindings");
    SessionSettings::export_all(&cfg).expect("SessionSettings bindings");
    CreativeSession::export_all(&cfg).expect("CreativeSession bindings");
    HistoryState::export_all(&cfg).expect("HistoryState bindings");
    ClientCanonicalState::export_all(&cfg).expect("ClientCanonicalState bindings");
    AudioState::export_all(&cfg).expect("AudioState bindings");
    AudioAccessMode::export_all(&cfg).expect("AudioAccessMode bindings");
    AudioDevicePairing::export_all(&cfg).expect("AudioDevicePairing bindings");
    AudioChannelInfo::export_all(&cfg).expect("AudioChannelInfo bindings");
    AudioDriverInfo::export_all(&cfg).expect("AudioDriverInfo bindings");
    AudioDeviceProbe::export_all(&cfg).expect("AudioDeviceProbe bindings");
    DeviceChannels::export_all(&cfg).expect("DeviceChannels bindings");
    MidiDeviceInfo::export_all(&cfg).expect("MidiDeviceInfo bindings");
    RecordingStatus::export_all(&cfg).expect("RecordingStatus bindings");
    AudioStatus::export_all(&cfg).expect("AudioStatus bindings");
    AudioInternalEffectMeter::export_all(&cfg).expect("AudioInternalEffectMeter bindings");
    AudioDiagnostics::export_all(&cfg).expect("AudioDiagnostics bindings");
    AudioInstrumentFault::export_all(&cfg).expect("AudioInstrumentFault bindings");
    AudioDiagnosticsReport::export_all(&cfg).expect("AudioDiagnosticsReport bindings");
    AudioDiagnosticsDevice::export_all(&cfg).expect("AudioDiagnosticsDevice bindings");
    AudioDiagnosticsMute::export_all(&cfg).expect("AudioDiagnosticsMute bindings");
    AudioDiagnosticsRealtime::export_all(&cfg).expect("AudioDiagnosticsRealtime bindings");
    AudioDiagnosticsOutput::export_all(&cfg).expect("AudioDiagnosticsOutput bindings");
    RigState::export_all(&cfg).expect("RigState bindings");
    RuntimeProjectionState::export_all(&cfg).expect("RuntimeProjectionState bindings");
    ProjectionDiagnostics::export_all(&cfg).expect("ProjectionDiagnostics bindings");
    RuntimeProjectionStatus::export_all(&cfg).expect("RuntimeProjectionStatus bindings");
    TransportState::export_all(&cfg).expect("TransportState bindings");
    RecordingPhase::export_all(&cfg).expect("RecordingPhase bindings");
    TransportStatus::export_all(&cfg).expect("TransportStatus bindings");
    TrackAudioMeter::export_all(&cfg).expect("TrackAudioMeter bindings");
    AudioMeterFrame::export_all(&cfg).expect("AudioMeterFrame bindings");
    RecordingFinalized::export_all(&cfg).expect("RecordingFinalized bindings");
    RuntimeRestarted::export_all(&cfg).expect("RuntimeRestarted bindings");
    RuntimeStartupFinished::export_all(&cfg).expect("RuntimeStartupFinished bindings");
    RecordingStopResult::export_all(&cfg).expect("RecordingStopResult bindings");
    RecordingFinalizationOutcome::export_all(&cfg).expect("RecordingFinalizationOutcome bindings");
    ArrangementMutationResult::export_all(&cfg).expect("ArrangementMutationResult bindings");
    ArrangementProjectionOutcome::export_all(&cfg).expect("ArrangementProjectionOutcome bindings");
    TrackEffectSummarySource::export_all(&cfg).expect("TrackEffectSummarySource bindings");
    TrackEffectSummary::export_all(&cfg).expect("TrackEffectSummary bindings");
    TrackSummary::export_all(&cfg).expect("TrackSummary bindings");
    DeviceCapabilities::export_all(&cfg).expect("DeviceCapabilities bindings");
    DeviceInspection::export_all(&cfg).expect("DeviceInspection bindings");
    DeviceParameterChoice::export_all(&cfg).expect("DeviceParameterChoice bindings");
    DeviceParameterInfo::export_all(&cfg).expect("DeviceParameterInfo bindings");
    DeviceSidechainCapability::export_all(&cfg).expect("DeviceSidechainCapability bindings");
    PluginPresetInfo::export_all(&cfg).expect("PluginPresetInfo bindings");
    PluginStateSnapshot::export_all(&cfg).expect("PluginStateSnapshot bindings");
    BootstrapState::export_all(&cfg).expect("BootstrapState bindings");
    BrowserAccessMode::export_all(&cfg).expect("BrowserAccessMode bindings");
    BrowserAccessState::export_all(&cfg).expect("BrowserAccessState bindings");
    HostConnectionState::export_all(&cfg).expect("HostConnectionState bindings");
    HostConnectionBootstrap::export_all(&cfg).expect("HostConnectionBootstrap bindings");
    HostConnectionChangedEvent::export_all(&cfg).expect("HostConnectionChangedEvent bindings");
    NativeCommandError::export_all(&cfg).expect("NativeCommandError bindings");
    ProjectState::export_all(&cfg).expect("ProjectState bindings");
    ProjectActivationResult::export_all(&cfg).expect("ProjectActivationResult bindings");
    ScoreSyncStatus::export_all(&cfg).expect("ScoreSyncStatus bindings");
    AuditionStatus::export_all(&cfg).expect("AuditionStatus bindings");
    AuditionState::export_all(&cfg).expect("AuditionState bindings");
    ScoreSyncState::export_all(&cfg).expect("ScoreSyncState bindings");
    ScoreDiagnostic::export_all(&cfg).expect("ScoreDiagnostic bindings");
    ScoreRebuild::export_all(&cfg).expect("ScoreRebuild bindings");
    ScoreValidation::export_all(&cfg).expect("ScoreValidation bindings");
    ScoreSummary::export_all(&cfg).expect("ScoreSummary bindings");
    ScoreInspection::export_all(&cfg).expect("ScoreInspection bindings");
    ScoreSectionInspection::export_all(&cfg).expect("ScoreSectionInspection bindings");
    ScoreChordInspection::export_all(&cfg).expect("ScoreChordInspection bindings");
    ScoreInstrumentInspection::export_all(&cfg).expect("ScoreInstrumentInspection bindings");
    ScoreLaneInspection::export_all(&cfg).expect("ScoreLaneInspection bindings");
    AudioAnalysis::export_all(&cfg).expect("AudioAnalysis bindings");
    AudioDriverConfig::export_all(&cfg).expect("AudioDriverConfig bindings");
    LibraryAsset::export_all(&cfg).expect("LibraryAsset bindings");
    InstrumentCollection::export_all(&cfg).expect("InstrumentCollection bindings");
    InstrumentLibraryItem::export_all(&cfg).expect("InstrumentLibraryItem bindings");
    InstrumentOrigin::export_all(&cfg).expect("InstrumentOrigin bindings");
    MissingDependency::export_all(&cfg).expect("MissingDependency bindings");
    PluginEntry::export_all(&cfg).expect("PluginEntry bindings");
    PluginFormat::export_all(&cfg).expect("PluginFormat bindings");
    PluginRole::export_all(&cfg).expect("PluginRole bindings");
    PluginScanState::export_all(&cfg).expect("PluginScanState bindings");
    ProjectExport::export_all(&cfg).expect("ProjectExport bindings");
    RenderOptions::export_all(&cfg).expect("RenderOptions bindings");
    RenderRange::export_all(&cfg).expect("RenderRange bindings");
    RenderResult::export_all(&cfg).expect("RenderResult bindings");
    RenderStem::export_all(&cfg).expect("RenderStem bindings");
    RenderStemsResult::export_all(&cfg).expect("RenderStemsResult bindings");
    RenderStemsParams::export_all(&cfg).expect("RenderStemsParams bindings");
    ScanIssue::export_all(&cfg).expect("ScanIssue bindings");
    ScanReport::export_all(&cfg).expect("ScanReport bindings");
    RecordingCaptureStatus::export_all(&cfg).expect("RecordingCaptureStatus bindings");
    DropoutInformation::export_all(&cfg).expect("DropoutInformation bindings");
    RecordingCapture::export_all(&cfg).expect("RecordingCapture bindings");
    RecordingAsset::export_all(&cfg).expect("RecordingAsset bindings");
    ControlCommand::export_all(&cfg).expect("ControlCommand bindings");
    ControlOutput::export_all(&cfg).expect("ControlOutput bindings");
    std::fs::write(
        "../src/model/generated/ControlCommandResults.ts",
        typescript_result_map(),
    )
    .expect("ControlCommandResults bindings");
    std::fs::write(
        "../src/model/generated/ControlCommandWebAccess.ts",
        typescript_web_access_map(),
    )
    .expect("ControlCommandWebAccess bindings");
    let visual_cfg = Config::new()
        .with_out_dir("../../../packages/visual-renderer/src/generated")
        .with_large_int("number");
    VisualSnapshot::export_all(&visual_cfg).expect("VisualSnapshot bindings");
}
