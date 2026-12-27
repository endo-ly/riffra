#include "Oversampler.h"

#include <cmath>
#include <numbers>

namespace riffra::effects {
namespace {

/// Factor that follows the doubled rate, up to eight times 48 kHz in total.
[[nodiscard]] std::size_t wideFactor(const double sampleRate) noexcept {
    if (sampleRate < 96'000.0) return 4;
    if (sampleRate < 192'000.0) return 2;
    return 1;
}

/// Low-pass at half the rate, `distance` samples from the centre of a filter
/// that reaches `delay` samples to both sides.
[[nodiscard]] double lowPassResponse(const double distance, const int delay) noexcept {
    const auto magnitude = std::abs(distance);
    if (magnitude == 0.0) return 1.0;
    if (magnitude >= delay) return 0.0;
    const auto turn = std::numbers::pi * magnitude / delay;
    const auto window = 0.35875 + 0.48829 * std::cos(turn) + 0.14128 * std::cos(2.0 * turn) +
                        0.01168 * std::cos(3.0 * turn);
    const auto angle = std::numbers::pi * magnitude;
    return window * std::sin(angle) / angle;
}

}  // namespace

template <std::size_t MaxFactor, std::size_t Length>
void Oversampler::RateFilter<MaxFactor, Length>::prepare(const std::size_t rateFactor,
                                                         const int delay,
                                                         const double lead) noexcept {
    factor = rateFactor;
    const auto positions = static_cast<double>(rateFactor);
    const auto response = [&](const double offset, const double scale) {
        Response<Length> result;
        // An offset of zero reads the input itself.
        if (offset == 0.0) {
            result.kind = Response<Length>::Kind::direct;
            result.first = static_cast<std::size_t>(delay);
            result.count = 1;
            result.taps[0] = scale;
            return result;
        }
        std::array<double, Length> raw{};
        for (std::size_t index = 0; index < Length; ++index)
            raw[index] =
                scale * lowPassResponse(static_cast<double>(index) - delay + offset, delay);
        std::size_t first = 0;
        std::size_t end = Length;
        while (first < end && raw[first] == 0.0) ++first;
        while (end > first && raw[end - 1] == 0.0) --end;
        result.first = first;
        result.count = end - first;
        for (std::size_t index = 0; index < result.count; ++index)
            result.taps[index] = raw[first + index];
        if (result.count == 1) {
            result.kind = Response<Length>::Kind::direct;
        } else if (result.count > 1 && result.count % 2 == 0) {
            bool symmetric = true;
            const auto half = result.count / 2;
            for (std::size_t index = 0; index < half; ++index) {
                if (result.taps[index] != result.taps[result.count - 1 - index]) {
                    symmetric = false;
                    break;
                }
            }
            result.kind =
                symmetric ? Response<Length>::Kind::symmetric : Response<Length>::Kind::general;
        } else {
            result.kind = Response<Length>::Kind::general;
        }
        return result;
    };
    for (std::size_t position = 0; position < rateFactor; ++position) {
        const auto offset = static_cast<double>(position);
        up[position] = response(offset / positions, 1.0);
        down[position] = response((lead - offset) / positions, 1.0 / positions);
    }
}

template <std::size_t MaxFactor, std::size_t Length>
void Oversampler::RateStage<MaxFactor, Length>::clear() noexcept {
    upHistory.fill(0.0);
    for (auto& history : downHistory) history.fill(0.0);
    downActive.fill(0);
    upActive = 0;
    newest = 0;
}

void Oversampler::Channel::prepare(const Oversampler&) noexcept { clear(); }

void Oversampler::Channel::clear() noexcept {
    sharpStage.clear();
    wideStage.clear();
}

void Oversampler::prepare(const double sampleRate, const double lead) noexcept {
    sharp.prepare(2, kSharpDelay, 0.0);
    wide.prepare(wideFactor(sampleRate), kWideDelay, lead);
}

}  // namespace riffra::effects
