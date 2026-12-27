#pragma once

#include <array>
#include <cstddef>
#include <cstdint>

namespace riffra::effects {

/// Linear-phase filters that run a nonlinear stage at up to eight times 48 kHz.
///
/// The first change doubles the rate with a sharp edge at half the sample
/// rate; the second raises the doubled rate, where a wide transition is enough.
class Oversampler final {
    /// Delay of the filters that double the rate, in samples.
    static constexpr int kSharpDelay = 32;
    /// Delay of the filters above the doubled rate, in samples of that rate.
    static constexpr int kWideDelay = 8;
    static constexpr std::size_t kSharpLength = 2 * static_cast<std::size_t>(kSharpDelay) + 1;
    static constexpr std::size_t kWideLength = 2 * static_cast<std::size_t>(kWideDelay) + 1;
    static constexpr std::size_t kMaxSharpFactor = 2;
    static constexpr std::size_t kMaxWideFactor = 4;

    /// Consecutive filter taps, starting `first` samples behind the newest input.
    template <std::size_t MaxLength>
    struct Response final {
        enum class Kind : std::uint8_t { direct, symmetric, general };

        [[nodiscard]] double convolve(const double* const history) const noexcept {
            const auto* const samples = history + first;
            if (kind == Kind::direct) return samples[0] * taps[0];
            if (kind == Kind::symmetric) {
                const auto half = count / 2;
                const auto last = count - 1;
                auto s0 = 0.0;
                auto s1 = 0.0;
                auto s2 = 0.0;
                auto s3 = 0.0;
                std::size_t index = 0;
                for (; index + 4 <= half; index += 4) {
                    s0 += (samples[index] + samples[last - index]) * taps[index];
                    s1 += (samples[index + 1] + samples[last - (index + 1)]) * taps[index + 1];
                    s2 += (samples[index + 2] + samples[last - (index + 2)]) * taps[index + 2];
                    s3 += (samples[index + 3] + samples[last - (index + 3)]) * taps[index + 3];
                }
                auto sum = (s0 + s1) + (s2 + s3);
                for (; index < half; ++index)
                    sum += (samples[index] + samples[last - index]) * taps[index];
                return sum;
            }
            auto s0 = 0.0;
            auto s1 = 0.0;
            auto s2 = 0.0;
            auto s3 = 0.0;
            std::size_t index = 0;
            for (; index + 4 <= count; index += 4) {
                s0 += samples[index] * taps[index];
                s1 += samples[index + 1] * taps[index + 1];
                s2 += samples[index + 2] * taps[index + 2];
                s3 += samples[index + 3] * taps[index + 3];
            }
            auto sum = (s0 + s1) + (s2 + s3);
            for (; index < count; ++index) sum += samples[index] * taps[index];
            return sum;
        }

        Kind kind = Kind::direct;
        std::size_t first = 0;
        std::size_t count = 0;
        std::array<double, MaxLength> taps{};
    };

    /// Filters of one rate change, with one response per position of the
    /// higher rate.
    template <std::size_t MaxFactor, std::size_t Length>
    struct RateFilter final {
        /// `lead` moves the responses of `down` ahead, in higher-rate samples.
        void prepare(std::size_t rateFactor, int delay, double lead) noexcept;

        std::array<Response<Length>, MaxFactor> up{};
        std::array<Response<Length>, MaxFactor> down{};
        std::size_t factor = 0;
    };

    /// One rate change of one channel.
    template <std::size_t MaxFactor, std::size_t Length>
    class RateStage final {
    public:
        void clear() noexcept;
        /// Applies `inner` to every higher-rate sample `input` turns into and
        /// returns the result at the lower rate.
        template <typename Inner>
        [[nodiscard]] double process(const RateFilter<MaxFactor, Length>& filter,
                                     const double input, const Inner& inner) noexcept {
            newest = newest == 0 ? Length - 1 : newest - 1;
            if (input != 0.0) {
                upHistory[newest] = upHistory[newest + Length] = input;
                upActive = Length;
            } else if (upActive > 0) {
                upHistory[newest] = upHistory[newest + Length] = 0.0;
                --upActive;
            }
            const auto* const upWindow = upHistory.data() + newest;
            auto sum = 0.0;
            for (std::size_t position = 0; position < filter.factor; ++position) {
                const auto raised = upActive > 0 ? filter.up[position].convolve(upWindow) : 0.0;
                const auto value = inner(position, raised);
                auto& active = downActive[position];
                auto& history = downHistory[position];
                if (value != 0.0) {
                    history[newest] = history[newest + Length] = value;
                    active = Length;
                    sum += filter.down[position].convolve(history.data() + newest);
                } else if (active > 0) {
                    history[newest] = history[newest + Length] = 0.0;
                    --active;
                    if (active > 0) sum += filter.down[position].convolve(history.data() + newest);
                }
            }
            return sum;
        }

    private:
        std::array<double, 2 * Length> upHistory{};
        std::array<std::array<double, 2 * Length>, MaxFactor> downHistory{};
        std::array<std::size_t, MaxFactor> downActive{};
        std::size_t upActive = 0;
        std::size_t newest = 0;
    };

public:
    /// Delay of the result behind the input, in samples.
    static constexpr int kDelay = 2 * kSharpDelay + kWideDelay;
    /// Most positions one input sample turns into.
    static constexpr std::size_t kMaximumFactor = kMaxSharpFactor * kMaxWideFactor;

    /// Filter state of one channel.
    class Channel final {
    public:
        void prepare(const Oversampler& oversampler) noexcept;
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
            const auto steps = oversampler.wide.factor;
            return sharpStage.process(
                oversampler.sharp, input, [&](const std::size_t half, const double doubled) {
                    return wideStage.process(oversampler.wide, doubled,
                                             [&](const std::size_t step, const double value) {
                                                 return shape(half * steps + step, value);
                                             });
                });
        }

    private:
        RateStage<kMaxSharpFactor, kSharpLength> sharpStage;
        RateStage<kMaxWideFactor, kWideLength> wideStage;
    };

    /// `lead` moves the result ahead, in samples of the raised rate.
    void prepare(double sampleRate, double lead = 0.0) noexcept;

    /// Positions one input sample turns into.
    [[nodiscard]] std::size_t factor() const noexcept { return sharp.factor * wide.factor; }

private:
    RateFilter<kMaxSharpFactor, kSharpLength> sharp;
    RateFilter<kMaxWideFactor, kWideLength> wide;
};

}  // namespace riffra::effects
