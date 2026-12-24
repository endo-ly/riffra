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

/// First index whose left sample exceeds `floor`, or the buffer size.
std::size_t firstAudibleIndex(const StereoBuffer& buffer, const double floor) {
    for (std::size_t index = 0; index < buffer.size(); ++index)
        if (std::abs(static_cast<double>(buffer.left[index])) > floor) return index;
    return buffer.size();
}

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
    // Arrange
    const auto values = test::valuesWith(kType, {{"boost_db", 12.0}, {"ceiling_db", -1.0}});
    const auto input = test::sine(48'000, kSampleRate, 1000.0, 0.999);
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);

    // Act
    const auto output = test::render(*effect, input, 256);

    // Assert
    EXPECT_LE(output.peak(), decibelsToGain(-1.0) + 0.02);
    EXPECT_GT(output.peak(), 0.5f);
}

TEST(ClipperProcessorTest, DelaysEveryModeBySixSamplesAtEverySampleRate) {
    for (const auto sampleRate : {44'100.0, 48'000.0, 96'000.0, 192'000.0}) {
        for (const auto mode : {kNormal, kGainMatched, kOvershoot}) {
            for (const auto stages : kStageCounts) {
                SCOPED_TRACE(sampleRate);
                SCOPED_TRACE(mode);
                SCOPED_TRACE(stages);
                const auto values = test::valuesWith(kType, {{"boost_db", 12.0},
                                                             {"ceiling_db", -1.0},
                                                             {"output_mode", mode},
                                                             {"stages", stagesValue(stages)}});
                auto effect = test::makeRuntime(kType, sampleRate, kMaximumBlockSize, values);
                const auto output = test::render(*effect, test::unitImpulse(1024), 256);

                EXPECT_EQ(effect->latencySamples(), 6);
                EXPECT_EQ(firstAudibleIndex(output, 1.0e-6), 6U);
            }
        }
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
        EXPECT_NEAR(test::steadyGainDecibels(input.left, output.left, kSampleRate, 1000.0, 96), 0.0,
                    0.01);
    }
}

TEST(ClipperProcessorTest, OutputsTheSignedOvershootAtEveryStageCount) {
    // Arrange: whole periods after the latency, so any mean is an offset.
    constexpr std::size_t kLatency = 6;
    const auto input = test::sine(4800 + kLatency, kSampleRate, 1000.0, 0.9);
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
        auto difference = 0.0;
        for (std::size_t index = kLatency; index < output.size(); ++index) {
            const auto boosted = static_cast<double>(input.left[index - kLatency]) * gain;
            const auto expected =
                std::copysign(std::max(0.0, std::abs(boosted) - 1.0), boosted) * ceiling;
            difference =
                std::max(difference, std::abs(static_cast<double>(output.left[index]) - expected));
        }
        EXPECT_LT(difference, 1.0e-6);
        EXPECT_NEAR(test::meanValue(output.left), 0.0, 1.0e-6);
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
    auto difference = 0.0;
    for (std::size_t index = 6; index < input.size(); ++index)
        difference = std::max(difference, std::abs(static_cast<double>(output.left[index]) -
                                                   static_cast<double>(input.left[index - 6])));
    EXPECT_EQ(difference, 0.0);
}

TEST(ClipperProcessorTest, CrossfadesModeAndStageSwitchesWithoutAClick) {
    constexpr std::size_t kChangeSample = 4096;
    const auto input = test::sine(16'384, kSampleRate, 1000.0, 0.5);
    const auto initial = test::valuesWith(kType, {{"boost_db", 6.0}, {"ceiling_db", -0.5}});
    auto beforeEffect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, initial);
    const auto before = test::render(*beforeEffect, input, 256);
    const std::array<std::pair<const char*, double>, 2> switches{
        {{"output_mode", kOvershoot}, {"stages", stagesValue(6.0)}}};
    for (const auto& [id, value] : switches) {
        SCOPED_TRACE(id);
        auto changed = initial;
        changed[test::parameterIndex(kType, id)] = value;
        const auto output = renderSwitch(initial, changed, kChangeSample, input);
        auto afterEffect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, changed);
        const auto after = test::render(*afterEffect, input, 256);

        // The ideal transition blends the two steady outputs along the 15 ms
        // crossfade; only a click in the actual output leaves a
        // high-frequency residual against it.
        StereoBuffer ideal(input.size());
        const auto fadeSamples = 0.015 * kSampleRate;
        for (std::size_t index = 0; index < input.size(); ++index) {
            const auto progress =
                index < kChangeSample
                    ? 0.0
                    : std::min(1.0, static_cast<double>(index - kChangeSample) / fadeSamples);
            ideal.left[index] = static_cast<float>(
                static_cast<double>(before.left[index]) +
                (static_cast<double>(after.left[index]) - static_cast<double>(before.left[index])) *
                    progress);
            ideal.right[index] = static_cast<float>(static_cast<double>(before.right[index]) +
                                                    (static_cast<double>(after.right[index]) -
                                                     static_cast<double>(before.right[index])) *
                                                        progress);
        }
        StereoBuffer difference(input.size());
        for (std::size_t index = 0; index < input.size(); ++index) {
            difference.left[index] = output.left[index] - ideal.left[index];
            difference.right[index] = output.right[index] - ideal.right[index];
        }

        EXPECT_TRUE(output.isFinite());
        const auto residual =
            test::residualPeakAbove(difference.left, kSampleRate, 4000.0, kChangeSample,
                                    std::min(input.size(), kChangeSample + 4800));
        EXPECT_LT(test::decibels(residual), -40.0);
    }
}

}  // namespace
}  // namespace riffra::effects
