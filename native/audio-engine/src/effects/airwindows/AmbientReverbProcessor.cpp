/* ========================================
 *  Galactic3 - Galactic3.cpp
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#include "AmbientReverbProcessor.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <numbers>

namespace riffra::effects {
namespace {

inline constexpr std::size_t kPreDelayMs = catalogIndex(reverbAmbientParameters, "pre_delay_ms");
inline constexpr std::size_t kReplace = catalogIndex(reverbAmbientParameters, "replace");
inline constexpr std::size_t kBrightness = catalogIndex(reverbAmbientParameters, "brightness");
inline constexpr std::size_t kDetune = catalogIndex(reverbAmbientParameters, "detune");
inline constexpr std::size_t kDerez = catalogIndex(reverbAmbientParameters, "derez");
inline constexpr std::size_t kBigness = catalogIndex(reverbAmbientParameters, "bigness");
inline constexpr std::size_t kHpHz = catalogIndex(reverbAmbientParameters, "hp_hz");
inline constexpr std::size_t kLpHz = catalogIndex(reverbAmbientParameters, "lp_hz");
inline constexpr std::size_t kMix = catalogIndex(reverbAmbientParameters, "mix");
inline constexpr std::size_t kOutputDb = catalogIndex(reverbAmbientParameters, "output_db");

/// Tail the processor keeps producing signal for, in seconds.
constexpr double kTailSeconds = 2.0;
/// Reference rate the tank delays are voiced at, in Hz.
constexpr double kReferenceRateHz = 44100.0;
/// Vibrato delay length at the reference rate, in samples.
constexpr double kReferenceVibDelaySamples = 256.0;
/// Tank delay lengths at bigness one, in tank steps, in comb order.
constexpr std::array<double, 12> kBaseDelays{3407.0, 1823.0, 859.0,  331.0,  4801.0, 2909.0,
                                             1153.0, 461.0,  7607.0, 4217.0, 2269.0, 1597.0};
/// Storage capacity of each comb, in comb order.
constexpr std::array<int, 12> kCombCapacities{6480, 3660, 1720,  680,  9700, 6000,
                                              2320, 940,  15220, 8460, 4540, 3200};
/// Two full turns of the vibrato phase.
constexpr double kTwoPi = 2.0 * std::numbers::pi;

/// Householder combination of four signals: each output is its own input
/// minus the sum of the other three.
[[nodiscard]] std::array<double, 4> householder4(const std::array<double, 4>& input) noexcept {
    const auto sum = input[0] + input[1] + input[2] + input[3];
    return {input[0] - (sum - input[0]), input[1] - (sum - input[1]), input[2] - (sum - input[2]),
            input[3] - (sum - input[3])};
}

/// Wrapped vibrato buffer index of one read position.
[[nodiscard]] int vibIndex(const int position, const int delay) noexcept {
    return position > delay ? position - (delay + 1) : position;
}

}  // namespace

void AmbientReverbProcessor::prepare(const double value, const int) {
    const auto rate = std::max(1.0, value);
    tail = static_cast<int>(std::ceil(kTailSeconds * rate));
    overallScale = rate / kReferenceRateHz;
    sqrtOverallScale = std::sqrt(overallScale);
    delayVib = static_cast<int>(kReferenceVibDelaySamples * overallScale);
    vibL.assign(static_cast<std::size_t>(delayVib) + 16, 0.0);
    vibR.assign(static_cast<std::size_t>(delayVib) + 16, 0.0);
    for (std::size_t index = 0; index < combs.size(); ++index)
        combs[index].prepare(kCombCapacities[index]);
    wrapper.prepare(rate);
    replace.prepare(rate, ParameterSmoother::Domain::linear);
    brightness.prepare(rate, ParameterSmoother::Domain::linear);
    detune.prepare(rate, ParameterSmoother::Domain::linear);
    derez.prepare(rate, ParameterSmoother::Domain::linear);
    bigness.prepare(rate, ParameterSmoother::Domain::linear);
    setCatalogDefaults(*this, reverbAmbientParameters);
    reset();
}

void AmbientReverbProcessor::setParameterValues(const std::span<const double> values,
                                                const std::uint32_t immediateMask) noexcept {
    if (values.size() < reverbAmbientParameters.size()) return;
    applyParameter(replace, values, kReplace, immediateMask);
    applyParameter(brightness, values, kBrightness, immediateMask);
    applyParameter(detune, values, kDetune, immediateMask);
    applyParameter(derez, values, kDerez, immediateMask);
    applyParameter(bigness, values, kBigness, immediateMask);
    ReverbWrapperParams params;
    params.preDelayMs = values[kPreDelayMs];
    params.hpHz = values[kHpHz];
    params.lpHz = values[kLpHz];
    params.mixPercent = values[kMix];
    params.outputDb = values[kOutputDb];
    ReverbWrapperImmediate immediate;
    immediate.preDelay = isImmediate(immediateMask, kPreDelayMs);
    immediate.hp = isImmediate(immediateMask, kHpHz);
    immediate.lp = isImmediate(immediateMask, kLpHz);
    immediate.mix = isImmediate(immediateMask, kMix);
    immediate.output = isImmediate(immediateMask, kOutputDb);
    wrapper.setTargets(params, immediate);
}

void AmbientReverbProcessor::process(const InternalEffectBlock& block) noexcept {
    wrapper.process(
        block, [this](const int samples) { beginTankSegment(samples); },
        [this](const double inputLeft, const double inputRight, double& wetLeft, double& wetRight) {
            processTankSample(inputLeft, inputRight, wetLeft, wetRight);
        });
}

void AmbientReverbProcessor::beginTankSegment(const int samples) noexcept {
    replace.advance(samples);
    brightness.advance(samples);
    detune.advance(samples);
    derez.advance(samples);
    bigness.advance(samples);
    replaceAmount.moveTo(replace.value() * 0.01, samples);
    brightnessAmount.moveTo(brightness.value() * 0.01, samples);
    detuneAmount.moveTo(detune.value() * 0.01, samples);
    derezAmount.moveTo(derez.value() * 0.01, samples);
    bignessAmount.moveTo(bigness.value() * 0.01, samples);
}

void AmbientReverbProcessor::deriveParameters(const double replaceValue,
                                              const double brightnessValue,
                                              const double detuneValue, const double derezParam,
                                              const double bignessValue) noexcept {
    regen = 0.0625 + ((1.0 - replaceValue) * 0.0625);
    attenuate = (1.0 - (regen / 0.125)) * 1.333;
    const auto lowpassBase = brightnessValue + 0.00001;
    lowpass = (lowpassBase * lowpassBase) / sqrtOverallScale;
    drift = detuneValue * detuneValue * detuneValue * 0.001;
    auto derezRate = std::clamp(derezParam / overallScale, 0.0005, 1.0);
    derezValue = 1.0 / static_cast<double>(static_cast<int>(1.0 / derezRate));
    const auto size = (bignessValue * 1.77) + 0.1;
    for (std::size_t index = 0; index < delays.size(); ++index)
        delays[index] = static_cast<int>(kBaseDelays[index] * size);
    maxDelaySteps = delays[8];
}

void AmbientReverbProcessor::processTankSample(const double inputLeft, const double inputRight,
                                               double& wetLeft, double& wetRight) noexcept {
    deriveParameters(replaceAmount.next(), brightnessAmount.next(), detuneAmount.next(),
                     derezAmount.next(), bignessAmount.next());

    vibM += (oldfpd * drift) / overallScale;
    if (vibM > kTwoPi) {
        vibM = 0.0;
        oldfpd = 0.4294967295 + (static_cast<double>(rng.nextUInt32()) * 0.0000000000618);
    }

    const auto vibInL = inputLeft * attenuate;
    const auto vibInR = inputRight * attenuate;
    if (std::abs(vibInL) > kTankLoudThreshold || std::abs(vibInR) > kTankLoudThreshold)
        lastLoudVibSample = audioSamples;
    vibL[static_cast<std::size_t>(countVib)] = vibInL;
    vibR[static_cast<std::size_t>(countVib)] = vibInR;
    ++countVib;
    if (countVib > delayVib) countVib = 0;

    const auto offsetScale = 127.0 * overallScale;
    const auto offsetL = (std::sin(vibM) + 1.0) * offsetScale;
    const auto offsetR = (std::sin(vibM + std::numbers::pi / 2.0) + 1.0) * offsetScale;
    const auto workingL = static_cast<int>(countVib + offsetL);
    const auto workingR = static_cast<int>(countVib + offsetR);
    const auto fracL = offsetL - std::floor(offsetL);
    const auto fracR = offsetR - std::floor(offsetR);
    auto left = (vibL[static_cast<std::size_t>(vibIndex(workingL, delayVib))] * (1.0 - fracL)) +
                (vibL[static_cast<std::size_t>(vibIndex(workingL + 1, delayVib))] * fracL);
    auto right = (vibR[static_cast<std::size_t>(vibIndex(workingR, delayVib))] * (1.0 - fracR)) +
                 (vibR[static_cast<std::size_t>(vibIndex(workingR + 1, delayVib))] * fracR);

    iirAL = flushDenormal((iirAL * (1.0 - lowpass)) + (left * lowpass));
    left = iirAL;
    iirAR = flushDenormal((iirAR * (1.0 - lowpass)) + (right * lowpass));
    right = iirAR;

    bezCycle += derezValue;
    bezSampL = flushDenormal(bezSampL + ((left + bezInL) * derezValue));
    bezSampR = flushDenormal(bezSampR + ((right + bezInR) * derezValue));
    bezInL = left;
    bezInR = right;
    if (bezCycle > 1.0) {
        bezCycle = 0.0;
        runTankStep();
    }

    const auto cbL = (bezCL * (1.0 - bezCycle)) + (bezBL * bezCycle);
    const auto cbR = (bezCR * (1.0 - bezCycle)) + (bezBR * bezCycle);
    const auto baL = (bezBL * (1.0 - bezCycle)) + (bezAL * bezCycle);
    const auto baR = (bezBR * (1.0 - bezCycle)) + (bezAR * bezCycle);
    left = (bezBL + (cbL * (1.0 - bezCycle)) + (baL * bezCycle)) * 0.125;
    right = (bezBR + (cbR * (1.0 - bezCycle)) + (baR * bezCycle)) * 0.125;

    iirBL = flushDenormal((iirBL * (1.0 - lowpass)) + (left * lowpass));
    wetLeft = iirBL;
    iirBR = flushDenormal((iirBR * (1.0 - lowpass)) + (right * lowpass));
    wetRight = iirBR;
    ++audioSamples;
}

void AmbientReverbProcessor::runTankStep() noexcept {
    ++bezSteps;
    auto loud = false;
    const auto trackLoud = [&loud](const double value) {
        if (std::abs(value) > kTankLoudThreshold) loud = true;
    };

    const auto tankInL = bezSampL + bezUnInL;
    const auto tankInR = bezSampR + bezUnInR;
    const auto writeIL = tankInL + (feedbackAR * regen);
    const auto writeJL = tankInL + (feedbackBR * regen);
    const auto writeKL = tankInL + (feedbackCR * regen);
    const auto writeLL = tankInL + (feedbackDR * regen);
    bezUnInL = bezSampL;
    const auto writeIR = tankInR + (feedbackAL * regen);
    const auto writeJR = tankInR + (feedbackBL * regen);
    const auto writeKR = tankInR + (feedbackCL * regen);
    const auto writeLR = tankInR + (feedbackDL * regen);
    bezUnInR = bezSampR;
    trackLoud(writeIL);
    trackLoud(writeJL);
    trackLoud(writeKL);
    trackLoud(writeLL);
    trackLoud(writeIR);
    trackLoud(writeJR);
    trackLoud(writeKR);
    trackLoud(writeLR);

    const auto outI = combs[0].step(writeIL, writeIR, delays[0]);
    const auto outJ = combs[1].step(writeJL, writeJR, delays[1]);
    const auto outK = combs[2].step(writeKL, writeKR, delays[2]);
    const auto outL = combs[3].step(writeLL, writeLR, delays[3]);

    const auto stageTwoL = householder4({outI[0], outJ[0], outK[0], outL[0]});
    const auto stageTwoR = householder4({outI[1], outJ[1], outK[1], outL[1]});
    trackLoud(stageTwoL[0]);
    trackLoud(stageTwoL[1]);
    trackLoud(stageTwoL[2]);
    trackLoud(stageTwoL[3]);
    trackLoud(stageTwoR[0]);
    trackLoud(stageTwoR[1]);
    trackLoud(stageTwoR[2]);
    trackLoud(stageTwoR[3]);
    const auto outA = combs[4].step(stageTwoL[0], stageTwoR[0], delays[4]);
    const auto outB = combs[5].step(stageTwoL[1], stageTwoR[1], delays[5]);
    const auto outC = combs[6].step(stageTwoL[2], stageTwoR[2], delays[6]);
    const auto outD = combs[7].step(stageTwoL[3], stageTwoR[3], delays[7]);

    const auto stageThreeL = householder4({outA[0], outB[0], outC[0], outD[0]});
    const auto stageThreeR = householder4({outA[1], outB[1], outC[1], outD[1]});
    trackLoud(stageThreeL[0]);
    trackLoud(stageThreeL[1]);
    trackLoud(stageThreeL[2]);
    trackLoud(stageThreeL[3]);
    trackLoud(stageThreeR[0]);
    trackLoud(stageThreeR[1]);
    trackLoud(stageThreeR[2]);
    trackLoud(stageThreeR[3]);
    const auto outE = combs[8].step(stageThreeL[0], stageThreeR[0], delays[8]);
    const auto outF = combs[9].step(stageThreeL[1], stageThreeR[1], delays[9]);
    const auto outG = combs[10].step(stageThreeL[2], stageThreeR[2], delays[10]);
    const auto outH = combs[11].step(stageThreeL[3], stageThreeR[3], delays[11]);

    const auto feedbackL = householder4({outE[0], outF[0], outG[0], outH[0]});
    const auto feedbackR = householder4({outE[1], outF[1], outG[1], outH[1]});
    feedbackAL = feedbackL[0];
    feedbackBL = feedbackL[1];
    feedbackCL = feedbackL[2];
    feedbackDL = feedbackL[3];
    feedbackAR = feedbackR[0];
    feedbackBR = feedbackR[1];
    feedbackCR = feedbackR[2];
    feedbackDR = feedbackR[3];

    const auto sumL = (outE[0] + outF[0] + outG[0] + outH[0]) / 8.0;
    const auto sumR = (outE[1] + outF[1] + outG[1] + outH[1]) / 8.0;
    bezCL = bezBL;
    bezBL = bezAL;
    bezAL = sumL;
    bezSampL = 0.0;
    bezCR = bezBR;
    bezBR = bezAR;
    bezAR = sumR;
    bezSampR = 0.0;
    if (loud) lastLoudTankStep = bezSteps;
}

void AmbientReverbProcessor::advanceSilence(const int numSamples) noexcept {
    if (numSamples <= 0) return;
    replace.advance(numSamples);
    brightness.advance(numSamples);
    detune.advance(numSamples);
    derez.advance(numSamples);
    bigness.advance(numSamples);
    replaceAmount.snapTo(replace.value() * 0.01);
    brightnessAmount.snapTo(brightness.value() * 0.01);
    detuneAmount.snapTo(detune.value() * 0.01);
    derezAmount.snapTo(derez.value() * 0.01);
    bignessAmount.snapTo(bigness.value() * 0.01);
    wrapper.advanceSilence(numSamples);
    clearTankBuffers();
    deriveParameters(replace.value() * 0.01, brightness.value() * 0.01, detune.value() * 0.01,
                     derez.value() * 0.01, bigness.value() * 0.01);
    for (auto sample = 0; sample < numSamples; ++sample) {
        vibM += (oldfpd * drift) / overallScale;
        if (vibM > kTwoPi) {
            vibM = 0.0;
            oldfpd = 0.4294967295 + (static_cast<double>(rng.nextUInt32()) * 0.0000000000618);
        }
        bezCycle += derezValue;
        if (bezCycle > 1.0) bezCycle = 0.0;
    }
}

void AmbientReverbProcessor::reset() noexcept {
    replace.snapToTarget();
    brightness.snapToTarget();
    detune.snapToTarget();
    derez.snapToTarget();
    bigness.snapToTarget();
    replaceAmount.snapTo(replace.value() * 0.01);
    brightnessAmount.snapTo(brightness.value() * 0.01);
    detuneAmount.snapTo(detune.value() * 0.01);
    derezAmount.snapTo(derez.value() * 0.01);
    bignessAmount.snapTo(bigness.value() * 0.01);
    wrapper.reset();
    clearTankBuffers();
    rng.reset();
    vibM = 3.0;
    oldfpd = 429496.7295;
    bezCycle = 1.0;
    deriveParameters(replace.value() * 0.01, brightness.value() * 0.01, detune.value() * 0.01,
                     derez.value() * 0.01, bigness.value() * 0.01);
}

void AmbientReverbProcessor::clearTankBuffers() noexcept {
    for (auto& comb : combs) comb.clear();
    std::fill(vibL.begin(), vibL.end(), 0.0);
    std::fill(vibR.begin(), vibR.end(), 0.0);
    countVib = 1;
    feedbackAL = feedbackBL = feedbackCL = feedbackDL = 0.0;
    feedbackAR = feedbackBR = feedbackCR = feedbackDR = 0.0;
    iirAL = iirAR = iirBL = iirBR = 0.0;
    bezAL = bezAR = bezBL = bezBR = bezCL = bezCR = 0.0;
    bezInL = bezInR = bezUnInL = bezUnInR = 0.0;
    bezSampL = bezSampR = 0.0;
    bezSteps = 0;
    lastLoudTankStep = -(std::int64_t{1} << 40);
    audioSamples = 0;
    lastLoudVibSample = -(std::int64_t{1} << 40);
}

}  // namespace riffra::effects
