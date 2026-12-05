#pragma once

#include <JuceHeader.h>

#include <cstddef>
#include <cstdint>
#include <optional>
#include <variant>
#include <vector>

namespace riffra {

enum class EffectOwnerKindSpec { track, bus, master };

struct EffectOwnerSpec final {
    EffectOwnerKindSpec kind = EffectOwnerKindSpec::track;
    juce::String id;
    bool operator==(const EffectOwnerSpec&) const = default;
};

enum class TrackKindSpec { audio, instrument };
enum class FadeShapeSpec { linear, equalPower, smooth };
enum class TakeVariantSpec { raw, processed };
enum class MidiEventKindSpec { controlChange, pitchBend, channelPressure };

struct TempoChangeSpec final {
    std::uint64_t tick = 0;
    double bpm = 120.0;
    bool operator==(const TempoChangeSpec&) const = default;
};

struct TimeSignatureChangeSpec final {
    std::uint64_t tick = 0;
    std::uint8_t numerator = 4;
    std::uint8_t denominator = 4;
    bool operator==(const TimeSignatureChangeSpec&) const = default;
};

struct TimebaseSpec final {
    std::uint32_t ppq = 960;
    std::vector<TempoChangeSpec> tempoChanges{{0, 120.0}};
    std::vector<TimeSignatureChangeSpec> timeSignatureChanges{{0, 4, 4}};
    bool operator==(const TimebaseSpec&) const = default;
};

struct TickRangeSpec final {
    std::uint64_t startTick = 0;
    std::uint64_t endTick = 0;
    bool operator==(const TickRangeSpec&) const = default;
};

struct LoopRangeSpec final {
    bool enabled = false;
    std::uint64_t startTick = 0;
    std::uint64_t endTick = 0;
    bool operator==(const LoopRangeSpec&) const = default;
};

struct AudioInputSpec final {
    std::uint32_t channelIndex = 0;
    bool operator==(const AudioInputSpec&) const = default;
};

struct MidiInputSpec final {
    std::optional<juce::String> deviceId;
    std::optional<std::uint8_t> channel;
    bool operator==(const MidiInputSpec&) const = default;
};

struct AutomationPointSpec final {
    std::uint64_t tick = 0;
    double value = 0.0;
    bool operator==(const AutomationPointSpec&) const = default;
};

enum class AutomationTargetKind {
    trackVolume,
    trackPan,
    busGain,
    busPan,
    masterGain,
    sendLevel,
    sidechainSendLevel,
    deviceParameter
};
enum class AutomationInterpolationSpec { linear, step, linearAmplitude };

struct AutomationLaneSpec final {
    AutomationTargetKind kind = AutomationTargetKind::trackVolume;
    juce::String id;
    juce::String parameterId;
    AutomationInterpolationSpec interpolation = AutomationInterpolationSpec::linear;
    std::vector<AutomationPointSpec> points;
    double transitionSeconds = 0.0;
    bool operator==(const AutomationLaneSpec&) const = default;
};

struct PluginStateSpec final {
    std::optional<juce::String> stateData;
    std::vector<float> parameterValues;
    bool bypassed = false;
    bool operator==(const PluginStateSpec&) const = default;
};

struct PluginDeviceSpec final {
    juce::String id;
    juce::String path;
    PluginStateSpec state;
    bool operator==(const PluginDeviceSpec&) const = default;
};

/// Whether two effect projections carry the same devices in the same order.
/// The persisted state is not part of a device's topology.
inline bool sameEffectTopology(const std::vector<PluginDeviceSpec>& left,
                               const std::vector<PluginDeviceSpec>& right) noexcept {
    if (left.size() != right.size()) return false;
    for (std::size_t index = 0; index < left.size(); ++index) {
        if (left[index].id != right[index].id || left[index].path != right[index].path)
            return false;
    }
    return true;
}

enum class PlayableNotesKindSpec { range, set };

struct PlayableNotesSpec final {
    PlayableNotesKindSpec kind = PlayableNotesKindSpec::range;
    std::uint8_t start = 0;
    std::uint8_t end = 127;
    std::vector<std::uint8_t> notes;
    bool operator==(const PlayableNotesSpec&) const = default;
};

struct InstrumentKeyswitchSpec final {
    std::uint8_t note = 0;
    juce::String name;
    bool operator==(const InstrumentKeyswitchSpec&) const = default;
};

struct InstrumentMidiSpec final {
    std::int16_t transposeSemitones = 0;
    std::optional<PlayableNotesSpec> playableNotes;
    std::vector<InstrumentKeyswitchSpec> keyswitches;
    bool operator==(const InstrumentMidiSpec&) const = default;
};

struct Vst3InstrumentSpec final {
    juce::String id;
    juce::String path;
    PluginStateSpec state;
    InstrumentMidiSpec midi;
    bool playsOwnScore = false;
    bool operator==(const Vst3InstrumentSpec&) const = default;
};

struct InternalInstrumentSpec final {
    juce::String id;
    juce::String definitionJson;
    juce::String definitionBaseDir;
    InstrumentMidiSpec midi;
    bool operator==(const InternalInstrumentSpec&) const = default;
};

using InstrumentSpec = std::variant<Vst3InstrumentSpec, InternalInstrumentSpec>;

struct AudioClipSpec final {
    juce::String id;
    juce::String path;
    std::uint32_t sourceSampleRate = 0;
    std::uint64_t sourceStartFrame = 0;
    std::uint64_t sourceEndFrame = 0;
    std::uint64_t durationFrames = 0;
    std::uint32_t durationSampleRate = 0;
    std::uint64_t startTick = 0;
    std::uint64_t fadeInFrames = 0;
    std::uint64_t fadeOutFrames = 0;
    FadeShapeSpec fadeShape = FadeShapeSpec::linear;
    double gainDb = 0.0;
    double pan = 0.0;
    TakeVariantSpec takeVariant = TakeVariantSpec::raw;
    bool loopEnabled = false;
    bool muted = false;
    bool operator==(const AudioClipSpec&) const = default;
};

struct MidiNoteSpec final {
    std::uint64_t startTick = 0;
    std::uint64_t durationTicks = 0;
    std::uint8_t note = 0;
    std::uint8_t velocity = 0;
    std::uint8_t channel = 0;
    bool operator==(const MidiNoteSpec&) const = default;
};

struct MidiEventSpec final {
    MidiEventKindSpec kind = MidiEventKindSpec::controlChange;
    std::uint64_t tick = 0;
    std::uint8_t channel = 0;
    std::uint8_t data1 = 0;
    std::uint8_t data2 = 0;
    bool operator==(const MidiEventSpec&) const = default;
};

struct InstrumentControlEventSpec final {
    juce::String id;
    std::uint64_t tick = 0;
    std::uint32_t sourceOrder = 0;
    juce::String type;
    bool down = false;
    float value = 0.0f;
    juce::String parameter;
    float endValue = 0.0f;
    std::uint64_t durationTicks = 0;
    std::uint8_t note = 0;
    bool latch = false;
    std::uint8_t controllerNumber = 0;
    std::uint8_t controllerValue = 0;
    bool operator==(const InstrumentControlEventSpec&) const = default;
};

struct MidiClipSpec final {
    juce::String id;
    std::uint64_t startTick = 0;
    std::uint64_t durationTicks = 0;
    bool loopEnabled = false;
    bool muted = false;
    std::vector<MidiNoteSpec> notes;
    std::vector<MidiEventSpec> events;
    std::vector<InstrumentControlEventSpec> instrumentControlEvents;
    bool operator==(const MidiClipSpec&) const = default;
};

struct TrackSpec final {
    juce::String id;
    TrackKindSpec kind = TrackKindSpec::audio;
    double gainDb = 0.0;
    double pan = 0.0;
    bool muted = false;
    bool solo = false;
    juce::String panLaw = "equalPower";
    std::vector<juce::String> externalAudioSourceTrackIds;
    std::optional<juce::String> outputBusId;
    bool armed = false;
    bool monitorInput = false;
    std::optional<AudioInputSpec> audioInput;
    MidiInputSpec midiInput;
    std::vector<PluginDeviceSpec> effects;
    std::optional<InstrumentSpec> instrument;
    std::vector<AudioClipSpec> audioClips;
    std::vector<MidiClipSpec> midiClips;
    bool operator==(const TrackSpec&) const = default;
};

enum class MixBusKindSpec { group, returnBus };
enum class SendPositionSpec { preFader, postFader };

struct MixBusSpec final {
    juce::String id;
    MixBusKindSpec kind = MixBusKindSpec::group;
    double gainDb = 0.0;
    double pan = 0.0;
    juce::String panLaw = "unityCenterStereo";
    bool muted = false;
    bool solo = false;
    std::vector<PluginDeviceSpec> effects;
    bool operator==(const MixBusSpec&) const = default;
};

struct SendSpec final {
    juce::String id;
    juce::String trackId;
    juce::String returnBusId;
    double levelDb = 0.0;
    SendPositionSpec position = SendPositionSpec::postFader;
    bool enabled = true;
    bool operator==(const SendSpec&) const = default;
};

struct SidechainSendSpec final {
    juce::String id;
    juce::String sourceTrackId;
    juce::String targetDeviceId;
    double levelDb = 0.0;
    SendPositionSpec position = SendPositionSpec::postFader;
    bool enabled = true;
    bool operator==(const SidechainSendSpec&) const = default;
};

struct MixerSpec final {
    std::vector<PluginDeviceSpec> masterEffects;
    std::vector<MixBusSpec> buses;
    std::vector<SendSpec> sends;
    std::vector<SidechainSendSpec> sidechainSends;
    bool operator==(const MixerSpec&) const = default;
};

enum class MetronomeSoundSpec { beep, wood };

struct ExecutionGraph final {
    std::vector<AutomationLaneSpec> automation;
    TimebaseSpec timebase;
    LoopRangeSpec loopRange;
    std::optional<TickRangeSpec> punchRange;
    bool metronomeEnabled = false;
    MetronomeSoundSpec metronomeSound = MetronomeSoundSpec::beep;
    double masterGainDb = 0.0;
    std::vector<TrackSpec> tracks;
    MixerSpec mixer;
    std::uint64_t musicalEndTick = 0;
    double tailSeconds = 0.0;
    double pluginWarmUpSeconds = 2.0;
    double fadeOutSeconds = 0.0;
    bool operator==(const ExecutionGraph&) const = default;
};

struct TimelineSnapshotSpec final {
    juce::String projectId;
    std::uint64_t revision = 0;
    ExecutionGraph graph;
    bool operator==(const TimelineSnapshotSpec&) const = default;
};

/// One rig played outside the Project: a physical input and an effect chain.
struct RigProjectionSpec final {
    juce::String rigId;
    std::uint64_t revision = 0;
    std::uint32_t audioInputChannel = 0;
    double gainDb = 0.0;
    std::vector<PluginDeviceSpec> effects;
    bool operator==(const RigProjectionSpec&) const = default;
};

struct OfflineStemOutputSpec final {
    juce::String trackId;
    juce::String destination;
    bool operator==(const OfflineStemOutputSpec&) const = default;
};

enum class OfflineCaptureKind { track, bus, master };

struct OfflineCaptureTarget final {
    OfflineCaptureKind kind = OfflineCaptureKind::master;
    juce::String id;
    bool operator==(const OfflineCaptureTarget&) const = default;
};

struct OfflineCaptureOutputSpec final {
    OfflineCaptureTarget target;
    juce::String destination;
    bool operator==(const OfflineCaptureOutputSpec&) const = default;
};

/// Pacing of the offline render's production loop.
enum class RenderMode { offline, realtime };

struct OfflineRenderRequestSpec final {
    ExecutionGraph graph;
    juce::String destination;
    std::uint64_t startTick = 0;
    std::uint64_t endTick = 0;
    std::uint32_t sampleRate = 0;
    std::uint32_t blockSize = 0;
    bool normalize = false;
    double tailSeconds = 0.0;
    bool includeEndEvents = false;
    std::vector<OfflineStemOutputSpec> stems;
    std::vector<OfflineCaptureOutputSpec> captures;
    /// Pacing of the production loop. Offline runs without wall-clock constraints; realtime
    /// runs at 1.0x speed so asynchronous synthesizers keep their pipeline fed.
    RenderMode renderMode = RenderMode::offline;
    bool operator==(const OfflineRenderRequestSpec&) const = default;
};

}  // namespace riffra
