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

/// Largest magnitude of one channel read through the 48th-order Hann-windowed
/// sinc of the loudness meter.
double truePeak(const std::vector<float>& samples, const double sampleRate) {
    constexpr int kOrder = 48;
    const auto factor = sampleRate < 96'000.0 ? 4 : sampleRate < 192'000.0 ? 2 : 1;
    std::array<double, kOrder> filter{};
    for (auto index = 0; index < kOrder; ++index) {
        const auto angle = std::numbers::pi * static_cast<double>(index - kOrder / 2) /
                           static_cast<double>(factor);
        filter[static_cast<std::size_t>(index)] =
            0.5 * (1.0 - std::cos(2.0 * std::numbers::pi * index / kOrder)) *
            (index == kOrder / 2 ? 1.0 : std::sin(angle) / angle);
    }
    auto peak = test::peakBetween(samples, 0, samples.size());
    const auto taps = kOrder / factor;
    for (auto newest = taps; newest < static_cast<int>(samples.size()); ++newest) {
        for (auto phase = 1; phase < factor; ++phase) {
            auto value = 0.0;
            for (auto tap = 0; tap < taps; ++tap)
                value += filter[static_cast<std::size_t>(tap * factor + phase)] *
                         static_cast<double>(samples[static_cast<std::size_t>(newest - tap)]);
            peak = std::max(peak, std::abs(value));
        }
    }
    return peak;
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
            {"white noise", test::whiteNoise(size, 1.0, 7U)},
            {"alternating bursts", signal(size,
                                          [](const std::size_t index) {
                                              if (index % 700 >= 24) return 0.0;
                                              return index % 2 == 0 ? 1.0 : -1.0;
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
            const auto peakDb = test::decibels(truePeak(output.left, sampleRate));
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
