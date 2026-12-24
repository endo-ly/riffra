#include <gtest/gtest.h>

#include <algorithm>
#include <array>
#include <cmath>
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
    test::expectDelayedInput(output, input, effect->latencySamples());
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

TEST(DriveSaturatorProcessorTest, AddsHarmonicsAtMixingLevels) {
    // Arrange: the mixing level the Score references measure at, well below
    // the full scale the sine stage needs on its own to fold.
    const auto input = test::sine(kLength, kSampleRate, 100.0, 0.25);
    const std::array<double, 4> drives{0.0, 30.0, 60.0, 100.0};
    std::array<double, 4> thirdToFundamental{};
    for (std::size_t index = 0; index < drives.size(); ++index) {
        auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                        test::valuesWith(kType, {{"drive", drives[index]}}));

        // Act
        const auto output = test::render(*effect, input, 256);

        // Assert
        const auto fundamental =
            test::magnitudeAt(output.left, kSampleRate, 100.0, kSteadyBegin, kLength);
        const auto third =
            test::magnitudeAt(output.left, kSampleRate, 300.0, kSteadyBegin, kLength);
        thirdToFundamental[index] =
            20.0 * std::log10(std::max(third, 1.0e-12) / std::max(fundamental, 1.0e-12));
    }
    EXPECT_GT(thirdToFundamental[2], -40.0) << thirdToFundamental[2];
    EXPECT_GT(thirdToFundamental[3], -20.0) << thirdToFundamental[3];
    for (std::size_t index = 1; index < drives.size(); ++index) {
        SCOPED_TRACE(drives[index]);
        EXPECT_GT(thirdToFundamental[index], thirdToFundamental[index - 1]);
    }
}

TEST(DriveSaturatorProcessorTest, FoldsNoHarmonicIntoTheAudibleBand) {
    // Arrange
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                    test::valuesWith(kType, {{"drive", 80.0}}));

    // Act
    const auto level = test::foldedHarmonicDecibels(*effect);

    // Assert
    EXPECT_LT(level, -50.0);
}

TEST(DriveSaturatorProcessorTest, PassesThroughAtZeroMix) {
    // Arrange
    const auto input = test::whiteNoise(8192, 0.5, 11U);
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                    test::valuesWith(kType, {{"drive", 80.0}, {"mix", 0.0}}));

    // Act
    const auto output = test::render(*effect, input, 256);

    // Assert
    test::expectDelayedInput(output, input, effect->latencySamples());
}

}  // namespace
}  // namespace riffra::effects
