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

[[nodiscard]] juce::var encodeAudioDeviceProbe(const AudioDeviceProbeSpec& probe);
[[nodiscard]] juce::var encodeDeviceChannels(const DeviceChannelsSpec& channels);
[[nodiscard]] juce::var encodePluginScanResult(const PluginScanResultSpec& result);
[[nodiscard]] juce::var encodePluginScanError(const PluginScanErrorSpec& error);
[[nodiscard]] juce::var encodePluginLoadTestResult(const PluginLoadTestResultSpec& result);
[[nodiscard]] juce::var encodePluginSidechainCapability(
    const PluginSidechainCapabilityResultSpec& result);
[[nodiscard]] juce::var encodePluginParameters(const PluginParametersResultSpec& result);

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
[[nodiscard]] std::string_view sidecarResponseType(const SidecarResponseSpec& response) noexcept;
/// Returns the `type` written for one event.
[[nodiscard]] std::string_view sidecarEventType(const SidecarEventSpec& event) noexcept;

[[nodiscard]] juce::var encodeResponse(std::uint64_t requestId,
                                       const SidecarResponseSpec& response);
[[nodiscard]] juce::var encodeError(std::uint64_t requestId, const SidecarErrorSpec& error);
[[nodiscard]] juce::var encodeEvent(const SidecarEventSpec& event);
[[nodiscard]] juce::var encodeDeviceSwitchDetails(const DeviceSwitchDetailsSpec& details);
[[nodiscard]] juce::var encodeInputChannelDetails(const InputChannelDetailsSpec& details);
[[nodiscard]] juce::var encodeOfflineRenderComplete(const OfflineRenderCompleteSpec& result);
[[nodiscard]] juce::var encodeOfflineRenderError(const SidecarErrorSpec& error);

}  // namespace riffra
