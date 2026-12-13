#include <gtest/gtest.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <vector>

#include "effects/InternalEffectTestSupport.h"

namespace riffra::effects {
namespace {

using test::StereoBuffer;

constexpr double kSampleRate = 48'000.0;
constexpr int kMaximumBlockSize = 512;

const auto kType = test::effectType(InternalEffectKind::clipper);

/// First index whose left sample exceeds `floor`, or the buffer size.
std::size_t firstAudibleIndex(const StereoBuffer& buffer, const double floor) {
    for (std::size_t index = 0; index < buffer.size(); ++index)
        if (std::abs(static_cast<double>(buffer.left[index])) > floor) return index;
    return buffer.size();
}

/// Renders a sine while the clip mode jumps to `targetMode` at `change`.
StereoBuffer renderModeSwitch(const double targetMode, const std::size_t change,
                              const StereoBuffer& input) {
    const auto initial = test::valuesWith(kType, {{"boost_db", 6.0}, {"ceiling_db", -0.5}});
    auto changed = initial;
    changed[test::parameterIndex(kType, "clip_mode")] = targetMode;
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
        for (auto mode = 0; mode < 8; ++mode) {
            SCOPED_TRACE(sampleRate);
            SCOPED_TRACE(mode);
            const auto values = test::valuesWith(kType, {{"boost_db", 12.0},
                                                         {"ceiling_db", -1.0},
                                                         {"clip_mode", static_cast<double>(mode)}});
            auto effect = test::makeRuntime(kType, sampleRate, kMaximumBlockSize, values);
            const auto output = test::render(*effect, test::unitImpulse(1024), 256);

            EXPECT_EQ(effect->latencySamples(), 6);
            EXPECT_EQ(firstAudibleIndex(output, 1.0e-6), 6U);
        }
    }
}

TEST(ClipperProcessorTest, OutputsTheDelayedOvershootInClipOnlyMode) {
    // Arrange: a constant input whose overshoot is a constant (DC) level.
    const auto values =
        test::valuesWith(kType, {{"boost_db", 12.0}, {"ceiling_db", 0.0}, {"clip_mode", 2.0}});
    StereoBuffer input(256);
    std::fill(input.left.begin(), input.left.end(), 1.0f);
    std::fill(input.right.begin(), input.right.end(), 1.0f);
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);

    // Act
    const auto output = test::render(*effect, input, 256);

    // Assert: silence for the six-sample latency, then the overshoot level
    // (|1 * phi * gain| - phi) * (1 / phi) = gain - 1.
    for (std::size_t index = 0; index < 6; ++index) EXPECT_EQ(output.left[index], 0.0f);
    const auto expected = decibelsToGain(12.0) - 1.0;
    EXPECT_NEAR(output.left[6], expected, 1.0e-3);
    EXPECT_NEAR(output.left[255], expected, 1.0e-3);
    EXPECT_GT(test::meanValue(output.left), 1.0);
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

TEST(ClipperProcessorTest, CrossfadesClipModeSwitchesWithoutAClick) {
    constexpr std::size_t kChangeSample = 4096;
    const auto input = test::sine(16'384, kSampleRate, 1000.0, 0.5);
    const auto initial = test::valuesWith(kType, {{"boost_db", 6.0}, {"ceiling_db", -0.5}});
    auto beforeEffect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, initial);
    const auto before = test::render(*beforeEffect, input, 256);
    for (const auto targetMode : {2.0, 7.0}) {
        SCOPED_TRACE(targetMode);
        const auto output = renderModeSwitch(targetMode, kChangeSample, input);
        auto changed = initial;
        changed[test::parameterIndex(kType, "clip_mode")] = targetMode;
        auto afterEffect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, changed);
        const auto after = test::render(*afterEffect, input, 256);

        // The ideal transition blends the two steady outputs along the 15 ms
        // mode crossfade; only a click in the actual output leaves a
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
