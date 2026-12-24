#pragma once

#include <JuceHeader.h>

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <optional>
#include <span>

#include "GainReductionTrace.h"
#include "InternalDspPrimitives.h"
#include "InternalEffectProcessor.h"
#include "InternalEffectRegistry.h"
#include "contract/ExecutionGraph.h"
#include "plugins/EffectRuntime.h"

namespace riffra {

/// Runtime of one native effect.
///
/// Everything the runtime needs is allocated by `create` on the worker thread:
/// the audio thread only reads published atomics, processes the processor into
/// a prepared buffer, and publishes gain reduction meters. Automation and
/// parameter smoothing run on the fixed control grid so the output never
/// depends on the audio block size.
class InternalEffectRuntime final : public EffectRuntime {
public:
    /// Creates and primes the runtime. Worker thread only.
    [[nodiscard]] static std::unique_ptr<InternalEffectRuntime> create(
        const NativeEffectSpec& device, double sampleRate, int maximumBlockSize,
        juce::String& error);

    /// Publishes the projected parameter values and bypass of this device. Any
    /// control thread; the audio thread reads them lock-free.
    void applyProjection(const NativeEffectSpec& device) noexcept;

    /// Applies mid-gesture GUI values without a new projection.
    void applyPreviewValues(std::span<const double> values) noexcept;

    /// Binds one automation lane to a catalog parameter of this effect.
    [[nodiscard]] std::optional<PluginParameterAutomation> bindAutomation(
        const juce::String& parameterId, AutomationRuntime lane, bool stepped,
        AutomationBindingFailure& failure, juce::String& error);
    /// Applies or clears a transient normalized automation preview value.
    [[nodiscard]] bool setAutomationPreview(const juce::String& parameterId,
                                            std::uint64_t previewToken, std::optional<float> value,
                                            juce::String& error);
    /// Whether a lane wrote this effect during the last processed block.
    [[nodiscard]] bool automationActive() const noexcept {
        return driven.load(std::memory_order_acquire);
    }
    [[nodiscard]] const effects::InternalEffectSpec& catalog() const noexcept {
        return *specification;
    }
    /// Whether this runtime already runs the projected catalog identity.
    [[nodiscard]] bool matches(const InternalEffectTypeSpec& type) const noexcept;

    [[nodiscard]] const juce::String& deviceId() const noexcept override { return id; }
    [[nodiscard]] bool isInternal() const noexcept override { return true; }

    void setBypassed(bool bypassed) noexcept override;

    void reset() noexcept override;
    void allNotesOff() noexcept override {}
    void advanceSilence(int numSamples) noexcept override;

    void process(const float* const* inputChannels, int inputChannelCount,
                 const float* const* auxChannels, int auxChannelCount, float* const* outputChannels,
                 int outputChannelCount, int numSamples, const juce::MidiBuffer* midi,
                 std::span<PluginParameterAutomation> automation, std::int64_t timelineSample,
                 bool playing, const PluginTransportPosition* transport) noexcept override;

    [[nodiscard]] int latencySamples() const noexcept override { return latency; }
    [[nodiscard]] int tailSamples() const noexcept override { return processor->tailSamples(); }
    [[nodiscard]] bool hasPendingActivity() const noexcept override {
        return processor->hasPendingActivity();
    }
    [[nodiscard]] PluginSidechainCapability sidechainCapability() const noexcept override;
    [[nodiscard]] bool reportsGainReduction() const noexcept override {
        return specification->reportsGainReduction;
    }
    [[nodiscard]] effects::InternalGainReduction consumeGainReduction() noexcept override;
    /// Records the gain reduction of every played segment into `trace` instead of the meters.
    /// `contentLatency` spans from the chain input to this effect's output. Call while the audio
    /// thread is not processing; `trace` must outlive the processing that follows.
    void attachGainReductionTrace(effects::GainReductionTrace* trace,
                                  std::int64_t contentLatency) noexcept;

private:
    InternalEffectRuntime(const NativeEffectSpec& device,
                          const effects::InternalEffectSpec& catalogSpec, double sampleRate,
                          int maximumBlockSize);

    [[nodiscard]] std::optional<std::size_t> findCatalogParameter(
        const juce::String& parameterId) const noexcept;
    void applyControlGrid(std::span<PluginParameterAutomation> automation,
                          std::int64_t timelineSample, bool playing) noexcept;
    [[nodiscard]] effects::EffectTransport gridPositionAt(
        std::int64_t sample, bool playing, const PluginTransportPosition* transport) const noexcept;
    /// Fills the delayed dry signal of `count` samples and advances the dry ring.
    void delayDry(const float* const* inputChannels, int inputChannelCount, int offset,
                  int count) noexcept;
    void clearDryDelay() noexcept;

    juce::String id;
    const effects::InternalEffectSpec* specification = nullptr;
    std::unique_ptr<effects::InternalEffectProcessor> processor;
    double sampleRate = 48000.0;
    int latency = 0;
    juce::AudioBuffer<float> wetBuffer;
    /// Silent channel pair that stands in for a source the block does not have.
    juce::AudioBuffer<float> silentInput;
    juce::AudioBuffer<float> dryDelayRing;
    juce::AudioBuffer<float> delayedDry;
    int dryWriteIndex = 0;
    std::array<std::atomic<double>, effects::kMaximumInternalParameters> projections{};
    std::array<AutomationPreviewValue, effects::kMaximumInternalParameters> automationPreview{};
    std::size_t parameterCount = 0;
    std::atomic<bool> bypassedTarget{false};
    effects::Crossfade wet;
    effects::SegmentRamp wetMix;
    double segmentWetStart = 1.0;
    double segmentWetEnd = 1.0;
    std::atomic<float> peakReductionDb{0.0f};
    std::atomic<float> averageReductionDb{0.0f};
    std::atomic<bool> driven{false};
    effects::GainReductionTrace* gainReductionTrace = nullptr;
    std::int64_t traceContentLatency = 0;
};

}  // namespace riffra
