#pragma once

#include <JuceHeader.h>
#include <sonalloy.h>

#include <cstddef>
#include <cstdint>
#include <span>

#include "plugins/PluginTransportPosition.h"

namespace riffra {

class LivePluginRack;
struct PluginParameterAutomation;

struct InstrumentProcessContext final {
    std::uint64_t absoluteFrame = 0;
    double tempoBpm = 120.0;
    double beatPosition = 0.0;
    double barPosition = 0.0;
    std::uint16_t timeSignatureNumerator = 4;
    std::uint16_t timeSignatureDenominator = 4;
    bool playing = false;
    std::span<PluginParameterAutomation> automation;
    std::int64_t timelineSample = 0;
    const SonalloyEvent* timelineEvents = nullptr;
    std::size_t timelineEventCount = 0;
    const float* const* externalInput = nullptr;
    int externalInputChannelCount = 0;
    PluginTransportPosition transport;
};

/// Canonical ordering of events that share one tick, shared by the Sonalloy
/// and VST3 timeline paths and by Sonalloy live MIDI insertion: note-offs
/// first so a note ending where the pedal goes down is not captured by that
/// pedal, then the sustain pedal, then every other control, then note-ons.
enum class InstrumentEventCategory : int {
    noteOff = 0,
    sustainPedal = 1,
    control = 2,
    noteOn = 3,
};

/// Returns the canonical same-tick category of a Sonalloy event.
[[nodiscard]] constexpr InstrumentEventCategory instrumentEventCategory(
    const SonalloyEvent& event) noexcept {
    switch (event.event_type) {
        case SONALLOY_EVENT_NOTE_OFF:
            return InstrumentEventCategory::noteOff;
        case SONALLOY_EVENT_SUSTAIN:
            return InstrumentEventCategory::sustainPedal;
        case SONALLOY_EVENT_NOTE_ON:
            return InstrumentEventCategory::noteOn;
        default:
            return InstrumentEventCategory::control;
    }
}

/// Runtime interface shared by VST3 and Riffra Sonalloy instruments.
class InstrumentRuntime {
public:
    virtual ~InstrumentRuntime() = default;

    [[nodiscard]] virtual bool isLoaded() const noexcept = 0;
    virtual void process(float* const* outputChannels, int outputChannelCount, int numSamples,
                         const juce::MidiBuffer* midi,
                         const InstrumentProcessContext& context) noexcept = 0;
    [[nodiscard]] virtual bool enqueueMidi(const juce::MidiMessage& message) noexcept = 0;
    /// Reserves callback MIDI storage for prepared timeline events.
    [[nodiscard]] virtual bool prepareTimelineMidiCapacity(std::size_t eventCapacity,
                                                           juce::String& error) noexcept = 0;
    virtual void allNotesOff() noexcept = 0;
    virtual void resetForTransportDiscontinuity() noexcept = 0;
    [[nodiscard]] virtual int latencySamples() const noexcept = 0;
    [[nodiscard]] virtual int tailSamples() const noexcept = 0;
    virtual void setBypassed(bool shouldBypass) noexcept = 0;
    /// Stable runtime family name used by read-only diagnostics.
    [[nodiscard]] virtual const char* typeName() const noexcept { return "unknown"; }
    [[nodiscard]] virtual std::uint32_t faultCode() const noexcept { return 0; }
    [[nodiscard]] virtual std::uint64_t droppedMidiEvents() const noexcept { return 0; }

    [[nodiscard]] virtual LivePluginRack* vst3Rack() noexcept { return nullptr; }
    [[nodiscard]] virtual const LivePluginRack* vst3Rack() const noexcept { return nullptr; }
};

}  // namespace riffra
