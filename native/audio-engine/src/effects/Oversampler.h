#pragma once

#include <cstddef>
#include <vector>

namespace riffra::effects {

/// Linear-phase filters that run a nonlinear stage at up to eight times 48 kHz.
///
/// The first change doubles the rate with a sharp edge at half the sample
/// rate; the second raises the doubled rate, where a wide transition is enough.
class Oversampler final {
    /// Consecutive filter taps, starting `first` samples after the input.
    struct Response final {
        std::size_t first = 0;
        std::vector<double> taps;
    };

    /// Filters of one rate change, with one response per position of the
    /// higher rate.
    struct RateFilter final {
        /// `lead` moves the responses of `down` ahead, in higher-rate samples.
        void prepare(std::size_t factor, int delay, double lead);

        std::vector<Response> up;
        std::vector<Response> down;
        std::size_t length = 0;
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

    /// One rate change of one channel.
    class RateStage final {
    public:
        void prepare(const RateFilter& filter);
        void clear() noexcept;
        /// Applies `inner` to every higher-rate sample `input` turns into and
        /// returns the result at the lower rate.
        template <typename Inner>
        [[nodiscard]] double process(const RateFilter& filter, const double input,
                                     const Inner& inner) noexcept {
            for (std::size_t position = 0; position < raised.size(); ++position) {
                raised[position].add(filter.up[position], input);
                const auto value = inner(position, raised[position].take());
                if (value != 0.0) lowered.add(filter.down[position], value);
            }
            return lowered.take();
        }

    private:
        std::vector<ResponseSum> raised;
        ResponseSum lowered;
    };

    /// Delay of the filters that double the rate, in samples.
    static constexpr int kSharpDelay = 32;
    /// Delay of the filters above the doubled rate, in samples of that rate.
    static constexpr int kWideDelay = 8;

public:
    /// Delay of the result behind the input, in samples.
    static constexpr int kDelay = 2 * kSharpDelay + kWideDelay;
    /// Most positions one input sample turns into.
    static constexpr std::size_t kMaximumFactor = 8;

    /// Filter state of one channel.
    class Channel final {
    public:
        void prepare(const Oversampler& oversampler);
        void clear() noexcept;
        /// Calls `shape(position, value)` for every position `input` turns
        /// into, in time order, and returns the band-limited result.
        ///
        /// Calls with the same position lie one input sample apart, so a stage
        /// that keeps its state per position has the frequency response it has
        /// at the input rate.
        template <typename Shape>
        [[nodiscard]] double process(const Oversampler& oversampler, const double input,
                                     const Shape& shape) noexcept {
            const auto steps = oversampler.wide.up.size();
            return sharpStage.process(
                oversampler.sharp, input, [&](const std::size_t half, const double doubled) {
                    return wideStage.process(oversampler.wide, doubled,
                                             [&](const std::size_t step, const double value) {
                                                 return shape(half * steps + step, value);
                                             });
                });
        }

    private:
        RateStage sharpStage;
        RateStage wideStage;
    };

    /// `lead` moves the result ahead, in samples of the raised rate.
    void prepare(double sampleRate, double lead = 0.0);

    /// Positions one input sample turns into.
    [[nodiscard]] std::size_t factor() const noexcept { return sharp.up.size() * wide.up.size(); }

private:
    RateFilter sharp;
    RateFilter wide;
};

}  // namespace riffra::effects
