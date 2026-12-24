#include <gtest/gtest.h>

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <numbers>
#include <string>
#include <utility>
#include <vector>

#include "effects/InternalEffectTestSupport.h"

namespace riffra::effects {
namespace {

constexpr double kSampleRate = 48'000.0;
constexpr int kMaximumBlockSize = 512;
constexpr std::size_t kLength = 48'000;
constexpr std::size_t kSteadyBegin = 24'000;

const auto kType = test::effectType(InternalEffectKind::compressor);

/// Gain reduction one setting reports for one steady input.
double reportedReduction(const std::vector<double>& values, const test::StereoBuffer& input) {
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);
    test::render(*effect, input, 256);
    return static_cast<double>(effect->consumeGainReduction().peakDb);
}

/// Amplitude whose 5 ms RMS sits at `levelDb`.
double amplitudeForRmsLevel(const double levelDb) {
    return std::pow(10.0, levelDb / 20.0) * std::numbers::sqrt2;
}

TEST(CompressorProcessorTest, ReportsTheHardKneeLaw) {
    const auto values = test::valuesWith(kType, {{"detector", 1.0},
                                                 {"threshold_db", -20.0},
                                                 {"ratio", 4.0},
                                                 {"knee_db", 0.0},
                                                 {"attack_ms", 20.0},
                                                 {"release_ms", 200.0}});

    // A 5 ms RMS detector reports the steady level, so the law is exact.
    // 0.5 RMS is -6.02 dBFS, so the static reduction is -0.75 * 13.98 dB.
    EXPECT_NEAR(reportedReduction(values, test::sine(kLength, kSampleRate, 1000.0, 0.7071)), -10.48,
                0.05);
    EXPECT_NEAR(reportedReduction(
                    values, test::sine(kLength, kSampleRate, 1000.0, amplitudeForRmsLevel(-20.0))),
                0.0, 0.05);
}

TEST(CompressorProcessorTest, ReportsTheSoftKneeLaw) {
    const auto values = test::valuesWith(kType, {{"detector", 1.0},
                                                 {"threshold_db", -20.0},
                                                 {"ratio", 4.0},
                                                 {"knee_db", 12.0},
                                                 {"attack_ms", 20.0},
                                                 {"release_ms", 200.0}});

    // Exactly at the threshold a 12 dB knee reduces by slope * knee / 8.
    EXPECT_NEAR(reportedReduction(
                    values, test::sine(kLength, kSampleRate, 1000.0, amplitudeForRmsLevel(-20.0))),
                -1.125, 0.05);
    // Below the knee the compressor does not act.
    EXPECT_NEAR(reportedReduction(
                    values, test::sine(kLength, kSampleRate, 1000.0, amplitudeForRmsLevel(-40.0))),
                0.0, 0.05);
}

TEST(CompressorProcessorTest, DetectsTheLevelWithEitherDetector) {
    const auto shared =
        std::initializer_list<std::pair<const char*, double>>{{"threshold_db", -20.0},
                                                              {"ratio", 4.0},
                                                              {"knee_db", 0.0},
                                                              {"attack_ms", 0.1},
                                                              {"release_ms", 5.0}};
    const auto input = test::sine(kLength, kSampleRate, 1000.0, 0.5);

    const auto peak = reportedReduction(test::valuesWith(kType, shared), input);
    auto rmsValues = test::valuesWith(kType, shared);
    rmsValues[test::parameterIndex(kType, "detector")] = 1.0;
    const auto rms = reportedReduction(rmsValues, input);

    // The RMS of a sine sits 3.01 dB below its peak, so it reduces 0.75 * 3.01 dB less;
    // the peak detector lags slightly on its own, which takes a further share.
    EXPECT_NEAR(rms - peak, 2.26, 0.5);
}

TEST(CompressorProcessorTest, LinksBothChannels) {
    const auto values = test::valuesWith(
        kType, {{"threshold_db", -40.0}, {"ratio", 8.0}, {"knee_db", 0.0}, {"release_ms", 100.0}});
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);
    auto input = test::sine(kLength, kSampleRate, 1000.0, 0.5);
    for (std::size_t index = 0; index < input.right.size(); ++index) input.right[index] *= 0.25f;

