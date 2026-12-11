#include <gtest/gtest.h>

#include <algorithm>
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
constexpr std::size_t kLength = 24'000;
// Measurement starts well after the all pass cascade settled.
constexpr std::size_t kSteadyBegin = 12'000;
/// Position a render starts at when it has to reopen in the middle of a cycle.
constexpr std::int64_t kSeekSample = 3'000;

InternalEffectTypeSpec phaserType() {
    return test::projectedType({InternalEffectKind::phaser, CompressorMode::clean});
}

std::vector<double> valuesWith(std::initializer_list<std::pair<const char*, double>> overrides) {
    auto values = test::defaultValues(phaserType());
    for (const auto& [id, value] : overrides)
        values[test::parameterIndex(phaserType(), id)] = value;
    return values;
}

/// Gain of one static phaser setting at one frequency.
double measuredGain(const std::vector<double>& values, const double hz) {
    auto effect = test::makeRuntime(phaserType(), kSampleRate, kMaximumBlockSize, values);
    const auto input = test::sine(kLength, kSampleRate, hz, 0.25);
    const auto output = test::render(*effect, input, 256);
    return test::steadyGainDecibels(input.left, output.left, kSampleRate, hz, kSteadyBegin);
}

/// One range of a buffer, copied out.
StereoBuffer take(const StereoBuffer& source, const std::size_t offset, const std::size_t count) {
    StereoBuffer result(count);
    std::copy_n(source.left.begin() + static_cast<std::ptrdiff_t>(offset), count,
                result.left.begin());
    std::copy_n(source.right.begin() + static_cast<std::ptrdiff_t>(offset), count,
                result.right.begin());
    return result;
}

/// Writes a whole buffer into a range of a larger one.
void place(const StereoBuffer& source, StereoBuffer& destination, const std::size_t offset) {
    std::copy(source.left.begin(), source.left.end(),
              destination.left.begin() + static_cast<std::ptrdiff_t>(offset));
    std::copy(source.right.begin(), source.right.end(),
              destination.right.begin() + static_cast<std::ptrdiff_t>(offset));
}

