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

const auto kType =
    test::projectedType({InternalEffectKind::saturator, InternalEffectMode::wavefold});

/// Steady output of one wavefold setting over the whole input.
test::StereoBuffer renderSteady(const std::vector<double>& values,
                                const test::StereoBuffer& input) {
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);
    return test::render(*effect, input, 256);
}

/// Fifth-harmonic magnitude of one steady render.
double fifthHarmonic(const test::StereoBuffer& output) {
    const auto end = test::periodAlignedEnd(output.left.size(), kSampleRate, 1000.0, kSteadyBegin);
    return test::magnitudeAt(output.left, kSampleRate, 5000.0, kSteadyBegin, end);
}

TEST(WavefoldSaturatorProcessorTest, AddsHarmonicsWithDriveAndStages) {
    const auto input = test::sine(kLength, kSampleRate, 1000.0, 0.5);
    const auto clean = fifthHarmonic(renderSteady(test::defaultValues(kType), input));
    const auto driven =
        fifthHarmonic(renderSteady(test::valuesWith(kType, {{"drive_db", 12.0}}), input));
    const auto stagesValue = test::choiceForValue(kType, "stages", 4.0);
    const auto folded =
        fifthHarmonic(renderSteady(test::valuesWith(kType, {{"stages", stagesValue}}), input));

    EXPECT_GT(driven, clean * 3.0) << "clean " << clean << " driven " << driven;
    EXPECT_GT(folded, clean * 3.0) << "clean " << clean << " folded " << folded;
}

TEST(WavefoldSaturatorProcessorTest, FoldsNoHarmonicIntoTheAudibleBand) {
    // Arrange
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                    test::valuesWith(kType, {{"drive_db", 12.0}}));

    // Act
    const auto level = test::foldedHarmonicDecibels(*effect);

    // Assert
    EXPECT_LT(level, -50.0);
}

TEST(WavefoldSaturatorProcessorTest, StaysFiniteOnExtremeInputAtMaximumStages) {
    const auto stagesValue = test::choiceForValue(kType, "stages", 8.0);
    const auto values = test::valuesWith(kType, {{"drive_db", 20.0}, {"stages", stagesValue}});
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);

    const auto output = test::render(*effect, test::sine(8192, kSampleRate, 1000.0, 1.0e20), 256);

    EXPECT_TRUE(output.isFinite());
    EXPECT_LT(output.peak(), 2.0f);
}

TEST(WavefoldSaturatorProcessorTest, DoesNotDependOnTheBlockSize) {
    const auto input = test::sine(8192, kSampleRate, 1000.0, 0.5);
    auto fine = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize);
    auto coarse = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize);

    const auto fineOutput = test::render(*fine, input, 64);
    const auto coarseOutput = test::render(*coarse, input, 512);

    EXPECT_LT(test::maximumDifference(fineOutput, coarseOutput), 1.0e-5);
}

TEST(WavefoldSaturatorProcessorTest, CrossfadesStageSwitchesWithoutAClick) {
    // Arrange: the sine is quiet and low, so only a click leaves content above
    // 4 kHz.
    constexpr std::size_t kSwitchSample = 4864;
    const auto input = test::sine(14'400, kSampleRate, 100.0, 0.05);
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize);

    // Act
    const auto output = test::renderSwitch(
        *effect, test::valuesWith(kType, {{"stages", test::choiceForValue(kType, "stages", 6.0)}}),
        kSwitchSample, input);

    // Assert
    const auto residual = test::residualPeakAbove(output.left, kSampleRate, 4000.0, kSwitchSample,
                                                  kSwitchSample + 4800);
    EXPECT_LT(test::decibels(residual), -70.0);
}

}  // namespace
}  // namespace riffra::effects
