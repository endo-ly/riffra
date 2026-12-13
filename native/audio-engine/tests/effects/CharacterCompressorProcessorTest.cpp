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

TEST(CharacterCompressorProcessorTest, ReportsNoLatency) {
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize);
    EXPECT_EQ(effect->latencySamples(), 0);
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
