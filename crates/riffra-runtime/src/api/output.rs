//! Typed results of Control Commands.
//!
//! On the wire a result is `{"type": ..., "value": ...}`; the variant name in
//! camelCase is the `type`.

mod audio;
mod audition;
mod device;
mod host;
mod job;
mod library;
mod project;
mod recording;
mod rig;
mod session;

pub use audio::*;
pub use audition::*;
pub use device::*;
pub use host::*;
pub use job::*;
pub use library::*;
pub use project::*;
pub use recording::*;
pub use riffra_score::output::{
    ScoreAudioClipInspection, ScoreAudioWritten, ScoreAutomationInspection, ScoreBusInspection,
    ScoreChordInspection, ScoreDiagnostic, ScoreDiagnosticSeverity, ScoreEffectInspection,
    ScoreExport, ScoreExportOmission, ScoreFileWritten, ScoreInspection, ScoreInstrumentInspection,
    ScoreInstrumentKind, ScoreKitInspection, ScoreLaneInspection, ScoreRebuild, ScoreRestore,
    ScoreSectionInspection, ScoreSendInspection, ScoreSidechainInspection, ScoreSpec,
    ScoreSpecTopicSummary, ScoreSummary, ScoreSyncState, ScoreSyncStatus, ScoreTrackInspection,
    ScoreValidation,
};
pub use riffra_score::visual::{VisualExport, VisualSnapshot};
pub use rig::*;
pub use session::*;

use super::params::AudioDriverConfig;
use riffra_control::CommandResult;
use riffra_core::application::{
    MusicalHarmonyEventView, MusicalMidiNoteView, MusicalNoteListView, MusicalRegionView,
    SessionInspection,
};
use riffra_core::{AssetId, AudioClip, AutomationLane, HarmonyChord, MidiClip};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The result of one Control Command.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(tag = "type", content = "value", rename_all = "camelCase")]
pub enum ControlOutput {
    Session(SessionView),
    Timebase(riffra_core::ProjectTimebase),
    Mixdown(MixdownView),
    Mixer(MixerView),
    MixBuses(Vec<MixBusView>),
    Sends(Vec<riffra_core::Send>),
    SidechainSends(Vec<riffra_core::SidechainSend>),
    InstrumentEvents(Vec<riffra_core::InstrumentControlEvent>),
    InstrumentMidi(InstrumentMidiInspection),
    SessionInspection(SessionInspection),
    HistoryList(HistoryList),
    HistoryDiff(HistoryDiff),
    AuditionStatus(AuditionStatus),
    RenderExport(RenderExportResult),
    RenderList(Vec<RenderHistoryEntry>),
    RenderDelete(RenderDeleteResult),
    ArrangementMutation(ArrangementMutationResult),
    BatchMutation(BatchMutationResult),
    AutomationLanes(Vec<AutomationLane>),
    AutomationEvaluation(AutomationEvaluation),
    Tracks(Vec<TrackSummary>),
    AudioClips(Vec<AudioClip>),
    MidiClips(Vec<MidiClip>),
    MusicNotes(MusicalNoteListView),
    MusicNote(MusicalMidiNoteView),
    HarmonyChord(HarmonyChord),
    HarmonyEvents(Vec<MusicalHarmonyEventView>),
    PhrasePreview(PhrasePreview),
    Regions(Vec<MusicalRegionView>),
    AssetId(AssetId),
    ProjectState(ProjectState),
    ProjectActivation(ProjectActivationResult),
    ProjectExport(ProjectExport),
    ScoreRebuild(ScoreRebuild),
    ScoreExport(ScoreExport),
    ScoreRestore(ScoreRestore),
    ScoreFileWritten(ScoreFileWritten),
    ScoreAudioWritten(ScoreAudioWritten),
    ScoreValidation(ScoreValidation),
    ScoreInspection(ScoreInspection),
    ScoreSpec(ScoreSpec),
    MidiExport(MidiExport),
    VisualExport(VisualExport),
    VisualSnapshot(Option<VisualSnapshot>),
    InstrumentLibrary(Vec<InstrumentLibraryItem>),
    InstrumentLibraryItem(InstrumentLibraryItem),
    InstrumentCategories(Vec<String>),
    InstrumentExport(InstrumentExport),
    InstrumentCollections(Vec<InstrumentCollection>),
    InstrumentCollection(InstrumentCollection),
    DeviceInspection(DeviceInspection),
    DeviceParameters(Vec<DeviceParameterInfo>),
    DeviceParameter(DeviceParameterInfo),
    DeviceParameterMutation(DeviceParameterMutationResult),
    DeviceParameterText(String),
    PluginState(PluginStateSnapshot),
    PluginStateInspection(PluginStateInspection),
    PluginStateRead(PluginStateReadResult),
    PluginPresets(Vec<PluginPresetInfo>),
    PluginPreset(PluginPresetInfo),
    Plugins(Vec<PluginEntry>),
    Plugin(PluginEntry),
    PluginScan(ScanReport),
    Missing(Vec<MissingDependency>),
    RigState(RigState),
    HostStatus(HostStatus),
    HostInfo(HostInfo),
    HostBootstrap(Box<HostBootstrap>),
    AudioStatus(Box<AudioStatus>),
    AudioDiagnostics(AudioDiagnosticsReport),
    AudioProbe(AudioDeviceProbe),
    DeviceChannels(DeviceChannels),
    AudioDriver(AudioDriverConfig),
    RuntimeProjection(RuntimeProjectionStatus),
    RecordingStop(Box<RecordingStopResult>),
    Recordings(Vec<RecordingAsset>),
    RecordingId(String),
    RecordingDuplicates(Vec<Vec<String>>),
    Job(Option<BackgroundJobStatus>),
    Library(Vec<LibraryAsset>),
    LibraryAsset(LibraryAsset),
    Analysis(AudioAnalysis),
    Ok(()),
}

impl From<ControlOutput> for CommandResult {
    fn from(output: ControlOutput) -> Self {
        let mut tagged = serde_json::to_value(output).expect("control outputs serialize");
        let result_type = tagged["type"]
            .as_str()
            .expect("control outputs are tagged with their wire name")
            .to_owned();
        Self {
            result_type,
            value: tagged["value"].take(),
        }
    }
}

impl TryFrom<CommandResult> for ControlOutput {
    type Error = serde_json::Error;

    fn try_from(result: CommandResult) -> Result<Self, Self::Error> {
        serde_json::from_value(serde_json::to_value(result)?)
    }
}