    const auto output = test::render(*effect, input, 256);

    const auto left =
        test::steadyGainDecibels(input.left, output.left, kSampleRate, 1000.0, kSteadyBegin);
    const auto right =
        test::steadyGainDecibels(input.right, output.right, kSampleRate, 1000.0, kSteadyBegin);
    EXPECT_LT(left, -3.0);
    EXPECT_NEAR(left, right, 0.1);
}

TEST(CompressorProcessorTest, AttacksWithTheRequestedTimeConstant) {
    constexpr double kAttackMs = 40.0;
    const auto values = test::valuesWith(kType, {{"detector", 0.0},
                                                 {"threshold_db", -40.0},
                                                 {"ratio", 8.0},
                                                 {"knee_db", 0.0},
                                                 {"attack_ms", kAttackMs},
                                                 {"release_ms", 200.0}});
    auto steady = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);
    test::render(*steady, test::sine(kLength, kSampleRate, 1000.0, 0.5), 256);
    const auto settled = static_cast<double>(steady->consumeGainReduction().peakDb);
    ASSERT_LT(settled, -15.0);

    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);
    const auto block = test::sine(64, kSampleRate, 1000.0, 0.5);
    const auto target = settled * 0.632;
    auto elapsed = 0.0;
    auto current = 0.0;
    while (elapsed < 4.0 * kAttackMs) {
        test::render(*effect, block, 64);
        current = static_cast<double>(effect->consumeGainReduction().peakDb);
        elapsed += 1000.0 * static_cast<double>(block.size()) / kSampleRate;
        if (current <= target) break;
    }

    EXPECT_NEAR(elapsed, kAttackMs, 0.25 * kAttackMs) << "reached " << current << " dB";
}

TEST(CompressorProcessorTest, ReleasesWithTheRequestedTimeConstant) {
    constexpr double kReleaseMs = 100.0;
    const auto values = test::valuesWith(kType, {{"threshold_db", -40.0},
                                                 {"ratio", 8.0},
                                                 {"knee_db", 0.0},
                                                 {"attack_ms", 0.1},
                                                 {"release_ms", kReleaseMs}});
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);

    test::render(*effect, test::sine(kLength, kSampleRate, 1000.0, 0.5), 256);
    const auto settled = static_cast<double>(effect->consumeGainReduction().peakDb);
    ASSERT_LT(settled, -5.0);

    // A silent input drives the envelope back to unity, one release constant at a time.
    const auto block = test::silence(64);
    auto elapsed = 0.0;
    auto current = 0.0;
    const auto target = settled * (1.0 - 0.632);
    while (elapsed < 4.0 * kReleaseMs) {
        test::render(*effect, block, 64);
        current = static_cast<double>(effect->consumeGainReduction().peakDb);
        elapsed += 1000.0 * static_cast<double>(block.size()) / kSampleRate;
        if (current >= target) break;
    }

    EXPECT_NEAR(elapsed, kReleaseMs, 0.20 * kReleaseMs) << "reached " << current << " dB";
}

TEST(CompressorProcessorTest, IgnoresTheFundamentalThroughItsSidechainFilter) {
    const auto input = test::sine(kLength, kSampleRate, 50.0, 0.5);
    const auto withoutFilter = reportedReduction(
        test::valuesWith(
            kType,
            {{"threshold_db", -40.0}, {"ratio", 8.0}, {"knee_db", 0.0}, {"sc_freq_hz", 20.0}}),
        input);
    const auto withFilter = reportedReduction(
        test::valuesWith(
            kType,
            {{"threshold_db", -40.0}, {"ratio", 8.0}, {"knee_db", 0.0}, {"sc_freq_hz", 300.0}}),
        input);

    EXPECT_LT(withoutFilter, -20.0);
    EXPECT_GT(withFilter - withoutFilter, 10.0);
}

