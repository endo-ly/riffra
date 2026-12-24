#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <span>
#include <vector>

#include "InternalDspPrimitives.h"
#include "InternalEffectProcessor.h"
#include "TruePeakDetector.h"

namespace riffra::effects {

/// Look-ahead true-peak limiter.
///
/// Boost → stereo-linked peak of the samples and the interpolated values
/// between them → smallest gain of the look-ahead window → instant attack and
/// exponential release → moving average → gain on the delayed input. The audio
/// path itself is never interpolated, so input below the ceiling is only
/// delayed.
class LimiterProcessor final : public InternalEffectProcessor {
public:
    void prepare(double sampleRate, int maximumBlockSize) override;
    void setParameterValues(std::span<const double> values,
                            std::uint32_t immediateMask) noexcept override;
    void process(const InternalEffectBlock& block) noexcept override;
    void advanceSilence(int numSamples) noexcept override;
    void reset() noexcept override;
    [[nodiscard]] int latencySamples() const noexcept override { return latency; }
    [[nodiscard]] int tailSamples() const noexcept override { return latency; }
    [[nodiscard]] bool hasPendingActivity() const noexcept override { return signalTail.pending(); }
    [[nodiscard]] InternalGainReduction consumeGainReduction() noexcept override;

private:
    void beginSegment(int samples) noexcept;
    void clearLine() noexcept;
    /// Line slot of the frame written `distance` frames before the newest one.
    [[nodiscard]] std::size_t frameIndex(int distance) const noexcept;
    /// Advances the gain by one frame whose level exceeds the ceiling by the
    /// factor `overshoot`; 1 stands for a level the ceiling admits.
    [[nodiscard]] double followGain(double overshoot) noexcept;

    double sampleRate = 48000.0;
    int latency = 0;
    ParameterSmoother boostDb;
    ParameterSmoother ceilingDb;
    ParameterSmoother releaseMs;
    SegmentRamp boostGain;
    SegmentRamp ceilingGain;
    double release = 0.0;
    std::array<std::vector<double>, 2> line;
    int newestFrame = 0;
    SignalTail signalTail;
    TruePeakDetector detector;
    PeakHold overshootHold;
    double envelope = 1.0;
    MovingAverage gainAverage;
    GainReductionMeter reductionMeter;
};

}  // namespace riffra::effects
