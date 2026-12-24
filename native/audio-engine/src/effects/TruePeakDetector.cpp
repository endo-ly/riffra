#include "TruePeakDetector.h"

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <numbers>

namespace riffra::effects {
namespace {

/// Positions evaluated per sample.
[[nodiscard]] int oversamplingFactor(const double sampleRate) noexcept {
    if (sampleRate < 96'000.0) return 8;
    if (sampleRate < 192'000.0) return 4;
    return 2;
}

}  // namespace

void TruePeakDetector::prepare(const double sampleRate) {
    const auto factor = oversamplingFactor(sampleRate);
    interpolation.resize(static_cast<std::size_t>(factor) - 1);
    for (std::size_t phase = 0; phase < interpolation.size(); ++phase) {
        auto& taps = interpolation[phase];
        auto sum = 0.0;
        for (auto tap = 0; tap < kTaps; ++tap) {
            const auto distance = tap - kDelay + static_cast<double>(phase + 1) / factor;
            const auto window = 0.5 * (1.0 + std::cos(std::numbers::pi * distance / kDelay));
            const auto angle = std::numbers::pi * distance;
            taps[static_cast<std::size_t>(tap)] = window * std::sin(angle) / angle;
            sum += taps[static_cast<std::size_t>(tap)];
        }
        for (auto& coefficient : taps) coefficient /= sum;
    }
    reset();
}

void TruePeakDetector::reset() noexcept {
    recent = {};
    newest = 0;
    previousInterpolatedPeak = 0.0;
}

double TruePeakDetector::interpolatedPeak() const noexcept {
    auto peak = 0.0;
    for (const auto& channel : recent) {
        const auto* const samples = channel.data() + newest;
        for (const auto& taps : interpolation) {
            auto value = 0.0;
            for (auto tap = 0; tap < kTaps; ++tap)
                value += taps[static_cast<std::size_t>(tap)] * samples[tap];
            peak = std::max(peak, std::abs(value));
        }
    }
    return peak;
}

double TruePeakDetector::process(const double left, const double right) noexcept {
    newest = newest == 0 ? kTaps - 1 : newest - 1;
    const auto slot = static_cast<std::size_t>(newest);
    recent[0][slot] = recent[0][slot + kTaps] = left;
    recent[1][slot] = recent[1][slot + kTaps] = right;
    const auto measured = slot + kDelay;
    const auto next = interpolatedPeak();
    const auto peak = std::max({std::abs(recent[0][measured]), std::abs(recent[1][measured]),
                                previousInterpolatedPeak, next});
    previousInterpolatedPeak = next;
    return peak;
}

}  // namespace riffra::effects
