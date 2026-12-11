#include <gtest/gtest.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <numbers>
#include <numeric>
#include <string>
#include <utility>
#include <vector>

#include "effects/InternalEffectTestSupport.h"

namespace riffra::effects {
namespace {

using test::StereoBuffer;

constexpr double kSampleRate = 48'000.0;
constexpr int kMaximumBlockSize = 512;
constexpr std::size_t kLength = 48'000;
// Measurement starts well after the 5 ms parameter smoothing settled.
constexpr std::size_t kSteadyBegin = 24'000;

InternalEffectTypeSpec filterType() {
    return test::projectedType({InternalEffectKind::filter, CompressorMode::clean});
}

std::vector<double> valuesWith(std::initializer_list<std::pair<const char*, double>> overrides) {
    auto values = test::defaultValues(filterType());
    for (const auto& [id, value] : overrides)
        values[test::parameterIndex(filterType(), id)] = value;
    return values;
}

/// Gain in dB of one setting at one frequency over whole periods of `begin`.
double exactGain(const std::vector<float>& input, const std::vector<float>& output,
                 const double sampleRate, const double hz, const std::size_t begin) {
    const auto fs = static_cast<std::int64_t>(std::llround(sampleRate));
    const auto frequency = static_cast<std::int64_t>(std::llround(hz));
    const auto samplesPerPeriod = fs / std::gcd(fs, frequency);
    const auto count = (input.size() - begin) / static_cast<std::size_t>(samplesPerPeriod) *
                       static_cast<std::size_t>(samplesPerPeriod);
    const auto end = begin + count;
    const auto source = test::magnitudeAt(input, sampleRate, hz, begin, end);
    const auto rendered = test::magnitudeAt(output, sampleRate, hz, begin, end);
    return 20.0 * std::log10(std::max(rendered, 1.0e-12) / std::max(source, 1.0e-12));
}

/// Gain in dB of one setting at one frequency.
double measuredGain(const std::vector<double>& values, const double hz,
                    const double sampleRate = kSampleRate, const double amplitude = 0.25) {
    auto effect = test::makeRuntime(filterType(), sampleRate, kMaximumBlockSize, values);
    const auto input = test::sine(kLength, sampleRate, hz, amplitude);
    const auto output = test::render(*effect, input, 256);
    return test::steadyGainDecibels(input.left, output.left, sampleRate, hz, kSteadyBegin);
}

/// Highest gain of a sine sweep, and the frequency that produced it.
std::pair<double, double> resonancePeak(const double slope) {
    auto maximum = -100.0;
    auto at = 0.0;
    for (const auto hz : {950.0, 975.0, 985.0, 995.0, 1000.0, 1005.0, 1015.0, 1025.0, 1050.0}) {
        const auto gain = measuredGain(valuesWith({{"slope", slope}, {"resonance", 100.0}}), hz,
                                       kSampleRate, 1.0);
        if (gain > maximum) {
            maximum = gain;
            at = hz;
        }
    }
    return {maximum, at};
}

double rmsBetween(const std::vector<float>& samples, const std::size_t begin,
                  const std::size_t end) {
    auto power = 0.0;
    for (auto index = begin; index < std::min(end, samples.size()); ++index)
        power += static_cast<double>(samples[index]) * samples[index];
    return std::sqrt(power / static_cast<double>(end - begin));
}

/// Renders a stereo signal while one parameter jumps to `changed` at `change`.
StereoBuffer renderSwitch(const std::vector<double>& initial, const std::vector<double>& changed,
                          const std::size_t change, const StereoBuffer& input) {
    auto effect = test::makeRuntime(filterType(), kSampleRate, kMaximumBlockSize, initial);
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

TEST(FilterProcessorTest, ShapesEveryResponseAtTheRequestedSlope) {
    struct Check final {
        int type = 0;
        std::string name;
        double passbandHz = 1000.0;
        double nearHz = 1000.0;
        double farHz = 1000.0;
        double decibelsPerOctave = 0.0;
    };
    const std::array checks{
        Check{0, "low pass", 250.0, 2000.0, 4000.0, 12.0},
        Check{2, "high pass", 4000.0, 500.0, 250.0, 12.0},
        Check{1, "band pass", 1000.0, 500.0, 250.0, 6.0},
    };
    for (const auto& check : checks) {
        for (const auto slope : {0.0, 1.0}) {
            SCOPED_TRACE(check.name + " slope " + std::to_string(static_cast<int>(slope)));
            const auto values = valuesWith({{"filter_type", static_cast<double>(check.type)},
                                            {"slope", slope},
                                            {"cutoff_hz", 1000.0},
                                            {"resonance", 0.0}});
            EXPECT_NEAR(measuredGain(values, check.passbandHz), 0.0, 0.1);
            const auto skirt =
                measuredGain(values, check.farHz) - measuredGain(values, check.nearHz);
            const auto expected = check.decibelsPerOctave * (slope == 0.0 ? 1.0 : 2.0);
            EXPECT_NEAR(skirt, -expected, slope == 0.0 ? 1.0 : 1.5);
        }
    }
}

TEST(FilterProcessorTest, KeepsBothChannelsIndependent) {
    auto input = test::sine(kLength, kSampleRate, 250.0, 0.25);
    const auto right = test::sine(kLength, kSampleRate, 4000.0, 0.25);
    input.right = right.right;
    auto effect =
        test::makeRuntime(filterType(), kSampleRate, kMaximumBlockSize,
                          valuesWith({{"slope", 1.0}, {"cutoff_hz", 1000.0}, {"resonance", 0.0}}));

    const auto output = test::render(*effect, input, 256);

    EXPECT_NEAR(test::steadyGainDecibels(input.left, output.left, kSampleRate, 250.0, kSteadyBegin),
                0.0, 0.1);
    EXPECT_LT(
        test::steadyGainDecibels(input.right, output.right, kSampleRate, 4000.0, kSteadyBegin),
        -40.0);
}

TEST(FilterProcessorTest, KeepsTheTopOctaveSmoothAtFortyFourOne) {
    std::array<double, 2> top{};
    for (const auto slope : {0.0, 1.0}) {
        SCOPED_TRACE(slope);
        const auto renderGain = [&](const double hz) {
            const auto input = test::sine(kLength, 44'100.0, hz, 0.25);
            auto runtime = test::makeRuntime(
                filterType(), 44'100.0, kMaximumBlockSize,
                valuesWith({{"slope", slope}, {"cutoff_hz", 20'000.0}, {"resonance", 0.0}}));
            const auto output = test::render(*runtime, input, 256);
            return exactGain(input.left, output.left, 44'100.0, hz, 16'000);
        };
        EXPECT_NEAR(renderGain(1000.0), 0.0, 0.05);
        EXPECT_LT(std::abs(renderGain(10'000.0)), 0.5);
        // A 20 kHz Butterworth corner at 44.1 kHz droops by about 2.1 dB
        // (12 dB/oct) and 1.5 dB (24 dB/oct) at 18 kHz.
        top[static_cast<std::size_t>(slope)] = renderGain(18'000.0);
        EXPECT_GT(top[static_cast<std::size_t>(slope)], -2.5);
        EXPECT_LT(top[static_cast<std::size_t>(slope)], -0.8);
    }
    EXPECT_GT(top[1], top[0]);
}

TEST(FilterProcessorTest, ReachesTheResonancePeakOfBothSlopes) {
    for (const auto slope : {0.0, 1.0}) {
        SCOPED_TRACE(slope);
        const auto [gain, hz] = resonancePeak(slope);
        EXPECT_NEAR(gain, 18.0, 1.5);
        EXPECT_GT(hz, 950.0);
        EXPECT_LT(hz, 1050.0);
    }
}

TEST(FilterProcessorTest, KeepsTheDrivenPeakBoundedAndTheRmsGrowing) {
    const auto amplitude = std::pow(10.0, -18.0 / 20.0) * std::numbers::sqrt3;
    auto previousRms = 0.0;
    for (const auto drive : {0.0, 6.0, 12.0, 18.0, 24.0}) {
        SCOPED_TRACE(drive);
        auto effect = test::makeRuntime(filterType(), kSampleRate, kMaximumBlockSize,
                                        valuesWith({{"drive_db", drive}, {"resonance", 0.0}}));
        const auto input = test::whiteNoise(kLength, amplitude, 7U);
        const auto output = test::render(*effect, input, 256);
        EXPECT_LE(output.peak(), 1.0f);
        const auto rms = rmsBetween(output.left, kSteadyBegin, kLength);
        EXPECT_GT(rms, previousRms);
        previousRms = rms;
    }
}

TEST(FilterProcessorTest, SuppressesAliasingAtHighDrive) {
    auto effect = test::makeRuntime(filterType(), kSampleRate, kMaximumBlockSize,
                                    valuesWith({{"filter_type", 2.0},
                                                {"slope", 0.0},
                                                {"cutoff_hz", 20.0},
                                                {"resonance", 0.0},
                                                {"drive_db", 18.0}}));
    // -24 dBFS keeps every folded harmonic of the driven sine below the limit.
    const auto input = test::sine(96'000, kSampleRate, 5000.0, 0.0625);
    const auto output = test::render(*effect, input, 256);
    constexpr std::size_t kBegin = 48'000;
    constexpr std::size_t kEnd = 96'000;
    const auto fundamental = test::magnitudeAt(output.left, kSampleRate, 5000.0, kBegin, kEnd);
    auto largest = 0.0;
    for (const auto hz : {1000.0, 3000.0, 7000.0, 9000.0, 11'000.0, 13'000.0, 17'000.0, 19'000.0,
                          21'000.0, 23'000.0})
        largest = std::max(largest, test::magnitudeAt(output.left, kSampleRate, hz, kBegin, kEnd));
    EXPECT_LT(20.0 * std::log10(std::max(largest, 1.0e-12) / fundamental), -70.0);
}

TEST(FilterProcessorTest, KeepsItsLatencyWhenParametersChange) {
    for (const auto sampleRate : {44'100.0, 48'000.0, 96'000.0}) {
        SCOPED_TRACE(sampleRate);
        auto effect = test::makeRuntime(filterType(), sampleRate, kMaximumBlockSize);
        const auto latency = effect->latencySamples();
        EXPECT_GT(latency, 0);
        effect->applyPreviewValues(valuesWith({{"filter_type", 2.0},
                                               {"slope", 0.0},
                                               {"cutoff_hz", 30.0},
                                               {"resonance", 100.0},
                                               {"drive_db", 24.0},
                                               {"mix", 0.0},
                                               {"output_db", -24.0}}));
        const auto output = test::render(*effect, test::unitImpulse(1024), 128);
        EXPECT_TRUE(output.isFinite());
        EXPECT_EQ(effect->latencySamples(), latency);
    }
}

TEST(FilterProcessorTest, MixesTheDelayedInputAtZeroWet) {
    const auto input = test::whiteNoise(8192, 0.5, 3U);
    auto effect =
        test::makeRuntime(filterType(), kSampleRate, kMaximumBlockSize, valuesWith({{"mix", 0.0}}));
    const auto output = test::render(*effect, input, 256);
    const auto latency = static_cast<std::size_t>(effect->latencySamples());
    auto difference = 0.0;
    for (std::size_t index = latency; index < input.size(); ++index)
        difference =
            std::max(difference, std::abs(static_cast<double>(output.left[index]) -
                                          static_cast<double>(input.left[index - latency])));
    EXPECT_EQ(difference, 0.0);

    auto wet = test::makeRuntime(filterType(), kSampleRate, kMaximumBlockSize);
    const auto wetOutput = test::render(*wet, input, 256);
    EXPECT_GT(test::maximumDifference(wetOutput, output), 0.1);
}

TEST(FilterProcessorTest, CrossfadesASteepCutoffAutomation) {
    constexpr std::size_t kChangeSample = 4096;
    constexpr std::size_t kAutomationLength = 16'384;
    const auto points = std::vector<AutomationRuntime::Point>{
        {0, 1.0f}, {kChangeSample, 0.333f}, {2 * kChangeSample, 1.0f}};
    auto effect = test::makeRuntime(filterType(), kSampleRate, kMaximumBlockSize);
    auto automation = std::vector<PluginParameterAutomation>{
        test::internalAutomation(*effect, filterType(), "cutoff_hz", points)};
    const auto input = test::sine(kAutomationLength, kSampleRate, 1000.0, 0.5);

    const auto output = test::render(*effect, input, 256, automation);

    EXPECT_TRUE(output.isFinite());
    EXPECT_LT(output.peak(), 4.0f);
    const auto residual =
        test::residualPeakAbove(output.left, kSampleRate, 4000.0, kChangeSample, kAutomationLength);
    EXPECT_LT(test::decibels(residual), -40.0);
}

TEST(FilterProcessorTest, CrossfadesADiscreteShapeSwitch) {
    constexpr std::size_t kChangeSample = 4096;
    const auto input = test::sine(16'384, kSampleRate, 1000.0, 0.5);
    auto initial = test::defaultValues(filterType());
    initial[test::parameterIndex(filterType(), "cutoff_hz")] = 1000.0;
    for (const auto& [id, value] :
         std::vector<std::pair<std::string, double>>{{"filter_type", 2.0}, {"slope", 0.0}}) {
        SCOPED_TRACE(id);
        auto changed = initial;
        changed[test::parameterIndex(filterType(), id)] = value;
        const auto output = renderSwitch(initial, changed, kChangeSample, input);
        EXPECT_TRUE(output.isFinite());
        const auto residual =
            test::residualPeakAbove(output.left, kSampleRate, 4000.0, kChangeSample, input.size());
        EXPECT_LT(test::decibels(residual), -40.0);
    }
}

}  // namespace
}  // namespace riffra::effects
