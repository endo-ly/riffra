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
// Measurement starts well after the line and the modulation settled.
constexpr std::size_t kSteadyBegin = 12'000;
/// Position a render starts at when it has to reopen in the middle of a cycle.
constexpr std::int64_t kSeekSample = 3'000;

InternalEffectTypeSpec flangerType() {
    return test::projectedType({InternalEffectKind::flanger, CompressorMode::clean});
}

std::vector<double> valuesWith(std::initializer_list<std::pair<const char*, double>> overrides) {
    auto values = test::defaultValues(flangerType());
    for (const auto& [id, value] : overrides)
        values[test::parameterIndex(flangerType(), id)] = value;
    return values;
}

/// Gain of one flanger setting at one frequency, with the modulation held still.
double measuredGain(const std::vector<double>& values, const double hz) {
    auto effect = test::makeRuntime(flangerType(), kSampleRate, kMaximumBlockSize, values);
    const auto input = test::sine(kLength, kSampleRate, hz, 0.25);
    const auto output = test::render(*effect, input, 256);
    return test::steadyGainDecibels(input.left, output.left, kSampleRate, hz, kSteadyBegin);
}

TEST(FlangerProcessorTest, NullsTheCombAtTheDelayPeriod) {
    const auto still = valuesWith({{"depth", 0.0}, {"feedback", 0.0}, {"mix", 50.0}});

    // A 2.5 ms delay cancels at 1 kHz, sums in phase at 1.2 kHz, and sits
    // between the two a quarter cycle further on.
    EXPECT_LT(measuredGain(still, 1'000.0), -20.0);
    EXPECT_GT(measuredGain(still, 1'200.0), -1.0);
    EXPECT_NEAR(measuredGain(still, 1'100.0), -3.0, 0.5);
}

TEST(FlangerProcessorTest, FollowsTheTransportAcrossBlockSizes) {
    const TimelineTimebase timebase;
    const auto transport = test::timelineTransport(timebase, kSampleRate, 0, true);
    const auto values =
        valuesWith({{"sync", 1.0}, {"note_division", 4.0}, {"depth", 100.0}, {"mix", 50.0}});
    const auto input = test::sine(kLength, kSampleRate, 1'000.0, 0.5);
    const auto render = [&](const int blockSize, const std::int64_t start) {
        auto effect = test::makeRuntime(flangerType(), kSampleRate, kMaximumBlockSize, values);
        return test::render(*effect, input, blockSize, {}, start, &transport);
    };

    const auto fine = render(64, kSeekSample);
    const auto coarse = render(512, kSeekSample);
    const auto fromStart = render(512, 0);

    // A seek reopens the modulation at the phase of the transport position, so
    // both block sizes agree, and the position itself changes the result.
    EXPECT_LT(test::maximumDifference(fine, coarse), 1.0e-5);
    EXPECT_GT(test::maximumDifference(fromStart, coarse), 0.01);
}

TEST(FlangerProcessorTest, CrossfadesTheTapAfterASeek) {
    const TimelineTimebase timebase;
    const auto transport = test::timelineTransport(timebase, kSampleRate, 0, true);
    auto effect = test::makeRuntime(
        flangerType(), kSampleRate, kMaximumBlockSize,
        valuesWith({{"sync", 1.0}, {"note_division", 4.0}, {"depth", 100.0}, {"mix", 50.0}}));
    const auto input = test::sine(kLength, kSampleRate, 1'000.0, 0.5);

    const auto primed = test::render(*effect, input, 256, {}, 0, &transport);
    // The transport jumps ten seconds ahead between the two halves.
    const auto reopened = test::render(*effect, input, 256, {},
                                       10 * static_cast<std::int64_t>(kSampleRate), &transport);

    // The jump moves the modulation, and the reopened half does not click.
    EXPECT_GT(test::maximumDifference(primed, reopened), 0.01);
    const auto residual =
        test::decibels(test::residualPeakAbove(reopened.left, kSampleRate, 4'000.0, 0, kLength));
    EXPECT_LT(residual, -40.0);
}

TEST(FlangerProcessorTest, GeneratesTheStereoPhaseOffset) {
    const auto render = [](const double stereoPhase) {
        auto effect = test::makeRuntime(
            flangerType(), kSampleRate, kMaximumBlockSize,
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

TEST(FlangerProcessorTest, StaysBoundedAndCentredWithBipolarFeedback) {
    for (const auto feedback : {-90.0, 90.0}) {
        SCOPED_TRACE(feedback);
        auto effect = test::makeRuntime(flangerType(), kSampleRate, kMaximumBlockSize,
                                        valuesWith({{"feedback", feedback}, {"mix", 100.0}}));
        const auto output =
            test::render(*effect, test::sine(2 * kLength, kSampleRate, 1'000.0, 1.0), 256);

        EXPECT_TRUE(output.isFinite());
        EXPECT_LT(output.peak(), 6.0f);
    }

    // A constant input charges the loop through the feedback path unless the DC
    // blocker removes its direct current first.
    auto effect = test::makeRuntime(flangerType(), kSampleRate, kMaximumBlockSize,
                                    valuesWith({{"feedback", 90.0}, {"mix", 100.0}}));
    auto constant = test::silence(kLength);
    std::fill(constant.left.begin(), constant.left.end(), 0.5f);
    std::fill(constant.right.begin(), constant.right.end(), 0.5f);
    const auto output = test::render(*effect, constant, 256);

    EXPECT_NEAR(test::meanValue(output.left), 0.5, 0.1);
}

}  // namespace
}  // namespace riffra::effects
