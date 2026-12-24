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
inline constexpr std::size_t kDecay = catalogIndex(reverbAmbientParameters, "decay");
inline constexpr std::size_t kFreeze = catalogIndex(reverbAmbientParameters, "freeze");
inline constexpr std::size_t kBrightness = catalogIndex(reverbAmbientParameters, "brightness");
inline constexpr std::size_t kDetune = catalogIndex(reverbAmbientParameters, "detune");
inline constexpr std::size_t kLofi = catalogIndex(reverbAmbientParameters, "lofi");
inline constexpr std::size_t kSize = catalogIndex(reverbAmbientParameters, "size");
inline constexpr std::size_t kHpHz = catalogIndex(reverbAmbientParameters, "hp_hz");
inline constexpr std::size_t kLpHz = catalogIndex(reverbAmbientParameters, "lp_hz");
inline constexpr std::size_t kMix = catalogIndex(reverbAmbientParameters, "mix");
inline constexpr std::size_t kOutputDb = catalogIndex(reverbAmbientParameters, "output_db");

/// Tail the processor keeps producing signal for, in seconds.
constexpr double kTailSeconds = 2.0;
/// Rate the vibrato and the input filters are voiced at, in Hz.
constexpr double kReferenceRateHz = 44100.0;
/// Rate the tank delays are voiced at and the tank targets without lo-fi, in
/// Hz.
constexpr double kReferenceTankRateHz = 22050.0;
/// Octaves the tank rate drops at full lo-fi.
constexpr double kLofiOctaves = 5.0;
/// Fewest audio samples per tank step.
constexpr int kMinimumStepPeriod = 2;
/// Delay scale at zero size, and its growth up to full size.
constexpr double kMinimumDelayScale = 0.1;
constexpr double kDelayScaleRange = 1.77;
/// Largest tank rate over its reference that rounding the step period yields.
constexpr double kMaximumTankRateRatio = 1.25;
/// Vibrato delay length at the reference rate, in samples.
constexpr double kReferenceVibDelaySamples = 256.0;
/// Unscaled tank delay lengths at the reference tank rate, in comb order.
constexpr std::array<double, 12> kBaseDelays{3407.0, 1823.0, 859.0,  331.0,  4801.0, 2909.0,
                                             1153.0, 461.0,  7607.0, 4217.0, 2269.0, 1597.0};
/// One full turn of the vibrato phase.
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
    rate = std::max(1.0, value);
    tail = static_cast<int>(std::ceil(kTailSeconds * rate));
    overallScale = rate / kReferenceRateHz;
    sqrtOverallScale = std::sqrt(overallScale);
    delayVib = static_cast<int>(kReferenceVibDelaySamples * overallScale);
    vibL.assign(static_cast<std::size_t>(delayVib) + 16, 0.0);
    vibR.assign(static_cast<std::size_t>(delayVib) + 16, 0.0);
    for (std::size_t index = 0; index < combs.size(); ++index)
        combs[index].prepare(
            static_cast<int>(kBaseDelays[index] * (kMinimumDelayScale + kDelayScaleRange) *
                             kMaximumTankRateRatio) +
            2);
    wrapper.prepare(rate);
    decay.prepare(rate, ParameterSmoother::Domain::linear);
    freeze.prepare(rate);
    brightness.prepare(rate, ParameterSmoother::Domain::linear);
    detune.prepare(rate, ParameterSmoother::Domain::linear);
    lofi.prepare(rate, ParameterSmoother::Domain::linear);
    size.prepare(rate, ParameterSmoother::Domain::linear);
    setCatalogDefaults(*this, reverbAmbientParameters);
    reset();
}

void AmbientReverbProcessor::setParameterValues(const std::span<const double> values,
                                                const std::uint32_t immediateMask) noexcept {
    if (values.size() < reverbAmbientParameters.size()) return;
    applyParameter(decay, values, kDecay, immediateMask);
    freeze.setGoal(values[kFreeze] >= 0.5 ? 1.0 : 0.0);
    applyParameter(brightness, values, kBrightness, immediateMask);
    applyParameter(detune, values, kDetune, immediateMask);
    applyParameter(lofi, values, kLofi, immediateMask);
    applyParameter(size, values, kSize, immediateMask);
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
    decay.advance(samples);
    freeze.advance(samples);
    brightness.advance(samples);
    detune.advance(samples);
    lofi.advance(samples);
    size.advance(samples);
    deriveParameters();
}

