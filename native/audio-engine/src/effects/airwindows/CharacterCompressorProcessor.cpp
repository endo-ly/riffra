/* ========================================
 *  Pressure5 - Pressure5.cpp
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#include "CharacterCompressorProcessor.h"

#include <algorithm>
#include <numbers>

namespace riffra::effects {
namespace {

inline constexpr std::size_t kPressure = catalogIndex(compressorCharacterParameters, "pressure");
inline constexpr std::size_t kSpeed = catalogIndex(compressorCharacterParameters, "speed");
inline constexpr std::size_t kMewiness = catalogIndex(compressorCharacterParameters, "mewiness");
inline constexpr std::size_t kPawClaw = catalogIndex(compressorCharacterParameters, "paw_claw");
inline constexpr std::size_t kMix = catalogIndex(compressorCharacterParameters, "mix");
inline constexpr std::size_t kOutputDb = catalogIndex(compressorCharacterParameters, "output_db");

/// Frequency ratio the fixed biquads are tuned to, in cycles per sample.
constexpr double kUltrasonicHz = 24000.0;
/// Butterworth quality of the fixed biquads.
constexpr double kUltrasonicQ = 0.7071;
/// Pre-filter runs only below this normalized frequency.
constexpr double kPreFilterLimit = 0.4999;
/// Post-filter runs only below this normalized frequency.
constexpr double kPostFilterLimit = 0.49999;
/// Deepest gain reduction the meter reports.
constexpr double kGainReductionFloorDb = -60.0;
/// Golden-ratio factor of the paw/claw coupling.
constexpr double kPawClawFactor = 1.618033988749894848204586;

/// Advances one vari-mu side by one sample and returns its new coefficient.
double updateMu(double& muSpeed, double& muCoefficient, const double inputSense,
                const double threshold, const double release, const double fastest) noexcept {
    if (inputSense > threshold) {
        // The ratio limit is the true target; clamping it at the threshold
        // would cancel the makeup gain and leave hot input at unity.
        const auto vary = threshold / inputSense;
        const auto attack = std::sqrt(std::abs(muSpeed));
        muCoefficient = muCoefficient * (attack - 1.0);
        muCoefficient = muCoefficient + vary;
        muCoefficient = muCoefficient / attack;
    } else {
        muCoefficient = muCoefficient * ((muSpeed * muSpeed) - 1.0);
        muCoefficient = muCoefficient + 1.0;
        muCoefficient = muCoefficient / (muSpeed * muSpeed);
    }
    const auto newSpeed = muSpeed * (muSpeed - 1.0) + std::abs(inputSense * release) + fastest;
    muSpeed = newSpeed / muSpeed;
    return muCoefficient;
}

}  // namespace

void CharacterCompressorProcessor::prepare(const double value, const int) {
    const auto rate = std::max(1.0, value);
    overallScale = rate / 44100.0;
    pressure.prepare(rate, ParameterSmoother::Domain::linear);
    speed.prepare(rate, ParameterSmoother::Domain::linear);
    mewiness.prepare(rate, ParameterSmoother::Domain::linear);
    pawClaw.prepare(rate, ParameterSmoother::Domain::linear);
    mix.prepare(rate, ParameterSmoother::Domain::linear);
    output.prepare(rate);
    const auto frequency = kUltrasonicHz / rate;
    preFilterActive = frequency < kPreFilterLimit;
    postFilterActive = frequency < kPostFilterLimit;
    const auto tangent = std::tan(std::numbers::pi * frequency);
    const auto norm = 1.0 / (1.0 + tangent / kUltrasonicQ + tangent * tangent);
    const auto a0 = tangent * tangent * norm;
    biquadCoefficients = {a0, 2.0 * a0, a0, 2.0 * (tangent * tangent - 1.0) * norm,
                          (1.0 - tangent / kUltrasonicQ + tangent * tangent) * norm};
    setCatalogDefaults(*this, compressorCharacterParameters);
    reset();
}

void CharacterCompressorProcessor::setParameterValues(const std::span<const double> values,
                                                      const std::uint32_t immediateMask) noexcept {
    if (values.size() < compressorCharacterParameters.size()) return;
    applyParameter(pressure, values, kPressure, immediateMask);
    applyParameter(speed, values, kSpeed, immediateMask);
    applyParameter(mewiness, values, kMewiness, immediateMask);
    applyParameter(pawClaw, values, kPawClaw, immediateMask);
    applyParameter(mix, values, kMix, immediateMask);
    output.setTarget(values[kOutputDb], isImmediate(immediateMask, kOutputDb));
}

void CharacterCompressorProcessor::beginSegment(const int samples) noexcept {
    pressure.advance(samples);
    speed.advance(samples);
    mewiness.advance(samples);
    pawClaw.advance(samples);
    mix.advance(samples);
    output.beginSegment(samples);
    settings.threshold = 1.0 - pressure.value() * 0.01 * 0.95;
    settings.makeupGain = 1.0 / settings.threshold;
    const auto releaseRaw = std::pow(1.28 - speed.value() * 0.01, 5.0) * 32768.0;
    settings.release = releaseRaw / overallScale;
    settings.fastest = std::sqrt(releaseRaw) / overallScale;
    settings.mewinessRef = mewiness.value() * 0.01;
    settings.pawsClaws = -(((pawClaw.value() + 100.0) / 200.0) - 0.5) * kPawClawFactor;
    mixAmount.moveTo(std::clamp(mix.value() * 0.01, 0.0, 1.0), samples);
}

double CharacterCompressorProcessor::biquad(const int filter, const int channel,
                                            const double input) noexcept {
    auto& state = (filter == 0 ? preState : postState)[static_cast<std::size_t>(channel)];
    const auto temp = input * biquadCoefficients[0] + state.first;
    const auto nextFirst =
        input * biquadCoefficients[1] - temp * biquadCoefficients[3] + state.second;
    const auto nextSecond = input * biquadCoefficients[2] - temp * biquadCoefficients[4];
    state.first = flushDenormal(nextFirst);
    state.second = flushDenormal(nextSecond);
    return temp;
}

void CharacterCompressorProcessor::advanceMuSilence() noexcept {
    if (flip)
        updateMu(muSpeedA, muCoefficientA, 0.0, settings.threshold, settings.release,
                 settings.fastest);
    else
        updateMu(muSpeedB, muCoefficientB, 0.0, settings.threshold, settings.release,
                 settings.fastest);
    flip = !flip;
}

void CharacterCompressorProcessor::process(const InternalEffectBlock& block) noexcept {
    if (block.numSamples <= 0 || block.output == nullptr) return;
    const auto channelCount = std::min(2, block.outputChannelCount);
    if (channelCount <= 0) return;
    auto offset = 0;
    auto phase = block.controlPhase;
    while (offset < block.numSamples) {
        const auto segment = std::min(block.numSamples - offset, kControlGridSamples - phase);
        if (phase == 0) beginSegment(kControlGridSamples);
        for (auto sample = 0; sample < segment; ++sample) {
            const auto index = offset + sample;
            const auto dryLeft = block.drySample(0, index);
            const auto dryRight = block.drySample(1, index);
            auto left = block.inputSample(0, index) * settings.makeupGain;
            auto right = block.inputSample(1, index) * settings.makeupGain;
            if (preFilterActive) {
                left = biquad(0, 0, left);
                right = biquad(0, 1, right);
            }
            const auto inputSense = std::max(std::abs(left), std::abs(right));
            auto mewing = std::sin(settings.mewinessRef + slewMax * settings.pawsClaws);
            const auto positiveMu = mewing >= 0.0;
            if (mewing < 0.0) mewing = -mewing;

            const auto updated =
                flip ? updateMu(muSpeedA, muCoefficientA, inputSense, settings.threshold,
                                settings.release, settings.fastest)
                     : updateMu(muSpeedB, muCoefficientB, inputSense, settings.threshold,
                                settings.release, settings.fastest);
            auto coefficient = positiveMu ? std::pow(updated, 2.0) : std::sqrt(updated);
            coefficient = coefficient * mewing + updated * (1.0 - mewing);
            // Squaring past the ratio limit would make a louder input come out
            // quieter, so the limit bounds the whole character law.
            if (inputSense > settings.threshold) coefficient = std::max(coefficient, updated);

            const auto reductionDb =
                coefficient < 1.0 ? std::max(kGainReductionFloorDb,
                                             20.0 * std::log10(std::max(coefficient, 1.0e-6)))
                                  : 0.0;
            peakReductionDb = std::min(peakReductionDb, reductionDb);
            sumReductionDb += reductionDb;
            ++measuredSamples;

            left *= coefficient;
            right *= coefficient;
            flip = !flip;
            if (postFilterActive) {
                left = biquad(1, 0, left);
                right = biquad(1, 1, right);
            }
            const auto wet = mixAmount.next();
            const auto trim = output.next();
            const auto outLeft = dryLeft + (left - dryLeft) * wet;
            const auto outRight = dryRight + (right - dryRight) * wet;
            slewMax =
                std::max(std::abs(outLeft - lastSampleLeft), std::abs(outRight - lastSampleRight));
            lastSampleLeft = flushDenormal(outLeft);
            lastSampleRight = flushDenormal(outRight);
            if (block.output[0] != nullptr)
                block.output[0][index] = static_cast<float>(outLeft * trim);
            if (channelCount > 1 && block.output[1] != nullptr)
                block.output[1][index] = static_cast<float>(outRight * trim);
        }
        offset += segment;
        phase = (phase + segment) % kControlGridSamples;
    }
}

void CharacterCompressorProcessor::advanceSilence(const int numSamples) noexcept {
    if (numSamples <= 0) return;
    beginSegment(numSamples);
    mixAmount.snapToTarget();
    output.settleSegment();
    preState = {};
    postState = {};
    lastSampleLeft = 0.0;
    lastSampleRight = 0.0;
    slewMax = 0.0;
    for (auto sample = 0; sample < numSamples; ++sample) advanceMuSilence();
}

void CharacterCompressorProcessor::reset() noexcept {
    pressure.snapToTarget();
    speed.snapToTarget();
    mewiness.snapToTarget();
    pawClaw.snapToTarget();
    mix.snapToTarget();
    output.snapToTarget();
    beginSegment(0);
    mixAmount.snapToTarget();
    preState = {};
    postState = {};
    muSpeedA = 10000.0;
    muSpeedB = 10000.0;
    muCoefficientA = 1.0;
    muCoefficientB = 1.0;
    flip = false;
    slewMax = 0.0;
    lastSampleLeft = 0.0;
    lastSampleRight = 0.0;
    peakReductionDb = 0.0;
    sumReductionDb = 0.0;
    measuredSamples = 0;
}

InternalGainReduction CharacterCompressorProcessor::consumeGainReduction() noexcept {
    InternalGainReduction reduction;
    if (measuredSamples > 0) {
        reduction.peakDb = static_cast<float>(peakReductionDb);
        reduction.averageDb = static_cast<float>(sumReductionDb / measuredSamples);
    }
    peakReductionDb = 0.0;
    sumReductionDb = 0.0;
    measuredSamples = 0;
    return reduction;
}

}  // namespace riffra::effects
