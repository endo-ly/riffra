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

constexpr int kMaximumBlockSize = 512;
constexpr std::size_t kLength = 24'000;
/// Carrier the envelope is measured on; its period divides the RMS window.
constexpr double kCarrierHz = 200.0;
/// Modulation rate whose period the envelope measurement checks.
constexpr double kRateHz = 2.0;
/// RMS window of the envelope, in seconds; one carrier period at 200 Hz.
constexpr double kWindowSeconds = 0.005;

const auto kType = test::effectType(InternalEffectKind::chorus);

/// RMS of one channel in consecutive windows of `windowSeconds`.
std::vector<double> windowRms(const std::vector<float>& samples, const double sampleRate) {
    const auto window = static_cast<std::size_t>(std::llround(kWindowSeconds * sampleRate));
    std::vector<double> series;
    for (std::size_t begin = 0; begin + window <= samples.size(); begin += window) {
        auto sum = 0.0;
        for (auto index = begin; index < begin + window; ++index) {
            const auto value = static_cast<double>(samples[index]);
            sum += value * value;
        }
        series.push_back(std::sqrt(sum / static_cast<double>(window)));
    }
    return series;
}

/// Mean of a series.
double meanOf(const std::vector<double>& series) {
    auto sum = 0.0;
    for (const auto value : series) sum += value;
    return series.empty() ? 0.0 : sum / static_cast<double>(series.size());
}

/// Root mean square of one channel inside `[begin, end)`.
double windowRmsValue(const std::vector<float>& samples, const std::size_t begin,
                      const std::size_t end) {
    auto sum = 0.0;
    const auto last = std::min(end, samples.size());
    for (auto index = begin; index < last; ++index) {
        const auto value = static_cast<double>(samples[index]);
        sum += value * value;
    }
    const auto count = static_cast<double>(last > begin ? last - begin : 0);
    return count > 0.0 ? std::sqrt(sum / count) : 0.0;
}

/// Dominant period of the envelope, in seconds, by autocorrelation search.
double envelopePeriod(const std::vector<double>& series) {
    const auto mean = meanOf(series);
    std::vector<double> centered(series.size());
    auto power = 0.0;
    for (std::size_t index = 0; index < series.size(); ++index) {
        centered[index] = series[index] - mean;
        power += centered[index] * centered[index];
    }
    const auto minLag = static_cast<std::size_t>(0.30 / kWindowSeconds);
    const auto maxLag = static_cast<std::size_t>(0.80 / kWindowSeconds);
    auto bestLag = minLag;
    auto bestCorrelation = -1.0;
    for (auto lag = minLag; lag <= maxLag && lag < centered.size(); ++lag) {
        auto correlation = 0.0;
        for (std::size_t index = 0; index + lag < centered.size(); ++index)
            correlation += centered[index] * centered[index + lag];
        correlation /= power;
        if (correlation > bestCorrelation) {
            bestCorrelation = correlation;
            bestLag = lag;
        }
    }
    return static_cast<double>(bestLag) * kWindowSeconds;
}

/// Render of one chorus setting at one sample rate.
StereoBuffer chorusRender(const double sampleRate, const std::vector<double>& values,
                          const StereoBuffer& input) {
    auto effect = test::makeRuntime(kType, sampleRate, kMaximumBlockSize, values);
    return test::render(*effect, input, 256);
}

TEST(ChorusProcessorTest, ModulatesAtTheSamePhysicalRateAndDepthAtEverySampleRate) {
    for (const auto sampleRate : {48'000.0, 192'000.0}) {
        SCOPED_TRACE(sampleRate);
        const auto length = static_cast<std::size_t>(2.5 * sampleRate);
        const auto input = test::sine(length, sampleRate, kCarrierHz, 0.5);

        const auto deep = chorusRender(
            sampleRate,
            test::valuesWith(kType, {{"rate_hz", kRateHz}, {"depth_ms", 12.0}, {"mix", 100.0}}),
            input);

        // The envelope repeats once per modulation cycle at both rates.
        EXPECT_NEAR(envelopePeriod(windowRms(deep.left, sampleRate)), 1.0 / kRateHz, 0.08);

        // The deeper sweep smears the carrier phase over full cycles, so
        // less of the output energy stays on the carrier tone, at the same
        // physical depth at both rates.
        const auto shallow = chorusRender(
            sampleRate,
            test::valuesWith(kType, {{"rate_hz", kRateHz}, {"depth_ms", 0.5}, {"mix", 100.0}}),
            input);
        const auto tonality = [&](const StereoBuffer& rendered) {
            const auto begin = rendered.left.size() / 2;
            const auto tone = test::magnitudeAt(rendered.left, sampleRate, kCarrierHz, begin,
                                                rendered.left.size());
            const auto level = windowRmsValue(rendered.left, begin, rendered.left.size());
            return tone / (std::sqrt(2.0) * std::max(level, 1.0e-12));
        };
        EXPECT_LT(tonality(deep), 0.7 * tonality(shallow));
    }
}

TEST(ChorusProcessorTest, KeepsTheChannelsIndependent) {
    StereoBuffer input(kLength);
    const auto lowOmega = 2.0 * std::numbers::pi * 1000.0 / 48'000.0;
    const auto highOmega = 2.0 * std::numbers::pi * 2500.0 / 48'000.0;
    for (std::size_t index = 0; index < kLength; ++index) {
        input.left[index] =
            static_cast<float>(0.5 * std::sin(lowOmega * static_cast<double>(index)));
        input.right[index] =
            static_cast<float>(0.5 * std::sin(highOmega * static_cast<double>(index)));
    }
    const auto output = chorusRender(48'000.0, test::valuesWith(kType, {{"mix", 100.0}}), input);

    // Each channel carries its own tone through its own taps.
    EXPECT_GT(test::magnitudeAt(output.left, 48'000.0, 1000.0, kLength / 2, kLength),
              4.0 * test::magnitudeAt(output.left, 48'000.0, 2500.0, kLength / 2, kLength));
    EXPECT_GT(test::magnitudeAt(output.right, 48'000.0, 2500.0, kLength / 2, kLength),
              4.0 * test::magnitudeAt(output.right, 48'000.0, 1000.0, kLength / 2, kLength));
    EXPECT_GT(test::maximumDifference(output, input), 0.05);
}

TEST(ChorusProcessorTest, PassesTheDrySignalAtZeroMix) {
    const auto input = test::whiteNoise(8192, 0.5, 12345U);
    const auto output = chorusRender(48'000.0, test::valuesWith(kType, {{"mix", 0.0}}), input);

    EXPECT_EQ(test::maximumDifference(output, input), 0.0);
}

TEST(ChorusProcessorTest, MatchesAnOfflineRenderAfterAdvanceSilence) {
    const auto values = test::valuesWith(kType, {{"rate_hz", kRateHz}, {"depth_ms", 8.0}});
    auto skipped = test::makeRuntime(kType, 48'000.0, kMaximumBlockSize, values);
    auto rendered = test::makeRuntime(kType, 48'000.0, kMaximumBlockSize, values);
    const auto probe = test::sine(4096, 48'000.0, 1000.0, 0.5);

    skipped->advanceSilence(8192);
    const auto afterSkip = test::render(*skipped, probe, 256);
    static_cast<void>(test::render(*rendered, test::silence(8192), 256));
    const auto afterSilence = test::render(*rendered, probe, 256);

    EXPECT_LT(test::maximumDifference(afterSkip, afterSilence), 1.0e-5);
}

}  // namespace
}  // namespace riffra::effects
