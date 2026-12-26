#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <span>

#include "InternalDspPrimitives.h"
#include "InternalEffectProcessor.h"

namespace riffra::effects {

/// Largest stage count the catalog offers.
inline constexpr std::size_t kMaximumPhaserStages =
    static_cast<std::size_t>(phaserStagesChoiceValues.back());

/// Swept all pass phaser with up to twelve stages.
///
/// Every channel runs the full cascade so a stage switch always crossfades
/// between two settled taps. The all pass centre follows a tempo-synced
/// oscillator in the logarithmic frequency domain, and a 5 ms ramp in that
/// domain smooths the snap a seek or a sync switch produces.
class PhaserProcessor final : public InternalEffectProcessor {
public:
    void prepare(double sampleRate, int maximumBlockSize) override;
    void setParameterValues(std::span<const double> values,
                            std::uint32_t immediateMask) noexcept override;
    void process(const InternalEffectBlock& block) noexcept override;
    void advanceSilence(int numSamples) noexcept override;
    void reset() noexcept override;
    [[nodiscard]] int latencySamples() const noexcept override { return 0; }
    [[nodiscard]] int tailSamples() const noexcept override { return tail; }

private:
    void beginSegment(const EffectTransport& transport, int samples) noexcept;
    void adoptStages(std::size_t stages) noexcept;

    double sampleRate = 48'000.0;
    int tail = 0;
    int rampLength = 1;
    double logMinimumHz = 0.0;
    double logMaximumHz = 0.0;
    ParameterSmoother rateHz;
    ParameterSmoother centerHz;
    ParameterSmoother depth;
    ParameterSmoother feedback;
    ParameterSmoother stereoPhaseDegrees;
    ParameterSmoother mix;
    TempoSyncedLfo lfo;
    std::array<std::array<OnePoleAllpass, kMaximumPhaserStages>, 2> allpasses;
    std::array<double, 2> feedbackInput{};
    std::array<double, 2> logFrequency{};
    std::array<double, 2> rampStart{};
    std::array<int, 2> rampRemaining{};
    /// All pass coefficient of the latest logarithmic frequency.
    LatestResult<> allpassCoefficient;
    Crossfade stageFade;
    SegmentRamp logCenter;
    SegmentRamp sweepAmount;
    SegmentRamp feedbackAmount;
    SegmentRamp mixAmount;
    OutputTrim output;
    std::size_t stageTarget = 0;
    std::size_t activeStages = 0;
    std::size_t outgoingStages = 0;
    bool syncTarget = false;
    std::size_t divisionTarget = 0;
    /// Whether the oscillator already follows the transport.
    bool lfoInitialized = false;
};

}  // namespace riffra::effects
