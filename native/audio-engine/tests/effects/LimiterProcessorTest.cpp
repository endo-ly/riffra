#include <gtest/gtest.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <numbers>
#include <utility>
#include <vector>

#include "effects/InternalEffectTestSupport.h"

namespace riffra::effects {
namespace {

using test::StereoBuffer;

constexpr double kSampleRate = 48'000.0;
constexpr int kMaximumBlockSize = 512;

const auto kType = test::effectType(InternalEffectKind::limiter);

/// Largest magnitude of one channel between its samples, read at 16 positions
/// per sample through a sinc four times as long as the one of the limiter.
double truePeak(const std::vector<float>& samples) {
    constexpr int kPhases = 16;
    constexpr int kHalfTaps = 64;
    static const auto filter = [] {
        std::array<std::array<double, 2 * kHalfTaps>, kPhases> taps{};
        for (auto phase = 1; phase < kPhases; ++phase) {
            for (auto tap = 0; tap < 2 * kHalfTaps; ++tap) {
                const auto distance = tap - kHalfTaps + static_cast<double>(phase) / kPhases;
                const auto edge = distance / kHalfTaps;
                const auto angle = std::numbers::pi * distance;
                taps[static_cast<std::size_t>(phase)][static_cast<std::size_t>(tap)] =
                    0.5 * (1.0 + std::cos(std::numbers::pi * edge)) * std::sin(angle) / angle;
            }
        }
        return taps;
    }();
    auto peak = test::peakBetween(samples, 0, samples.size());
    for (auto newest = std::size_t{2 * kHalfTaps}; newest < samples.size(); ++newest) {
        // Only a loud neighbourhood can carry the largest peak.
        const auto centre = newest - kHalfTaps;
        if (test::peakBetween(samples, centre - 3, centre + 4) < 0.7 * peak) continue;
        for (const auto& taps : filter) {
            auto value = 0.0;
            for (std::size_t tap = 0; tap < taps.size(); ++tap)
                value += taps[tap] * static_cast<double>(samples[newest - tap]);
            peak = std::max(peak, std::abs(value));
        }
    }
    return peak;
}

/// White noise without the content above the audible band.
StereoBuffer audibleNoise(const std::size_t size, const double sampleRate) {
    auto noise = test::whiteNoise(size, 1.0, 7U);
    for (auto* channel : {&noise.left, &noise.right})
        for (auto pass = 0; pass < 3; ++pass) test::applyLowPass(*channel, sampleRate, 18'000.0);
    return noise;
}

/// Signal whose two channels carry `sampleAt(index)`.
template <typename Function>
StereoBuffer signal(const std::size_t size, const Function& sampleAt) {
    StereoBuffer buffer(size);
    for (std::size_t index = 0; index < size; ++index)
        buffer.left[index] = buffer.right[index] = static_cast<float>(sampleAt(index));
    return buffer;
}

TEST(LimiterProcessorTest, KeepsTheTruePeakBelowTheCeiling) {
    constexpr double kCeilingDb = -1.0;
    for (const auto sampleRate : {44'100.0, 48'000.0, 96'000.0, 192'000.0}) {
        // Arrange
        const auto size = static_cast<std::size_t>(0.15 * sampleRate);
        const std::vector<std::pair<const char*, StereoBuffer>> signals{
            {"quarter-rate sine between the samples",
             signal(size,
                    [](const std::size_t index) {
                        return std::sin(std::numbers::pi * (0.5 * index + 0.25));
                    })},
            {"audible noise", audibleNoise(size, sampleRate)},
            {"quarter-rate bursts", signal(size,
                                           [](const std::size_t index) {
                                               if (index % 700 >= 24) return 0.0;
                                               return std::sin(std::numbers::pi *
                                                               (0.5 * index + 0.25));
                                           })},
            {"square wave",
             signal(size, [](const std::size_t index) { return index % 96 < 48 ? 1.0 : -1.0; })},
        };
        for (const auto& [name, input] : signals) {
            SCOPED_TRACE(sampleRate);
            SCOPED_TRACE(name);
            auto limiter = test::makeRuntime(
                kType, sampleRate, kMaximumBlockSize,
                test::valuesWith(
                    kType, {{"boost_db", 12.0}, {"ceiling_db", kCeilingDb}, {"release_ms", 10.0}}));

            // Act
            const auto output = test::render(*limiter, input, 512);

            // Assert
            const auto peakDb = test::decibels(truePeak(output.left));
            EXPECT_LE(peakDb, kCeilingDb);
            EXPECT_GT(peakDb, kCeilingDb - 1.0);
        }
    }
}

TEST(LimiterProcessorTest, OnlyDelaysInputBelowTheCeiling) {
    // Arrange: a limited burst precedes the quiet part, so its gain has to
    // return to unity.
    constexpr std::size_t kQuietBegin = 4'800;
    constexpr std::size_t kSettledBegin = 28'800;
    auto input = test::whiteNoise(48'000, 0.25, 21U);
    for (std::size_t index = 0; index < kQuietBegin; ++index) input.left[index] *= 16.0f;
    auto limiter = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                     test::valuesWith(kType, {{"release_ms", 10.0}}));
    const auto latency = static_cast<std::size_t>(limiter->latencySamples());

    // Act
    const auto output = test::render(*limiter, input, 512);

    // Assert
    EXPECT_LT(output.peak(), 1.0f);
    for (auto index = kSettledBegin; index < input.size(); ++index) {
        ASSERT_EQ(output.left[index], input.left[index - latency]) << index;
        ASSERT_EQ(output.right[index], input.right[index - latency]) << index;
    }
}

TEST(LimiterProcessorTest, KeepsTheBalanceOfBothChannels) {
    // Arrange
    auto input = test::whiteNoise(9'600, 1.0, 3U);
    for (std::size_t index = 0; index < input.size(); ++index)
        input.right[index] = 0.25f * input.left[index];
    auto limiter = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                     test::valuesWith(kType, {{"boost_db", 12.0}}));

    // Act
    const auto output = test::render(*limiter, input, 512);

    // Assert
    for (std::size_t index = 0; index < output.size(); ++index)
        ASSERT_NEAR(output.right[index], 0.25f * output.left[index], 1.0e-7f) << index;
}

}  // namespace
}  // namespace riffra::effects
