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

/// Correlation of the two channels over everything after `begin`.
double channelCorrelation(const StereoBuffer& buffer, const std::size_t begin) {
    auto leftPower = 0.0;
    auto rightPower = 0.0;
    auto cross = 0.0;
    for (auto index = begin; index < buffer.size(); ++index) {
        const auto left = static_cast<double>(buffer.left[index]);
        const auto right = static_cast<double>(buffer.right[index]);
        leftPower += left * left;
        rightPower += right * right;
        cross += left * right;
    }
    return cross / std::sqrt(std::max(leftPower * rightPower, 1.0e-24));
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
            const auto level = test::rootMeanSquare(rendered.left, begin, rendered.left.size());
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

TEST(ChorusProcessorTest, WidensAMonoInput) {
    // Arrange: the same noise on both channels, fully wet.
    auto input = test::whiteNoise(48'000, 0.5, 99U);
    input.right = input.left;

    // Act
    const auto output = chorusRender(48'000.0, test::valuesWith(kType, {{"mix", 100.0}}), input);

    // Assert
    EXPECT_LE(channelCorrelation(output, output.size() / 2), 0.5);
}

TEST(ChorusProcessorTest, KeepsTheWetLevelAboveTheLowEnd) {
    const auto values = test::valuesWith(kType, {{"mix", 100.0}});

    // Act: the band above the wet high pass keeps the dry level.
    const auto noise = test::whiteNoise(48'000, 0.5, 4242U);
    const auto wetNoise = chorusRender(48'000.0, values, noise);
    auto dryBand = noise.left;
    auto wetBand = wetNoise.left;
    test::applyHighPass(dryBand, 48'000.0, 200.0);
    test::applyHighPass(wetBand, 48'000.0, 200.0);
    test::applyLowPass(dryBand, 48'000.0, 10'000.0);
    test::applyLowPass(wetBand, 48'000.0, 10'000.0);
    const auto begin = dryBand.size() / 2;
    const auto bandGain = 20.0 * std::log10(test::rootMeanSquare(wetBand, begin, wetBand.size()) /
                                            test::rootMeanSquare(dryBand, begin, dryBand.size()));

    // Act: a tone below the corner stays with the dry signal.
    const auto low = test::sine(48'000, 48'000.0, 60.0, 0.5);
    const auto wetLow = chorusRender(48'000.0, values, low);
    const auto lowBegin = low.left.size() / 2;
    const auto lowGain =
        20.0 * std::log10(test::rootMeanSquare(wetLow.left, lowBegin, low.left.size()) /
                          test::rootMeanSquare(low.left, lowBegin, low.left.size()));

    // Assert
    EXPECT_NEAR(bandGain, 0.0, 1.5) << bandGain;
    EXPECT_LT(lowGain, -6.0) << lowGain;
}

/// Earliest delay at which a pulse train reaches the output, in samples.
std::size_t earliestPulseDelay(const StereoBuffer& output, const std::size_t spacing) {
    auto earliest = output.size();
    for (std::size_t start = 0; start + spacing <= output.size(); start += spacing) {
        const auto end = start + spacing;
        auto peak = 0.0;
        for (auto index = start; index < end; ++index)
            peak = std::max(peak, std::abs(static_cast<double>(output.left[index])));
        if (peak < 1.0e-6) continue;
        for (auto index = start; index < end; ++index)
            if (std::abs(static_cast<double>(output.left[index])) >= 0.05 * peak) {
                earliest = std::min(earliest, index - start);
                break;
            }
    }
    return earliest;
}

TEST(ChorusProcessorTest, KeepsTheBaseDelayIndependentOfDepth) {
    // Arrange: pulses far enough apart that each response is isolated, and a
    // fast sweep that samples the whole modulation cycle several times.
    constexpr std::size_t kSpacing = 1920;
    constexpr std::size_t kPulses = 25;
    constexpr std::size_t kBaseSamples = 336;
    StereoBuffer input(kSpacing * kPulses);
    for (std::size_t pulse = 0; pulse < kPulses; ++pulse) {
        input.left[pulse * kSpacing] = 1.0f;
        input.right[pulse * kSpacing] = 1.0f;
    }

    for (const auto depth : {0.5, 2.0, 5.0, 10.0, 15.0}) {
        SCOPED_TRACE(depth);
        auto effect = test::makeRuntime(
            kType, 48'000.0, kMaximumBlockSize,
            test::valuesWith(kType, {{"rate_hz", 5.0}, {"depth_ms", depth}, {"mix", 100.0}}));

        // Act
        const auto output = test::render(*effect, input, 256);
        const auto earliest = earliestPulseDelay(output, kSpacing);

        // Assert: depth sweeps above the 7 ms base, never below it.
        EXPECT_GE(earliest, kBaseSamples - 48) << earliest;
        EXPECT_LT(earliest, kSpacing);
    }
}

}  // namespace
}  // namespace riffra::effects
