#pragma once

#include <JuceHeader.h>

#include <cstddef>
#include <cstdint>
#include <memory>
#include <span>
#include <utility>
#include <variant>

#include "LivePluginRack.h"
#include "PluginTransportPosition.h"
#include "effects/InternalEffectProcessor.h"

namespace riffra {

/// Execution-only view of one prepared effect.
///
/// Loading, state capture, parameter formatting, and editor hosting stay with
/// the concrete runtime; a chain only publishes, processes, resets, and meters.
class EffectRuntime {
public:
    virtual ~EffectRuntime() = default;

    [[nodiscard]] virtual const juce::String& deviceId() const noexcept = 0;
    /// Whether this runtime hosts a native effect instead of a plugin.
    [[nodiscard]] virtual bool isInternal() const noexcept = 0;

    virtual void setBypassed(bool bypassed) noexcept = 0;

    virtual void reset() noexcept = 0;
    virtual void allNotesOff() noexcept = 0;
    /// Advances the analysed state of `numSamples` of input silence.
    virtual void advanceSilence(int numSamples) noexcept = 0;

    virtual void process(const float* const* inputChannels, int inputChannelCount,
                         const float* const* auxChannels, int auxChannelCount,
                         float* const* outputChannels, int outputChannelCount, int numSamples,
                         const juce::MidiBuffer* midi,
                         std::span<PluginParameterAutomation> automation,
                         std::int64_t timelineSample, bool playing,
                         const PluginTransportPosition* transport) noexcept = 0;

    [[nodiscard]] virtual int latencySamples() const noexcept = 0;
    [[nodiscard]] virtual int tailSamples() const noexcept = 0;
    [[nodiscard]] virtual bool hasPendingActivity() const noexcept = 0;
    /// Auxiliary input support; a native effect that takes a sidechain accepts both layouts.
    [[nodiscard]] virtual PluginSidechainCapability sidechainCapability() const noexcept {
        return {};
    }
    /// Whether this runtime publishes gain reduction meters.
    [[nodiscard]] virtual bool reportsGainReduction() const noexcept { return false; }
    /// Gain reduction of the last processed block of a native effect.
    [[nodiscard]] virtual effects::InternalGainReduction consumeGainReduction() noexcept {
        return {};
    }
    /// The hosted plugin, when this runtime loads one.
    [[nodiscard]] virtual LivePluginRack* vst3() noexcept { return nullptr; }
    [[nodiscard]] virtual const LivePluginRack* vst3() const noexcept { return nullptr; }
};

/// `EffectRuntime` of a VST3 device, forwarding to its prepared plugin rack.
class Vst3EffectRuntime final : public EffectRuntime {
public:
    /// Takes ownership of one prepared rack shared with the chain that prepared it.
    Vst3EffectRuntime(std::shared_ptr<LivePluginRack> hostedRack, juce::String device)
        : rack(std::move(hostedRack)), id(std::move(device)) {}

    [[nodiscard]] const std::shared_ptr<LivePluginRack>& sharedRack() const noexcept {
        return rack;
    }

    [[nodiscard]] const juce::String& deviceId() const noexcept override { return id; }
    [[nodiscard]] bool isInternal() const noexcept override { return false; }

    void setBypassed(const bool bypassed) noexcept override { rack->setBypassed(bypassed); }

    void reset() noexcept override { rack->reset(); }
    void allNotesOff() noexcept override { rack->allNotesOff(); }
    void advanceSilence(const int) noexcept override {}

    void process(const float* const* inputChannels, const int inputChannelCount,
                 const float* const* auxChannels, const int auxChannelCount,
                 float* const* outputChannels, const int outputChannelCount, const int numSamples,
                 const juce::MidiBuffer* midi,
                 const std::span<PluginParameterAutomation> automation,
                 const std::int64_t timelineSample, const bool playing,
                 const PluginTransportPosition* transport) noexcept override {
        rack->process(inputChannels, inputChannelCount, auxChannels, auxChannelCount,
                      outputChannels, outputChannelCount, numSamples, midi, automation,
                      timelineSample, playing, transport);
    }

    [[nodiscard]] int latencySamples() const noexcept override { return rack->latencySamples(); }
    [[nodiscard]] int tailSamples() const noexcept override { return rack->tailSamples(); }
    [[nodiscard]] bool hasPendingActivity() const noexcept override {
        return rack->hasPendingActivity();
    }
    [[nodiscard]] PluginSidechainCapability sidechainCapability() const noexcept override {
        return rack->status().sidechain;
    }
    [[nodiscard]] LivePluginRack* vst3() noexcept override { return rack.get(); }
    [[nodiscard]] const LivePluginRack* vst3() const noexcept override { return rack.get(); }

private:
    std::shared_ptr<LivePluginRack> rack;
    juce::String id;
};

/// Whether a projected effect is bypassed.
[[nodiscard]] inline bool effectDeviceBypassed(const EffectDeviceSpec& device) noexcept {
    const auto* plugin = std::get_if<Vst3EffectSpec>(&device);
    return plugin != nullptr ? plugin->state.bypassed : std::get<NativeEffectSpec>(device).bypassed;
}

}  // namespace riffra
