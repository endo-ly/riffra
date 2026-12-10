#include <gtest/gtest.h>

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <string>
#include <utility>
#include <vector>

#include "effects/InternalEffectTestSupport.h"

namespace riffra::effects {
namespace {

using test::StereoBuffer;

constexpr double kSampleRate = 48'000.0;
constexpr int kMaximumBlockSize = 512;
constexpr std::size_t kLength = 24'000;
constexpr std::size_t kSteadyBegin = 12'000;

InternalEffectTypeSpec utilityType() {
    return test::projectedType({InternalEffectKind::utility, CompressorMode::clean});
}

std::vector<double> valuesWith(std::initializer_list<std::pair<const char*, double>> overrides) {
    auto values = test::defaultValues(utilityType());
    for (const auto& [id, value] : overrides)
        values[test::parameterIndex(utilityType(), id)] = value;
    return values;
}

TEST(UtilityProcessorTest, KeepsAMonoInputBitExactUnderMonoBass) {
    auto effect = test::makeRuntime(utilityType(), kSampleRate, kMaximumBlockSize,
                                    valuesWith({{"mono_bass_enabled", 1.0},
                                                {"mono_below_hz", 150.0}}));
    auto input = test::whiteNoise(4096, 0.5, 3U);
    input.right = input.left;

    const auto output = test::render(*effect, input, 256);

    EXPECT_EQ(test::maximumDifference(input, output), 0.0);
}

TEST(UtilityProcessorTest, AttenuatesLowSideContent) {
    auto effect = test::makeRuntime(utilityType(), kSampleRate, kMaximumBlockSize,
                                    valuesWith({{"mono_bass_enabled", 1.0},
                                                {"mono_below_hz", 150.0}}));
    const auto input = test::antiPhaseSine(kLength, kSampleRate, 60.0, 0.25);

    const auto output = test::render(*effect, input, 256);

    const auto gain = test::steadyGainDecibels(input.left, output.left, kSampleRate, 60.0,
                                               kSteadyBegin);
    EXPECT_LT(gain, -30.0);
}

TEST(UtilityProcessorTest, CollapsesTheSideToMonoAtZeroWidth) {
    auto effect = test::makeRuntime(utilityType(), kSampleRate, kMaximumBlockSize,
                                    valuesWith({{"width", 0.0}}));
    auto input = test::sine(kLength, kSampleRate, 1000.0, 0.25);
    for (std::size_t index = 0; index < input.right.size(); ++index) input.right[index] *= 0.5f;

    const auto output = test::render(*effect, input, 256);

    auto difference = 0.0f;
    for (std::size_t index = kSteadyBegin; index < kLength; ++index)
        difference = std::max(difference, std::abs(output.left[index] - output.right[index]));
    EXPECT_EQ(difference, 0.0f);
    EXPECT_NEAR(output.left[kSteadyBegin], 0.375f * std::sin(2.0 * 3.141592653589793 *
                                                             1000.0 *
                                                             static_cast<double>(kSteadyBegin) /
                                                             kSampleRate),
                1.0e-4);
}

TEST(UtilityProcessorTest, PassesThroughAtFullWidth) {
    auto effect = test::makeRuntime(utilityType(), kSampleRate, kMaximumBlockSize);
    const auto input = test::whiteNoise(4096, 0.5, 5U);

    const auto output = test::render(*effect, input, 256);

    EXPECT_LT(test::maximumDifference(input, output), 1.0e-6);
}

TEST(UtilityProcessorTest, CrossfadesAPolaritySwitch) {
    constexpr std::size_t kChangeSample = 1280;
    auto effect = test::makeRuntime(utilityType(), kSampleRate, kMaximumBlockSize);
    const auto changed = valuesWith({{"invert_left", 1.0}});
    const auto input = test::sine(kLength, kSampleRate, 1000.0, 0.5);

    auto output = StereoBuffer(kLength);
    constexpr std::size_t kChunk = 256;
    for (std::size_t offset = 0; offset < kLength; offset += kChunk) {
        if (offset == kChangeSample) effect->applyPreviewValues(changed);
        const auto count = std::min(kChunk, kLength - offset);
        StereoBuffer slice(count);
        std::copy_n(input.left.begin() + static_cast<std::ptrdiff_t>(offset), count,
                    slice.left.begin());
        std::copy_n(input.right.begin() + static_cast<std::ptrdiff_t>(offset), count,
                    slice.right.begin());
        const auto rendered =
            test::render(*effect, slice, static_cast<int>(count), {},
                         static_cast<std::int64_t>(offset));
        std::copy(rendered.left.begin(), rendered.left.end(),
                  output.left.begin() + static_cast<std::ptrdiff_t>(offset));
        std::copy(rendered.right.begin(), rendered.right.end(),
                  output.right.begin() + static_cast<std::ptrdiff_t>(offset));
    }

    const auto residual =
        test::residualPeakAbove(output.left, kSampleRate, 4000.0, kChangeSample, kLength);
    EXPECT_LT(test::decibels(residual), -40.0);
}

}  // namespace
}  // namespace riffra::effects
