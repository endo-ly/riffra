#include <gtest/gtest.h>

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <numbers>
#include <vector>

#include "effects/InternalDspPrimitives.h"
#include "effects/InternalEffectTestSupport.h"

namespace riffra::effects {
namespace {

constexpr double kSampleRate = 48'000.0;

/// Gain of one SVF configuration at `hz`, measured after the stage settled.
double svfGain(const SvfCoefficients& coefficients, const double hz) {
    SvfStage stage;
    stage.prepare();
    stage.snapTo(coefficients);
    const auto input = test::sine(24'000, kSampleRate, hz, 0.25);
    std::vector<float> output(input.size());
    for (std::size_t index = 0; index < input.size(); ++index) {
        stage.advance();
        output[index] = static_cast<float>(stage.process(input.left[index], 0));
    }
    return test::steadyGainDecibels(input.left, output, kSampleRate, hz, 12'000);
}

TEST(InternalDspPrimitivesTest, SmoothersFollowTheirRequestedTimeConstant) {
    // Arrange
    ParameterSmoother smoother;
    smoother.prepare(kSampleRate, ParameterSmoother::Domain::linear, 0.02);
    smoother.snapTo(0.0);
    Crossfade crossfade;
    crossfade.prepare(kSampleRate, 0.02);

    // Act
    smoother.setTarget(1.0);
    smoother.advance(960);
    crossfade.setGoal(1.0);
    crossfade.advance(480);

    // Assert: 20 ms is the 63.2% reach time of the smoother and the full length
    // of the linear crossfade.
    EXPECT_NEAR(smoother.value(), 0.632, 0.01);
    EXPECT_NEAR(crossfade.value(), 0.5, 0.001);
    smoother.advance(48'000);
    crossfade.advance(960);
    EXPECT_DOUBLE_EQ(smoother.value(), 1.0);
    EXPECT_DOUBLE_EQ(crossfade.value(), 1.0);
}

TEST(InternalDspPrimitivesTest, SoftLimitKeepsItsKneeContinuousAndItsCeiling) {
    // Act / Assert
    EXPECT_DOUBLE_EQ(softLimit(1.5, 4.0), 1.5);
    EXPECT_NEAR(softLimit(2.0, 4.0), 2.0, 1.0e-12);
    EXPECT_GT(softLimit(2.5, 4.0), 2.0);
    EXPECT_LT(softLimit(2.5, 4.0), 2.5);
    EXPECT_LE(softLimit(1000.0, 4.0), 4.0);
    EXPECT_NEAR(softLimit(1000.0, 4.0), 4.0, 1.0e-6);
    EXPECT_DOUBLE_EQ(softLimit(-2.5, 4.0), -softLimit(2.5, 4.0));
}

TEST(InternalDspPrimitivesTest, BandPassPassesItsCentreAndRejectsTwiceItsFrequency) {
    // Arrange
    const auto bandPass = makeBandPass(1'000.0, kSampleRate, 1.0);

    // Act / Assert
    EXPECT_NEAR(svfGain(bandPass, 1'000.0), 0.0, 0.2);
    EXPECT_LT(svfGain(bandPass, 2'000.0), -4.5);
    EXPECT_LT(svfGain(bandPass, 4'000.0), -10.0);
}

TEST(InternalDspPrimitivesTest, FractionalDelayLineReadsWholeAndInterpolatedFrames) {
    // Arrange
    FractionalDelayLine line;
    line.prepare(64);
    for (int index = 0; index < 128; ++index) line.write(static_cast<float>(index), 0.0f);

    // Act / Assert: the newest frame is 127, and a linear ramp is reproduced
    // exactly by the cubic interpolation.
    EXPECT_FLOAT_EQ(line.read(0, 1.0), 126.0f);
    EXPECT_FLOAT_EQ(line.read(0, 2.0), 125.0f);
    EXPECT_NEAR(line.read(0, 4.5), 122.5, 1.0e-5);
    EXPECT_NEAR(line.read(0, 10.25), 116.75, 1.0e-5);
    // The whole interpolation window of the largest delay is still stored.
    EXPECT_FLOAT_EQ(line.read(0, 64.0), 63.0f);
    EXPECT_NEAR(line.read(0, 63.5), 63.5, 1.0e-5);

    // A delay reaching past the written history reads silence.
    FractionalDelayLine shortLine;
    shortLine.prepare(64);
    for (int index = 0; index < 4; ++index) shortLine.write(static_cast<float>(index), 0.0f);
    EXPECT_FLOAT_EQ(shortLine.read(0, 16.0), 0.0f);
}

TEST(InternalDspPrimitivesTest, FractionalDelayLineReportsItsRemainingSignal) {
    // Arrange
    FractionalDelayLine line;
    line.prepare(32);

    // Act / Assert
    EXPECT_FALSE(line.hasPendingActivity());
    line.write(1.0f, 0.0f);
    EXPECT_TRUE(line.hasPendingActivity());
    for (int index = 0; index < 32; ++index) line.write(0.0f, 0.0f);
    EXPECT_TRUE(line.hasPendingActivity());
    line.write(0.0f, 0.0f);
    EXPECT_FALSE(line.hasPendingActivity());
    line.write(1.0f, 1.0f);
    line.clear();
    EXPECT_FALSE(line.hasPendingActivity());
    EXPECT_FLOAT_EQ(line.read(0, 2.0), 0.0f);
}

TEST(InternalDspPrimitivesTest, EnvelopeFollowsItsAttackAndReleaseWindows) {
    // Arrange
    OnePoleEnvelope envelope;
    envelope.prepare(kSampleRate, 0.01, 0.1);

    // Act: a unit step reaches 63.2% after one attack window.
    const auto attackSamples = static_cast<int>(0.01 * kSampleRate);
    for (int index = 0; index < attackSamples; ++index) envelope.process(1.0);

    // Assert
    EXPECT_NEAR(envelope.value(), 0.632, 0.01);

    // Act: silence releases the level by the same law.
    const auto releaseSamples = static_cast<int>(0.1 * kSampleRate);
    for (int index = 0; index < releaseSamples; ++index) envelope.process(0.0);

    // Assert
    EXPECT_NEAR(envelope.value(), 0.632 * 0.368, 0.01);
}

TEST(InternalDspPrimitivesTest, EnvelopeAdvancesSilenceAnalytically) {
    // Arrange
    OnePoleEnvelope processed;
    processed.prepare(kSampleRate, 0.01, 0.1);
    OnePoleEnvelope skipped;
    skipped.prepare(kSampleRate, 0.01, 0.1);
    for (int index = 0; index < 480; ++index) {
        processed.process(1.0);
        skipped.process(1.0);
    }

    // Act
    constexpr int kSilenceSamples = 2400;
    for (int index = 0; index < kSilenceSamples; ++index) processed.process(0.0);
    skipped.advanceSilence(kSilenceSamples);

    // Assert
    EXPECT_NEAR(skipped.value(), processed.value(), 1.0e-9);
}

TEST(InternalDspPrimitivesTest, AllpassKeepsItsMagnitudeAndReversesAboveThePole) {
    // Arrange
    const auto coefficient = onePoleAllpassCoefficient(1'000.0, kSampleRate);
    OnePoleAllpass allpass;
    allpass.setCoefficient(coefficient);
    const auto input = test::sine(24'000, kSampleRate, 1'000.0, 0.25);
    std::vector<float> output(input.size());
    for (std::size_t index = 0; index < input.size(); ++index)
        output[index] = static_cast<float>(allpass.process(input.left[index]));

    // Act / Assert: an all pass never changes the amplitude of a settled tone.
    EXPECT_NEAR(test::steadyGainDecibels(input.left, output, kSampleRate, 1'000.0, 12'000), 0.0,
                0.01);
    EXPECT_LT(coefficient, 0.0);
    EXPECT_GT(onePoleAllpassCoefficient(20'000.0, kSampleRate), 0.0);
}

TEST(InternalDspPrimitivesTest, AllpassFollowsItsRecurrence) {
    // Arrange
    OnePoleAllpass allpass;
    allpass.setCoefficient(0.5);
    double previousInput = 0.0;
    double previousOutput = 0.0;

    // Act / Assert
    for (const auto input : {1.0, 0.25, -0.5, 0.0}) {
        const auto expected = 0.5 * input + previousInput - 0.5 * previousOutput;
        const auto output = allpass.process(input);
        EXPECT_NEAR(output, expected, 1.0e-15);
        previousInput = input;
        previousOutput = expected;
    }
    allpass.reset();
    EXPECT_DOUBLE_EQ(allpass.process(1.0), 0.5);
}

TEST(InternalDspPrimitivesTest, DcBlockerRemovesAConstantAndKeepsThePassband) {
    // Arrange
    DcBlocker directCurrent;
    directCurrent.prepare(kSampleRate);
    DcBlocker tone;
    tone.prepare(kSampleRate);
    const auto input = test::sine(24'000, kSampleRate, 1'000.0, 0.25);
    std::vector<float> output(input.size());
    auto constant = 0.0;
    for (std::size_t index = 0; index < input.size(); ++index) {
        constant = directCurrent.process(1.0);
        output[index] = static_cast<float>(tone.process(input.left[index]));
    }

    // Act / Assert
    EXPECT_LT(std::abs(constant), 1.0e-6);
    EXPECT_NEAR(test::steadyGainDecibels(input.left, output, kSampleRate, 1'000.0, 12'000), 0.0,
                0.01);
}

TEST(InternalDspPrimitivesTest, TempoSyncedLfoFollowsTheTransportPhase) {
    // Arrange
    TempoSyncedLfo lfo;
    lfo.prepare(kSampleRate);
    lfo.setTargets(true, 4.0, 1.0, 0.0);
    TempoSyncedLfo::Transport transport;
    transport.hasTransport = true;
    transport.playing = true;
    transport.bpm = 120.0;
    transport.ppqPosition = 4.0;

    // Act
    lfo.advanceControlGrid(transport);

    // Assert: a quarter of a four beat cycle is one cycle, so the sine restarts.
    EXPECT_NEAR(lfo.value(0), 0.0, 1.0e-12);
    EXPECT_FALSE(lfo.snapped());
    for (auto index = 0; index < 512; ++index) lfo.advanceFrame();
    // 512 samples at 120 BPM are 1.0666 beats of the four beat cycle.
    EXPECT_NEAR(lfo.value(0),
                std::sin(2.0 * std::numbers::pi * 512.0 * 120.0 / (60.0 * kSampleRate * 4.0)),
                1.0e-12);
}

TEST(InternalDspPrimitivesTest, TempoSyncedLfoFlagsASeekAndStaysQuietAfterSilence) {
    // Arrange
    TempoSyncedLfo lfo;
    lfo.prepare(kSampleRate);
    lfo.setTargets(true, 4.0, 1.0, 0.0);
    TempoSyncedLfo::Transport transport;
    transport.hasTransport = true;
    transport.playing = true;
    transport.bpm = 120.0;
    lfo.advanceControlGrid(transport);

    // Act: a seek moves the transport into the middle of the cycle.
    transport.ppqPosition = 6.0;
    lfo.advanceControlGrid(transport);
    const auto seek = lfo.snapped();

    // Act: a suspended grid resumes at the advanced position.
    lfo.advanceSilence(960);
    transport.samplePosition += 960;
    transport.ppqPosition = 12.0;
    lfo.advanceControlGrid(transport);

    // Assert
    EXPECT_TRUE(seek);
    EXPECT_FALSE(lfo.snapped());
    EXPECT_NEAR(lfo.value(0), 0.0, 1.0e-12);
}

TEST(InternalDspPrimitivesTest, TempoSyncedLfoIntegratesAFreeRateAndFlagsJumps) {
    // Arrange
    TempoSyncedLfo lfo;
    lfo.prepare(kSampleRate);
    lfo.setTargets(false, 1.0, 1.0, 90.0);
    TempoSyncedLfo::Transport transport;
    transport.hasTransport = true;
    transport.playing = true;

    // Act: playback starts at sample 48000, one cycle into the free rate.
    transport.samplePosition = 48'000;
    lfo.advanceControlGrid(transport);
    const auto start = lfo.snapped();
    const auto left = lfo.value(0);
    const auto right = lfo.value(1);
    for (auto index = 0; index < 32; ++index) lfo.advanceFrame();

    // Assert
    EXPECT_TRUE(start);
    EXPECT_NEAR(left, 0.0, 1.0e-12);
    // A 90 degree offset makes the right channel a cosine of the same phase.
    EXPECT_NEAR(right, 1.0, 1.0e-12);
    EXPECT_NEAR(lfo.value(0), std::sin(2.0 * std::numbers::pi * 32.0 / kSampleRate), 1.0e-12);

    // Act: a loop jump is a discontinuity; the next continuous grid is not.
    transport.samplePosition = 0;
    lfo.advanceControlGrid(transport);
    const auto jump = lfo.snapped();
    for (auto index = 0; index < 32; ++index) lfo.advanceFrame();
    transport.samplePosition += 32;
    lfo.advanceControlGrid(transport);
    const auto continuous = lfo.snapped();

    // Assert
    EXPECT_TRUE(jump);
    EXPECT_FALSE(continuous);
}

TEST(InternalDspPrimitivesTest, TempoSyncedLfoFreeRunsWhileStopped) {
    // Arrange
    TempoSyncedLfo lfo;
    lfo.prepare(kSampleRate);
    lfo.setTargets(false, 1.0, 1.0, 0.0);
    TempoSyncedLfo::Transport transport;
    transport.hasTransport = true;
    transport.playing = false;

    // Act
    lfo.advanceControlGrid(transport);
    for (auto index = 0; index < 480; ++index) lfo.advanceFrame();

    // Assert: the oscillator keeps its rate although no transport drives it.
    EXPECT_NEAR(lfo.value(0), std::sin(2.0 * std::numbers::pi * 480.0 / kSampleRate), 1.0e-12);
}

TEST(InternalDspPrimitivesTest, OutputTrimRampsUnlessItIsImmediate) {
    // Arrange
    OutputTrim smoothed;
    smoothed.prepare(kSampleRate);
    OutputTrim immediate;
    immediate.prepare(kSampleRate);

    // Act
    smoothed.setTarget(6.0, false);
    smoothed.beginSegment(kControlGridSamples);
    const auto first = smoothed.next();
    immediate.setTarget(6.0, true);
    immediate.beginSegment(kControlGridSamples);
    auto last = 0.0;
    for (auto segment = 0; segment < 256; ++segment) {
        smoothed.beginSegment(kControlGridSamples);
        for (auto sample = 0; sample < kControlGridSamples; ++sample) last = smoothed.next();
    }

    // Assert
    EXPECT_GT(first, 1.0);
    EXPECT_LT(first, 1.5);
    EXPECT_NEAR(immediate.next(), decibelsToGain(6.0), 1.0e-12);
    EXPECT_NEAR(last, decibelsToGain(6.0), 1.0e-9);
}

}  // namespace
}  // namespace riffra::effects