TEST(CompressorProcessorTest, CompressesOnlyTheBandOfItsBandPassSidechain) {
    const auto values = test::valuesWith(kType, {{"threshold_db", -30.0},
                                                 {"ratio", 8.0},
                                                 {"knee_db", 0.0},
                                                 {"sc_mode", 1.0},
                                                 {"sc_freq_hz", 6'000.0},
                                                 {"sc_q", 4.0}});

    const auto inBand = reportedReduction(values, test::sine(kLength, kSampleRate, 6'000.0, 0.25));
    const auto below = reportedReduction(values, test::sine(kLength, kSampleRate, 500.0, 0.25));
    const auto above = reportedReduction(values, test::sine(kLength, kSampleRate, 18'000.0, 0.25));

    EXPECT_LT(inBand, -10.0);
    EXPECT_NEAR(below, 0.0, 0.01);
    EXPECT_NEAR(above, 0.0, 0.01);
}

TEST(CompressorProcessorTest, ReducesFromTheExternalSidechain) {
    const auto values = test::valuesWith(kType, {{"threshold_db", -20.0},
                                                 {"ratio", 4.0},
                                                 {"knee_db", 0.0},
                                                 {"attack_ms", 0.1},
                                                 {"release_ms", 5.0}});
    const auto quietMain = test::sine(4096, kSampleRate, 1000.0, 0.001);
    const auto loudKey = test::sine(4096, kSampleRate, 1000.0, 0.5);
    const auto silentKey = test::silence(4096);

    auto keyed = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);
    const std::array<const float*, 2> quietInputs{quietMain.left.data(), quietMain.right.data()};
    const std::array<const float*, 2> loudSidechain{loudKey.left.data(), loudKey.right.data()};
    std::array<float, 4096> left{};
    std::array<float, 4096> right{};
    const std::array<float*, 2> output{left.data(), right.data()};
    keyed->process(quietInputs.data(), 2, loudSidechain.data(), 2, output.data(), 2,
                   static_cast<int>(loudKey.size()), nullptr, {}, 0, true, nullptr);
    EXPECT_NEAR(static_cast<double>(keyed->consumeGainReduction().peakDb), -10.48, 0.4);

    auto unkeyed = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);
    const std::array<const float*, 2> loudInputs{loudKey.left.data(), loudKey.right.data()};
    const std::array<const float*, 2> silentSidechain{silentKey.left.data(),
                                                      silentKey.right.data()};
    unkeyed->process(loudInputs.data(), 2, silentSidechain.data(), 2, output.data(), 2,
                     static_cast<int>(loudKey.size()), nullptr, {}, 0, true, nullptr);
    EXPECT_NEAR(static_cast<double>(unkeyed->consumeGainReduction().peakDb), 0.0, 1.0e-3);
}

TEST(CompressorProcessorTest, PassesThroughAtZeroMix) {
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                    test::valuesWith(kType, {{"mix", 0.0}}));
    // The dry/wet smoother has to settle before the effect is a pure pass-through.
    test::render(*effect, test::silence(8192), 256);
    const auto input = test::whiteNoise(4096, 0.5, 11U);

    const auto output = test::render(*effect, input, 256);

    EXPECT_EQ(test::maximumDifference(input, output), 0.0);
}

TEST(CompressorProcessorTest, ReportsTheReductionItApplies) {
    const auto values = test::valuesWith(kType, {{"detector", 1.0},
                                                 {"threshold_db", -30.0},
                                                 {"ratio", 4.0},
                                                 {"knee_db", 0.0},
                                                 {"attack_ms", 20.0},
                                                 {"release_ms", 200.0}});
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);
    const auto input = test::sine(kLength, kSampleRate, 1000.0, 0.5);

    const auto output = test::render(*effect, input, 256);
    const auto reported = static_cast<double>(effect->consumeGainReduction().averageDb);
    const auto applied =
        test::steadyGainDecibels(input.left, output.left, kSampleRate, 1000.0, kSteadyBegin);

    EXPECT_NEAR(applied, reported, 0.3);
}

TEST(CompressorProcessorTest, MatchesAnOfflineRenderAfterAdvanceSilence) {
    const auto values =
        test::valuesWith(kType, {{"threshold_db", -30.0}, {"ratio", 6.0}, {"release_ms", 120.0}});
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
