#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <span>
#include <vector>

#include "InternalDspPrimitives.h"
#include "InternalEffectProcessor.h"
#include "Oversampler.h"
#include "TruePeakDetector.h"

namespace riffra::effects {

/// Oversampled hard clipper.
///
/// Drive → part above full scale, taken between the samples and band-limited →
/// delayed input minus that part → short look-ahead gain that holds the
/// ceiling. Only the removed part passes the oversampling filters, so input
/// that never clips is only delayed.
class ClipperProcessor final : public InternalEffectProcessor {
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

private:
    /// Fixed delay of a whole number of samples.
    class SampleDelay final {
    public:
        void prepare(int samples);
        void clear() noexcept;
        [[nodiscard]] double process(double input) noexcept;

    private:
        std::vector<double> buffer;
        std::size_t index = 0;
    };

    struct Channel final {
        void prepare(const Oversampler& oversampler, int lookahead);
        void clear() noexcept;
        /// Band-limited part of the driven input above full scale.
        [[nodiscard]] double overshoot(double driven, const Oversampler& oversampler) noexcept;

        Oversampler::Channel stage;
        double previous = 0.0;
        SampleDelay input;
        SampleDelay clipped;
        SampleDelay removed;
    };

    void updateGains(int samples) noexcept;
    void clearSignal() noexcept;

    int latency = 0;
    SignalTail signalTail;
    ParameterSmoother driveDb;
    ParameterSmoother ceilingDb;
    ParameterSmoother gainMatch;
    ParameterSmoother overshootShare;
    ParameterSmoother mix;
    SegmentRamp driveGain;
    SegmentRamp clippedGain;
    SegmentRamp overshootGain;
    SegmentRamp mixAmount;
    OutputTrim output;
    Oversampler oversampler;
    std::array<Channel, 2> channels;
    TruePeakDetector detector;
    PeakHold peakHold;
    std::array<MovingAverage, 2> gainAverages;
};

}  // namespace riffra::effects
