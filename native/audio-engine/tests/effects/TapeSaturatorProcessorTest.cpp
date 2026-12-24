#include <gtest/gtest.h>

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <vector>

#include "effects/InternalEffectTestSupport.h"

namespace riffra::effects {
namespace {

using test::StereoBuffer;

constexpr double kSampleRate = 48'000.0;
constexpr int kMaximumBlockSize = 512;
constexpr std::size_t kLength = 48'000;
constexpr std::size_t kSteadyBegin = 24'000;

const auto kType =
    InternalEffectTypeSpec{InternalEffectKindSpec::saturator, InternalEffectModeSpec::tape};

/// Magnitude of one harmonic over whole periods after the smoothing settled.
double harmonicMagnitude(const std::vector<double>& values, const double hz,
                         const double multiple) {
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);
    const auto input = test::sine(kLength, kSampleRate, hz, 0.5);
    const auto output = test::render(*effect, input, 256);
    return test::magnitudeAt(output.left, kSampleRate, hz * multiple, kSteadyBegin, kLength);
}

TEST(TapeSaturatorProcessorTest, GeneratesHarmonicsAtHighDrive) {
    // Arrange
    const auto driven = test::valuesWith(kType, {{"drive_db", 6.0}});
    const auto clean = test::valuesWith(kType, {{"drive_db", -12.0}});

    // Act
    const auto drivenThird = harmonicMagnitude(driven, 1000.0, 3.0);
    const auto cleanThird = harmonicMagnitude(clean, 1000.0, 3.0);

    // Assert
    EXPECT_GT(drivenThird, 0.01);
    EXPECT_GT(drivenThird, cleanThird * 3.0);
}

TEST(TapeSaturatorProcessorTest, FoldsNoHarmonicIntoTheAudibleBand) {
    // Arrange
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                    test::valuesWith(kType, {{"drive_db", 12.0}}));

    // Act
    const auto level = test::foldedHarmonicDecibels(*effect);

    // Assert
    EXPECT_LT(level, -50.0);
}

TEST(TapeSaturatorProcessorTest, BoostsLowFrequenciesWithTheHeadBump) {
    // Arrange
    const auto input = test::sine(kLength, kSampleRate, 50.0, 0.5);
    auto bumped = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                    test::valuesWith(kType, {{"head_bump", 100.0}}));
    auto flat = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                  test::valuesWith(kType, {{"head_bump", 0.0}}));

    // Act
    const auto bumpedOutput = test::render(*bumped, input, 256);
    const auto flatOutput = test::render(*flat, input, 256);
    const auto bumpedGain =
        test::steadyGainDecibels(input.left, bumpedOutput.left, kSampleRate, 50.0, kSteadyBegin);
    const auto flatGain =
        test::steadyGainDecibels(input.left, flatOutput.left, kSampleRate, 50.0, kSteadyBegin);

    // Assert
    EXPECT_GT(bumpedGain, flatGain + 1.0);
}

TEST(TapeSaturatorProcessorTest, DoesNotHardClipAboveUnityAtZeroDrive) {
    // Arrange
    const auto input = test::sine(kLength, kSampleRate, 1000.0, decibelsToGain(6.0));
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize);

    // Act
    const auto output = test::render(*effect, input, 256);

    // Assert: a hard ceiling at unity would pin the peak at about 0.955.
    EXPECT_TRUE(output.isFinite());
    EXPECT_GT(output.peak(), 1.0f);
}

TEST(TapeSaturatorProcessorTest, IsDeterministicAfterResetWithFlutter) {
    // Arrange
    const auto values = test::valuesWith(kType, {{"flutter", 80.0}, {"flutter_speed", 60.0}});
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);
    const auto input = test::sine(16'384, kSampleRate, 1000.0, 0.5);

    // Act
    const auto first = test::render(*effect, input, 256);
    effect->reset();
    const auto second = test::render(*effect, input, 256);

    // Assert
    EXPECT_EQ(test::maximumDifference(first, second), 0.0);
}

TEST(TapeSaturatorProcessorTest, MatchesRenderedSilenceAfterAdvanceSilence) {
    // Arrange
    const auto values = test::valuesWith(kType, {{"flutter", 80.0}, {"flutter_speed", 50.0}});
    const auto input = test::sine(4096, kSampleRate, 1000.0, 0.5);
    const auto probe = test::sine(16'384, kSampleRate, 1000.0, 0.5);
    auto skipped = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);
    auto rendered = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);

    // Act
    test::render(*skipped, input, 256);
    skipped->advanceSilence(8192);
    const auto afterSkip = test::render(*skipped, probe, 256);
    test::render(*rendered, input, 256);
    test::render(*rendered, test::silence(8192), 256);
    const auto afterSilence = test::render(*rendered, probe, 256);

    // Assert: the cleared dubly and head-bump states converge within a few
    // milliseconds of the probe, while the flutter sweep phase and random
    // sequence persist, so the converged segment still measures them.
    constexpr std::size_t kConvergedBegin = 8192;
    const auto skippedSegment = test::take(afterSkip, kConvergedBegin, 8192);
    const auto renderedSegment = test::take(afterSilence, kConvergedBegin, 8192);
    EXPECT_LT(test::maximumDifference(skippedSegment, renderedSegment), 1.0e-5);
}

}  // namespace
}  // namespace riffra::effects
