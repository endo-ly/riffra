#pragma once

#include <JuceHeader.h>
#include <sonalloy.h>

#include <cstddef>
#include <cstdint>
#include <vector>

#include "MidiNoteTransform.h"
#include "contract/ExecutionGraph.h"
#include "instruments/InstrumentRuntime.h"
#include "plugins/TimelineTimebase.h"

namespace riffra {

/// Conditions for compiling source MIDI into a prepared timeline clip.
struct MidiCompileOptions final {
    std::uint64_t startTick = 0;
    bool loop = false;
    bool directInstrumentEvents = false;
    std::uint64_t noteIdBase = 0;
};

enum class MidiControlKind : std::uint8_t {
    none,
    keyswitchHold,
    keyswitchLatch,
    controlChange,
    pitchBend,
    channelPressure,
};

struct CompiledMidiEvent final {
    std::int64_t sampleOffset = 0;
    /// Same-tick category; see InstrumentEventCategory.
    InstrumentEventCategory ordering = InstrumentEventCategory::control;
    juce::MidiMessage message;
    std::uint64_t originalTick = 0;
    std::uint32_t sourceOrder = 0;
    std::optional<SonalloyEvent> instrumentEvent;
    juce::String parameter;
    MidiControlKind controlKind = MidiControlKind::none;
    std::uint8_t controlNumber = 0;
    // 0-127 for controllers and channel pressure; 0-16383 for pitch bend.
    std::uint16_t controlValue = 0;
};

struct CompiledMidiClip final {
    std::uint64_t startTick = 0;
    std::uint64_t durationTicks = 0;
    std::int64_t startSample = 0;
    std::int64_t lengthSamples = 1;
    bool loop = false;
    bool muted = false;
    std::vector<CompiledMidiEvent> events;
    std::uint64_t noteIdStride = 0;
};

/// Ordering key of one scheduled instrument event. The field order mirrors
/// the VST3 scheduling key so both paths resolve ties identically.
struct InstrumentEventOrder final {
    std::uint64_t tick = 0;
    InstrumentEventCategory ordering = InstrumentEventCategory::control;
    std::uint64_t clipOrder = 0;
    std::uint64_t iteration = 0;
    std::uint32_t sourceOrder = 0;
    std::uint64_t eventOrder = 0;
    std::int64_t absoluteSample = 0;
};

/// A prepared event reference used to order overlapping clips without realtime allocation.
struct MidiEventRef final {
    const CompiledMidiEvent* event = nullptr;
    std::int64_t absoluteSample = 0;
    std::uint64_t absoluteTick = 0;
    std::uint64_t clipOrder = 0;
    std::uint64_t iteration = 0;
    std::uint64_t eventOrder = 0;
};

/// Compiles timeline MIDI once during graph preparation and schedules only the
/// event range intersecting the current audio block.
class MidiScheduler final {
public:
    using CompiledMidiClip = riffra::CompiledMidiClip;

    static constexpr std::size_t kMaximumMessageBytes = 3;
    static constexpr std::size_t kMidiEventOverhead = sizeof(std::int32_t) + sizeof(std::uint16_t);

    /// Returns the maximum number of compiled events that can intersect a
    /// block of `blockSize` samples for the prepared clips.
    [[nodiscard]] static std::size_t maximumEventsPerBlock(
        const std::vector<CompiledMidiClip>& clips, int blockSize) noexcept;

    /// Returns the number of distinct instrument controls seek restoration
    /// can re-emit for these clips (see `scheduleInstrumentEvents`).
    [[nodiscard]] static std::size_t maximumRestoredInstrumentControls(
        const std::vector<CompiledMidiClip>& clips) noexcept;

    /// Prepares a JUCE MIDI buffer for the exact event capacity calculated at
    /// snapshot preparation time.
    [[nodiscard]] static bool prepareBuffer(juce::MidiBuffer& buffer,
                                            std::size_t eventCapacity) noexcept;

    [[nodiscard]] static bool compile(const MidiClipSpec& source, const MidiCompileOptions& options,
                                      const TimelineTimebase& timebase, double sampleRate,
                                      CompiledMidiClip& destination, juce::String& error,
                                      const MidiNoteTransform* transform = nullptr);

    static void schedule(const std::vector<CompiledMidiClip>& clips, std::int64_t rangeStart,
                         int sampleCount, juce::MidiBuffer& destination,
                         std::vector<MidiEventRef>& eventRefs,
                         bool restoreControls = false) noexcept;
    static std::size_t scheduleInstrumentEvents(const std::vector<CompiledMidiClip>& clips,
                                                std::int64_t rangeStart, int sampleCount,
                                                SonalloyEvent* destination,
                                                InstrumentEventOrder* ordering,
                                                std::size_t capacity,
                                                bool restoreControls = false) noexcept;
};

}  // namespace riffra
