#include <gtest/gtest.h>

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <vector>

#include "effects/InternalEffectTestSupport.h"

namespace riffra::effects {
namespace {

constexpr double kSampleRate = 48'000.0;
constexpr int kMaximumBlockSize = 512;
constexpr std::size_t kLength = 48'000;
constexpr std::size_t kSteadyBegin = 24'000;

const auto kType = test::effectType(InternalEffectKind::bitcrusher);

TEST(BitcrusherProcessorTest, PassesTheInputAtZeroMix) {
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                    test::valuesWith(kType, {{"mix", 0.0}}));
    const auto input = test::sine(8192, kSampleRate, 1000.0, 0.5);

    const auto output = test::render(*effect, input, 256);

    EXPECT_EQ(test::maximumDifference(input, output), 0.0);
}

TEST(BitcrusherProcessorTest, DistortsAtALowRateAndFewBits) {
    const auto values = test::valuesWith(kType, {{"rate_hz", 2000.0}, {"bits", 4.0}});
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);
    const auto input = test::sine(kLength, kSampleRate, 2500.0, 0.5);

    const auto output = test::render(*effect, input, 256);
    const auto end = test::periodAlignedEnd(output.left.size(), kSampleRate, 2500.0, kSteadyBegin);
    const auto alias = test::magnitudeAt(output.left, kSampleRate, 500.0, kSteadyBegin, end);

    EXPECT_GT(test::maximumDifference(input, output), 0.1);
    EXPECT_GT(alias, 0.01) << "alias magnitude " << alias;
}

TEST(BitcrusherProcessorTest, DoesNotDependOnTheBlockSize) {
    const auto input = test::sine(8192, kSampleRate, 1000.0, 0.5);
    auto fine = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize);
    auto coarse = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize);

    const auto fineOutput = test::render(*fine, input, 64);
    const auto coarseOutput = test::render(*coarse, input, 512);

    EXPECT_LT(test::maximumDifference(fineOutput, coarseOutput), 1.0e-5);
}

TEST(BitcrusherProcessorTest, QuantizesSymmetrically) {
    // Arrange
    const auto values = test::valuesWith(kType, {{"rate_hz", 44100.0}, {"bits", 4.0}});
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);
    const auto input = test::sine(kLength, kSampleRate, 1000.0, 0.5);

    // Act
    const auto output = test::render(*effect, input, 256);

    // Assert: rounding leaves no DC, and the two peaks share one grid step.
    const auto begin = static_cast<std::ptrdiff_t>(kSteadyBegin);
    const std::vector<float> steady(output.left.begin() + begin, output.left.end());
    const auto peak = *std::max_element(steady.begin(), steady.end());
    const auto trough = *std::min_element(steady.begin(), steady.end());
    EXPECT_LT(std::abs(test::meanValue(steady)), 1.0e-4);
    EXPECT_LT(std::abs(static_cast<double>(peak) + trough), 1.0 / 16.0);
}

TEST(BitcrusherProcessorTest, MatchesAnOfflineRenderAfterAdvanceSilence) {
    const auto values = test::valuesWith(kType, {{"rate_hz", 8000.0}, {"bits", 6.0}});
    const auto input = test::sine(4096, kSampleRate, 1000.0, 0.5);
    auto skipped = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);
    auto rendered = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);

    test::render(*skipped, input, 256);
    skipped->advanceSilence(8192);
    const auto afterSkip = test::render(*skipped, input, 256);

    test::render(*rendered, input, 256);
    test::render(*rendered, test::silence(8192), 256);
    const auto afterSilence = test::render(*rendered, input, 256);

    EXPECT_LT(test::maximumDifference(afterSkip, afterSilence), 1.0e-5);
}

}  // namespace
}  // namespace riffra::effects
