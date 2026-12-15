#pragma once
#include <JuceHeader.h>

#include <array>
#include <cstdint>
#include <optional>
#include <string_view>
#include <variant>
#include <vector>

#include "ExecutionGraph.h"
#include "LoadProgress.h"
#include "generated/ContractCodecSupport.gen.hpp"
#include "generated/SidecarProtocol.gen.hpp"

namespace riffra {

/// Version announced by `ready` and required by every `riffra-render` request.
inline constexpr std::uint32_t kSidecarProtocolVersion = 5;

enum class AudioStateSpec { ready, muted, faulted };
enum class RecoveryStatusSpec { clean, partial };
enum class TransportStateSpec { stopped, starting, playing, paused, faulted };
enum class RecordingPhaseSpec { idle, countingIn, recording, stopping };

struct AudioChannelSpec final {
    std::uint32_t index = 0;
    juce::String name;
};

struct MidiDeviceSpec final {
    juce::String id;
    juce::String name;
};

struct AudioDeviceProbeSpec final {
    struct Device final {
        juce::String name;
        std::vector<AudioChannelSpec> channels;
    };
    struct Driver final {
        juce::String name;
        juce::String accessMode;
        juce::String devicePairing;
        std::vector<Device> inputs;
        std::vector<Device> outputs;
    };
    std::vector<Driver> drivers;
    std::uint64_t refreshedAtMs = 0;
    juce::String message;
    std::uint32_t muteReasons = 0;
    double limiterCeiling = 0.98;
};

struct DeviceChannelsSpec final {
    juce::String driver;
    juce::String inputDevice;
    std::vector<AudioChannelSpec> inputChannels;
    juce::String outputDevice;
    std::vector<AudioChannelSpec> outputChannels;
};

struct PluginScanResultSpec final {
    juce::String path;
    std::vector<juce::PluginDescription> plugins;
    bool loadTested = false;
    juce::String loadTestMessage;
    double loadTestDurationMs = 0.0;
    double scanDurationMs = 0.0;
};

struct PluginScanErrorSpec final {
    juce::String path;
    juce::String message;
};

struct PluginLoadTestResultSpec final {
    juce::String path;
    bool success = false;
    juce::String message;
    double durationMs = 0.0;
};

/// Auxiliary input capability of a plugin probe.
struct DeviceSidechainCapabilitySpec final {
    bool available = false;
    bool mono = false;
    bool stereo = false;
    std::uint32_t channels = 0;
    std::optional<juce::String> reason;
};

struct PluginSidechainCapabilityResultSpec final {
    juce::String path;
    DeviceSidechainCapabilitySpec sidechain;
};

struct PluginParameterChoiceSpec final {
    float value = 0.0f;
    juce::String displayValue;
};

struct PluginParameterDescriptionSpec final {
    std::uint32_t index = 0;
    std::optional<juce::String> parameterId;
    juce::String name;
    float defaultValue = 0.0f;
    bool automatable = false;
    bool discrete = false;
    std::vector<PluginParameterChoiceSpec> choices;
};

struct PluginParameterDisplayConversionSpec final {
    std::uint32_t index = 0;
    std::optional<float> value;
    std::optional<juce::String> error;
};

struct PluginParametersResultSpec final {
    juce::String path;
    std::vector<PluginParameterDescriptionSpec> parameters;
    std::vector<float> parameterValues;
    std::optional<juce::String> stateData;
    std::vector<std::vector<PluginParameterDisplayConversionSpec>> conversions;
};


struct RecordingStatusSpec final {
    bool active = false;
    bool processing = false;
    bool cancelled = false;
    std::optional<juce::String> directory;
    std::optional<double> sampleRate;
    std::uint64_t samplesWritten = 0;
    std::uint64_t droppedMidiEvents = 0;
    std::uint64_t droppedBlocks = 0;
    std::uint64_t missingSamples = 0;
    std::uint64_t rawAttemptedSamples = 0;
    std::uint64_t processedAttemptedSamples = 0;
    std::uint64_t rawDroppedBlocks = 0;
    std::uint64_t processedDroppedBlocks = 0;
    std::uint64_t rawMissingSamples = 0;
    std::uint64_t processedMissingSamples = 0;
    std::optional<std::uint64_t> rawDropoutStartSample;
    std::optional<std::uint64_t> rawDropoutEndSample;
    std::optional<std::uint64_t> processedDropoutStartSample;
    std::optional<std::uint64_t> processedDropoutEndSample;
    RecoveryStatusSpec recoveryStatus = RecoveryStatusSpec::clean;
    std::optional<juce::String> error;
};

struct InstrumentFaultSpec final {
    juce::String trackId;
    juce::String instrumentType;
    std::uint32_t faultCode = 0;
    std::uint64_t droppedMidiEvents = 0;
};

struct CallbackWindowSpec final {
    std::uint32_t durationMs = 1000;
    std::uint32_t callbackCount = 0;
    std::uint32_t overruns = 0;
    std::uint32_t averageCallbackDurationUs = 0;
    std::uint32_t maximumCallbackDurationUs = 0;
};

struct RealtimeDiagnosticsSpec final {
    std::uint64_t callbackCount = 0;
    std::uint64_t callbackOverruns = 0;
    CallbackWindowSpec window;
};

struct TrackLoadSpec final {
    juce::String trackId;
    std::uint32_t averageProcessingUs = 0;
    std::uint32_t maximumProcessingUs = 0;
};

struct AudioDiagnosticsSpec final {
    RealtimeDiagnosticsSpec realtime;
    std::vector<TrackLoadSpec> trackLoads;
    double preLimiterPeak = 0.0;
    double limiterGainReductionDb = 0.0;
    std::uint64_t hardClipSamples = 0;
    std::uint64_t liveMidiDrops = 0;
    std::uint64_t graphRevision = 0;
    std::uint64_t graphPublishCount = 0;
    std::uint64_t trackCount = 0;
    std::uint64_t instrumentRuntimeCount = 0;
    std::uint64_t pluginCount = 0;
    std::uint64_t maximumLatencySamples = 0;
    std::vector<juce::String> automationWarnings;
    std::vector<InstrumentFaultSpec> instrumentFaults;
};

/// Gain reduction of one native compressor in the active graph.
struct InternalEffectMeterSpec final {
    juce::String deviceId;
    double grDbPeak = 0.0;
    double grDbAvg = 0.0;
};

struct AudioStatusSpec final {
    AudioStateSpec state = AudioStateSpec::ready;
    juce::String message;
    std::optional<juce::String> driver;
    std::optional<juce::String> inputDevice;
    std::optional<std::uint32_t> inputChannel;
    std::vector<AudioChannelSpec> inputChannels;
    std::vector<std::uint32_t> activeInputChannels;
    std::optional<juce::String> outputDevice;
    std::vector<AudioChannelSpec> outputChannels;
    std::vector<std::uint32_t> activeOutputChannels;
    std::optional<double> sampleRate;
    std::optional<std::uint32_t> bufferSize;
    std::optional<double> roundTripMs;
    std::optional<std::uint64_t> timelineTick;
    RecordingStatusSpec recording;
    std::vector<MidiDeviceSpec> midiInputs;
    std::vector<MidiDeviceSpec> midiOutputs;
    bool midiInputActive = false;
    std::uint64_t midiMessages = 0;
    std::optional<std::uint8_t> lastMidiNote;
    double inputPeak = 0.0;
    double outputPeak = 0.0;
    std::uint64_t invalidSamples = 0;
    bool feedbackSuspected = false;
    bool previewing = false;
    bool instrumentPreviewing = false;
    std::uint32_t muteReasons = 0;
    std::vector<InternalEffectMeterSpec> internalEffectMeters;
    AudioDiagnosticsSpec diagnostics;
};

struct TrackMeterSpec final {
    juce::String trackId;
    double peakLeft = 0.0;
    double peakRight = 0.0;
    double rmsLeft = 0.0;
    double rmsRight = 0.0;
};

struct BusMeterSpec final {
    juce::String busId;
    double peakLeft = 0.0;
    double peakRight = 0.0;
    double rmsLeft = 0.0;
    double rmsRight = 0.0;
};

struct AudioMetersSpec final {
    std::optional<juce::String> projectId;
    double inputPeak = 0.0;
    double outputPeak = 0.0;
    double outputPeakLeft = 0.0;
    double outputPeakRight = 0.0;
    std::uint64_t invalidSamples = 0;
    double preLimiterPeak = 0.0;
    double limiterGainReductionDb = 0.0;
    std::uint64_t hardClipSamples = 0;
    std::uint32_t muteReasons = 0;
    bool feedbackSuspected = false;
    bool previewing = false;
    bool instrumentPreviewing = false;
    std::vector<TrackMeterSpec> trackMeters;
    std::vector<BusMeterSpec> busMeters;
};

struct TransportStatusSpec final {
    TransportStateSpec state = TransportStateSpec::stopped;
    std::optional<std::uint64_t> revision;
    std::uint64_t timelineTick = 0;
    std::int64_t timelineSample = 0;
    std::uint64_t audioClockSample = 0;
    std::optional<double> sampleRate;
    std::uint64_t appliedCommandSequence = 0;
    RecordingPhaseSpec recordingPhase = RecordingPhaseSpec::idle;
    std::uint64_t recordingStartTick = 0;
    std::uint32_t recordingPassOrdinal = 0;
    std::vector<juce::String> armedTrackIds;
    std::vector<InstrumentFaultSpec> instrumentFaults;
    std::uint64_t clockGeneration = 0;
    std::uint64_t discontinuity = 0;
};

/// Completes `prepareTimelineSnapshot`, `commitTimelineSnapshot` and
/// `discardTimelineSnapshot`.
struct TimelineAckSpec final {};
struct TimelineLoadProgressSpec final {
    std::uint64_t requestId;
    LoadProgressSpec progress;
};
/// Completes `waitForTimelineIdle`.
struct TimelineIdleAckSpec final {};
/// Completes `sendTrackMidi` and `panicTrackMidi`.
struct MidiAckSpec final {};
/// Completes `setChannelMix` and `setSendLevel`.
struct MixAckSpec final {};
/// Completes the Track Device commands that change a device or open its editor.
struct DeviceAckSpec final {};
/// Completes the rig commands that change playback or open a rig editor.
struct RigAckSpec final {};

/// A transport command accepted by the realtime command queue.
struct TransportAcceptedSpec final {
    std::uint64_t commandSequence = 0;
};

struct DeviceCapabilitiesSpec final {
    bool parameters = false;
    bool state = false;
    bool presets = false;
    bool editor = false;
    DeviceSidechainCapabilitySpec sidechain;
};

struct DeviceStatusSpec final {
    juce::String name;
    bool bypassed = false;
    std::uint32_t parameterCount = 0;
    DeviceCapabilitiesSpec capabilities;
};

struct DeviceParameterChoiceSpec final {
    float value = 0.0f;
    juce::String displayValue;
};

struct DeviceParameterSpec final {
    std::uint32_t index = 0;
    std::optional<juce::String> parameterId;
    juce::String name;
    float value = 0.0f;
    float defaultValue = 0.0f;
    bool automatable = false;
    juce::String displayValue;
    juce::String label;
    bool discrete = false;
    std::uint32_t stepCount = 0;
    std::vector<DeviceParameterChoiceSpec> choices;
};

struct DeviceParametersSpec final {
    std::vector<DeviceParameterSpec> parameters;
};

struct DeviceProgramSpec final {
    std::uint32_t index = 0;
    juce::String name;
};

struct DeviceProgramsSpec final {
    std::optional<std::uint32_t> currentIndex;
    std::vector<DeviceProgramSpec> programs;
};

struct PluginStateResponseSpec final {
    PluginStateSpec state;
};

/// Completes `setDeviceProgram` with the state the program loaded.
struct DeviceProgramChangedSpec final {
    PluginStateSpec state;
};

using SidecarResponseSpec =
    std::variant<AudioStatusSpec, TransportAcceptedSpec, TimelineAckSpec, TimelineIdleAckSpec,
                 MidiAckSpec, MixAckSpec, DeviceAckSpec, RigAckSpec, DeviceStatusSpec,
                 DeviceParametersSpec, DeviceProgramsSpec, PluginStateResponseSpec,
                 DeviceProgramChangedSpec>;

struct SidecarErrorSpec final {
    juce::String kind;
    juce::String message;
    juce::String operation;
    /// Kind-specific diagnostic object, or void when the kind carries none.
    juce::var details;
};

struct ReadySpec final {
    AudioStatusSpec status;
};

struct RecordingCompleteSpec final {
    juce::String directory;
    bool success = false;
    std::optional<juce::String> message;
};

struct PluginStateChangedSpec final {
    juce::String projectId;
    EffectOwnerSpec owner;
    juce::String deviceId;
    PluginStateSpec state;
    std::uint64_t arrangementRevision = 0;
    bool finalCapture = false;
    juce::String sourcePluginPath;
};

struct PluginParameterChangedSpec final {
    juce::String projectId;
    EffectOwnerSpec owner;
    juce::String deviceId;
    std::uint32_t parameterIndex = 0;
    float value = 0.0f;
};

/// Plugin state captured from a rig's native editor.
struct RigPluginStateChangedSpec final {
    juce::String rigId;
    juce::String deviceId;
    PluginStateSpec state;
    std::uint64_t revision = 0;
    bool finalCapture = false;
    juce::String sourcePluginPath;
};

struct FaultSpec final {
    SidecarErrorSpec error;
};

/// Details of a failed audio device switch.
struct DeviceSwitchDetailsSpec final {
    juce::String driver;
    juce::String inputDevice;
    juce::String outputDevice;
    bool restoredPreviousDevice = false;
};

/// Details of a rejected startup input channel.
struct InputChannelDetailsSpec final {
    std::uint32_t inputChannel = 0;
    std::uint32_t availableInputChannels = 0;
};

using SidecarEventSpec =
    std::variant<ReadySpec, AudioStatusSpec, AudioMetersSpec, TransportStatusSpec,
                 RecordingCompleteSpec, PluginStateChangedSpec, PluginParameterChangedSpec,
                 FaultSpec, TimelineLoadProgressSpec, RigPluginStateChangedSpec>;

struct OfflineRenderCompleteSpec final {
    std::uint64_t frames = 0;
    std::uint32_t sampleRate = 0;
    std::vector<juce::String> automationWarnings;
};

/// Every response `type` written on stdout.
inline constexpr std::array<std::string_view, 13> kSidecarResponseTypes{
    "audioStatus",
    "transportAccepted",
    "timelineAck",
    "timelineIdleAck",
    "midiAck",
    "mixAck",
    "deviceAck",
    "rigAck",
    "deviceStatus",
    "deviceParameters",
    "devicePrograms",
    "pluginState",
    "deviceProgramChanged",
};

/// Every event `type` written on stdout.
inline constexpr std::array<std::string_view, 11> kSidecarEventTypes{
    "ready",
    "audioStatus",
    "audioMeters",
    "transportStatus",
    "recordingComplete",
    "pluginStateChanged",
    "pluginParameterChanged",
    "fault",
    "timelineLoadProgress",
    "rigPluginStateChanged",
    "rigPluginStateFinal",
};

/// Returns the `type` written for one response.
[[nodiscard]] inline std::string_view sidecarResponseType(
    const SidecarResponseSpec& response) noexcept {
    return kSidecarResponseTypes[response.index()];
}
/// Returns the `type` written for one event.
[[nodiscard]] inline std::string_view sidecarEventType(const SidecarEventSpec& event) noexcept {
    if (const auto* rig = std::get_if<RigPluginStateChangedSpec>(&event))
        return rig->finalCapture ? "rigPluginStateFinal" : "rigPluginStateChanged";
    return kSidecarEventTypes[event.index()];
}

namespace contract_detail {

inline wire::WireAudioState toWireAudioState(const AudioStateSpec state) noexcept {
    switch (state) {
        case AudioStateSpec::ready:
            return wire::WireAudioState::ready;
        case AudioStateSpec::muted:
            return wire::WireAudioState::muted;
        case AudioStateSpec::faulted:
            return wire::WireAudioState::faulted;
    }
    return wire::WireAudioState::faulted;
}

inline wire::WireRecoveryStatus toWireRecoveryStatus(const RecoveryStatusSpec status) noexcept {
    return status == RecoveryStatusSpec::clean ? wire::WireRecoveryStatus::clean
                                               : wire::WireRecoveryStatus::partial;
}

inline wire::WireTransportState toWireTransportState(const TransportStateSpec state) noexcept {
    switch (state) {
        case TransportStateSpec::stopped:
            return wire::WireTransportState::stopped;
        case TransportStateSpec::starting:
            return wire::WireTransportState::starting;
        case TransportStateSpec::playing:
            return wire::WireTransportState::playing;
        case TransportStateSpec::paused:
            return wire::WireTransportState::paused;
        case TransportStateSpec::faulted:
            return wire::WireTransportState::faulted;
    }
    return wire::WireTransportState::faulted;
}

inline wire::WireRecordingPhase toWireRecordingPhase(const RecordingPhaseSpec phase) noexcept {
    switch (phase) {
        case RecordingPhaseSpec::idle:
            return wire::WireRecordingPhase::idle;
        case RecordingPhaseSpec::countingIn:
            return wire::WireRecordingPhase::countingIn;
        case RecordingPhaseSpec::recording:
            return wire::WireRecordingPhase::recording;
        case RecordingPhaseSpec::stopping:
            return wire::WireRecordingPhase::stopping;
    }
    return wire::WireRecordingPhase::idle;
}

inline wire::RuntimeLoadPhase toWireLoadPhase(const LoadPhase phase) noexcept {
    switch (phase) {
        case LoadPhase::queued:
            return wire::RuntimeLoadPhase::queued;
        case LoadPhase::creating:
            return wire::RuntimeLoadPhase::creating;
        case LoadPhase::restoring:
            return wire::RuntimeLoadPhase::restoring;
        case LoadPhase::preparing:
            return wire::RuntimeLoadPhase::preparing;
        case LoadPhase::deviceReady:
            return wire::RuntimeLoadPhase::deviceReady;
        case LoadPhase::routing:
            return wire::RuntimeLoadPhase::routing;
        case LoadPhase::prepared:
            return wire::RuntimeLoadPhase::prepared;
    }
    return wire::RuntimeLoadPhase::queued;
}

inline wire::EffectOwner toWireEffectOwner(const EffectOwnerSpec& owner) {
    wire::EffectOwner result;
    switch (owner.kind) {
        case EffectOwnerKindSpec::track:
            result.value = wire::EffectOwner::Track{owner.id};
            break;
        case EffectOwnerKindSpec::bus:
            result.value = wire::EffectOwner::Bus{owner.id};
            break;
        case EffectOwnerKindSpec::master:
            result.value = wire::EffectOwner::Master{};
            break;
    }
    return result;
}

inline wire::WirePluginState toWirePluginState(const PluginStateSpec& state) {
    wire::WirePluginState result;
    result.parameterValues = state.parameterValues;
    result.stateData = state.stateData;
    result.bypassed = state.bypassed;
    return result;
}

inline std::vector<wire::WireAudioChannel> toWireAudioChannels(
    const std::vector<AudioChannelSpec>& channels) {
    std::vector<wire::WireAudioChannel> result;
    result.reserve(channels.size());
    for (const auto& channel : channels) {
        wire::WireAudioChannel entry;
        entry.index = channel.index;
        entry.name = channel.name;
        result.push_back(std::move(entry));
    }
    return result;
}

inline std::vector<wire::AudioChannelInfo> toWireProbeChannels(
    const std::vector<AudioChannelSpec>& channels) {
    std::vector<wire::AudioChannelInfo> result;
    result.reserve(channels.size());
    for (const auto& channel : channels) {
        wire::AudioChannelInfo entry;
        entry.index = channel.index;
        entry.name = channel.name;
        result.push_back(std::move(entry));
    }
    return result;
}

inline wire::WireRecordingStatus toWireRecordingStatus(const RecordingStatusSpec& recording) {
    wire::WireRecordingStatus result;
    result.active = recording.active;
    result.processing = recording.processing;
    result.cancelled = recording.cancelled;
    result.directory = recording.directory;
    result.sampleRate = recording.sampleRate;
    result.samplesWritten = recording.samplesWritten;
    result.droppedMidiEvents = recording.droppedMidiEvents;
    result.droppedBlocks = recording.droppedBlocks;
    result.missingSamples = recording.missingSamples;
    result.rawAttemptedSamples = recording.rawAttemptedSamples;
    result.processedAttemptedSamples = recording.processedAttemptedSamples;
    result.rawDroppedBlocks = recording.rawDroppedBlocks;
    result.processedDroppedBlocks = recording.processedDroppedBlocks;
    result.rawMissingSamples = recording.rawMissingSamples;
    result.processedMissingSamples = recording.processedMissingSamples;
    result.rawDropoutStartSample = recording.rawDropoutStartSample;
    result.rawDropoutEndSample = recording.rawDropoutEndSample;
    result.processedDropoutStartSample = recording.processedDropoutStartSample;
    result.processedDropoutEndSample = recording.processedDropoutEndSample;
    result.recoveryStatus = toWireRecoveryStatus(recording.recoveryStatus);
    result.error = recording.error;
    return result;
}

inline std::vector<wire::WireInstrumentFault> toWireInstrumentFaults(
    const std::vector<InstrumentFaultSpec>& faults) {
    std::vector<wire::WireInstrumentFault> result;
    result.reserve(faults.size());
    for (const auto& fault : faults) {
        wire::WireInstrumentFault entry;
        entry.trackId = fault.trackId;
        entry.instrumentType = fault.instrumentType;
        entry.faultCode = fault.faultCode;
        entry.droppedMidiEvents = fault.droppedMidiEvents;
        result.push_back(std::move(entry));
    }
    return result;
}

inline wire::WireAudioDiagnostics toWireAudioDiagnostics(
    const AudioDiagnosticsSpec& diagnostics) {
    wire::WireAudioDiagnostics result;
    result.realtime.callbackCount = diagnostics.realtime.callbackCount;
    result.realtime.callbackOverruns = diagnostics.realtime.callbackOverruns;
    result.realtime.window.durationMs = diagnostics.realtime.window.durationMs;
    result.realtime.window.callbackCount = diagnostics.realtime.window.callbackCount;
    result.realtime.window.overruns = diagnostics.realtime.window.overruns;
    result.realtime.window.averageCallbackDurationUs =
        diagnostics.realtime.window.averageCallbackDurationUs;
    result.realtime.window.maximumCallbackDurationUs =
        diagnostics.realtime.window.maximumCallbackDurationUs;
    result.trackLoads.reserve(diagnostics.trackLoads.size());
    for (const auto& load : diagnostics.trackLoads) {
        wire::AudioTrackLoad entry;
        entry.trackId = load.trackId;
        entry.averageProcessingUs = load.averageProcessingUs;
        entry.maximumProcessingUs = load.maximumProcessingUs;
        result.trackLoads.push_back(std::move(entry));
    }
    result.preLimiterPeak = diagnostics.preLimiterPeak;
    result.limiterGainReductionDb = diagnostics.limiterGainReductionDb;
    result.hardClipSamples = diagnostics.hardClipSamples;
    result.liveMidiDrops = diagnostics.liveMidiDrops;
    result.graphRevision = diagnostics.graphRevision;
    result.graphPublishCount = diagnostics.graphPublishCount;
    result.trackCount = diagnostics.trackCount;
    result.instrumentRuntimeCount = diagnostics.instrumentRuntimeCount;
    result.pluginCount = diagnostics.pluginCount;
    result.maximumLatencySamples = diagnostics.maximumLatencySamples;
    result.automationWarnings = diagnostics.automationWarnings;
    result.instrumentFaults = toWireInstrumentFaults(diagnostics.instrumentFaults);
    return result;
}

inline std::vector<wire::WireInternalEffectMeter> toWireInternalEffectMeters(
    const std::vector<InternalEffectMeterSpec>& meters) {
    std::vector<wire::WireInternalEffectMeter> result;
    result.reserve(meters.size());
    for (const auto& meter : meters) {
        wire::WireInternalEffectMeter entry;
        entry.deviceId = meter.deviceId;
        entry.grDbPeak = meter.grDbPeak;
        entry.grDbAvg = meter.grDbAvg;
        result.push_back(std::move(entry));
    }
    return result;
}

template <typename Target>
inline Target toWireAudioStatus(const AudioStatusSpec& status) {
    Target result;
    result.state = toWireAudioState(status.state);
    result.message = status.message;
    result.driver = status.driver;
    result.inputDevice = status.inputDevice;
    result.inputChannel = status.inputChannel;
    result.inputChannels = toWireAudioChannels(status.inputChannels);
    result.activeInputChannels = status.activeInputChannels;
    result.outputDevice = status.outputDevice;
    result.outputChannels = toWireAudioChannels(status.outputChannels);
    result.activeOutputChannels = status.activeOutputChannels;
    result.sampleRate = status.sampleRate;
    result.bufferSize = status.bufferSize;
    result.roundTripMs = status.roundTripMs;
    result.timelineTick = status.timelineTick;
    result.recording = toWireRecordingStatus(status.recording);
    result.midiInputs.reserve(status.midiInputs.size());
    for (const auto& device : status.midiInputs) {
        wire::WireMidiDevice entry;
        entry.id = device.id;
        entry.name = device.name;
        result.midiInputs.push_back(std::move(entry));
    }
    result.midiOutputs.reserve(status.midiOutputs.size());
    for (const auto& device : status.midiOutputs) {
        wire::WireMidiDevice entry;
        entry.id = device.id;
        entry.name = device.name;
        result.midiOutputs.push_back(std::move(entry));
    }
    result.midiInputActive = status.midiInputActive;
    result.midiMessages = status.midiMessages;
    result.lastMidiNote = status.lastMidiNote;
    result.inputPeak = status.inputPeak;
    result.outputPeak = status.outputPeak;
    result.invalidSamples = status.invalidSamples;
    result.feedbackSuspected = status.feedbackSuspected;
    result.previewing = status.previewing;
    result.instrumentPreviewing = status.instrumentPreviewing;
    result.muteReasons = status.muteReasons;
    result.internalEffectMeters = toWireInternalEffectMeters(status.internalEffectMeters);
    result.diagnostics = toWireAudioDiagnostics(status.diagnostics);
    return result;
}

inline wire::SidecarEvent::AudioMeters toWireAudioMeters(const AudioMetersSpec& meters) {
    wire::SidecarEvent::AudioMeters result;
    result.projectId = meters.projectId;
    result.inputPeak = meters.inputPeak;
    result.outputPeak = meters.outputPeak;
    result.outputPeakLeft = meters.outputPeakLeft;
    result.outputPeakRight = meters.outputPeakRight;
    result.invalidSamples = meters.invalidSamples;
    result.preLimiterPeak = meters.preLimiterPeak;
    result.limiterGainReductionDb = meters.limiterGainReductionDb;
    result.hardClipSamples = meters.hardClipSamples;
    result.muteReasons = meters.muteReasons;
    result.feedbackSuspected = meters.feedbackSuspected;
    result.previewing = meters.previewing;
    result.instrumentPreviewing = meters.instrumentPreviewing;
    result.trackMeters.reserve(meters.trackMeters.size());
    for (const auto& meter : meters.trackMeters) {
        wire::WireTrackMeter entry;
        entry.trackId = meter.trackId;
        entry.peakLeft = meter.peakLeft;
        entry.peakRight = meter.peakRight;
        entry.rmsLeft = meter.rmsLeft;
        entry.rmsRight = meter.rmsRight;
        result.trackMeters.push_back(std::move(entry));
    }
    result.busMeters.reserve(meters.busMeters.size());
    for (const auto& meter : meters.busMeters) {
        wire::BusAudioMeter entry;
        entry.busId = meter.busId;
        entry.peakLeft = meter.peakLeft;
        entry.peakRight = meter.peakRight;
        entry.rmsLeft = meter.rmsLeft;
        entry.rmsRight = meter.rmsRight;
        result.busMeters.push_back(std::move(entry));
    }
    return result;
}

inline wire::SidecarEvent::TransportStatus toWireTransportStatus(
    const TransportStatusSpec& status) {
    wire::SidecarEvent::TransportStatus result;
    result.state = toWireTransportState(status.state);
    result.revision = status.revision;
    result.timelineTick = status.timelineTick;
    result.timelineSample = status.timelineSample;
    result.audioClockSample = status.audioClockSample;
    result.sampleRate = status.sampleRate;
    result.appliedCommandSequence = status.appliedCommandSequence;
    result.recordingPhase = toWireRecordingPhase(status.recordingPhase);
    result.recordingStartTick = status.recordingStartTick;
    result.recordingPassOrdinal = status.recordingPassOrdinal;
    result.armedTrackIds = status.armedTrackIds;
    result.instrumentFaults = toWireInstrumentFaults(status.instrumentFaults);
    result.clockGeneration = status.clockGeneration;
    result.discontinuity = status.discontinuity;
    return result;
}

inline wire::WireDeviceSidechainCapability toWireDeviceSidechainCapability(
    const DeviceSidechainCapabilitySpec& sidechain) {
    wire::WireDeviceSidechainCapability result;
    result.available = sidechain.available;
    result.mono = sidechain.mono;
    result.stereo = sidechain.stereo;
    result.channels = sidechain.channels;
    result.reason = sidechain.reason;
    return result;
}

inline wire::WireDeviceCapabilities toWireDeviceCapabilities(
    const DeviceCapabilitiesSpec& capabilities) {
    wire::WireDeviceCapabilities result;
    result.parameters = capabilities.parameters;
    result.state = capabilities.state;
    result.presets = capabilities.presets;
    result.editor = capabilities.editor;
    result.sidechain = toWireDeviceSidechainCapability(capabilities.sidechain);
    return result;
}

inline wire::SidecarResponse::DeviceStatus toWireDeviceStatus(const DeviceStatusSpec& status) {
    wire::SidecarResponse::DeviceStatus result;
    result.name = status.name;
    result.bypassed = status.bypassed;
    result.parameterCount = status.parameterCount;
    result.capabilities = toWireDeviceCapabilities(status.capabilities);
    return result;
}

inline wire::SidecarResponse::DeviceParameters toWireDeviceParameters(
    const DeviceParametersSpec& parameters) {
    wire::SidecarResponse::DeviceParameters result;
    result.parameters.reserve(parameters.parameters.size());
    for (const auto& parameter : parameters.parameters) {
        wire::WireDeviceParameter entry;
        entry.parameterId = parameter.parameterId;
        entry.index = parameter.index;
        entry.name = parameter.name;
        entry.value = parameter.value;
        entry.defaultValue = parameter.defaultValue;
        entry.automatable = parameter.automatable;
        entry.displayValue = parameter.displayValue;
        entry.label = parameter.label;
        entry.discrete = parameter.discrete;
        entry.stepCount = parameter.stepCount;
        entry.choices.reserve(parameter.choices.size());
        for (const auto& choice : parameter.choices) {
            wire::WireDeviceParameterChoice item;
            item.value = choice.value;
            item.displayValue = choice.displayValue;
            entry.choices.push_back(std::move(item));
        }
        result.parameters.push_back(std::move(entry));
    }
    return result;
}

inline wire::SidecarResponse::DevicePrograms toWireDevicePrograms(
    const DeviceProgramsSpec& programs) {
    wire::SidecarResponse::DevicePrograms result;
    result.currentIndex = programs.currentIndex;
    result.programs.reserve(programs.programs.size());
    for (const auto& program : programs.programs) {
        wire::WireDeviceProgram entry;
        entry.index = program.index;
        entry.name = program.name;
        result.programs.push_back(std::move(entry));
    }
    return result;
}

inline wire::SidecarResponse toWireResponse(const SidecarResponseSpec& response) {
    wire::SidecarResponse result;
    if (const auto* audioStatus = std::get_if<AudioStatusSpec>(&response)) {
        result.value = toWireAudioStatus<wire::SidecarResponse::AudioStatus>(*audioStatus);
    } else if (const auto* accepted = std::get_if<TransportAcceptedSpec>(&response)) {
        wire::SidecarResponse::TransportAccepted entry;
        entry.commandSequence = accepted->commandSequence;
        result.value = std::move(entry);
    } else if (std::holds_alternative<TimelineAckSpec>(response)) {
        result.value = wire::SidecarResponse::TimelineAck{};
    } else if (std::holds_alternative<TimelineIdleAckSpec>(response)) {
        result.value = wire::SidecarResponse::TimelineIdleAck{};
    } else if (std::holds_alternative<MidiAckSpec>(response)) {
        result.value = wire::SidecarResponse::MidiAck{};
    } else if (std::holds_alternative<MixAckSpec>(response)) {
        result.value = wire::SidecarResponse::MixAck{};
    } else if (std::holds_alternative<DeviceAckSpec>(response)) {
        result.value = wire::SidecarResponse::DeviceAck{};
    } else if (std::holds_alternative<RigAckSpec>(response)) {
        result.value = wire::SidecarResponse::RigAck{};
    } else if (const auto* deviceStatus = std::get_if<DeviceStatusSpec>(&response)) {
        result.value = toWireDeviceStatus(*deviceStatus);
    } else if (const auto* parameters = std::get_if<DeviceParametersSpec>(&response)) {
        result.value = toWireDeviceParameters(*parameters);
    } else if (const auto* programs = std::get_if<DeviceProgramsSpec>(&response)) {
        result.value = toWireDevicePrograms(*programs);
    } else if (const auto* pluginState = std::get_if<PluginStateResponseSpec>(&response)) {
        wire::SidecarResponse::PluginState entry;
        entry.state = toWirePluginState(pluginState->state);
        result.value = std::move(entry);
    } else if (const auto* programState = std::get_if<DeviceProgramChangedSpec>(&response)) {
        wire::SidecarResponse::DeviceProgramChanged entry;
        entry.state = toWirePluginState(programState->state);
        result.value = std::move(entry);
    }
    return result;
}

inline wire::SidecarEvent::PluginStateChanged toWirePluginStateChanged(
    const PluginStateChangedSpec& changed) {
    wire::SidecarEvent::PluginStateChanged result;
    result.projectId = changed.projectId;
    result.owner = toWireEffectOwner(changed.owner);
    result.deviceId = changed.deviceId;
    result.state = toWirePluginState(changed.state);
    result.arrangementRevision = changed.arrangementRevision;
    return result;
}

inline wire::SidecarEvent::PluginStateFinal toWirePluginStateFinal(
    const PluginStateChangedSpec& changed) {
    wire::SidecarEvent::PluginStateFinal result;
    result.projectId = changed.projectId;
    result.owner = toWireEffectOwner(changed.owner);
    result.deviceId = changed.deviceId;
    result.state = toWirePluginState(changed.state);
    result.arrangementRevision = changed.arrangementRevision;
    result.sourcePluginPath = changed.sourcePluginPath;
    return result;
}

inline wire::SidecarEvent toWireEvent(const SidecarEventSpec& event) {
    wire::SidecarEvent result;
    if (const auto* ready = std::get_if<ReadySpec>(&event)) {
        wire::SidecarEvent::Ready entry;
        entry.protocolVersion = kSidecarProtocolVersion;
        entry.status = toWireAudioStatus<wire::WireAudioStatus>(ready->status);
        result.value = std::move(entry);
    } else if (const auto* audioStatus = std::get_if<AudioStatusSpec>(&event)) {
        result.value = toWireAudioStatus<wire::SidecarEvent::AudioStatus>(*audioStatus);
    } else if (const auto* meters = std::get_if<AudioMetersSpec>(&event)) {
        result.value = toWireAudioMeters(*meters);
    } else if (const auto* transportStatus = std::get_if<TransportStatusSpec>(&event)) {
        result.value = toWireTransportStatus(*transportStatus);
    } else if (const auto* complete = std::get_if<RecordingCompleteSpec>(&event)) {
        wire::SidecarEvent::RecordingComplete entry;
        entry.directory = complete->directory;
        entry.success = complete->success;
        entry.message = complete->message;
        result.value = std::move(entry);
    } else if (const auto* changed = std::get_if<PluginStateChangedSpec>(&event)) {
        if (changed->finalCapture)
            result.value = toWirePluginStateFinal(*changed);
        else
            result.value = toWirePluginStateChanged(*changed);
    } else if (const auto* parameterChanged = std::get_if<PluginParameterChangedSpec>(&event)) {
        wire::SidecarEvent::PluginParameterChanged entry;
        entry.projectId = parameterChanged->projectId;
        entry.owner = toWireEffectOwner(parameterChanged->owner);
        entry.deviceId = parameterChanged->deviceId;
        entry.parameterIndex = parameterChanged->parameterIndex;
        entry.value = parameterChanged->value;
        result.value = std::move(entry);
    } else if (const auto* fault = std::get_if<FaultSpec>(&event)) {
        wire::SidecarEvent::Fault entry;
        entry.kind = fault->error.kind;
        entry.message = fault->error.message;
        entry.operation = fault->error.operation;
        entry.details = fault->error.details;
        result.value = std::move(entry);
    } else if (const auto* progress = std::get_if<TimelineLoadProgressSpec>(&event)) {
        wire::SidecarEvent::TimelineLoadProgress entry;
        entry.requestId = progress->requestId;
        entry.progress.phase = toWireLoadPhase(progress->progress.phase);
        entry.progress.ownerId = progress->progress.ownerId;
        entry.progress.deviceId = progress->progress.deviceId;
        entry.progress.pluginPath = progress->progress.pluginPath;
        entry.progress.completedDevices = progress->progress.completedDevices;
        entry.progress.totalDevices = progress->progress.totalDevices;
        result.value = std::move(entry);
    } else if (const auto* rig = std::get_if<RigPluginStateChangedSpec>(&event)) {
        if (rig->finalCapture) {
            wire::SidecarEvent::RigPluginStateFinal entry;
            entry.rigId = rig->rigId;
            entry.deviceId = rig->deviceId;
            entry.state = toWirePluginState(rig->state);
            entry.revision = rig->revision;
            entry.sourcePluginPath = rig->sourcePluginPath;
            result.value = std::move(entry);
        } else {
            wire::SidecarEvent::RigPluginStateChanged entry;
            entry.rigId = rig->rigId;
            entry.deviceId = rig->deviceId;
            entry.state = toWirePluginState(rig->state);
            entry.revision = rig->revision;
            result.value = std::move(entry);
        }
    }
    return result;
}

inline wire::SidecarError toWireError(const SidecarErrorSpec& error) {
    wire::SidecarError result;
    result.kind = error.kind;
    result.message = error.message;
    result.operation = error.operation;
    result.details = error.details;
    return result;
}

inline wire::AudioAccessMode toWireAccessMode(const juce::String& mode) noexcept {
    if (mode == "shared") return wire::AudioAccessMode::shared;
    if (mode == "exclusive") return wire::AudioAccessMode::exclusive;
    return wire::AudioAccessMode::driverManaged;
}

inline wire::AudioDevicePairing toWireDevicePairing(const juce::String& pairing) noexcept {
    return pairing == "sameDevice" ? wire::AudioDevicePairing::sameDevice
                                   : wire::AudioDevicePairing::independent;
}

inline wire::AudioDriverInfo toWireDriver(const AudioDeviceProbeSpec::Driver& driver) {
    wire::AudioDriverInfo result;
    result.name = driver.name;
    result.accessMode = toWireAccessMode(driver.accessMode);
    result.devicePairing = toWireDevicePairing(driver.devicePairing);
    for (const auto& device : driver.inputs) {
        wire::AudioDeviceInfo entry;
        entry.name = device.name;
        entry.channels = toWireProbeChannels(device.channels);
        result.inputs.push_back(std::move(entry));
    }
    for (const auto& device : driver.outputs) {
        wire::AudioDeviceInfo entry;
        entry.name = device.name;
        entry.channels = toWireProbeChannels(device.channels);
        result.outputs.push_back(std::move(entry));
    }
    return result;
}

inline wire::PluginScanMetadata toWirePluginMetadata(const juce::PluginDescription& plugin) {
    wire::PluginScanMetadata result;
    result.name = plugin.name;
    result.descriptiveName = plugin.descriptiveName;
    result.vendor = plugin.manufacturerName;
    result.version = plugin.version;
    result.category = plugin.category;
    result.format = plugin.pluginFormatName;
    result.path = plugin.fileOrIdentifier;
    result.identifier = plugin.createIdentifierString();
    result.uniqueId = static_cast<std::int64_t>(plugin.uniqueId);
    result.deprecatedUid = static_cast<std::int64_t>(plugin.deprecatedUid);
    result.numInputs = static_cast<std::uint32_t>(plugin.numInputChannels);
    result.numOutputs = static_cast<std::uint32_t>(plugin.numOutputChannels);
    result.isInstrument = plugin.isInstrument;
    result.hasSharedContainer = plugin.hasSharedContainer;
    result.lastFileModifiedMs = plugin.lastFileModTime.toMilliseconds();
    result.lastInfoUpdatedMs = plugin.lastInfoUpdateTime.toMilliseconds();
    return result;
}

inline wire::PluginParameterDescription toWirePluginParameterDescription(
    const PluginParameterDescriptionSpec& parameter) {
    wire::PluginParameterDescription result;
    result.index = parameter.index;
    result.parameterId = parameter.parameterId;
    result.name = parameter.name;
    result.defaultValue = parameter.defaultValue;
    result.automatable = parameter.automatable;
    result.discrete = parameter.discrete;
    result.choices.reserve(parameter.choices.size());
    for (const auto& choice : parameter.choices) {
        wire::PluginParameterChoice entry;
        entry.value = choice.value;
        entry.displayValue = choice.displayValue;
        result.choices.push_back(std::move(entry));
    }
    return result;
}

inline wire::PluginParameterDisplayConversion toWirePluginParameterConversion(
    const PluginParameterDisplayConversionSpec& conversion) {
    wire::PluginParameterDisplayConversion result;
    result.index = conversion.index;
    result.value = conversion.value;
    result.error = conversion.error;
    return result;
}

}  // namespace contract_detail

inline juce::var encodeResponse(const std::uint64_t requestId,
                                const SidecarResponseSpec& response) {
    wire::SidecarMessage message;
    message.value = wire::SidecarMessage::Response{
        requestId, contract_detail::toWireResponse(response)};
    return wire::encodeSidecarMessage(message);
}

inline juce::var encodeError(const std::uint64_t requestId, const SidecarErrorSpec& error) {
    wire::SidecarMessage message;
    message.value = wire::SidecarMessage::Error{
        requestId, contract_detail::toWireError(error)};
    return wire::encodeSidecarMessage(message);
}

inline juce::var encodeEvent(const SidecarEventSpec& event) {
    wire::SidecarMessage message;
    message.value = wire::SidecarMessage::Event{contract_detail::toWireEvent(event)};
    return wire::encodeSidecarMessage(message);
}

inline juce::var encodeDeviceSwitchDetails(const DeviceSwitchDetailsSpec& details) {
    wire::detail::JsonObjectWriter writer;
    writer.set("driver", details.driver)
        .set("inputDevice", details.inputDevice)
        .set("outputDevice", details.outputDevice)
        .set("restoredPreviousDevice", details.restoredPreviousDevice);
    return writer.build();
}

inline juce::var encodeInputChannelDetails(const InputChannelDetailsSpec& details) {
    wire::detail::JsonObjectWriter writer;
    writer.set("inputChannel", static_cast<juce::int64>(details.inputChannel))
        .set("availableInputChannels", static_cast<juce::int64>(details.availableInputChannels));
    return writer.build();
}

inline juce::var encodeAudioDeviceProbe(const AudioDeviceProbeSpec& probe) {
    wire::ProbeMessage message;
    wire::ProbeMessage::AudioDeviceProbe payload;
    payload.drivers.reserve(probe.drivers.size());
    for (const auto& driver : probe.drivers)
        payload.drivers.push_back(contract_detail::toWireDriver(driver));
    payload.refreshedAtMs = probe.refreshedAtMs;
    payload.message = probe.message;
    payload.muteReasons = probe.muteReasons;
    payload.limiterCeiling = probe.limiterCeiling;
    message.value = std::move(payload);
    return wire::encodeProbeMessage(message);
}

inline juce::var encodeDeviceChannels(const DeviceChannelsSpec& channels) {
    wire::ProbeMessage message;
    wire::ProbeMessage::DeviceChannels payload;
    payload.driver = channels.driver;
    payload.inputDevice = channels.inputDevice;
    payload.inputChannels = contract_detail::toWireProbeChannels(channels.inputChannels);
    payload.outputDevice = channels.outputDevice;
    payload.outputChannels = contract_detail::toWireProbeChannels(channels.outputChannels);
    message.value = std::move(payload);
    return wire::encodeProbeMessage(message);
}

inline juce::var encodePluginScanResult(const PluginScanResultSpec& result) {
    wire::PluginScanMessage message;
    wire::PluginScanMessage::PluginScanResult payload;
    payload.path = result.path;
    payload.plugins.reserve(result.plugins.size());
    for (const auto& plugin : result.plugins)
        payload.plugins.push_back(contract_detail::toWirePluginMetadata(plugin));
    payload.loadTested = result.loadTested;
    payload.loadTestMessage = result.loadTestMessage;
    payload.loadTestDurationMs = result.loadTestDurationMs;
    payload.scanDurationMs = result.scanDurationMs;
    message.value = std::move(payload);
    return wire::encodePluginScanMessage(message);
}

inline juce::var encodePluginScanError(const PluginScanErrorSpec& error) {
    wire::PluginScanMessage message;
    wire::PluginScanMessage::PluginScanError payload;
    payload.kind = "pluginScanRejected";
    payload.path = error.path;
    payload.message = error.message;
    payload.operation = "plugin.scan";
    if (!error.path.isEmpty()) payload.details.path = error.path;
    message.value = std::move(payload);
    return wire::encodePluginScanMessage(message);
}

inline juce::var encodePluginLoadTestResult(const PluginLoadTestResultSpec& result) {
    wire::PluginScanMessage message;
    wire::PluginScanMessage::PluginLoadTestResult payload;
    payload.path = result.path;
    payload.success = result.success;
    payload.message = result.message;
    payload.durationMs = result.durationMs;
    message.value = std::move(payload);
    return wire::encodePluginScanMessage(message);
}

inline juce::var encodePluginSidechainCapability(
    const PluginSidechainCapabilityResultSpec& result) {
    wire::PluginScanMessage message;
    wire::PluginScanMessage::PluginSidechainCapability payload;
    payload.path = result.path;
    payload.sidechain = contract_detail::toWireDeviceSidechainCapability(result.sidechain);
    message.value = std::move(payload);
    return wire::encodePluginScanMessage(message);
}

inline juce::var encodePluginParameters(const PluginParametersResultSpec& result) {
    wire::PluginScanMessage message;
    wire::PluginScanMessage::PluginParameters payload;
    payload.path = result.path;
    payload.parameters.reserve(result.parameters.size());
    for (const auto& parameter : result.parameters)
        payload.parameters.push_back(
            contract_detail::toWirePluginParameterDescription(parameter));
    payload.parameterValues = result.parameterValues;
    payload.stateData = result.stateData;
    payload.conversions.reserve(result.conversions.size());
    for (const auto& conversions : result.conversions) {
        std::vector<wire::PluginParameterDisplayConversion> entries;
        entries.reserve(conversions.size());
        for (const auto& conversion : conversions)
            entries.push_back(contract_detail::toWirePluginParameterConversion(conversion));
        payload.conversions.push_back(std::move(entries));
    }
    message.value = std::move(payload);
    return wire::encodePluginScanMessage(message);
}

inline juce::var encodeOfflineRenderComplete(const OfflineRenderCompleteSpec& result) {
    wire::RenderMessage message;
    wire::RenderMessage::OfflineRenderComplete payload;
    payload.frames = result.frames;
    payload.sampleRate = result.sampleRate;
    payload.automationWarnings = result.automationWarnings;
    message.value = std::move(payload);
    return wire::encodeRenderMessage(message);
}

inline juce::var encodeOfflineRenderError(const SidecarErrorSpec& error) {
    wire::RenderMessage message;
    wire::RenderMessage::Error payload;
    payload.kind = error.kind;
    payload.message = error.message;
    payload.operation = error.operation;
    payload.details = error.details;
    message.value = std::move(payload);
    return wire::encodeRenderMessage(message);
}

}  // namespace riffra
