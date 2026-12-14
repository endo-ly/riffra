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
constexpr std::size_t kLength = 48'000;
constexpr std::size_t kSteadyBegin = 24'000;

const auto kType =
    test::projectedType({InternalEffectKind::compressor, InternalEffectMode::character});

TEST(CharacterCompressorProcessorTest, CompressesALoudSignalAndReportsGainReduction) {
    const auto values = test::valuesWith(kType, {{"pressure", 80.0}});
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);
    const auto input = test::sine(kLength, kSampleRate, 1000.0, 0.9);

    const auto output = test::render(*effect, input, 256);
    const auto reduction = effect->consumeGainReduction();
    const auto applied =
        test::steadyGainDecibels(input.left, output.left, kSampleRate, 1000.0, kSteadyBegin);

    EXPECT_LT(applied, -3.0) << "applied gain " << applied << " dB";
    EXPECT_LT(reduction.peakDb, 0.0f);
    EXPECT_LT(reduction.averageDb, 0.0f);
    EXPECT_EQ(effect->latencySamples(), 0);
}

TEST(CharacterCompressorProcessorTest, PawClawChangesTheTransientResponse) {
    const auto input = test::whiteNoise(8192, 0.9, 4242U);
    auto clawed = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                    test::valuesWith(kType, {{"paw_claw", 100.0}}));
    auto pawed = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                   test::valuesWith(kType, {{"paw_claw", -100.0}}));

    const auto clawedOutput = test::render(*clawed, input, 256);
    const auto pawedOutput = test::render(*pawed, input, 256);

    EXPECT_GT(test::maximumDifference(clawedOutput, pawedOutput), 0.01);
}

TEST(CharacterCompressorProcessorTest, KeepsTheStaticCurveMonotonic) {
    // Arrange: one second per step leaves the envelope settled; the second
    // half of each step is measured.
    constexpr std::size_t kStepSamples = 48'000;
    constexpr std::size_t kSettled = kStepSamples / 2;
    const std::array<double, 9> levels{-40.0, -35.0, -30.0, -25.0, -20.0, -15.0, -10.0, -5.0, 0.0};
    StereoBuffer input(kStepSamples * levels.size());
    for (std::size_t step = 0; step < levels.size(); ++step)
        test::place(
            test::sine(kStepSamples, kSampleRate, 1000.0, std::pow(10.0, levels[step] / 20.0)),
            input, step * kStepSamples);
    const auto levelOf = [&](const std::vector<float>& samples, const std::size_t step) {
        const auto begin = step * kStepSamples + kSettled;
        const auto end = (step + 1) * kStepSamples;
        return 20.0 * std::log10(std::max(test::rootMeanSquare(samples, begin, end), 1.0e-12));
    };

    for (const auto pressure : {0.0, 35.0, 85.0, 100.0})
        for (const auto mewiness : {0.0, 50.0, 100.0})
            for (const auto pawClaw : {-100.0, 0.0, 100.0}) {
                SCOPED_TRACE(pressure);
                SCOPED_TRACE(mewiness);
                SCOPED_TRACE(pawClaw);
                auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                                test::valuesWith(kType, {{"pressure", pressure},
                                                                         {"mewiness", mewiness},
                                                                         {"paw_claw", pawClaw}}));

                // Act
                const auto output = test::render(*effect, input, 256);

                // Assert: a louder step never comes out quieter.
                for (std::size_t step = 1; step < levels.size(); ++step)
                    EXPECT_GE(levelOf(output.left, step), levelOf(output.left, step - 1) - 0.1)
                        << levels[step] << " dBFS";
            }

    // A fast release pulls the coefficient up between cycles the most, so it
    // is the hardest case for the ratio limit.
    {
        SCOPED_TRACE("speed 100");
        auto effect = test::makeRuntime(
            kType, kSampleRate, kMaximumBlockSize,
            test::valuesWith(kType, {{"pressure", 100.0}, {"mewiness", 50.0}, {"speed", 100.0}}));

        // Act
        const auto output = test::render(*effect, input, 256);

        // Assert
        for (std::size_t step = 1; step < levels.size(); ++step)
            EXPECT_GE(levelOf(output.left, step), levelOf(output.left, step - 1) - 0.1)
                << levels[step] << " dBFS";
    }
}

TEST(CharacterCompressorProcessorTest, MatchesAnOfflineRenderAfterAdvanceSilence) {
    const auto values = test::valuesWith(kType, {{"pressure", 65.0}});
    const auto input = test::sine(4096, kSampleRate, 1000.0, 0.5);
    auto skipped = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);
    auto rendered = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);

    test::render(*skipped, input, 256);
    skipped->advanceSilence(8192);
    const auto afterSkip = test::render(*skipped, input, 256);

    test::render(*rendered, input, 256);
    test::render(*rendered, test::silence(8192), 256);
    const auto afterSilence = test::render(*rendered, input, 256);

    EXPECT_LT(test::maximumDifference(afterSkip, afterSilence), 1.0e-5);
}

}  // namespace
}  // namespace riffra::effects
