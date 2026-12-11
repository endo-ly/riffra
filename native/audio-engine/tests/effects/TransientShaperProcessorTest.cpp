#include <gtest/gtest.h>

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <numbers>
#include <utility>
#include <vector>

#include "effects/InternalEffectTestSupport.h"

namespace riffra::effects {
namespace {

using test::StereoBuffer;

constexpr double kSampleRate = 48'000.0;
constexpr int kMaximumBlockSize = 512;
constexpr std::size_t kLength = 48'000;
constexpr std::size_t kBurstSamples = 1920;
constexpr std::size_t kAttackWindow = 480;

InternalEffectTypeSpec shaperType() {
    return test::projectedType({InternalEffectKind::transient_shaper, CompressorMode::clean});
}

std::vector<double> valuesWith(std::initializer_list<std::pair<const char*, double>> overrides) {
    auto values = test::defaultValues(shaperType());
    for (const auto& [id, value] : overrides)
        values[test::parameterIndex(shaperType(), id)] = value;
    return values;
}

/// Tone burst that starts after 50 ms and lasts 40 ms.
StereoBuffer burst(const std::size_t size) {
    StereoBuffer buffer(size);
    const auto start = static_cast<std::size_t>(0.05 * kSampleRate);
    for (std::size_t index = start; index < std::min(size, start + kBurstSamples); ++index) {
        const auto value =
            static_cast<float>(0.5 * std::sin(2.0 * std::numbers::pi * 1000.0 *
                                              static_cast<double>(index - start) / kSampleRate));
        buffer.left[index] = value;
        buffer.right[index] = value;
    }
    return buffer;
}

/// 440 Hz tone whose amplitude decays with a 100 ms time constant.
StereoBuffer decay(const std::size_t size) {
    StereoBuffer buffer(size);
    for (std::size_t index = 0; index < size; ++index) {
        const auto envelope = std::exp(-static_cast<double>(index) / (0.1 * kSampleRate));
        const auto value = static_cast<float>(
            0.5 * envelope *
            std::sin(2.0 * std::numbers::pi * 440.0 * static_cast<double>(index) / kSampleRate));
        buffer.left[index] = value;
        buffer.right[index] = value;
    }
    return buffer;
}

double peakBetween(const std::vector<float>& samples, const std::size_t begin,
                   const std::size_t end) {
    auto peak = 0.0;
    for (auto index = begin; index < std::min(end, samples.size()); ++index)
        peak = std::max(peak, std::abs(static_cast<double>(samples[index])));
    return peak;
}

double rmsBetween(const std::vector<float>& samples, const std::size_t begin,
                  const std::size_t end) {
    auto power = 0.0;
    for (auto index = begin; index < std::min(end, samples.size()); ++index)
        power += static_cast<double>(samples[index]) * samples[index];
    return std::sqrt(power / static_cast<double>(end - begin));
}

double attackGain(const StereoBuffer& input) {
    const auto start = static_cast<std::size_t>(0.05 * kSampleRate);
    auto effect = test::makeRuntime(shaperType(), kSampleRate, kMaximumBlockSize,
                                    valuesWith({{"attack", 100.0}}));
    const auto output = test::render(*effect, input, 256);
    return 20.0 * std::log10(peakBetween(output.left, start, start + kAttackWindow) /
                             peakBetween(input.left, start, start + kAttackWindow));
}

TEST(TransientShaperProcessorTest, PassesTheDefaultSettingUnchanged) {
    auto effect = test::makeRuntime(shaperType(), kSampleRate, kMaximumBlockSize);
    const auto input = test::whiteNoise(4096, 0.5, 7U);

    const auto output = test::render(*effect, input, 256);

    EXPECT_EQ(test::maximumDifference(input, output), 0.0);
}

TEST(TransientShaperProcessorTest, ShapesTheAttackOfABurst) {
    const auto input = burst(19'200);
    const auto start = static_cast<std::size_t>(0.05 * kSampleRate);
    const auto source = peakBetween(input.left, start, start + kAttackWindow);
    for (const auto [attack, above] :
         std::vector<std::pair<double, bool>>{{100.0, true}, {-100.0, false}}) {
        SCOPED_TRACE(attack);
        auto effect = test::makeRuntime(shaperType(), kSampleRate, kMaximumBlockSize,
                                        valuesWith({{"attack", attack}}));
        const auto output = test::render(*effect, input, 256);
        const auto gain =
            20.0 * std::log10(peakBetween(output.left, start, start + kAttackWindow) / source);
        if (above)
            EXPECT_GT(gain, 6.0);
        else
            EXPECT_LT(gain, -3.0);
    }
}

TEST(TransientShaperProcessorTest, ShapesTheDecayOfASound) {
    const auto input = decay(38'400);
    const auto begin = static_cast<std::size_t>(0.15 * kSampleRate);
    const auto end = static_cast<std::size_t>(0.35 * kSampleRate);
    const auto source = rmsBetween(input.left, begin, end);
    for (const auto [sustain, above] :
         std::vector<std::pair<double, bool>>{{100.0, true}, {-100.0, false}}) {
        SCOPED_TRACE(sustain);
        auto effect = test::makeRuntime(shaperType(), kSampleRate, kMaximumBlockSize,
                                        valuesWith({{"sustain", sustain}}));
        const auto output = test::render(*effect, input, 256);
        const auto gain = 20.0 * std::log10(rmsBetween(output.left, begin, end) / source);
        if (above)
            EXPECT_GT(gain, 6.0);
        else
            EXPECT_LT(gain, -6.0);
    }
}

TEST(TransientShaperProcessorTest, IgnoresTheNoiseFloor) {
    auto effect = test::makeRuntime(shaperType(), kSampleRate, kMaximumBlockSize,
                                    valuesWith({{"sustain", 100.0}}));
    const auto input = test::whiteNoise(kLength, 0.0001, 5U);

    const auto output = test::render(*effect, input, 256);

    const auto gain = 20.0 * std::log10(rmsBetween(output.left, kLength / 2, kLength) /
                                        rmsBetween(input.left, kLength / 2, kLength));
    EXPECT_NEAR(gain, 0.0, 0.05);
}

TEST(TransientShaperProcessorTest, KeepsLowNotesFreeOfEnvelopeDistortion) {
    const auto input = test::sine(72'000, kSampleRate, 60.0, 0.5);
    constexpr std::size_t kBegin = 24'000;
    constexpr std::size_t kEnd = 48'000;
    for (const auto attack : {-100.0, 100.0}) {
        SCOPED_TRACE(attack);
        auto effect = test::makeRuntime(shaperType(), kSampleRate, kMaximumBlockSize,
                                        valuesWith({{"attack", attack}}));
        const auto output = test::render(*effect, input, 256);
        const auto fundamental = test::magnitudeAt(output.left, kSampleRate, 60.0, kBegin, kEnd);
        auto harmonics = 0.0;
        for (auto harmonic = 2; harmonic <= 20; ++harmonic) {
            const auto magnitude =
                test::magnitudeAt(output.left, kSampleRate, 60.0 * harmonic, kBegin, kEnd);
            harmonics += magnitude * magnitude;
        }
        EXPECT_LT(20.0 * std::log10(std::sqrt(harmonics) / fundamental), -60.0);
    }
}

TEST(TransientShaperProcessorTest, LinksBothChannels) {
    auto input = burst(19'200);
    for (auto& value : input.right) value *= 0.25f;
    auto effect = test::makeRuntime(shaperType(), kSampleRate, kMaximumBlockSize,
                                    valuesWith({{"attack", 100.0}}));

    const auto output = test::render(*effect, input, 256);

    const auto start = static_cast<std::size_t>(0.05 * kSampleRate);
    auto difference = 0.0;
    for (std::size_t index = start; index < start + kBurstSamples; ++index) {
        if (std::abs(input.left[index]) < 1.0e-4f) continue;
        const auto left = static_cast<double>(output.left[index] / input.left[index]);
        const auto right = static_cast<double>(output.right[index] / input.right[index]);
        difference = std::max(difference, std::abs(left - right));
    }
    EXPECT_LT(difference, 1.0e-3);
}

TEST(TransientShaperProcessorTest, AppliesTheSameGainAtEveryLevel) {
    auto input = burst(19'200);
    const auto loud = attackGain(input);
    for (auto& value : input.left) value *= 0.125f;
    for (auto& value : input.right) value *= 0.125f;
    const auto quiet = attackGain(input);

    EXPECT_NEAR(loud, quiet, 0.05);
}

TEST(TransientShaperProcessorTest, MatchesAnOfflineRenderAfterAdvanceSilence) {
    const auto input = decay(9600);
    for (const auto sustain : {0.0, 100.0}) {
        SCOPED_TRACE(sustain);
        auto skipped = test::makeRuntime(shaperType(), kSampleRate, kMaximumBlockSize,
                                         valuesWith({{"sustain", sustain}}));
        auto rendered = test::makeRuntime(shaperType(), kSampleRate, kMaximumBlockSize,
                                          valuesWith({{"sustain", sustain}}));

        static_cast<void>(test::render(*skipped, input, 256));
        skipped->advanceSilence(8192);
        const auto afterSkip = test::render(*skipped, input, 256);

        static_cast<void>(test::render(*rendered, input, 256));
        static_cast<void>(test::render(*rendered, test::silence(8192), 256));
        const auto afterSilence = test::render(*rendered, input, 256);

        EXPECT_LT(test::maximumDifference(afterSkip, afterSilence), 1.0e-5);
    }
}

}  // namespace
}  // namespace riffra::effects
