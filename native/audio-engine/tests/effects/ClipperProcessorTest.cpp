#include <gtest/gtest.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <utility>
#include <vector>

#include "effects/InternalEffectTestSupport.h"

namespace riffra::effects {
namespace {

using test::StereoBuffer;

constexpr double kSampleRate = 48'000.0;
constexpr int kMaximumBlockSize = 512;

const auto kType = test::effectType(InternalEffectKind::clipper);

/// Projection values of the `output_mode` choices.
constexpr double kNormal = 0.0;
constexpr double kGainMatched = 1.0;
constexpr double kOvershoot = 2.0;

constexpr std::array<double, 6> kStageCounts{1.0, 2.0, 3.0, 4.0, 5.0, 6.0};

double stagesValue(const double count) { return test::choiceForValue(kType, "stages", count); }

/// Renders `input` while the parameters jump from `initial` to `changed` at
/// `change`.
StereoBuffer renderSwitch(const std::vector<double>& initial, const std::vector<double>& changed,
                          const std::size_t change, const StereoBuffer& input) {
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, initial);
    StereoBuffer output(input.size());
    constexpr std::size_t kChunk = 256;
    for (std::size_t offset = 0; offset < input.size(); offset += kChunk) {
        if (offset == change) effect->applyPreviewValues(changed);
        const auto count = std::min(kChunk, input.size() - offset);
        const std::array<const float*, 2> inputs{input.left.data() + offset,
                                                 input.right.data() + offset};
        const std::array<float*, 2> outputs{output.left.data() + offset,
                                            output.right.data() + offset};
        effect->process(inputs.data(), 2, nullptr, 0, outputs.data(), 2, static_cast<int>(count),
                        nullptr, {}, static_cast<std::int64_t>(offset), true, nullptr);
    }
    return output;
}

TEST(ClipperProcessorTest, LimitsThePeakAtTheCeiling) {
    for (const auto sampleRate : {44'100.0, 48'000.0, 96'000.0, 192'000.0}) {
        for (const auto& input :
             {test::sine(16'384, sampleRate, 1000.0, 1.0),
              test::sine(16'384, sampleRate, 9000.0, 1.0), test::whiteNoise(16'384, 1.0, 5U)}) {
            SCOPED_TRACE(sampleRate);
            // Arrange
            auto effect = test::makeRuntime(
                kType, sampleRate, kMaximumBlockSize,
                test::valuesWith(kType, {{"boost_db", 12.0}, {"ceiling_db", -1.0}}));

            // Act
            const auto output = test::render(*effect, input, 256);

            // Assert
            const auto peakDb = test::decibels(output.peak());
            EXPECT_LE(peakDb, -1.0 + 1.0e-4);
            EXPECT_GT(peakDb, -1.5);
        }
    }
}

TEST(ClipperProcessorTest, OnlyDelaysInputThatNeverClips) {
    const auto input = test::whiteNoise(4096, 0.5, 7U);
    for (const auto sampleRate : {44'100.0, 48'000.0, 96'000.0, 192'000.0}) {
        SCOPED_TRACE(sampleRate);
        auto effect = test::makeRuntime(kType, sampleRate, kMaximumBlockSize,
                                        test::valuesWith(kType, {{"ceiling_db", 0.0}}));

        const auto output = test::render(*effect, input, 256);

        const auto latency = static_cast<std::size_t>(effect->latencySamples());
        for (std::size_t index = latency; index < input.size(); ++index)
            ASSERT_EQ(output.left[index], input.left[index - latency]) << index;
    }
}

TEST(ClipperProcessorTest, FoldsNoHarmonicIntoTheAudibleBand) {
    // Arrange: the fifth harmonic of 9 kHz folds onto 3 kHz at 48 kHz.
    const auto input = test::sine(48'000, kSampleRate, 9000.0, 1.0);

    for (const auto mode : {kNormal, kGainMatched, kOvershoot}) {
        SCOPED_TRACE(mode);
        auto effect = test::makeRuntime(
            kType, kSampleRate, kMaximumBlockSize,
            test::valuesWith(
                kType, {{"boost_db", 12.0}, {"output_mode", mode}, {"stages", stagesValue(6.0)}}));

        // Act
        const auto output = test::render(*effect, input, 256);

        // Assert
        const auto level = [&output](const double hz) {
            return test::decibels(test::magnitudeAt(output.left, kSampleRate, hz, 24'000, 48'000));
        };
        EXPECT_LT(level(3000.0), level(9000.0) - 60.0);
    }
}

TEST(ClipperProcessorTest, KeepsTheSmallSignalGainInGainMatchedModeAtEveryStageCount) {
    // Arrange
    const auto input = test::sine(4096, kSampleRate, 1000.0, 0.01);

    for (const auto stages : kStageCounts) {
        SCOPED_TRACE(stages);
        auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                        test::valuesWith(kType, {{"boost_db", 12.0},
                                                                 {"ceiling_db", 0.0},
                                                                 {"output_mode", kGainMatched},
                                                                 {"stages", stagesValue(stages)}}));

        // Act
        const auto output = test::render(*effect, input, 256);

        // Assert
        EXPECT_NEAR(test::steadyGainDecibels(input.left, output.left, kSampleRate, 1000.0, 480),
                    0.0, 0.01);
    }
}

TEST(ClipperProcessorTest, OutputsTheSignedOvershootAtEveryStageCount) {
    const auto input = test::sine(9600, kSampleRate, 1000.0, 0.9);
    const auto gain = decibelsToGain(12.0);
    const auto ceiling = decibelsToGain(-3.0);

    for (const auto stages : kStageCounts) {
        SCOPED_TRACE(stages);
        auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                        test::valuesWith(kType, {{"boost_db", 12.0},
                                                                 {"ceiling_db", -3.0},
                                                                 {"output_mode", kOvershoot},
                                                                 {"stages", stagesValue(stages)}}));

        // Act
        const auto output = test::render(*effect, input, 256);

        // Assert
        const auto latency = static_cast<std::size_t>(effect->latencySamples());
        const auto drive = std::pow((gain - 1.0) / stages + 1.0, stages);
        auto difference = 0.0;
        for (std::size_t index = 2 * latency; index < output.size(); ++index) {
            const auto driven = static_cast<double>(input.left[index - latency]) * drive;
            const auto expected =
                std::copysign(std::max(0.0, std::abs(driven) - 1.0), driven) * ceiling;
            difference =
                std::max(difference, std::abs(static_cast<double>(output.left[index]) - expected));
        }
        // The band limit rounds the corner where the overshoot starts.
        EXPECT_LT(difference, 0.01 * drive);
        EXPECT_NEAR(test::meanValue(test::take(output, 4800, 4800).left), 0.0, 1.0e-6);
    }
}

TEST(ClipperProcessorTest, PassesTheDelayedDryAtZeroMix) {
    // Arrange
    const auto input = test::whiteNoise(8192, 0.5, 3U);
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                    test::valuesWith(kType, {{"mix", 0.0}}));

