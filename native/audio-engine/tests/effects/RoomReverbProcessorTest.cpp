#include <gtest/gtest.h>

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <initializer_list>
#include <utility>
#include <vector>

#include "effects/InternalEffectTestSupport.h"

namespace riffra::effects {
namespace {

using test::StereoBuffer;

constexpr double kSampleRate = 48'000.0;
constexpr int kMaximumBlockSize = 512;

const auto kType = test::projectedType({InternalEffectKind::reverb, InternalEffectMode::room});

/// Fully wet output of `input` after the given parameter overrides.
StereoBuffer renderWet(const StereoBuffer& input, const double sampleRate,
                       const std::initializer_list<std::pair<const char*, double>> overrides) {
    auto values = test::valuesWith(kType, overrides);
    values[test::parameterIndex(kType, "mix")] = 100.0;
    auto effect = test::makeRuntime(kType, sampleRate, kMaximumBlockSize, values);
    return test::render(*effect, input, kMaximumBlockSize);
}

StereoBuffer impulseResponse(
    const double sampleRate, const double seconds,
    const std::initializer_list<std::pair<const char*, double>> overrides) {
    return renderWet(test::unitImpulse(static_cast<std::size_t>(seconds * sampleRate)), sampleRate,
                     overrides);
}

/// RT60 extrapolated from the 5 dB to 35 dB span of the backward-integrated
/// energy decay.
double reverberationSeconds(const std::vector<float>& response, const double sampleRate) {
    std::vector<double> remaining(response.size() + 1, 0.0);
    for (auto index = response.size(); index-- > 0;) {
        const auto value = static_cast<double>(response[index]);
        remaining[index] = remaining[index + 1] + value * value;
    }
    const auto reached = [&remaining](const double decibels) {
        const auto threshold = remaining.front() * std::pow(10.0, decibels / 10.0);
        return std::ranges::find_if(remaining,
                                    [threshold](const double value) { return value < threshold; }) -
               remaining.begin();
    };
    return 2.0 * static_cast<double>(reached(-35.0) - reached(-5.0)) / sampleRate;
}

/// Level of one channel between 200 Hz and 5 kHz after the first second, in dB.
double bandLevelDecibels(std::vector<float> samples, const double sampleRate) {
    test::applyHighPass(samples, sampleRate, 200.0);
    test::applyLowPass(samples, sampleRate, 5'000.0);
    return gainToDecibels(
        test::rootMeanSquare(samples, static_cast<std::size_t>(sampleRate), samples.size()));
}

TEST(RoomReverbProcessorTest, KeepsItsDecayAndLevelAcrossSampleRates) {
    const auto decaySeconds = [](const double sampleRate) {
        return reverberationSeconds(impulseResponse(sampleRate, 4.0, {{"decay", 50.0}}).left,
                                    sampleRate);
    };
    const auto wetGain = [](const double sampleRate) {
        const auto noise = test::whiteNoise(static_cast<std::size_t>(6.0 * sampleRate), 0.3, 7U);
        return bandLevelDecibels(renderWet(noise, sampleRate, {}).left, sampleRate) -
               bandLevelDecibels(noise.left, sampleRate);
    };

    EXPECT_NEAR(decaySeconds(96'000.0) / decaySeconds(48'000.0), 1.0, 0.05);
    EXPECT_NEAR(wetGain(96'000.0), wetGain(48'000.0), 0.5);
}

TEST(RoomReverbProcessorTest, LengthensTheTailWithDecay) {
    const auto dead = impulseResponse(kSampleRate, 4.0, {{"decay", 10.0}});
    const auto live = impulseResponse(kSampleRate, 4.0, {{"decay", 70.0}});

    EXPECT_GT(reverberationSeconds(live.left, kSampleRate),
              3.0 * reverberationSeconds(dead.left, kSampleRate));
}

TEST(RoomReverbProcessorTest, DarkensTheTailWithDamping) {
    // The share of the tail above 4 kHz, measured after the first half second.
    const auto brightness = [](const double damping) {
        auto tail = impulseResponse(kSampleRate, 2.0, {{"decay", 70.0}, {"damping", damping}}).left;
        const auto begin = static_cast<std::size_t>(0.5 * kSampleRate);
        const auto full = test::rootMeanSquare(tail, begin, tail.size());
        test::applyHighPass(tail, kSampleRate, 4'000.0);
        return gainToDecibels(test::rootMeanSquare(tail, begin, tail.size()) / full);
    };

    EXPECT_LT(brightness(100.0), brightness(0.0) - 12.0);
}

TEST(RoomReverbProcessorTest, StaysBoundedAtFullDecay) {
    const auto seconds = [](const double value) {
        return static_cast<std::size_t>(value * kSampleRate);
    };
    auto input = test::silence(seconds(12.0));
    test::place(test::whiteNoise(seconds(2.0), 0.5, 7U), input, 0);

    const auto output = renderWet(input, kSampleRate, {{"decay", 100.0}, {"damping", 0.0}});

    // Once the input stops the energy only falls.
    const auto early = test::rootMeanSquare(output.left, seconds(2.5), seconds(3.5));
    const auto late = test::rootMeanSquare(output.left, seconds(11.0), seconds(12.0));
    EXPECT_GT(early, 0.0);
    EXPECT_LT(late, 0.1 * early);
}

TEST(RoomReverbProcessorTest, CrossfadesToTheLatestDistance) {
    const auto valuesAt = [](const double distance) {
        return test::valuesWith(kType,
                                {{"distance", distance}, {"early_level", 100.0}, {"mix", 100.0}});
    };
    auto moved = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, valuesAt(40.0));
    auto settled = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, valuesAt(0.0));
    const auto tone = test::sine(48'000, kSampleRate, 200.0, 0.5);

    // The second change lands inside the exchange that the first one started.
    static_cast<void>(test::render(*moved, tone, 256));
    moved->applyPreviewValues(valuesAt(100.0));
    auto exchange = test::render(*moved, test::take(tone, 0, 1'920), 256);
    moved->applyPreviewValues(valuesAt(0.0));
    const auto remainder = test::render(*moved, test::take(tone, 1'920, 24'000), 256);
    exchange.left.insert(exchange.left.end(), remainder.left.begin(), remainder.left.end());
    static_cast<void>(test::render(*moved, test::silence(192'000), 256));

    EXPECT_LT(
        test::residualPeakAbove(exchange.left, kSampleRate, 4'000.0, 480, exchange.left.size()),
        1.0e-3);
    EXPECT_LT(test::maximumDifference(test::render(*moved, test::unitImpulse(4'096), 256),
                                      test::render(*settled, test::unitImpulse(4'096), 256)),
              1.0e-5);
}

TEST(RoomReverbProcessorTest, ReportsPendingActivityWhileTheTailSounds) {
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize);

    static_cast<void>(test::render(*effect, test::unitImpulse(4096), 256));
    EXPECT_TRUE(effect->hasPendingActivity());

    static_cast<void>(
        test::render(*effect, test::silence(static_cast<std::size_t>(4.0 * kSampleRate)), 256));
    EXPECT_FALSE(effect->hasPendingActivity());
}

}  // namespace
}  // namespace riffra::effects
