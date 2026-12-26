/* ========================================
 *  ChorusEnsemble - ChorusEnsemble.cpp
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#include "ChorusProcessor.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <numbers>

namespace riffra::effects {
namespace {

inline constexpr std::size_t kRateHz = catalogIndex(chorusParameters, "rate_hz");
inline constexpr std::size_t kDepthMs = catalogIndex(chorusParameters, "depth_ms");
inline constexpr std::size_t kMix = catalogIndex(chorusParameters, "mix");
inline constexpr std::size_t kOutputDb = catalogIndex(chorusParameters, "output_db");

/// Tail the processor keeps producing signal for, in seconds.
constexpr double kTailSeconds = 0.2;
/// Length of the delay loop, in seconds of audio at the current rate.
constexpr double kLoopSeconds = 0.08;
/// One full turn of the modulation phase.
constexpr double kTwoPi = 2.0 * std::numbers::pi;
/// Initial modulation phase, a quarter turn.
constexpr double kInitialSweep = std::numbers::pi / 2.0;
/// Base delay of each ensemble tap, in milliseconds; depth only sweeps above it.
constexpr std::array<double, 4> kTapBaseMs{7.0, 9.0, 11.5, 14.0};
/// Cosine and sine of each tap's phase offset; the taps sit one radian apart.
constexpr std::array<double, 4> kTapCosine{1.0, 0.54030230586813972, -0.41614683654714239,
                                           -0.98999249660044546};
constexpr std::array<double, 4> kTapSine{0.0, 0.84147098480789651, 0.90929742682568170,
                                         0.14112000805986722};
/// Gain that keeps four decorrelated taps, each weighted about 2 by readTap, at unity RMS.
constexpr double kTapNormalization = 0.25;
/// Corner below which the wet path is removed so the low end stays with the dry signal.
constexpr double kWetHighPassHz = 120.0;
/// Time the depth takes to follow a change; slower than the other parameters so
/// a depth jump cannot sweep the comb through the tone as a transient.
constexpr double kDepthSmoothingSeconds = 0.03;

/// One interpolated tap of the ensemble.
[[nodiscard]] double readTap(const std::vector<float>& line, const int count,
                             const double offset) noexcept {
    const auto whole = static_cast<int>(std::floor(offset));
    const auto frac = offset - std::floor(offset);
    const auto base = count + whole;
    const auto first = static_cast<double>(line[static_cast<std::size_t>(base)]);
    const auto second = static_cast<double>(line[static_cast<std::size_t>(base + 1)]);
    const auto third = static_cast<double>(line[static_cast<std::size_t>(base + 2)]);
    auto tap = first * (1.0 - frac);
    tap += second;
    tap += third * frac;
    tap -= (((first - second) - (second - third)) / 50.0);
    return tap;
}

}  // namespace

void ChorusProcessor::prepare(const double value, const int) {
    sampleRate = std::max(1.0, value);
    tail = static_cast<int>(std::ceil(kTailSeconds * sampleRate));
    loopLimit = static_cast<int>(std::ceil(kLoopSeconds * sampleRate));
    const auto capacity = static_cast<std::size_t>(2 * loopLimit + 16);
    for (auto& line : delayLines) line.assign(capacity, 0.0f);
    wetHighPass.prepare();
    wetHighPass.snapTo(makeHighPass(kWetHighPassHz, sampleRate, kButterworthQ));
    rateHz.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    depthMs.prepare(sampleRate, ParameterSmoother::Domain::logarithmic, kDepthSmoothingSeconds);
    mix.prepare(sampleRate, ParameterSmoother::Domain::linear);
    output.prepare(sampleRate);
    setCatalogDefaults(*this, chorusParameters);
    reset();
}

void ChorusProcessor::setParameterValues(const std::span<const double> values,
                                         const std::uint32_t immediateMask) noexcept {
    if (values.size() < chorusParameters.size()) return;
    applyParameter(rateHz, values, kRateHz, immediateMask);
    applyParameter(depthMs, values, kDepthMs, immediateMask);
    applyParameter(mix, values, kMix, immediateMask);
    output.setTarget(values[kOutputDb], isImmediate(immediateMask, kOutputDb));
}

double ChorusProcessor::sweepIncrement() const noexcept {
    return kTwoPi * rateHz.value() / sampleRate;
}

void ChorusProcessor::beginSegment(const int samples) noexcept {
    rateHz.advance(samples);
    depthMs.advance(samples);
    mix.advance(samples);
    output.beginSegment(samples);
    rateAmount.moveTo(sweepIncrement(), samples);
    depthAmount.moveTo(depthMs.value() * 0.001 * sampleRate, samples);
    mixAmount.moveTo(mix.value() * 0.01, samples);
}

void ChorusProcessor::process(const InternalEffectBlock& block) noexcept {
    if (block.numSamples <= 0 || block.output == nullptr) return;
    const auto channelCount = std::min(2, block.outputChannelCount);
    if (channelCount <= 0) return;
    auto tapBase = kTapBaseMs;
    for (auto& base : tapBase) base = base * 0.001 * sampleRate;
    auto offset = 0;
    auto phase = block.controlPhase;
    while (offset < block.numSamples) {
        const auto segment = std::min(block.numSamples - offset, kControlGridSamples - phase);
        if (phase == 0) beginSegment(kControlGridSamples);
        for (auto sample = 0; sample < segment; ++sample) {
            const auto index = offset + sample;
            const auto increment = rateAmount.next();
            const auto range = depthAmount.next();
            const auto wetAmount = mixAmount.next();
            const auto trim = output.next();
            const auto dryLeft = block.drySample(0, index);
            const auto dryRight = block.drySample(1, index);
            auto inputLeft = block.inputSample(0, index);
            auto inputRight = block.inputSample(1, index);

            airFactorL = airPrevL - inputLeft;
            if (fpFlip) {
                airEvenL += airFactorL;
                airOddL -= airFactorL;
                airFactorL = airEvenL;
            } else {
                airOddL += airFactorL;
                airEvenL -= airFactorL;
                airFactorL = airOddL;
            }
            airOddL = (airOddL - ((airOddL - airEvenL) / 256.0)) / 1.0001;
            airEvenL = (airEvenL - ((airEvenL - airOddL) / 256.0)) / 1.0001;
            airPrevL = inputLeft;
            inputLeft += airFactorL;

            airFactorR = airPrevR - inputRight;
            if (fpFlip) {
                airEvenR += airFactorR;
                airOddR -= airFactorR;
                airFactorR = airEvenR;
            } else {
                airOddR += airFactorR;
                airEvenR -= airFactorR;
                airFactorR = airOddR;
            }
            airOddR = (airOddR - ((airOddR - airEvenR) / 256.0)) / 1.0001;
            airEvenR = (airEvenR - ((airEvenR - airOddR) / 256.0)) / 1.0001;
            airPrevR = inputRight;
            inputRight += airFactorR;

            if (gcount < 1 || gcount > loopLimit) gcount = loopLimit;
            const auto writeIndex = static_cast<std::size_t>(gcount);
            const auto mirrorIndex = static_cast<std::size_t>(gcount + loopLimit);
            delayLines[0][mirrorIndex] = delayLines[0][writeIndex] = static_cast<float>(inputLeft);
            delayLines[1][mirrorIndex] = delayLines[1][writeIndex] = static_cast<float>(inputRight);
            --gcount;

            auto wetLeft = 0.0;
            auto wetRight = 0.0;
            const auto swing = 0.5 * range;
            const auto sweepSine = std::sin(sweep);
            const auto sweepCosine = std::cos(sweep);
            for (std::size_t tap = 0; tap < tapBase.size(); ++tap) {
                // The right channel sweeps a quarter turn ahead, so it follows the cosine.
                const auto left = sweepSine * kTapCosine[tap] + sweepCosine * kTapSine[tap];
                const auto right = sweepCosine * kTapCosine[tap] - sweepSine * kTapSine[tap];
                wetLeft += readTap(delayLines[0], gcount, tapBase[tap] + swing * (1.0 + left));
                wetRight += readTap(delayLines[1], gcount, tapBase[tap] + swing * (1.0 + right));
            }
            wetLeft = wetHighPass.process(wetLeft * kTapNormalization, 0);
            wetRight = wetHighPass.process(wetRight * kTapNormalization, 1);

            sweep += increment;
            if (sweep > kTwoPi) sweep -= kTwoPi;
            fpFlip = !fpFlip;

            if (block.output[0] != nullptr) {
                const auto blended = dryLeft + (wetLeft - dryLeft) * wetAmount;
                block.output[0][index] = static_cast<float>(blended * trim);
            }
            if (channelCount > 1 && block.output[1] != nullptr) {
                const auto blended = dryRight + (wetRight - dryRight) * wetAmount;
                block.output[1][index] = static_cast<float>(blended * trim);
            }
        }
        offset += segment;
        phase = (phase + segment) % kControlGridSamples;
    }
}

void ChorusProcessor::advanceSilence(const int numSamples) noexcept {
    if (numSamples <= 0) return;
    rateHz.advance(numSamples);
    depthMs.advance(numSamples);
    mix.advance(numSamples);
    output.advanceSilence(numSamples);
    rateAmount.snapTo(sweepIncrement());
    depthAmount.snapTo(depthMs.value() * 0.001 * sampleRate);
    mixAmount.snapTo(mix.value() * 0.01);
    clearDelay();
    const auto increment = sweepIncrement();
    for (auto sample = 0; sample < numSamples; ++sample) {
        sweep += increment;
        if (sweep > kTwoPi) sweep -= kTwoPi;
    }
    if ((numSamples & 1) != 0) fpFlip = !fpFlip;
}

void ChorusProcessor::reset() noexcept {
    rateHz.snapToTarget();
    depthMs.snapToTarget();
    mix.snapToTarget();
    output.snapToTarget();
    rateAmount.snapTo(sweepIncrement());
    depthAmount.snapTo(depthMs.value() * 0.001 * sampleRate);
    mixAmount.snapTo(mix.value() * 0.01);
    clearDelay();
    sweep = kInitialSweep;
    gcount = 0;
    fpFlip = true;
}

void ChorusProcessor::clearDelay() noexcept {
    for (auto& line : delayLines) std::fill(line.begin(), line.end(), 0.0f);
    airPrevL = airEvenL = airOddL = airFactorL = 0.0;
    airPrevR = airEvenR = airOddR = airFactorR = 0.0;
    wetHighPass.reset();
}

}  // namespace riffra::effects
