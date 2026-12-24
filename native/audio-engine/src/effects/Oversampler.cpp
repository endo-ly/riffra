#include "Oversampler.h"

#include <algorithm>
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
    if (distance == 0.0) return 1.0;
    if (std::abs(distance) >= delay) return 0.0;
    const auto turn = std::numbers::pi * distance / delay;
    const auto window = 0.35875 + 0.48829 * std::cos(turn) + 0.14128 * std::cos(2.0 * turn) +
                        0.01168 * std::cos(3.0 * turn);
    const auto angle = std::numbers::pi * distance;
    return window * std::sin(angle) / angle;
}

}  // namespace

void Oversampler::RateFilter::prepare(const std::size_t factor, const int delay,
                                      const double lead) {
    const auto positions = static_cast<double>(factor);
    length = 2 * static_cast<std::size_t>(delay) + 1;
    const auto response = [&](const double offset, const double scale) {
        // An offset of zero reads the input itself.
        if (offset == 0.0) return Response{static_cast<std::size_t>(delay), {scale}};
        Response result{0, std::vector<double>(length)};
        for (std::size_t index = 0; index < length; ++index)
            result.taps[index] =
                scale * lowPassResponse(static_cast<double>(index) - delay + offset, delay);
        return result;
    };
    up.clear();
    down.clear();
    for (std::size_t position = 0; position < factor; ++position) {
        const auto offset = static_cast<double>(position);
        up.push_back(response(offset / positions, 1.0));
        down.push_back(response((lead - offset) / positions, 1.0 / positions));
    }
}

void Oversampler::ResponseSum::prepare(const std::size_t responseLength) {
    length = responseLength;
    sums.resize(4 * responseLength);
    clear();
}

void Oversampler::ResponseSum::clear() noexcept {
    std::fill(sums.begin(), sums.end(), 0.0);
    head = 0;
}

void Oversampler::ResponseSum::add(const Response& response, const double scale) noexcept {
    auto* const reached = sums.data() + head + response.first;
    const auto* const taps = response.taps.data();
    const auto count = response.taps.size();
    for (std::size_t index = 0; index < count; ++index) reached[index] += scale * taps[index];
}

double Oversampler::ResponseSum::take() noexcept {
    const auto oldest = sums[head++];
    if (head + length > sums.size()) {
        const auto kept =
            std::copy(sums.begin() + static_cast<std::ptrdiff_t>(head), sums.end(), sums.begin());
        std::fill(kept, sums.end(), 0.0);
        head = 0;
    }
    return oldest;
}

void Oversampler::RateStage::prepare(const RateFilter& filter) {
    raised.resize(filter.up.size());
    for (auto& position : raised) position.prepare(filter.length);
    lowered.prepare(filter.length);
}

void Oversampler::RateStage::clear() noexcept {
    for (auto& position : raised) position.clear();
    lowered.clear();
}

void Oversampler::Channel::prepare(const Oversampler& oversampler) {
    sharpStage.prepare(oversampler.sharp);
    wideStage.prepare(oversampler.wide);
}

void Oversampler::Channel::clear() noexcept {
    sharpStage.clear();
    wideStage.clear();
}

void Oversampler::prepare(const double sampleRate, const double lead) {
    sharp.prepare(2, kSharpDelay, 0.0);
    wide.prepare(wideFactor(sampleRate), kWideDelay, lead);
}

}  // namespace riffra::effects
