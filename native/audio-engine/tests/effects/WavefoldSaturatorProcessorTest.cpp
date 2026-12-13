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
constexpr std::size_t kSwitchSample = 4864;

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
    const auto input = test::sine(14'400, kSampleRate, 1000.0, 0.5);
    const auto stagesValue = test::choiceForValue(kType, "stages", 6.0);
    const auto afterValues = test::valuesWith(kType, {{"stages", stagesValue}});

    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize);
    test::StereoBuffer output(input.size());
    constexpr std::size_t kChunk = 256;
    for (std::size_t offset = 0; offset < input.size(); offset += kChunk) {
        if (offset == kSwitchSample) effect->applyPreviewValues(afterValues);
        const auto count = std::min(kChunk, input.size() - offset);
        test::StereoBuffer slice(count);
        std::copy_n(input.left.begin() + static_cast<std::ptrdiff_t>(offset), count,
                    slice.left.begin());
        std::copy_n(input.right.begin() + static_cast<std::ptrdiff_t>(offset), count,
                    slice.right.begin());
        const auto rendered = test::render(*effect, slice, static_cast<int>(count), {},
                                           static_cast<std::int64_t>(offset));
        std::copy(rendered.left.begin(), rendered.left.end(),
                  output.left.begin() + static_cast<std::ptrdiff_t>(offset));
        std::copy(rendered.right.begin(), rendered.right.end(),
                  output.right.begin() + static_cast<std::ptrdiff_t>(offset));
    }

    const auto before = renderSteady(test::defaultValues(kType), input);
    const auto after = renderSteady(afterValues, input);
    test::StereoBuffer ideal(input.size());
    const auto fadeSamples = 0.015 * kSampleRate;
    for (std::size_t index = 0; index < input.size(); ++index) {
        if (index < kSwitchSample) {
            ideal.left[index] = before.left[index];
            ideal.right[index] = before.right[index];
            continue;
        }
        const auto progress =
            std::min(1.0, static_cast<double>(index - kSwitchSample) / fadeSamples);
        ideal.left[index] = static_cast<float>(
            static_cast<double>(before.left[index]) +
            (static_cast<double>(after.left[index]) - static_cast<double>(before.left[index])) *
                progress);
        ideal.right[index] = static_cast<float>(
            static_cast<double>(before.right[index]) +
            (static_cast<double>(after.right[index]) - static_cast<double>(before.right[index])) *
                progress);
    }
    test::StereoBuffer difference(input.size());
    for (std::size_t index = 0; index < input.size(); ++index) {
        difference.left[index] = output.left[index] - ideal.left[index];
        difference.right[index] = output.right[index] - ideal.right[index];
    }
    const auto residual =
        test::residualPeakAbove(difference.left, kSampleRate, 4000.0, kSwitchSample,
                                std::min(input.size(), kSwitchSample + 4800));
    EXPECT_LT(test::decibels(residual), -40.0);
}

}  // namespace
}  // namespace riffra::effects
