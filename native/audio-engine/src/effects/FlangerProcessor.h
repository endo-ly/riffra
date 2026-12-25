#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <span>

#include "InternalDspPrimitives.h"
#include "InternalEffectProcessor.h"

namespace riffra::effects {

/// Tempo-synced flanger built on a very short fractional delay.
///
/// The oscillator modulates the read distance exponentially, two taps crossfade
/// across a phase snap, and a DC blocker keeps the bipolar feedback from
/// charging the line.
class FlangerProcessor final : public InternalEffectProcessor {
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
    void switchTap() noexcept;

    double sampleRate = 48'000.0;
    int tail = 0;
    ParameterSmoother rateHz;
    ParameterSmoother delayMs;
    ParameterSmoother depth;
    ParameterSmoother feedback;
    ParameterSmoother stereoPhaseDegrees;
    ParameterSmoother mix;
    TempoSyncedLfo lfo;
    FractionalDelayLine line;
    std::array<DcBlocker, 2> dcBlockers;
    Crossfade tapFade;
    /// Read distance of the modulated tap of the current sample, in samples.
    std::array<double, 2> tapSamples{};
    /// Read distance the outgoing tap is frozen at, in samples.
    std::array<double, 2> outgoingSamples{};
    /// Base delay in octaves of one millisecond.
    SegmentRamp log2BaseMs;
    /// Modulated delay in milliseconds of the latest exponent.
    LatestResult<> modulatedMs;
    SegmentRamp depthAmount;
    SegmentRamp feedbackAmount;
    SegmentRamp mixAmount;
    OutputTrim output;
    bool syncTarget = false;
    std::size_t divisionTarget = 0;
    /// Whether the oscillator already follows the transport.
    bool lfoInitialized = false;
};

}  // namespace riffra::effects
