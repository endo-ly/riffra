#include <gtest/gtest.h>

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <string>
#include <vector>

#include "effects/InternalEffectTestSupport.h"

namespace riffra::effects {
namespace {

using test::StereoBuffer;

constexpr double kSampleRate = 48'000.0;
constexpr int kMaximumBlockSize = 512;
constexpr std::size_t kLength = 24'000;
// Measurement starts well after the 5 ms parameter smoothing settled.
constexpr std::size_t kSteadyBegin = 12'000;

InternalEffectTypeSpec eqType() {
    return test::projectedType({InternalEffectKind::eq, CompressorMode::clean});
}

std::vector<double> valuesWith(std::initializer_list<std::pair<const char*, double>> overrides) {
    auto values = test::defaultValues(eqType());
    for (const auto& [id, value] : overrides) values[test::parameterIndex(eqType(), id)] = value;
    return values;
}

/// Gain in dB of two EQ settings in series at one frequency.
double measuredSeriesGain(const std::vector<double>& first, const std::vector<double>& second,
                          const double hz) {
    auto firstEffect = test::makeRuntime(eqType(), kSampleRate, kMaximumBlockSize, first);
    auto secondEffect = test::makeRuntime(eqType(), kSampleRate, kMaximumBlockSize, second);
    const auto input = test::sine(kLength, kSampleRate, hz, 0.25);
    const auto intermediate = test::render(*firstEffect, input, 256);
    const auto output = test::render(*secondEffect, intermediate, 256);
    return test::steadyGainDecibels(input.left, output.left, kSampleRate, hz, kSteadyBegin);
}

/// Gain in dB of one EQ setting at one frequency.
double measuredGain(const std::vector<double>& values, const double hz) {
    auto effect = test::makeRuntime(eqType(), kSampleRate, kMaximumBlockSize, values);
    const auto input = test::sine(kLength, kSampleRate, hz, 0.25);
    const auto output = test::render(*effect, input, 256);
    return test::steadyGainDecibels(input.left, output.left, kSampleRate, hz, kSteadyBegin);
}

TEST(EqProcessorTest, PassesAFullyFlatSetting) {
    auto effect = test::makeRuntime(eqType(), kSampleRate, kMaximumBlockSize);
    const auto input = test::whiteNoise(4096, 0.5, 7U);

    const auto output = test::render(*effect, input, 256);

    EXPECT_EQ(test::maximumDifference(input, output), 0.0);
}

TEST(EqProcessorTest, BoostsEveryBellAtItsCentre) {
    for (const auto& [band, hz] : std::vector<std::pair<std::string, double>>{
             {"band2", 300.0}, {"band3", 1000.0}, {"band4", 3500.0}}) {
        SCOPED_TRACE(band);
        const auto gainId = band + "_gain_db";
        const auto values = valuesWith({{gainId.c_str(), 9.0}});
        EXPECT_NEAR(measuredGain(values, hz), 9.0, 0.2);
    }
}

TEST(EqProcessorTest, BoostsEveryShelfAcrossItsRange) {
    EXPECT_NEAR(measuredGain(valuesWith({{"band1_gain_db", 9.0}}), 30.0), 9.0, 0.5);
    EXPECT_NEAR(measuredGain(valuesWith({{"band5_gain_db", 9.0}}), 20'000.0), 9.0, 0.5);
}

TEST(EqProcessorTest, AttenuatesAtTheButterworthSlope) {
    // One octave well inside the stopband reveals the asymptotic slope.
    const auto hpfSlopeGain = [](const double slope) {
        const auto values =
            valuesWith({{"hpf_enabled", 1.0}, {"hpf_hz", 400.0}, {"hpf_slope", slope}});
        return measuredGain(values, 50.0) - measuredGain(values, 100.0);
    };
    const auto lpfSlopeGain = [](const double slope) {
        const auto values =
            valuesWith({{"lpf_enabled", 1.0}, {"lpf_hz", 1000.0}, {"lpf_slope", slope}});
        return measuredGain(values, 4000.0) - measuredGain(values, 2000.0);
    };

    EXPECT_NEAR(hpfSlopeGain(0.0), -12.0, 1.0);
    EXPECT_NEAR(hpfSlopeGain(1.0), -24.0, 1.5);
    EXPECT_NEAR(lpfSlopeGain(0.0), -12.0, 1.0);
    EXPECT_NEAR(lpfSlopeGain(1.0), -24.0, 1.5);
}

TEST(EqProcessorTest, ClampsTheQualityOfAShelf) {
    // A bell quality far above the shelf range must behave like the clamp value.
    auto clamped = test::makeRuntime(
        eqType(), kSampleRate, kMaximumBlockSize,
        valuesWith({{"band3_gain_db", 12.0}, {"band3_q", 16.0}, {"band3_type", 2.0}}));
    auto explicitClamp = test::makeRuntime(
        eqType(), kSampleRate, kMaximumBlockSize,
        valuesWith({{"band3_gain_db", 12.0}, {"band3_q", 2.0}, {"band3_type", 2.0}}));
    const auto input = test::sine(kLength, kSampleRate, 1000.0, 0.25);

    const auto first = test::render(*clamped, input, 256);
    const auto second = test::render(*explicitClamp, input, 256);

    for (std::size_t index = kSteadyBegin; index < kLength; ++index) {
        EXPECT_NEAR(first.left[index], second.left[index], 1.0e-6);
        EXPECT_NEAR(first.right[index], second.right[index], 1.0e-6);
    }
}

TEST(EqProcessorTest, CrossfadesADiscreteSwitch) {
    constexpr std::size_t kChangeSample = 1280;
    const auto values = valuesWith({{"hpf_hz", 1000.0}, {"hpf_enabled", 1.0}});
    auto initial = test::defaultValues(eqType());
    initial[test::parameterIndex(eqType(), "hpf_hz")] = 1000.0;
    auto effect = test::makeRuntime(eqType(), kSampleRate, kMaximumBlockSize, initial);
    const auto input = test::sine(kLength, kSampleRate, 1000.0, 0.5);

    auto output = StereoBuffer(kLength);
    constexpr std::size_t kChunk = 256;
    for (std::size_t offset = 0; offset < kLength; offset += kChunk) {
        if (offset == kChangeSample) effect->applyPreviewValues(values);
        const auto count = std::min(kChunk, kLength - offset);
        StereoBuffer slice(count);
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

    const auto residual =
        test::residualPeakAbove(output.left, kSampleRate, 4000.0, kChangeSample, kLength);
    EXPECT_LT(test::decibels(residual), -40.0);
}

TEST(EqProcessorTest, CancelsABellBoostWithTheSameCut) {
    const auto boost = valuesWith({{"band3_gain_db", 9.0}});
    const auto cut = valuesWith({{"band3_gain_db", -9.0}});

    for (const auto hz : {50.0, 300.0, 1'000.0, 5'000.0, 10'000.0}) {
        SCOPED_TRACE(hz);
        EXPECT_NEAR(measuredSeriesGain(boost, cut, hz), 0.0, 1.0e-4);
    }
}

TEST(EqProcessorTest, CancelsAShelfBoostWithTheSameCut) {
    for (const auto band : {"band1", "band5"}) {
        SCOPED_TRACE(band);
        const auto gainId = std::string(band) + "_gain_db";
        const auto boost = valuesWith({{gainId.c_str(), 6.0}});
        const auto cut = valuesWith({{gainId.c_str(), -6.0}});
        for (const auto hz : {100.0, 1'000.0, 10'000.0}) {
            SCOPED_TRACE(hz);
            EXPECT_NEAR(measuredSeriesGain(boost, cut, hz), 0.0, 1.0e-4);
        }
    }
}

TEST(EqProcessorTest, CrossesAtHalfTheGainOfEachShelf) {
    EXPECT_NEAR(measuredGain(valuesWith({{"band1_gain_db", 6.0}}), 100.0), 3.0, 0.3);
    EXPECT_NEAR(measuredGain(valuesWith({{"band5_gain_db", 6.0}}), 10'000.0), 3.0, 0.3);
}

}  // namespace
}  // namespace riffra::effects
