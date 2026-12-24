#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <span>
#include <vector>

#include "InternalDspPrimitives.h"
#include "InternalEffectProcessor.h"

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
    [[nodiscard]] bool hasPendingActivity() const noexcept override { return pendingSamples > 0; }
    [[nodiscard]] InternalGainReduction consumeGainReduction() noexcept override;

private:
    /// Interpolation filter length per position between two samples.
    static constexpr int kInterpolationTaps = 32;
    /// Largest number of positions evaluated between two samples.
    static constexpr int kMaximumInterpolatedPhases = 7;
    /// Delay of the interpolated values behind the newest frame.
    static constexpr int kInterpolationDelay = kInterpolationTaps / 2;

    /// Mean of the most recent gains. The running sum is replaced by a freshly
    /// accumulated one on every lap, so rounding never builds up.
    class MovingAverage final {
    public:
        void prepare(int windowSamples);
        /// Fills the window with unity gain.
        void reset() noexcept;
        [[nodiscard]] double process(double input) noexcept;

    private:
        std::vector<double> recent;
        std::size_t index = 0;
        double sum = 0.0;
        double lapSum = 0.0;
    };

    void beginSegment(int samples) noexcept;
    void clearLine() noexcept;
    /// Line slot of the frame written `distance` frames before the newest one.
    [[nodiscard]] std::size_t frameIndex(int distance) const noexcept;
    /// Larger magnitude of both channels in one frame.
    [[nodiscard]] double linkedPeakAt(int distance) const noexcept;
    /// Linked peak between the frames `kInterpolationDelay` and
    /// `kInterpolationDelay - 1` before the newest one.
    [[nodiscard]] double interpolatedPeak() const noexcept;
    /// Advances the gain by one frame whose level exceeds the ceiling by the
    /// factor `overshoot`; 1 stands for a level the ceiling admits.
    [[nodiscard]] double followGain(double overshoot) noexcept;

    double sampleRate = 48000.0;
    int latency = 0;
    int interpolatedPhases = 0;
    std::array<std::array<double, kInterpolationTaps>, kMaximumInterpolatedPhases> interpolation{};
    ParameterSmoother boostDb;
    ParameterSmoother ceilingDb;
    ParameterSmoother releaseMs;
    SegmentRamp boostGain;
    SegmentRamp ceilingGain;
    double release = 0.0;
    std::array<std::vector<double>, 2> line;
    int newestFrame = 0;
    int pendingSamples = 0;
    double previousInterpolatedPeak = 0.0;
    PeakHold overshootHold;
    double envelope = 1.0;
    MovingAverage gainAverage;
    GainReductionMeter reductionMeter;
};

}  // namespace riffra::effects
