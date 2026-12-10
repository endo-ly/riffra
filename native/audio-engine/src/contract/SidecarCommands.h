#pragma once

#include <JuceHeader.h>

#include <array>
#include <cstdint>
#include <optional>
#include <string_view>
#include <variant>

#include "ExecutionGraph.h"
#include "InstrumentPreview.h"

namespace riffra {

struct StatusCommand final {};

struct SetEmergencyMuteCommand final {
    bool muted = false;
};

struct SetFeedbackProtectionCommand final {
    bool active = false;
};

struct SetEngineTransitionMuteCommand final {
    bool active = false;
};

struct PreviewMasterGainDbCommand final {
    double gainDb = 0.0;
};

struct PrepareTimelineSnapshotCommand final {
    TimelineSnapshotSpec snapshot;
};

struct CommitTimelineSnapshotCommand final {};

struct DiscardTimelineSnapshotCommand final {};

struct WaitForTimelineIdleCommand final {
    std::uint64_t timeoutMs = 0;
};

enum class TransportCommandKind { play, pause, setStarting, stop, seek };

struct TransportCommand final {
    TransportCommandKind kind = TransportCommandKind::stop;
    /// Target position of `seek`; zero for the other kinds.
    std::uint64_t tick = 0;
};

struct SetMidiListeningCommand final {
    bool listening = false;
};

struct SetLiveMidiTargetCommand final {
    std::optional<juce::String> trackId;
};

struct SendTrackMidiCommand final {
    juce::String trackId;
    juce::MidiMessage message;
};

struct PanicTrackMidiCommand final {
    juce::String trackId;
};

struct SetChannelMixCommand final {
    EffectOwnerSpec owner;
    std::optional<double> gainDb;
    std::optional<double> pan;
};

struct SetSendLevelCommand final {
    juce::String sendId;
    double levelDb = 0.0;
};

struct PreviewAutomationValueCommand final {
    AutomationTargetKind kind = AutomationTargetKind::trackVolume;
    juce::String id;
    juce::String parameterId;
    std::optional<double> value;
    std::uint64_t previewToken = 0;
};

struct SetDeviceBypassedCommand final {
    EffectOwnerSpec owner;
    juce::String deviceId;
    bool bypassed = false;
};

/// Applies transient parameters of one native effect to the running instance.
struct SetInternalEffectPreviewParamsCommand final {
    EffectOwnerSpec owner;
    juce::String deviceId;
    std::vector<double> parameterValues;
};

struct SetDeviceParameterCommand final {
    EffectOwnerSpec owner;
    juce::String deviceId;
    std::uint32_t parameterIndex = 0;
    std::optional<float> value;
    std::optional<juce::String> display;
    bool nearest = false;
};

enum class DeviceQuery {
    status,
    parameters,
    programs,
    pluginState,
    parameterText,
    parameterDisplay
};

struct GetDeviceCommand final {
    DeviceQuery query = DeviceQuery::status;
    juce::String parameterId;
    juce::String display;
    std::uint32_t parameterIndex = 0;
    double parameterValue = 0.0;
    EffectOwnerSpec owner;
    juce::String deviceId;
};

struct SetPluginStateCommand final {
    EffectOwnerSpec owner;
    juce::String deviceId;
    PluginStateSpec state;
};

struct SetDeviceProgramCommand final {
    EffectOwnerSpec owner;
    juce::String deviceId;
    std::uint32_t programIndex = 0;
};

/// Screen point in physical pixels that a native plugin editor window centers on.
struct EditorWindowAnchorSpec final {
    std::int32_t x = 0;
    std::int32_t y = 0;
};

struct OpenPluginEditorCommand final {
    juce::String projectId;
    EffectOwnerSpec owner;
    juce::String deviceId;
    std::optional<EditorWindowAnchorSpec> windowAnchor;
};

/// Closes the open Track Device editor and captures its closing state.
struct ClosePluginEditorCommand final {
    std::uint64_t timeoutMs = 0;
};

struct PreviewSampleCommand final {
    juce::String path;
    std::uint64_t startMs = 0;
    std::optional<std::uint64_t> endMs;
    double gain = 1.0;
    bool loop = false;
};

struct PreviewInstrumentCommand final {
    juce::String definitionJson;
    juce::String definitionBaseDir;
    InstrumentPreviewSpec preview;
};

struct StopPreviewCommand final {};

struct StopInstrumentPreviewCommand final {};

/// Opens a VST3's editor outside the Project, played live like its standalone application.
struct OpenPluginAuditionCommand final {
    juce::String path;
    std::optional<EditorWindowAnchorSpec> windowAnchor;
};

/// Replaces the whole playing rig.
struct OpenRigCommand final {
    RigProjectionSpec projection;
};

/// Stops the playing rig and closes its editor.
struct CloseRigCommand final {};

/// Opens the editor of one effect in the playing rig.
struct OpenRigEditorCommand final {
    juce::String deviceId;
    std::optional<EditorWindowAnchorSpec> windowAnchor;
};

/// Captures the closing state of the playing rig's editor.
struct CloseRigEditorCommand final {
    std::uint64_t timeoutMs = 0;
};

struct StartTakeComparisonCommand final {
    juce::String rawPath;
    juce::String processedPath;
    std::uint64_t rawStartFrame = 0;
    std::uint64_t rawEndFrame = 0;
    std::uint64_t processedStartFrame = 0;
    std::uint64_t processedEndFrame = 0;
};

enum class TakeComparisonVariantSpec { raw, processed };

struct SwitchTakeComparisonVariantCommand final {
    TakeComparisonVariantSpec variant = TakeComparisonVariantSpec::raw;
};

struct StopTakeComparisonCommand final {};

struct RecoverAudioDeviceCommand final {};

struct SetAudioDriverCommand final {
    juce::String driver;
    std::optional<juce::String> inputDevice;
    std::uint32_t inputChannel = 0;
    std::optional<juce::String> outputDevice;
    std::optional<std::uint32_t> sampleRate;
    std::optional<std::uint32_t> bufferSize;
};

struct StartArrangeRecordingCommand final {
    juce::String directory;
    std::uint8_t countInBeats = 0;
};

struct StopArrangeRecordingCommand final {};

using SidecarCommandSpec = std::variant<
    StatusCommand, SetEmergencyMuteCommand, SetFeedbackProtectionCommand,
    SetEngineTransitionMuteCommand, PreviewMasterGainDbCommand, PrepareTimelineSnapshotCommand,
    CommitTimelineSnapshotCommand, DiscardTimelineSnapshotCommand, WaitForTimelineIdleCommand,
    TransportCommand, SetMidiListeningCommand, SetLiveMidiTargetCommand, SendTrackMidiCommand,
    PanicTrackMidiCommand, SetChannelMixCommand, SetSendLevelCommand, SetDeviceBypassedCommand,
    SetInternalEffectPreviewParamsCommand, SetDeviceParameterCommand,
    PreviewAutomationValueCommand, GetDeviceCommand,
    SetPluginStateCommand, SetDeviceProgramCommand, OpenPluginEditorCommand,
    ClosePluginEditorCommand, PreviewSampleCommand, PreviewInstrumentCommand, StopPreviewCommand,
    StopInstrumentPreviewCommand, OpenPluginAuditionCommand, OpenRigCommand, CloseRigCommand,
    OpenRigEditorCommand, CloseRigEditorCommand, StartTakeComparisonCommand,
    SwitchTakeComparisonVariantCommand, StopTakeComparisonCommand, RecoverAudioDeviceCommand,
    SetAudioDriverCommand, StartArrangeRecordingCommand, StopArrangeRecordingCommand>;

/// One decoded stdin line of the realtime sidecar.
struct SidecarRequestSpec final {
    std::uint64_t requestId = 0;
    SidecarCommandSpec command;
};

/// Every command `type` accepted on stdin.
inline constexpr std::array<std::string_view, 51> kSidecarCommandTypes{
    "status",
    "setEmergencyMute",
    "setFeedbackProtection",
    "setEngineTransitionMute",
    "previewMasterGainDb",
    "prepareTimelineSnapshot",
    "commitTimelineSnapshot",
    "discardTimelineSnapshot",
    "waitForTimelineIdle",
    "playTimeline",
    "pauseTimeline",
    "setTransportStarting",
    "stopTimeline",
    "seekTimeline",
    "enableMidiListening",
    "disableMidiListening",
    "setLiveMidiTarget",
    "sendTrackMidi",
    "panicTrackMidi",
    "setChannelMix",
    "setSendLevel",
    "previewAutomationValue",
    "setDeviceBypassed",
    "setInternalEffectPreviewParams",
    "setDeviceParameter",
    "getDeviceStatus",
    "getDeviceParameters",
    "getDeviceParameterValueForText",
    "getDeviceParameterDisplayValue",
    "getDevicePrograms",
    "getPluginState",
    "setPluginState",
    "setDeviceProgram",
    "openPluginEditor",
    "closePluginEditor",
    "previewSample",
    "previewInstrument",
    "stopPreview",
    "stopInstrumentPreview",
    "openPluginAudition",
    "openRig",
    "closeRig",
    "openRigEditor",
    "closeRigEditor",
    "startTakeComparison",
    "switchTakeComparisonVariant",
    "stopTakeComparison",
    "recoverAudioDevice",
    "setAudioDriver",
    "startArrangeRecording",
    "stopArrangeRecording",
};

/// Reads the request id of an envelope whose command may be invalid.
[[nodiscard]] std::optional<std::uint64_t> readSidecarRequestId(const juce::var& envelope);

/// Decodes one envelope, rejecting unknown, missing, mistyped, and out-of-range keys.
[[nodiscard]] bool decodeSidecarRequest(const juce::var& envelope, SidecarRequestSpec& output,
                                        juce::String& error);

}  // namespace riffra
