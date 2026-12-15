#pragma once

#include <JuceHeader.h>

#include <array>
#include <cstdint>
#include <optional>
#include <string_view>
#include <variant>

#include "ExecutionGraph.h"
#include "ExecutionGraphDecoder.h"
#include "InstrumentPreview.h"
#include "generated/SidecarProtocol.gen.hpp"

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
    SetInternalEffectPreviewParamsCommand, SetDeviceParameterCommand, PreviewAutomationValueCommand,
    GetDeviceCommand, SetPluginStateCommand, SetDeviceProgramCommand, OpenPluginEditorCommand,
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

namespace contract_detail {

inline bool decodeMidiMessage(const std::vector<std::uint8_t>& bytes, juce::MidiMessage& message,
                              juce::String& error, const juce::String& path) {
    if (bytes.empty() || bytes.size() > 3)
        return failGraph(error, path, "must contain between 1 and 3 bytes");
    std::array<std::uint8_t, 3> values{};
    for (std::size_t index = 0; index < bytes.size(); ++index) {
        const auto byte = bytes[index];
        if (index == 0) {
            if (byte < 0x80) return failGraph(error, path, "must start with a status byte");
        } else if (byte > 0x7f) {
            return failGraph(error, path, "data bytes must be below 128");
        }
        values[index] = byte;
    }
    switch (bytes.size()) {
        case 1:
            message = juce::MidiMessage(values[0]);
            break;
        case 2:
            message = juce::MidiMessage(values[0], values[1]);
            break;
        default:
            message = juce::MidiMessage(values[0], values[1], values[2]);
            break;
    }
    return true;
}

inline bool validatePreview(const InstrumentPreviewSpec& preview, const juce::String& path,
                            juce::String& error) {
    if (preview.ticksPerBeat > instrument_preview::kMaximumTicksPerBeat ||
        !instrument_preview::isValidTicksPerBeat(preview.ticksPerBeat))
        return failGraph(error, path + ".ticksPerBeat", "is outside the supported range");
    if (!instrument_preview::isWithinDurationLimit(preview.tempoBpm, preview.ticksPerBeat,
                                                   preview.lengthTicks))
        return failGraph(error, path, "has an invalid tempo or length");
    if (!instrument_preview::isValidNumerator(preview.timeSignature.numerator) ||
        !instrument_preview::isValidDenominator(preview.timeSignature.denominator))
        return failGraph(error, path + ".timeSignature", "is invalid");
    if (preview.notes.size() < instrument_preview::kMinimumNoteCount ||
        preview.notes.size() > instrument_preview::kMaximumNoteCount)
        return failGraph(error, path + ".notes", "has an unsupported note count");
    for (std::size_t index = 0; index < preview.notes.size(); ++index) {
        const auto notePath = path + ".notes[" + juce::String(static_cast<int>(index)) + "]";
        const auto& note = preview.notes[index];
        if (note.note > instrument_preview::kMaximumMidiValue)
            return failGraph(error, notePath + ".note", "must be at most 127");
        if (note.velocity == 0 || note.velocity > instrument_preview::kMaximumMidiValue)
            return failGraph(error, notePath + ".velocity", "must be between 1 and 127");
        if (note.durationTicks == 0)
            return failGraph(error, notePath + ".durationTicks", "must be positive");
        if (note.tick >= preview.lengthTicks || note.durationTicks > preview.lengthTicks ||
            note.tick > preview.lengthTicks - note.durationTicks)
            return failGraph(error, notePath, "extends beyond the preview length");
        if (index > 0 && note.tick < preview.notes[index - 1].tick)
            return failGraph(error, notePath, "is out of order");
    }
    return true;
}

inline InstrumentPreviewSpec projectInstrumentPreview(
    const wire::InstrumentPreviewDefinition& preview) {
    InstrumentPreviewSpec result;
    result.tempoBpm = preview.tempoBpm;
    result.ticksPerBeat = preview.ticksPerBeat;
    result.timeSignature.numerator = preview.timeSignature.numerator;
    result.timeSignature.denominator = preview.timeSignature.denominator;
    result.lengthTicks = preview.lengthTicks;
    result.notes.reserve(preview.notes.size());
    for (const auto& note : preview.notes) {
        InstrumentPreviewNote entry;
        entry.tick = note.tick;
        entry.durationTicks = note.durationTicks;
        entry.note = note.note;
        entry.velocity = note.velocity;
        result.notes.push_back(entry);
    }
    return result;
}

inline EffectOwnerSpec projectEffectOwner(const wire::EffectOwner& owner) {
    EffectOwnerSpec result;
    if (const auto* track = std::get_if<wire::EffectOwner::Track>(&owner.value)) {
        result.kind = EffectOwnerKindSpec::track;
        result.id = track->id;
    } else if (const auto* bus = std::get_if<wire::EffectOwner::Bus>(&owner.value)) {
        result.kind = EffectOwnerKindSpec::bus;
        result.id = bus->id;
    } else {
        result.kind = EffectOwnerKindSpec::master;
    }
    return result;
}

inline EditorWindowAnchorSpec projectWindowAnchor(const wire::EditorWindowAnchor& anchor) {
    EditorWindowAnchorSpec result;
    result.x = anchor.x;
    result.y = anchor.y;
    return result;
}

inline TakeComparisonVariantSpec projectTakeComparisonVariant(
    const wire::TakeComparisonVariant variant) noexcept {
    return variant == wire::TakeComparisonVariant::processed ? TakeComparisonVariantSpec::processed
                                                             : TakeComparisonVariantSpec::raw;
}

inline bool projectCommand(const wire::SidecarCommand& command, SidecarCommandSpec& output,
                           juce::String& error) {
    if (std::holds_alternative<wire::SidecarCommand::Status>(command.value)) {
        output = StatusCommand{};
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::SetEmergencyMute>(&command.value)) {
        output = SetEmergencyMuteCommand{c->muted};
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::SetFeedbackProtection>(&command.value)) {
        output = SetFeedbackProtectionCommand{c->active};
        return true;
    }
    if (const auto* c =
            std::get_if<wire::SidecarCommand::SetEngineTransitionMute>(&command.value)) {
        output = SetEngineTransitionMuteCommand{c->active};
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::PreviewMasterGainDb>(&command.value)) {
        PreviewMasterGainDbCommand result;
        result.gainDb = c->gainDb;
        output = result;
        return true;
    }
    if (const auto* c =
            std::get_if<wire::SidecarCommand::PrepareTimelineSnapshot>(&command.value)) {
        PrepareTimelineSnapshotCommand result;
        result.snapshot = projectTimelineSnapshot(c->snapshot);
        if (!validateExecutionGraph(result.snapshot.graph, "command.snapshot.graph", error))
            return false;
        output = std::move(result);
        return true;
    }
    if (std::holds_alternative<wire::SidecarCommand::CommitTimelineSnapshot>(command.value)) {
        output = CommitTimelineSnapshotCommand{};
        return true;
    }
    if (std::holds_alternative<wire::SidecarCommand::DiscardTimelineSnapshot>(command.value)) {
        output = DiscardTimelineSnapshotCommand{};
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::WaitForTimelineIdle>(&command.value)) {
        if (c->timeoutMs == 0) return failGraph(error, "command.timeoutMs", "must be positive");
        output = WaitForTimelineIdleCommand{c->timeoutMs};
        return true;
    }
    if (std::holds_alternative<wire::SidecarCommand::PlayTimeline>(command.value)) {
        output = TransportCommand{TransportCommandKind::play, 0};
        return true;
    }
    if (std::holds_alternative<wire::SidecarCommand::PauseTimeline>(command.value)) {
        output = TransportCommand{TransportCommandKind::pause, 0};
        return true;
    }
    if (std::holds_alternative<wire::SidecarCommand::SetTransportStarting>(command.value)) {
        output = TransportCommand{TransportCommandKind::setStarting, 0};
        return true;
    }
    if (std::holds_alternative<wire::SidecarCommand::StopTimeline>(command.value)) {
        output = TransportCommand{TransportCommandKind::stop, 0};
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::SeekTimeline>(&command.value)) {
        output = TransportCommand{TransportCommandKind::seek, c->tick};
        return true;
    }
    if (std::holds_alternative<wire::SidecarCommand::EnableMidiListening>(command.value)) {
        output = SetMidiListeningCommand{true};
        return true;
    }
    if (std::holds_alternative<wire::SidecarCommand::DisableMidiListening>(command.value)) {
        output = SetMidiListeningCommand{false};
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::SetLiveMidiTarget>(&command.value)) {
        if (c->trackId.has_value() && c->trackId->isEmpty())
            return failGraph(error, "command.trackId", "must not be empty");
        output = SetLiveMidiTargetCommand{c->trackId};
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::SendTrackMidi>(&command.value)) {
        SendTrackMidiCommand result;
        result.trackId = c->trackId;
        if (!decodeMidiMessage(c->bytes, result.message, error, "command.bytes")) return false;
        output = std::move(result);
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::PanicTrackMidi>(&command.value)) {
        output = PanicTrackMidiCommand{c->trackId};
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::SetChannelMix>(&command.value)) {
        SetChannelMixCommand result;
        result.owner = projectEffectOwner(c->owner);
        result.gainDb = c->gainDb;
        result.pan = c->pan;
        output = result;
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::SetSendLevel>(&command.value)) {
        if (c->levelDb < -90.0 || c->levelDb > 24.0)
            return failGraph(error, "command.levelDb", "must be between -90 and 24");
        output = SetSendLevelCommand{c->sendId, c->levelDb};
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::PreviewAutomationValue>(&command.value)) {
        PreviewAutomationValueCommand result;
        projectAutomationTarget(c->target, result.kind, result.id, result.parameterId);
        result.value = c->value;
        result.previewToken = c->previewToken;
        if (result.previewToken == 0 ||
            (result.kind != AutomationTargetKind::masterGain && result.id.isEmpty()) ||
            (result.kind == AutomationTargetKind::deviceParameter && result.parameterId.isEmpty()))
            return failGraph(error, "command", "automation preview target and token are required");
        output = std::move(result);
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::SetDeviceBypassed>(&command.value)) {
        SetDeviceBypassedCommand result;
        result.owner = projectEffectOwner(c->owner);
        result.deviceId = c->deviceId;
        result.bypassed = c->bypassed;
        output = result;
        return true;
    }
    if (const auto* c =
            std::get_if<wire::SidecarCommand::SetInternalEffectPreviewParams>(&command.value)) {
        SetInternalEffectPreviewParamsCommand result;
        result.owner = projectEffectOwner(c->owner);
        result.deviceId = c->deviceId;
        result.parameterValues = c->parameterValues;
        output = std::move(result);
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::SetDeviceParameter>(&command.value)) {
        if (c->value.has_value() == c->display.has_value())
            return failGraph(error, "command.value", "select exactly one of value or display");
        if (c->nearest && !c->display.has_value())
            return failGraph(error, "command.nearest", "requires display text");
        if (c->value.has_value() && (*c->value < 0.0f || *c->value > 1.0f))
            return failGraph(error, "command.value", "must be between 0 and 1");
        SetDeviceParameterCommand result;
        result.owner = projectEffectOwner(c->owner);
        result.deviceId = c->deviceId;
        result.parameterIndex = c->parameterIndex;
        result.value = c->value;
        result.display = c->display;
        result.nearest = c->nearest;
        output = std::move(result);
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::GetDeviceStatus>(&command.value)) {
        GetDeviceCommand result;
        result.query = DeviceQuery::status;
        result.owner = projectEffectOwner(c->owner);
        result.deviceId = c->deviceId;
        output = result;
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::GetDeviceParameters>(&command.value)) {
        GetDeviceCommand result;
        result.query = DeviceQuery::parameters;
        result.owner = projectEffectOwner(c->owner);
        result.deviceId = c->deviceId;
        output = result;
        return true;
    }
    if (const auto* c =
            std::get_if<wire::SidecarCommand::GetDeviceParameterValueForText>(&command.value)) {
        GetDeviceCommand result;
        result.query = DeviceQuery::parameterText;
        result.owner = projectEffectOwner(c->owner);
        result.deviceId = c->deviceId;
        result.parameterId = c->parameterId;
        result.display = c->display;
        output = result;
        return true;
    }
    if (const auto* c =
            std::get_if<wire::SidecarCommand::GetDeviceParameterDisplayValue>(&command.value)) {
        GetDeviceCommand result;
        result.query = DeviceQuery::parameterDisplay;
        result.owner = projectEffectOwner(c->owner);
        result.deviceId = c->deviceId;
        result.parameterIndex = c->parameterIndex;
        result.parameterValue = static_cast<double>(c->value);
        if (result.parameterValue < 0.0 || result.parameterValue > 1.0)
            return failGraph(error, "command.value", "must be between 0 and 1");
        output = result;
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::GetDevicePrograms>(&command.value)) {
        GetDeviceCommand result;
        result.query = DeviceQuery::programs;
        result.owner = projectEffectOwner(c->owner);
        result.deviceId = c->deviceId;
        output = result;
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::GetPluginState>(&command.value)) {
        GetDeviceCommand result;
        result.query = DeviceQuery::pluginState;
        result.owner = projectEffectOwner(c->owner);
        result.deviceId = c->deviceId;
        output = result;
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::SetPluginState>(&command.value)) {
        SetPluginStateCommand result;
        result.owner = projectEffectOwner(c->owner);
        result.deviceId = c->deviceId;
        result.state = projectPluginState(c->state);
        output = std::move(result);
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::SetDeviceProgram>(&command.value)) {
        SetDeviceProgramCommand result;
        result.owner = projectEffectOwner(c->owner);
        result.deviceId = c->deviceId;
        result.programIndex = c->programIndex;
        output = result;
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::OpenPluginEditor>(&command.value)) {
        OpenPluginEditorCommand result;
        result.projectId = c->projectId;
        result.owner = projectEffectOwner(c->owner);
        result.deviceId = c->deviceId;
        if (c->windowAnchor.has_value())
            result.windowAnchor = projectWindowAnchor(*c->windowAnchor);
        output = std::move(result);
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::ClosePluginEditor>(&command.value)) {
        if (c->timeoutMs == 0) return failGraph(error, "command.timeoutMs", "must be positive");
        output = ClosePluginEditorCommand{c->timeoutMs};
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::PreviewSample>(&command.value)) {
        PreviewSampleCommand result;
        result.path = c->path;
        result.startMs = c->startMs;
        result.endMs = c->endMs;
        result.gain = static_cast<double>(c->gain);
        result.loop = c->loop;
        output = std::move(result);
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::PreviewInstrument>(&command.value)) {
        PreviewInstrumentCommand result;
        result.definitionJson = c->definitionJson;
        result.definitionBaseDir = c->definitionBaseDir;
        result.preview = projectInstrumentPreview(c->preview);
        if (!validatePreview(result.preview, "command.preview", error)) return false;
        output = std::move(result);
        return true;
    }
    if (std::holds_alternative<wire::SidecarCommand::StopPreview>(command.value)) {
        output = StopPreviewCommand{};
        return true;
    }
    if (std::holds_alternative<wire::SidecarCommand::StopInstrumentPreview>(command.value)) {
        output = StopInstrumentPreviewCommand{};
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::OpenPluginAudition>(&command.value)) {
        OpenPluginAuditionCommand result;
        result.path = c->path;
        if (c->windowAnchor.has_value())
            result.windowAnchor = projectWindowAnchor(*c->windowAnchor);
        output = std::move(result);
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::OpenRig>(&command.value)) {
        OpenRigCommand result;
        result.projection = projectRigProjection(c->projection);
        juce::String projectionError;
        if (!validateRigProjection(result.projection, projectionError))
            return failGraph(error, "command.projection", projectionError);
        output = std::move(result);
        return true;
    }
    if (std::holds_alternative<wire::SidecarCommand::CloseRig>(command.value)) {
        output = CloseRigCommand{};
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::OpenRigEditor>(&command.value)) {
        if (c->deviceId.isEmpty()) return failGraph(error, "command.deviceId", "must not be empty");
        OpenRigEditorCommand result;
        result.deviceId = c->deviceId;
        if (c->windowAnchor.has_value())
            result.windowAnchor = projectWindowAnchor(*c->windowAnchor);
        output = std::move(result);
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::CloseRigEditor>(&command.value)) {
        if (c->timeoutMs == 0) return failGraph(error, "command.timeoutMs", "must be positive");
        output = CloseRigEditorCommand{c->timeoutMs};
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::StartTakeComparison>(&command.value)) {
        StartTakeComparisonCommand result;
        result.rawPath = c->rawPath;
        result.processedPath = c->processedPath;
        result.rawStartFrame = c->rawStartFrame;
        result.rawEndFrame = c->rawEndFrame;
        result.processedStartFrame = c->processedStartFrame;
        result.processedEndFrame = c->processedEndFrame;
        output = std::move(result);
        return true;
    }
    if (const auto* c =
            std::get_if<wire::SidecarCommand::SwitchTakeComparisonVariant>(&command.value)) {
        output = SwitchTakeComparisonVariantCommand{projectTakeComparisonVariant(c->variant)};
        return true;
    }
    if (std::holds_alternative<wire::SidecarCommand::StopTakeComparison>(command.value)) {
        output = StopTakeComparisonCommand{};
        return true;
    }
    if (std::holds_alternative<wire::SidecarCommand::RecoverAudioDevice>(command.value)) {
        output = RecoverAudioDeviceCommand{};
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::SetAudioDriver>(&command.value)) {
        SetAudioDriverCommand result;
        result.driver = c->driver;
        result.inputDevice = c->inputDevice;
        result.inputChannel = c->inputChannel;
        result.outputDevice = c->outputDevice;
        result.sampleRate = c->sampleRate;
        result.bufferSize = c->bufferSize;
        output = std::move(result);
        return true;
    }
    if (const auto* c = std::get_if<wire::SidecarCommand::StartArrangeRecording>(&command.value)) {
        StartArrangeRecordingCommand result;
        result.directory = c->directory;
        result.countInBeats = c->countInBeats;
        output = std::move(result);
        return true;
    }
    if (std::holds_alternative<wire::SidecarCommand::StopArrangeRecording>(command.value)) {
        output = StopArrangeRecordingCommand{};
        return true;
    }
    return failGraph(error, "command.type", "unknown command");
}

}  // namespace contract_detail

/// Reads the request id of an envelope whose command may be invalid.
[[nodiscard]] inline std::optional<std::uint64_t> readSidecarRequestId(const juce::var& envelope) {
    const auto requestId = envelope.getProperty("requestId", {});
    if (!requestId.isInt() && !requestId.isInt64()) return std::nullopt;
    const auto value = static_cast<juce::int64>(requestId);
    if (value <= 0) return std::nullopt;
    return static_cast<std::uint64_t>(value);
}

/// Decodes one envelope, rejecting unknown, missing, mistyped, and out-of-range keys.
[[nodiscard]] inline bool decodeSidecarRequest(const juce::var& envelope,
                                               SidecarRequestSpec& output, juce::String& error) {
    if (!envelope.isObject())
        return contract_detail::failGraph(error, "request", "expected one JSON object per line");
    wire::SidecarCommandEnvelope decoded;
    if (!wire::decodeSidecarCommandEnvelope(envelope, "", decoded, error)) return false;
    if (decoded.requestId == 0)
        return contract_detail::failGraph(error, "requestId", "must be positive");
    output.requestId = decoded.requestId;
    return contract_detail::projectCommand(decoded.command, output.command, error);
}

}  // namespace riffra