TEST(PhaserProcessorTest, MeasuresTheNotchOfEachStageCount) {
    const auto staticSweep = valuesWith({{"depth", 0.0}, {"feedback", 0.0}, {"mix", 50.0}});
    const auto withStages = [&](const double stages) {
        auto values = staticSweep;
        values[test::parameterIndex(phaserType(), "stages")] = stages;
        return values;
    };

    // A two stage cascade notches only at its centre frequency.
    EXPECT_LT(measuredGain(withStages(0.0), 800.0), -20.0);
    // Six stages add the notches of the second and third quarter turn.
    EXPECT_LT(measuredGain(withStages(2.0), 800.0), -20.0);
    EXPECT_LT(measuredGain(withStages(2.0), 214.0), -20.0);
    EXPECT_LT(measuredGain(withStages(2.0), 2'980.0), -20.0);
    // Twelve stages add a lower notch and put the cascade back in phase at the
    // six stage notch.
    EXPECT_LT(measuredGain(withStages(4.0), 331.0), -20.0);
    EXPECT_LT(measuredGain(withStages(4.0), 1'930.0), -20.0);
    EXPECT_GT(measuredGain(withStages(4.0), 214.0), -1.0);
}

TEST(PhaserProcessorTest, FollowsTheTransportAcrossBlockSizes) {
    const TimelineTimebase timebase;
    const auto transport = test::timelineTransport(timebase, kSampleRate, 0, true);
    const auto values =
        valuesWith({{"sync", 1.0}, {"note_division", 4.0}, {"depth", 100.0}, {"mix", 50.0}});
    const auto input = test::sine(kLength, kSampleRate, 1'000.0, 0.5);
    const auto render = [&](const int blockSize, const std::int64_t start) {
        auto effect = test::makeRuntime(phaserType(), kSampleRate, kMaximumBlockSize, values);
        return test::render(*effect, input, blockSize, {}, start, &transport);
    };

    const auto fine = render(64, kSeekSample);
    const auto coarse = render(512, kSeekSample);
    const auto fromStart = render(512, 0);

    // A seek reopens the sweep at the phase of the transport position, so both
    // block sizes agree, and the position itself changes the result.
    EXPECT_LT(test::maximumDifference(fine, coarse), 1.0e-5);
    EXPECT_GT(test::maximumDifference(fromStart, coarse), 0.01);
}

TEST(PhaserProcessorTest, RampsTheSweepAfterASeek) {
    const TimelineTimebase timebase;
    const auto transport = test::timelineTransport(timebase, kSampleRate, 0, true);
    auto effect = test::makeRuntime(
        phaserType(), kSampleRate, kMaximumBlockSize,
        valuesWith({{"sync", 1.0}, {"note_division", 4.0}, {"depth", 100.0}, {"mix", 50.0}}));
    const auto input = test::sine(2 * kLength, kSampleRate, 1'000.0, 0.5);
    const auto before = take(input, 0, kLength);
    const auto after = take(input, kLength, kLength);

    // The transport jumps ten seconds ahead halfway through the render.
    const auto first = test::render(*effect, before, 256, {}, 0, &transport);
    const auto second = test::render(*effect, after, 256, {},
                                     10 * static_cast<std::int64_t>(kSampleRate), &transport);
    auto output = StereoBuffer(input.size());
    place(first, output, 0);
    place(second, output, kLength);

    const auto residual = test::decibels(
        test::residualPeakAbove(output.left, kSampleRate, 4'000.0, kLength, input.size()));
    EXPECT_LT(residual, -40.0);
}

TEST(PhaserProcessorTest, GeneratesTheStereoPhaseOffset) {
    const auto render = [](const double stereoPhase) {
        auto effect = test::makeRuntime(
            phaserType(), kSampleRate, kMaximumBlockSize,
            valuesWith({{"depth", 100.0}, {"mix", 50.0}, {"stereo_phase_deg", stereoPhase}}));
        return test::render(*effect, test::sine(kLength, kSampleRate, 1'000.0, 0.5), 256);
    };

    const auto aligned = render(0.0);
    const auto offset = render(90.0);

    // Without an offset both channels run the same modulation.
    for (std::size_t index = 0; index < kLength; ++index)
        EXPECT_EQ(aligned.left[index], aligned.right[index]);
    auto difference = 0.0f;
    for (std::size_t index = 0; index < kLength; ++index)
        difference = std::max(difference, std::abs(offset.left[index] - offset.right[index]));
    EXPECT_GT(difference, 0.05f);
}

TEST(PhaserProcessorTest, StaysStableWithBipolarFeedback) {
    for (const auto feedback : {-90.0, 90.0}) {
        SCOPED_TRACE(feedback);
        auto effect = test::makeRuntime(
            phaserType(), kSampleRate, kMaximumBlockSize,
            valuesWith({{"feedback", feedback}, {"depth", 100.0}, {"mix", 100.0}}));

        const auto output =
            test::render(*effect, test::sine(2 * kLength, kSampleRate, 1'000.0, 1.0), 256);

        EXPECT_TRUE(output.isFinite());
        EXPECT_LT(output.peak(), 6.0f);
    }
}

TEST(PhaserProcessorTest, CrossfadesTheStageCount) {
    constexpr std::size_t kChangeSample = 5'120;
    const auto initial =
        valuesWith({{"stages", 2.0}, {"depth", 0.0}, {"feedback", 0.0}, {"mix", 50.0}});
    auto changed = initial;
    changed[test::parameterIndex(phaserType(), "stages")] = 4.0;
    auto effect = test::makeRuntime(phaserType(), kSampleRate, kMaximumBlockSize, initial);
    const auto input = test::sine(kLength, kSampleRate, 1'000.0, 0.5);
    auto output = StereoBuffer(kLength);
    constexpr std::size_t kChunk = 256;
    for (std::size_t offset = 0; offset < kLength; offset += kChunk) {
        if (offset == kChangeSample) effect->applyPreviewValues(changed);
        const auto count = std::min(kChunk, kLength - offset);
        const auto slice = take(input, offset, count);
        const auto rendered = test::render(*effect, slice, static_cast<int>(count), {},
                                           static_cast<std::int64_t>(offset));
        place(rendered, output, offset);
    }

    const auto residual = test::decibels(
        test::residualPeakAbove(output.left, kSampleRate, 4'000.0, kChangeSample, kLength));
    EXPECT_LT(residual, -40.0);
}

}  // namespace
}  // namespace riffra::effects
