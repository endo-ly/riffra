#include <gtest/gtest.h>

#include <cstddef>

#include "effects/InternalEffectTestSupport.h"

namespace riffra::effects {
namespace {

constexpr double kSampleRate = 48'000.0;
constexpr int kMaximumBlockSize = 512;
constexpr std::size_t kLength = 48'000;
constexpr std::size_t kSteadyBegin = 24'000;

const auto kType =
    InternalEffectTypeSpec{InternalEffectKindSpec::saturator, InternalEffectModeSpec::drive};

TEST(DriveSaturatorProcessorTest, PassesCleanlyAtZeroDrive) {
    // Arrange
    const auto input = test::whiteNoise(8192, 0.5, 7U);
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                    test::valuesWith(kType, {{"drive", 0.0}}));

    // Act
    const auto output = test::render(*effect, input, 256);

    // Assert
    EXPECT_EQ(effect->latencySamples(), 0);
    EXPECT_EQ(test::maximumDifference(output, input), 0.0);
}

TEST(DriveSaturatorProcessorTest, AddsOddHarmonicsAtHighDrive) {
    // Arrange
    const auto input = test::sine(kLength, kSampleRate, 1000.0, 0.9);
    auto driven = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                    test::valuesWith(kType, {{"drive", 80.0}}));
    auto clean = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                   test::valuesWith(kType, {{"drive", 0.0}}));

    // Act
    const auto drivenOutput = test::render(*driven, input, 256);
    const auto cleanOutput = test::render(*clean, input, 256);
    const auto drivenThird =
        test::magnitudeAt(drivenOutput.left, kSampleRate, 3000.0, kSteadyBegin, kLength);
    const auto cleanThird =
        test::magnitudeAt(cleanOutput.left, kSampleRate, 3000.0, kSteadyBegin, kLength);

    // Assert
    EXPECT_GT(drivenThird, 0.005);
    EXPECT_GT(drivenThird, cleanThird * 10.0 + 0.001);
}

TEST(DriveSaturatorProcessorTest, PassesThroughAtZeroMix) {
    // Arrange
    const auto input = test::whiteNoise(8192, 0.5, 11U);
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                    test::valuesWith(kType, {{"drive", 80.0}, {"mix", 0.0}}));

    // Act
    const auto output = test::render(*effect, input, 256);

    // Assert
    EXPECT_EQ(test::maximumDifference(output, input), 0.0);
}

}  // namespace
}  // namespace riffra::effects
