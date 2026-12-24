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
    [[nodiscard]] bool hasPendingActivity() const noexcept override { return pendingSamples > 0; }

private:
    /// Consecutive filter taps, starting `first` samples after the input.
    struct Response final {
        std::size_t first = 0;
        std::vector<double> taps;
    };

    /// Output of a filter that adds the response of each input to the samples
    /// it reaches.
    class ResponseSum final {
    public:
        void prepare(std::size_t responseLength);
        void clear() noexcept;
        void add(const Response& response, double scale) noexcept;
        /// Returns the oldest value and drops it.
        [[nodiscard]] double take() noexcept;

    private:
        std::vector<double> sums;
        std::size_t length = 0;
        std::size_t head = 0;
    };

    /// Linear-phase filters of one rate change, with one response per position
    /// of the higher rate.
    struct RateFilter final {
        /// `lead` moves the responses of `down` ahead, in higher-rate samples.
        void prepare(std::size_t factor, int delay, double lead);

        std::vector<Response> up;
        std::vector<Response> down;
        std::size_t length = 0;
    };

    /// One rate change of one channel.
    class RateStage final {
    public:
        void prepare(const RateFilter& filter);
        void clear() noexcept;
        /// Applies `inner` to every higher-rate sample `input` turns into and
        /// returns the result at the lower rate.
        template <typename Inner>
        [[nodiscard]] double process(const RateFilter& filter, double input,
                                     const Inner& inner) noexcept;

    private:
        std::vector<ResponseSum> raised;
        ResponseSum lowered;
    };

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
        void prepare(const RateFilter& sharp, const RateFilter& wide, int lookahead);
        void clear() noexcept;
        /// Band-limited part of the driven input above full scale.
        [[nodiscard]] double overshoot(double driven, const RateFilter& sharp,
                                       const RateFilter& wide) noexcept;

        RateStage sharpStage;
        RateStage wideStage;
        double previous = 0.0;
        SampleDelay input;
        SampleDelay clipped;
        SampleDelay removed;
    };

    void updateGains(int samples) noexcept;
    void clearSignal() noexcept;

    int latency = 0;
    int pendingSamples = 0;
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
    /// Doubles the rate with the edge at half the sample rate.
    RateFilter sharpFilter;
    /// Raises the doubled rate, where a wide transition is enough.
    RateFilter wideFilter;
    std::array<Channel, 2> channels;
    TruePeakDetector detector;
    PeakHold peakHold;
    std::array<MovingAverage, 2> gainAverages;
};

}  // namespace riffra::effects