    // Act
    const auto output = test::render(*effect, input, 256);

    // Assert
    const auto latency = static_cast<std::size_t>(effect->latencySamples());
    for (std::size_t index = latency; index < input.size(); ++index)
        ASSERT_EQ(output.left[index], input.left[index - latency]) << index;
}

TEST(ClipperProcessorTest, SwitchesModeAndStagesWithoutAClick) {
    // Arrange: the sine stays below the clip level, so only a click leaves
    // content above it.
    constexpr std::size_t kChangeSample = 4096;
    const auto input = test::sine(16'384, kSampleRate, 100.0, 0.3);
    const auto initial = test::valuesWith(kType, {{"boost_db", 6.0}});
    const std::array<std::pair<const char*, double>, 3> switches{
        {{"output_mode", kGainMatched}, {"output_mode", kOvershoot}, {"stages", stagesValue(6.0)}}};
    for (const auto& [id, value] : switches) {
        SCOPED_TRACE(id);
        auto changed = initial;
        changed[test::parameterIndex(kType, id)] = value;

        // Act
        const auto output = renderSwitch(initial, changed, kChangeSample, input);

        // Assert
        const auto residual = test::residualPeakAbove(output.left, kSampleRate, 4000.0,
                                                      kChangeSample, kChangeSample + 4800);
        EXPECT_LT(test::decibels(residual), -50.0);
    }
}

}  // namespace
}  // namespace riffra::effects