void AmbientReverbProcessor::deriveParameters() noexcept {
    const auto frozen = freeze.value();
    const auto loopGain = (0.5 + 0.475 * decay.value() * 0.01) * (1.0 - frozen) + frozen;
    regen = 0.125 * loopGain;
    attenuate = (1.0 - loopGain) * 1.333;
    const auto lowpassBase = brightness.value() * 0.01 + 0.00001;
    lowpass = (lowpassBase * lowpassBase) / sqrtOverallScale;
    const auto detuneAmount = detune.value() * 0.01;
    drift = detuneAmount * detuneAmount * detuneAmount * 0.001;
    const auto targetTankRate =
        kReferenceTankRateHz * std::exp2(-kLofiOctaves * lofi.value() * 0.01);
    stepPeriod = std::max(kMinimumStepPeriod, static_cast<int>(std::lround(rate / targetTankRate)));
    const auto tankRateRatio = rate / static_cast<double>(stepPeriod) / kReferenceTankRateHz;
    const auto delayScale =
        (kDelayScaleRange * size.value() * 0.01 + kMinimumDelayScale) * tankRateRatio;
    for (std::size_t index = 0; index < delays.size(); ++index)
        delays[index] = std::max(1, static_cast<int>(kBaseDelays[index] * delayScale));
    maxDelaySteps = delays[8];
}

void AmbientReverbProcessor::processTankSample(const double inputLeft, const double inputRight,
                                               double& wetLeft, double& wetRight) noexcept {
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

    const auto inputGain = 2.0 / static_cast<double>(stepPeriod);
    bezSampL = flushDenormal(bezSampL + ((left + bezInL) * inputGain));
    bezSampR = flushDenormal(bezSampR + ((right + bezInR) * inputGain));
    bezInL = left;
    bezInR = right;
    if (++stepPhase >= stepPeriod) {
        stepPhase = 0;
        runTankStep();
    }

    const auto position = static_cast<double>(stepPhase) / static_cast<double>(stepPeriod - 1);
    const auto cbL = (bezCL * (1.0 - position)) + (bezBL * position);
    const auto cbR = (bezCR * (1.0 - position)) + (bezBR * position);
    const auto baL = (bezBL * (1.0 - position)) + (bezAL * position);
    const auto baR = (bezBR * (1.0 - position)) + (bezAR * position);
    left = (bezBL + (cbL * (1.0 - position)) + (baL * position)) * 0.125;
    right = (bezBR + (cbR * (1.0 - position)) + (baR * position)) * 0.125;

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
    decay.advance(numSamples);
    freeze.advance(numSamples);
    brightness.advance(numSamples);
    detune.advance(numSamples);
    lofi.advance(numSamples);
    size.advance(numSamples);
    wrapper.advanceSilence(numSamples);
    clearTankBuffers();
    deriveParameters();
    for (auto sample = 0; sample < numSamples; ++sample) {
        vibM += (oldfpd * drift) / overallScale;
        if (vibM > kTwoPi) {
            vibM = 0.0;
            oldfpd = 0.4294967295 + (static_cast<double>(rng.nextUInt32()) * 0.0000000000618);
        }
    }
    stepPhase = (stepPhase + numSamples) % stepPeriod;
}

void AmbientReverbProcessor::reset() noexcept {
    decay.snapToTarget();
    freeze.snapToGoal();
    brightness.snapToTarget();
    detune.snapToTarget();
    lofi.snapToTarget();
    size.snapToTarget();
    wrapper.reset();
    clearTankBuffers();
    rng.reset();
    vibM = 3.0;
    oldfpd = 429496.7295;
    stepPhase = 0;
    deriveParameters();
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
