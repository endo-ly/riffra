/* ========================================
 *  kPlateA - kPlateA.cpp
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#include "PlateReverbProcessor.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <numbers>

namespace riffra::effects {
namespace {

inline constexpr std::size_t kPreDelayMs = catalogIndex(reverbPlateParameters, "pre_delay_ms");
inline constexpr std::size_t kDecay = catalogIndex(reverbPlateParameters, "decay");
inline constexpr std::size_t kHpHz = catalogIndex(reverbPlateParameters, "hp_hz");
inline constexpr std::size_t kLpHz = catalogIndex(reverbPlateParameters, "lp_hz");
inline constexpr std::size_t kMix = catalogIndex(reverbPlateParameters, "mix");
inline constexpr std::size_t kOutputDb = catalogIndex(reverbPlateParameters, "output_db");

/// Tail the processor keeps producing signal for, in seconds.
constexpr double kTailSeconds = 2.0;
/// Reference toning the tank input averages run at, in Hz.
constexpr double kReferenceRateHz = 44100.0;

/// Householder combination of five signals: each output is three times its
/// own input minus twice the sum of the other four.
[[nodiscard]] std::array<double, 5> householder5(const std::array<double, 5>& input) noexcept {
    const auto sum = input[0] + input[1] + input[2] + input[3] + input[4];
    return {
        (input[0] * 3.0) - ((sum - input[0]) * 2.0), (input[1] * 3.0) - ((sum - input[1]) * 2.0),
        (input[2] * 3.0) - ((sum - input[2]) * 2.0), (input[3] * 3.0) - ((sum - input[3]) * 2.0),
        (input[4] * 3.0) - ((sum - input[4]) * 2.0),
    };
}

/// Fast sine curvature of the tank input stage.
[[nodiscard]] double bigFastSin(const double value) noexcept {
    const auto sample = std::clamp(value, -1.4137166941154, 1.4137166941154);
    return sample > 0.0 ? (sample / 2.0) * (2.8274333882308 - sample)
                        : -(sample / -2.0) * (2.8274333882308 + sample);
}

/// Inverse curvature of the tank output stage.
[[nodiscard]] double bigFastArcSin(const double value) noexcept {
    const auto sample = std::clamp(value, -2.8, 2.8);
    return sample > 0.0 ? (sample * 2.0) / (2.8274333882308 - sample)
                        : -(sample * -2.0) / (2.8274333882308 + sample);
}

/// Gain recovery term of the input and output stages.
[[nodiscard]] double gainRecovery(const double value) noexcept {
    const auto magnitude = std::abs(value * 4.0);
    return std::sin(magnitude > 1.0 ? 4.0 : magnitude) * std::pow(value, 4.0);
}

}  // namespace

void PlateReverbProcessor::prepare(const double value, const int) {
    const auto rate = std::max(1.0, value);
    tail = static_cast<int>(std::ceil(kTailSeconds * rate));
    cycleEnd = static_cast<int>(std::floor(rate / kReferenceRateHz));
    cycleEnd = std::clamp(cycleEnd, 1, 4);
    if (cycle > cycleEnd - 1) cycle = cycleEnd - 1;
    const auto downRate = rate / static_cast<double>(cycleEnd);
    iirAmount = ((0.3 + 0.04) * 1000.0) / downRate;
    // The tank predelay control is fixed at zero, so its length is zero at
    // every rate and the pre-delay belongs to the wrapper alone.
    predelayLength = 0;
    const auto freqA = 46.0 / downRate;
    const auto freqD = 22.0 / downRate;
    fixedBiquads = {makeFixedBiquad(freqA, 0.0061504),
                    makeFixedBiquad((freqA + freqA + freqD) / 3.0, 0.0045802),
                    makeFixedBiquad((freqA + freqD + freqD) / 3.0, 0.0030101),
                    makeFixedBiquad(freqD, 0.00144)};
    wrapper.prepare(rate);
    decay.prepare(rate, ParameterSmoother::Domain::linear);
    setCatalogDefaults(*this, reverbPlateParameters);
    reset();
}

void PlateReverbProcessor::setParameterValues(const std::span<const double> values,
                                              const std::uint32_t immediateMask) noexcept {
    if (values.size() < reverbPlateParameters.size()) return;
    applyParameter(decay, values, kDecay, immediateMask);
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

void PlateReverbProcessor::process(const InternalEffectBlock& block) noexcept {
    wrapper.process(
        block, [this](const int samples) { beginTankSegment(samples); },
        [this](const double inputLeft, const double inputRight, double& wetLeft, double& wetRight) {
            processTankSample(inputLeft, inputRight, wetLeft, wetRight);
        });
}

void PlateReverbProcessor::beginTankSegment(const int samples) noexcept {
    decay.advance(samples);
    decayAmount.moveTo(decay.value(), samples);
}

void PlateReverbProcessor::processTankSample(const double inputLeft, const double inputRight,
                                             double& wetLeft, double& wetRight) noexcept {
    currentDecay = decayAmount.next();
    auto left = inputLeft;
    auto right = inputRight;
    ++cycle;
    if (cycle == cycleEnd) runTankStep(left, right);
    wetLeft = bigFastArcSin(lastRefL[static_cast<std::size_t>(cycle)]);
    wetRight = bigFastArcSin(lastRefR[static_cast<std::size_t>(cycle)]);
}

void PlateReverbProcessor::runTankStep(double& inputLeft, double& inputRight) noexcept {
    ++tankSteps;
    stepLoud = false;
    const auto regen = (((currentDecay * 0.01 * 0.415) + 0.16) * 0.0001) + 0.00024;

    auto averageIn = [](double sample, double& previous) {
        const auto averaged = (sample + previous) * 0.5;
        previous = sample;
        return averaged;
    };
    inputLeft = averageIn(inputLeft, prevInAL);
    inputRight = averageIn(inputRight, prevInAR);
    iirAL = (iirAL * (1.0 - iirAmount)) + (inputLeft * iirAmount);
    inputLeft -= iirAL;
    iirAR = (iirAR * (1.0 - iirAmount)) + (inputRight * iirAmount);
    inputRight -= iirAR;

    inputLeft *= 0.5;
    inputRight *= 0.5;
    gainIn = std::clamp(gainIn, 0.0078125, 1.0);
    inputLeft *= gainIn;
    inputRight *= gainIn;
    gainIn += gainRecovery(inputLeft);
    gainIn += gainRecovery(inputRight);
    inputLeft = bigFastSin(inputLeft);
    inputRight = bigFastSin(inputRight);

    iirBL = (iirBL * (1.0 - iirAmount)) + (inputLeft * iirAmount);
    inputLeft -= iirBL;
    iirBR = (iirBR * (1.0 - iirAmount)) + (inputRight * iirAmount);
    inputRight -= iirBR;
    inputLeft = averageIn(inputLeft, prevInBL);
    inputRight = averageIn(inputRight, prevInBR);

    const auto oeAL = stepAllpass(inputLeft, eAL, earlyAL, kEarlyA);
    const auto oeBL = stepAllpass(inputLeft, eBL, earlyBL, kEarlyB);
    const auto oeCL = stepAllpass(inputLeft, eCL, earlyCL, kEarlyC);
    const auto oeCR = stepAllpass(inputRight, eCR, earlyCR, kEarlyC);
    const auto oeFR = stepAllpass(inputRight, eFR, earlyFR, kEarlyF);
    const auto oeIR = stepAllpass(inputRight, eIR, earlyIR, kEarlyI);
    const auto oeDL = stepAllpass((oeBL + oeCL) - oeAL, eDL, earlyDL, kEarlyD);
    const auto oeEL = stepAllpass((oeAL + oeCL) - oeBL, eEL, earlyEL, kEarlyE);
    const auto oeFL = stepAllpass((oeAL + oeBL) - oeCL, eFL, earlyFL, kEarlyF);
    const auto oeBR = stepAllpass((oeFR + oeIR) - oeCR, eBR, earlyBR, kEarlyB);
    const auto oeER = stepAllpass((oeCR + oeIR) - oeFR, eER, earlyER, kEarlyE);
    const auto oeHR = stepAllpass((oeCR + oeFR) - oeIR, eHR, earlyHR, kEarlyH);
    const auto oeGL = stepAllpass((oeEL + oeFL) - oeDL, eGL, earlyGL, kEarlyG);
    const auto oeHL = stepAllpass((oeDL + oeFL) - oeEL, eHL, earlyHL, kEarlyH);
    const auto oeIL = stepAllpass((oeDL + oeEL) - oeFL, eIL, earlyIL, kEarlyI);
    const auto oeAR = stepAllpass((oeER + oeHR) - oeBR, eAR, earlyAR, kEarlyA);
    const auto oeDR = stepAllpass((oeBR + oeHR) - oeER, eDR, earlyDR, kEarlyD);
    const auto oeGR = stepAllpass((oeBR + oeER) - oeHR, eGR, earlyGR, kEarlyG);

    const auto predelayL = (oeGL + oeHL + oeIL) * 0.25;
    const auto predelayR = (oeAR + oeDR + oeGR) * 0.25;
    if (std::abs(predelayL) > kTankLoudThreshold || std::abs(predelayR) > kTankLoudThreshold)
        stepLoud = true;
    aZL[static_cast<std::size_t>(countZ)] = predelayL;
    aZR[static_cast<std::size_t>(countZ)] = predelayR;
    ++countZ;
    if (countZ < 0 || countZ > predelayLength) countZ = 0;
    inputLeft = aZL[static_cast<std::size_t>(countZ)];
    inputRight = aZR[static_cast<std::size_t>(countZ)];

    auto outAL = stepComb(inputLeft + (feedbackAL * regen), aAL, countAL, kDelayA);
    auto outBL = stepComb(inputLeft + (feedbackBL * regen), aBL, countBL, kDelayB);
    auto outCL = stepComb(inputLeft + (feedbackCL * regen), aCL, countCL, kDelayC);
    auto outDL = stepComb(inputLeft + (feedbackDL * regen), aDL, countDL, kDelayD);
    auto outEL = stepComb(inputLeft + (feedbackEL * regen), aEL, countEL, kDelayE);
    auto outER = stepComb(inputRight + (feedbackER * regen), aER, countER, kDelayE);
    auto outJR = stepComb(inputRight + (feedbackJR * regen), aJR, countJR, kDelayJ);
    auto outOR = stepComb(inputRight + (feedbackOR * regen), aOR, countOR, kDelayO);
    auto outTR = stepComb(inputRight + (feedbackTR * regen), aTR, countTR, kDelayT);
    auto outYR = stepComb(inputRight + (feedbackYR * regen), aYR, countYR, kDelayY);

    outAL = fixedBiquads[0].processLeft(outAL);
    outER = fixedBiquads[0].processRight(outER);
    outBL = averageIn(outBL, prevMulchAL);
    outJR = averageIn(outJR, prevMulchAR);

    const auto stageTwoL = householder5({outAL, outBL, outCL, outDL, outEL});
    auto outFL = stepComb(stageTwoL[0], aFL, countFL, kDelayF);
    auto outGL = stepComb(stageTwoL[1], aGL, countGL, kDelayG);
    auto outHL = stepComb(stageTwoL[2], aHL, countHL, kDelayH);
    auto outIL = stepComb(stageTwoL[3], aIL, countIL, kDelayI);
    auto outJL = stepComb(stageTwoL[4], aJL, countJL, kDelayJ);
    const auto stageTwoR = householder5({outER, outJR, outOR, outTR, outYR});
    auto outDR = stepComb(stageTwoR[0], aDR, countDR, kDelayD);
    auto outIR = stepComb(stageTwoR[1], aIR, countIR, kDelayI);
    auto outNR = stepComb(stageTwoR[2], aNR, countNR, kDelayN);
    auto outSR = stepComb(stageTwoR[3], aSR, countSR, kDelayS);
    auto outXR = stepComb(stageTwoR[4], aXR, countXR, kDelayX);

    outFL = fixedBiquads[1].processLeft(outFL);
    outDR = fixedBiquads[1].processRight(outDR);
    outGL = averageIn(outGL, prevMulchBL);
    outIR = averageIn(outIR, prevMulchBR);

    const auto stageThreeL = householder5({outFL, outGL, outHL, outIL, outJL});
    auto outKL = stepComb(stageThreeL[0], aKL, countKL, kDelayK);
    auto outLL = stepComb(stageThreeL[1], aLL, countLL, kDelayL);
    auto outML = stepComb(stageThreeL[2], aML, countML, kDelayM);
    auto outNL = stepComb(stageThreeL[3], aNL, countNL, kDelayN);
    auto outOL = stepComb(stageThreeL[4], aOL, countOL, kDelayO);
    const auto stageThreeR = householder5({outDR, outIR, outNR, outSR, outXR});
    auto outCR = stepComb(stageThreeR[0], aCR, countCR, kDelayC);
    auto outHR = stepComb(stageThreeR[1], aHR, countHR, kDelayH);
    auto outMR = stepComb(stageThreeR[2], aMR, countMR, kDelayM);
    auto outRR = stepComb(stageThreeR[3], aRR, countRR, kDelayR);
    auto outWR = stepComb(stageThreeR[4], aWR, countWR, kDelayW);

    outKL = fixedBiquads[2].processLeft(outKL);
    outCR = fixedBiquads[2].processRight(outCR);
    outLL = averageIn(outLL, prevMulchCL);
    outHR = averageIn(outHR, prevMulchCR);

    const auto stageFourL = householder5({outKL, outLL, outML, outNL, outOL});
    auto outPL = stepComb(stageFourL[0], aPL, countPL, kDelayP);
    auto outQL = stepComb(stageFourL[1], aQL, countQL, kDelayQ);
    auto outRL = stepComb(stageFourL[2], aRL, countRL, kDelayR);
    auto outSL = stepComb(stageFourL[3], aSL, countSL, kDelayS);
    auto outTL = stepComb(stageFourL[4], aTL, countTL, kDelayT);
    const auto stageFourR = householder5({outCR, outHR, outMR, outRR, outWR});
    auto outBR = stepComb(stageFourR[0], aBR, countBR, kDelayB);
    auto outGR = stepComb(stageFourR[1], aGR, countGR, kDelayG);
    auto outLR = stepComb(stageFourR[2], aLR, countLR, kDelayL);
    auto outQR = stepComb(stageFourR[3], aQR, countQR, kDelayQ);
    auto outVR = stepComb(stageFourR[4], aVR, countVR, kDelayV);

    outPL = fixedBiquads[3].processLeft(outPL);
    outBR = fixedBiquads[3].processRight(outBR);
    outQL = averageIn(outQL, prevMulchDL);
    outGR = averageIn(outGR, prevMulchDR);

    const auto stageFiveL = householder5({outPL, outQL, outRL, outSL, outTL});
    auto outUL = stepComb(stageFiveL[0], aUL, countUL, kDelayU);
    auto outVL = stepComb(stageFiveL[1], aVL, countVL, kDelayV);
    auto outWL = stepComb(stageFiveL[2], aWL, countWL, kDelayW);
    auto outXL = stepComb(stageFiveL[3], aXL, countXL, kDelayX);
    auto outYL = stepComb(stageFiveL[4], aYL, countYL, kDelayY);
    const auto stageFiveR = householder5({outBR, outGR, outLR, outQR, outVR});
    auto outAR = stepComb(stageFiveR[0], aAR, countAR, kDelayA);
    auto outFR = stepComb(stageFiveR[1], aFR, countFR, kDelayF);
    auto outKR = stepComb(stageFiveR[2], aKR, countKR, kDelayK);
    auto outPR = stepComb(stageFiveR[3], aPR, countPR, kDelayP);
    auto outUR = stepComb(stageFiveR[4], aUR, countUR, kDelayU);

    outVL = averageIn(outVL, prevMulchEL);
    outFR = averageIn(outFR, prevMulchER);

    const auto feedbackL = householder5({outUL, outVL, outWL, outXL, outYL});
    const auto feedbackR = householder5({outAR, outFR, outKR, outPR, outUR});
    feedbackER = feedbackL[0];
    feedbackJR = feedbackL[1];
    feedbackOR = feedbackL[2];
    feedbackDL = feedbackL[3];
    feedbackEL = feedbackL[4];
    feedbackAL = feedbackR[0];
    feedbackBL = feedbackR[1];
    feedbackCL = feedbackR[2];
    feedbackTR = feedbackR[3];
    feedbackYR = feedbackR[4];

    inputLeft = (outUL + outVL + outWL + outXL + outYL) * 0.0016;
    inputRight = (outAR + outFR + outKR + outPR + outUR) * 0.0016;
    inputLeft *= 0.5;
    inputRight *= 0.5;
    gainOutL = std::clamp(gainOutL, 0.0078125, 1.0);
    gainOutR = std::clamp(gainOutR, 0.0078125, 1.0);
    inputLeft *= gainOutL;
    inputRight *= gainOutR;
    gainOutL += gainRecovery(inputLeft);
    gainOutR += gainRecovery(inputRight);
    inputLeft *= 2.0;
    inputRight *= 2.0;
    inputLeft = averageIn(inputLeft, prevOutAL);
    inputRight = averageIn(inputRight, prevOutAR);

    if (cycleEnd == 4) {
        lastRefL[0] = lastRefL[4];
        lastRefL[2] = (lastRefL[0] + inputLeft) / 2.0;
        lastRefL[1] = (lastRefL[0] + lastRefL[2]) / 2.0;
        lastRefL[3] = (lastRefL[2] + inputLeft) / 2.0;
        lastRefL[4] = inputLeft;
        lastRefR[0] = lastRefR[4];
        lastRefR[2] = (lastRefR[0] + inputRight) / 2.0;
        lastRefR[1] = (lastRefR[0] + lastRefR[2]) / 2.0;
        lastRefR[3] = (lastRefR[2] + inputRight) / 2.0;
        lastRefR[4] = inputRight;
    }
    if (cycleEnd == 3) {
        lastRefL[0] = lastRefL[3];
        lastRefL[2] = (lastRefL[0] + lastRefL[0] + inputLeft) / 3.0;
        lastRefL[1] = (lastRefL[0] + inputLeft + inputLeft) / 3.0;
        lastRefL[3] = inputLeft;
        lastRefR[0] = lastRefR[3];
        lastRefR[2] = (lastRefR[0] + lastRefR[0] + inputRight) / 3.0;
        lastRefR[1] = (lastRefR[0] + inputRight + inputRight) / 3.0;
        lastRefR[3] = inputRight;
    }
    if (cycleEnd == 2) {
        lastRefL[0] = lastRefL[2];
        lastRefL[1] = (lastRefL[0] + inputLeft) / 2.0;
        lastRefL[2] = inputLeft;
        lastRefR[0] = lastRefR[2];
        lastRefR[1] = (lastRefR[0] + inputRight) / 2.0;
        lastRefR[2] = inputRight;
    }
    if (cycleEnd == 1) {
        lastRefL[0] = inputLeft;
        lastRefR[0] = inputRight;
    }
    cycle = 0;
    if (stepLoud) lastLoudTankStep = tankSteps;
}

double PlateReverbProcessor::stepAllpass(const double input, const std::span<double> buffer,
                                         int& count, const int length) noexcept {
    const auto ahead = count + 1 > length ? 0 : count + 1;
    auto output = input - (buffer[static_cast<std::size_t>(ahead)] * 0.5);
    buffer[static_cast<std::size_t>(count)] = output;
    if (std::abs(output) > kTankLoudThreshold) stepLoud = true;
    output *= 0.5;
    ++count;
    if (count < 0 || count > length) count = 0;
    output += buffer[static_cast<std::size_t>(count)];
    return output;
}

double PlateReverbProcessor::stepComb(const double value, const std::span<double> buffer,
                                      int& count, const int length) noexcept {
    buffer[static_cast<std::size_t>(count)] = value;
    if (std::abs(value) > kTankLoudThreshold) stepLoud = true;
    ++count;
    if (count < 0 || count > length) count = 0;
    return buffer[static_cast<std::size_t>(count)];
}

PlateReverbProcessor::FixedBiquad PlateReverbProcessor::makeFixedBiquad(double frequency,
                                                                        double resonance) noexcept {
    const auto k = std::tan(std::numbers::pi * frequency);
    const auto norm = 1.0 / (1.0 + k / resonance + k * k);
    FixedBiquad biquad;
    biquad.a0 = k / resonance * norm;
    biquad.a1 = 0.0;
    biquad.a2 = -biquad.a0;
    biquad.b1 = 2.0 * (k * k - 1.0) * norm;
    biquad.b2 = (1.0 - k / resonance + k * k) * norm;
    return biquad;
}

void PlateReverbProcessor::advanceSilence(const int numSamples) noexcept {
    if (numSamples <= 0) return;
    decay.advance(numSamples);
    decayAmount.snapTo(decay.value());
    wrapper.advanceSilence(numSamples);
    clearTank();
    cycle = (cycle + numSamples) % cycleEnd;
}

void PlateReverbProcessor::reset() noexcept {
    decay.snapToTarget();
    decayAmount.snapTo(decay.value());
    currentDecay = decay.value();
    wrapper.reset();
    clearTank();
    cycle = 0;
}

void PlateReverbProcessor::clearTank() noexcept {
    const auto clearBuffer = [](auto& buffer) { buffer.fill(0.0); };
    clearBuffer(eAL);
    clearBuffer(eBL);
    clearBuffer(eCL);
    clearBuffer(eDL);
    clearBuffer(eEL);
    clearBuffer(eFL);
    clearBuffer(eGL);
    clearBuffer(eHL);
    clearBuffer(eIL);
    clearBuffer(eAR);
    clearBuffer(eBR);
    clearBuffer(eCR);
    clearBuffer(eDR);
    clearBuffer(eER);
    clearBuffer(eFR);
    clearBuffer(eGR);
    clearBuffer(eHR);
    clearBuffer(eIR);
    clearBuffer(aAL);
    clearBuffer(aBL);
    clearBuffer(aCL);
    clearBuffer(aDL);
    clearBuffer(aEL);
    clearBuffer(aFL);
    clearBuffer(aGL);
    clearBuffer(aHL);
    clearBuffer(aIL);
    clearBuffer(aJL);
    clearBuffer(aKL);
    clearBuffer(aLL);
    clearBuffer(aML);
    clearBuffer(aNL);
    clearBuffer(aOL);
    clearBuffer(aPL);
    clearBuffer(aQL);
    clearBuffer(aRL);
    clearBuffer(aSL);
    clearBuffer(aTL);
    clearBuffer(aUL);
    clearBuffer(aVL);
    clearBuffer(aWL);
    clearBuffer(aXL);
    clearBuffer(aYL);
    clearBuffer(aAR);
    clearBuffer(aBR);
    clearBuffer(aCR);
    clearBuffer(aDR);
    clearBuffer(aER);
    clearBuffer(aFR);
    clearBuffer(aGR);
    clearBuffer(aHR);
    clearBuffer(aIR);
    clearBuffer(aJR);
    clearBuffer(aKR);
    clearBuffer(aLR);
    clearBuffer(aMR);
    clearBuffer(aNR);
    clearBuffer(aOR);
    clearBuffer(aPR);
    clearBuffer(aQR);
    clearBuffer(aRR);
    clearBuffer(aSR);
    clearBuffer(aTR);
    clearBuffer(aUR);
    clearBuffer(aVR);
    clearBuffer(aWR);
    clearBuffer(aXR);
    clearBuffer(aYR);
    clearBuffer(aZL);
    clearBuffer(aZR);
    for (auto& biquad : fixedBiquads) biquad.clear();
    iirAL = iirAR = iirBL = iirBR = 0.0;
    gainIn = gainOutL = gainOutR = 1.0;
    prevInAL = prevInAR = prevInBL = prevInBR = 0.0;
    prevOutAL = prevOutAR = 0.0;
    prevMulchAL = prevMulchAR = prevMulchBL = prevMulchBR = 0.0;
    prevMulchCL = prevMulchCR = prevMulchDL = prevMulchDR = 0.0;
    prevMulchEL = prevMulchER = 0.0;
    feedbackAL = feedbackBL = feedbackCL = feedbackDL = feedbackEL = 0.0;
    feedbackER = feedbackJR = feedbackOR = feedbackTR = feedbackYR = 0.0;
    lastRefL.fill(0.0);
    lastRefR.fill(0.0);
    earlyAL = earlyBL = earlyCL = earlyDL = earlyEL = 1;
    earlyFL = earlyGL = earlyHL = earlyIL = 1;
    earlyAR = earlyBR = earlyCR = earlyDR = earlyER = 1;
    earlyFR = earlyGR = earlyHR = earlyIR = 1;
    countAL = countBL = countCL = countDL = countEL = 1;
    countFL = countGL = countHL = countIL = countJL = 1;
    countKL = countLL = countML = countNL = countOL = 1;
    countPL = countQL = countRL = countSL = countTL = 1;
    countUL = countVL = countWL = countXL = countYL = 1;
    countAR = countBR = countCR = countDR = countER = 1;
    countFR = countGR = countHR = countIR = countJR = 1;
    countKR = countLR = countMR = countNR = countOR = 1;
    countPR = countQR = countRR = countSR = countTR = 1;
    countUR = countVR = countWR = countXR = countYR = 1;
    countZ = 1;
    tankSteps = 0;
    lastLoudTankStep = -(std::int64_t{1} << 40);
    stepLoud = false;
}

}  // namespace riffra::effects
