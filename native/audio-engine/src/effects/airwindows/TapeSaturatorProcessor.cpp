/* ========================================
 *  ToTape8 - ToTape8.cpp
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#include "TapeSaturatorProcessor.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <limits>
#include <numbers>

namespace riffra::effects {
namespace {

inline constexpr std::size_t kDriveDb = catalogIndex(saturatorTapeParameters, "drive_db");
inline constexpr std::size_t kTilt = catalogIndex(saturatorTapeParameters, "tilt");
inline constexpr std::size_t kShape = catalogIndex(saturatorTapeParameters, "shape");
inline constexpr std::size_t kFlutter = catalogIndex(saturatorTapeParameters, "flutter");
inline constexpr std::size_t kFlutterSpeed = catalogIndex(saturatorTapeParameters, "flutter_speed");
inline constexpr std::size_t kBias = catalogIndex(saturatorTapeParameters, "bias");
inline constexpr std::size_t kHeadBump = catalogIndex(saturatorTapeParameters, "head_bump");
inline constexpr std::size_t kHeadBumpHz = catalogIndex(saturatorTapeParameters, "head_bump_hz");
inline constexpr std::size_t kMix = catalogIndex(saturatorTapeParameters, "mix");
inline constexpr std::size_t kOutputDb = catalogIndex(saturatorTapeParameters, "output_db");

/// Golden ratio the bias thresholds scale by.
constexpr double kGoldenRatio = 1.618033988749894848204586;
/// Tail the processor keeps producing signal for, in seconds.
constexpr double kTailSeconds = 0.1;
/// Largest flutter depth, in samples.
constexpr double kMaximumFlutterDepth = 498.0;
/// Length of the circular flutter buffer.
constexpr int kFlutterBufferLength = 1000;
/// Threshold slots of the interlocked bias array, from the widest slew down.
constexpr std::array<std::size_t, 9> kBiasThresholdIndices{26, 23, 20, 17, 14, 11, 8, 5, 2};

}  // namespace

void TapeSaturatorProcessor::prepare(const double value, const int) {
    sampleRate = std::max(1.0, value);
    overallScale = sampleRate / 44100.0;
    tail = static_cast<int>(std::ceil(kTailSeconds * sampleRate));
    driveDb.prepare(sampleRate, ParameterSmoother::Domain::linear);
    tilt.prepare(sampleRate, ParameterSmoother::Domain::linear);
    shape.prepare(sampleRate, ParameterSmoother::Domain::linear);
    flutter.prepare(sampleRate, ParameterSmoother::Domain::linear);
    flutterSpeed.prepare(sampleRate, ParameterSmoother::Domain::linear);
    bias.prepare(sampleRate, ParameterSmoother::Domain::linear);
    headBump.prepare(sampleRate, ParameterSmoother::Domain::linear);
    headBumpHz.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    mix.prepare(sampleRate, ParameterSmoother::Domain::linear);
    output.prepare(sampleRate);
    setCatalogDefaults(*this, saturatorTapeParameters);
    reset();
}

void TapeSaturatorProcessor::setParameterValues(const std::span<const double> values,
                                                const std::uint32_t immediateMask) noexcept {
    if (values.size() < saturatorTapeParameters.size()) return;
    applyParameter(driveDb, values, kDriveDb, immediateMask);
    applyParameter(tilt, values, kTilt, immediateMask);
    applyParameter(shape, values, kShape, immediateMask);
    applyParameter(flutter, values, kFlutter, immediateMask);
    applyParameter(flutterSpeed, values, kFlutterSpeed, immediateMask);
    applyParameter(bias, values, kBias, immediateMask);
    applyParameter(headBump, values, kHeadBump, immediateMask);
    applyParameter(headBumpHz, values, kHeadBumpHz, immediateMask);
    applyParameter(mix, values, kMix, immediateMask);
    output.setTarget(values[kOutputDb], isImmediate(immediateMask, kOutputDb));
}

void TapeSaturatorProcessor::setHeadBumpCoefficients(HeadBumpFilter& filter,
                                                     const double frequency) const noexcept {
    const auto k = std::tan(std::numbers::pi * frequency);
    const auto norm = 1.0 / (1.0 + k / kGoldenRatio + k * k);
    filter.a0 = k / kGoldenRatio * norm;
    filter.a1 = 0.0;
    filter.a2 = -filter.a0;
    filter.b1 = 2.0 * (k * k - 1.0) * norm;
    filter.b2 = (1.0 - k / kGoldenRatio + k * k) * norm;
}

void TapeSaturatorProcessor::updateCoefficients() noexcept {
    const auto tiltNorm = tilt.value() * 0.01;
    coefficients.dublyAmount = tiltNorm * 2.0;
    coefficients.outlyAmount = std::max((1.0 - tiltNorm) * -2.0, -1.0);
    const auto shapeNorm = shape.value() * 0.01;
    coefficients.encFreq = (1.0 - shapeNorm) / overallScale;
    coefficients.decFreq = shapeNorm / overallScale;
    coefficients.midFreq = ((shapeNorm * 0.618) + 0.382) / overallScale;
    coefficients.flutDepth =
        std::min(std::pow(flutter.value() * 0.01, 6.0) * overallScale * 50.0, kMaximumFlutterDepth);
    coefficients.flutFreq = (0.02 * std::pow(flutterSpeed.value() * 0.01, 3.0)) / overallScale;
    coefficients.bias = bias.value() * 0.01;
    coefficients.underBias = (std::pow(coefficients.bias, 4.0) * 0.25) / overallScale;
    auto overBias = std::pow(1.0 - coefficients.bias, 3.0) / overallScale;
    if (coefficients.bias > 0.0) coefficients.underBias = 0.0;
    if (coefficients.bias < 0.0) overBias = 1.0 / overallScale;
    auto scaled = overBias;
    for (const auto index : kBiasThresholdIndices) {
        gslew[index] = scaled;
        scaled *= kGoldenRatio;
    }
    const auto headNorm = headBump.value() * 0.01;
    coefficients.headBumpDrive = (headNorm * 0.1) / overallScale;
    coefficients.headBumpMix = headNorm * 0.5;
    coefficients.subFreq = (std::sin(headNorm * std::numbers::pi) * 0.008) / overallScale;
    const auto bumpShape = std::sqrt(std::max(0.0, (headBumpHz.value() - 25.0) / 175.0));
    const auto bumpFrequency = ((bumpShape * bumpShape) * 175.0 + 25.0) / sampleRate;
    setHeadBumpCoefficients(headBumpA, bumpFrequency);
    setHeadBumpCoefficients(headBumpB, bumpFrequency * 0.9375);
}

void TapeSaturatorProcessor::beginSegment(const int samples) noexcept {
    driveDb.advance(samples);
    tilt.advance(samples);
    shape.advance(samples);
    flutter.advance(samples);
    flutterSpeed.advance(samples);
    bias.advance(samples);
    headBump.advance(samples);
    headBumpHz.advance(samples);
    mix.advance(samples);
    output.beginSegment(samples);
    inputGainRamp.moveTo(decibelsToGain(driveDb.value()), samples);
    mixAmount.moveTo(std::clamp(mix.value() * 0.01, 0.0, 1.0), samples);
    updateCoefficients();
}

double TapeSaturatorProcessor::encodeDubly(Channel& channel, double sample) noexcept {
    channel.iirEnc = channel.iirEnc * (1.0 - coefficients.encFreq) + sample * coefficients.encFreq;
    auto highPart = (sample - channel.iirEnc) * 2.848;
    highPart += channel.avgEnc;
    channel.avgEnc = (sample - channel.iirEnc) * 1.152;
    highPart = std::clamp(highPart, -1.0, 1.0);
    auto dubly = std::abs(highPart);
    if (dubly > 0.0) {
        const auto adjust = std::log(1.0 + 255.0 * dubly) / 2.40823996531;
        if (adjust > 0.0) dubly /= adjust;
        channel.compEnc =
            channel.compEnc * (1.0 - coefficients.encFreq) + dubly * coefficients.encFreq;
        sample += highPart * channel.compEnc * coefficients.dublyAmount;
    }
    return sample;
}

double TapeSaturatorProcessor::decodeDubly(Channel& channel, double sample) noexcept {
    channel.iirDec = channel.iirDec * (1.0 - coefficients.decFreq) + sample * coefficients.decFreq;
    auto highPart = (sample - channel.iirDec) * 2.628;
    highPart += channel.avgDec;
    channel.avgDec = (sample - channel.iirDec) * 1.372;
    highPart = std::clamp(highPart, -1.0, 1.0);
    auto dubly = std::abs(highPart);
    if (dubly > 0.0) {
        const auto adjust = std::log(1.0 + 255.0 * dubly) / 2.40823996531;
        if (adjust > 0.0) dubly /= adjust;
        channel.compDec =
            channel.compDec * (1.0 - coefficients.decFreq) + dubly * coefficients.decFreq;
        sample += highPart * channel.compDec * coefficients.outlyAmount;
    }
    return sample;
}

TapeSaturatorProcessor::TapeSample TapeSaturatorProcessor::processTapeCore(
    Channel& channel, const double sample) noexcept {
    channel.midRoller =
        channel.midRoller * (1.0 - coefficients.midFreq) + sample * coefficients.midFreq;
    auto highs = sample - channel.midRoller;
    auto lows = channel.midRoller;
    if (coefficients.subFreq > 0.0) {
        channel.lowCutoff =
            channel.lowCutoff * (1.0 - coefficients.subFreq) + lows * coefficients.subFreq;
        lows -= channel.lowCutoff;
    }
    lows = std::sin(std::clamp(lows, -1.57079633, 1.57079633));
    auto thinned = std::min(std::abs(highs) * 1.57079633, 1.57079633);
    thinned = 1.0 - std::cos(thinned);
    if (highs < 0.0) thinned = -thinned;
    highs -= thinned;
    return {lows, highs};
}

void TapeSaturatorProcessor::applyBias(double& left, double& right) noexcept {
    if (std::abs(coefficients.bias) <= 0.001) return;
    std::array<double, 2> samples{left, right};
    for (std::size_t x = 0; x + 2 < gslew.size(); x += 3) {
        if (coefficients.underBias > 0.0) {
            for (auto channel = 0; channel < 2; ++channel) {
                const auto index = static_cast<std::size_t>(channel);
                const auto stuck =
                    std::abs(samples[index] - gslew[x + index] / 0.975) / coefficients.underBias;
                if (stuck < 1.0)
                    samples[index] =
                        samples[index] * stuck + (gslew[x + index] / 0.975) * (1.0 - stuck);
            }
        }
        for (auto channel = 0; channel < 2; ++channel) {
            const auto index = static_cast<std::size_t>(channel);
            if (samples[index] - gslew[x + index] > gslew[x + 2])
                samples[index] = gslew[x + index] + gslew[x + 2];
            if (-(samples[index] - gslew[x + index]) > gslew[x + 2])
                samples[index] = gslew[x + index] - gslew[x + 2];
            gslew[x + index] = samples[index] * 0.975;
        }
    }
    left = samples[0];
    right = samples[1];
}

double TapeSaturatorProcessor::nextFlutterRate(const int channel) noexcept {
    const auto random = channel == 0 ? rngLeft.nextUInt32() : rngRight.nextUInt32();
    return 0.24 + (static_cast<double>(random) /
                   static_cast<double>(std::numeric_limits<std::uint32_t>::max())) *
                      0.74;
}

void TapeSaturatorProcessor::processFlutter(double& left, double& right) noexcept {
    if (flutterCount < 0 || flutterCount > 999) flutterCount = 999;
    std::array<double, 2> samples{left, right};
    for (auto channel = 0; channel < 2; ++channel) {
        const auto index = static_cast<std::size_t>(channel);
        auto& buffer = flutterBuffer[index];
        buffer[static_cast<std::size_t>(flutterCount)] = samples[index];
        const auto offset =
            coefficients.flutDepth + coefficients.flutDepth * std::sin(sweep[index]);
        sweep[index] += nextMax[index] * coefficients.flutFreq;
        if (sweep[index] > 2.0 * std::numbers::pi) {
            sweep[index] -= 2.0 * std::numbers::pi;
            const auto first = nextFlutterRate(channel);
            const auto second = nextFlutterRate(channel);
            const auto other = static_cast<std::size_t>(1 - channel);
            const auto reference = std::sin(sweep[other] + nextMax[other]);
            nextMax[index] =
                std::abs(first - reference) < std::abs(second - reference) ? first : second;
        }
        const auto count = flutterCount + static_cast<int>(std::floor(offset));
        const auto fraction = offset - std::floor(offset);
        const auto first = count - (count > 999 ? kFlutterBufferLength : 0);
        const auto second = count + 1 - (count + 1 > 999 ? kFlutterBufferLength : 0);
        samples[index] = buffer[static_cast<std::size_t>(first)] * (1.0 - fraction) +
                         buffer[static_cast<std::size_t>(second)] * fraction;
    }
    --flutterCount;
    left = samples[0];
    right = samples[1];
}

void TapeSaturatorProcessor::advanceFlutter(const int samples) noexcept {
    for (auto sample = 0; sample < samples; ++sample) {
        if (flutterCount < 0 || flutterCount > 999) flutterCount = 999;
        flutterBuffer[0][static_cast<std::size_t>(flutterCount)] = 0.0;
        flutterBuffer[1][static_cast<std::size_t>(flutterCount)] = 0.0;
        for (auto channel = 0; channel < 2; ++channel) {
            const auto index = static_cast<std::size_t>(channel);
            sweep[index] += nextMax[index] * coefficients.flutFreq;
            if (sweep[index] > 2.0 * std::numbers::pi) {
                sweep[index] -= 2.0 * std::numbers::pi;
                const auto first = nextFlutterRate(channel);
                const auto second = nextFlutterRate(channel);
                const auto other = static_cast<std::size_t>(1 - channel);
                const auto reference = std::sin(sweep[other] + nextMax[other]);
                nextMax[index] =
                    std::abs(first - reference) < std::abs(second - reference) ? first : second;
            }
        }
        --flutterCount;
    }
}

void TapeSaturatorProcessor::clearSignalState() noexcept {
    for (auto& channel : channels) {
        channel.reset();
        // Silence drives the dubly gains to zero, not back to their initial
        // unity, so the skipped state matches a rendered silence.
        channel.compEnc = 0.0;
        channel.compDec = 0.0;
    }
    headBumpA.clearState();
    headBumpB.clearState();
    for (std::size_t x = 0; x + 2 < gslew.size(); x += 3) {
        gslew[x] = 0.0;
        gslew[x + 1] = 0.0;
    }
    for (auto& buffer : flutterBuffer) buffer.fill(0.0);
}

void TapeSaturatorProcessor::process(const InternalEffectBlock& block) noexcept {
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
            const auto inputGain = inputGainRamp.next();
            auto left = block.inputSample(0, index) * inputGain;
            auto right = block.inputSample(1, index) * inputGain;
            left = encodeDubly(channels[0], left);
            right = encodeDubly(channels[1], right);
            if (coefficients.flutDepth > 0.0) processFlutter(left, right);
            applyBias(left, right);
            const auto leftCore = processTapeCore(channels[0], left);
            const auto rightCore = processTapeCore(channels[1], right);
            auto bumpLeft = 0.0;
            auto bumpRight = 0.0;
            if (coefficients.headBumpMix > 0.0) {
                const auto cubic = 0.0618 / std::sqrt(overallScale);
                auto& stateLeft = channels[0];
                auto& stateRight = channels[1];
                stateLeft.headBump += leftCore.lows * coefficients.headBumpDrive;
                stateLeft.headBump -=
                    stateLeft.headBump * stateLeft.headBump * stateLeft.headBump * cubic;
                stateRight.headBump += rightCore.lows * coefficients.headBumpDrive;
                stateRight.headBump -=
                    stateRight.headBump * stateRight.headBump * stateRight.headBump * cubic;
                bumpLeft =
                    headBumpB.processChannel(headBumpA.processChannel(stateLeft.headBump, 0), 0);
                bumpRight =
                    headBumpB.processChannel(headBumpA.processChannel(stateRight.headBump, 1), 1);
            }
            left = leftCore.lows + leftCore.highs + bumpLeft * coefficients.headBumpMix;
            right = rightCore.lows + rightCore.highs + bumpRight * coefficients.headBumpMix;
            left = decodeDubly(channels[0], left);
            right = decodeDubly(channels[1], right);
            const auto wetAmount = mixAmount.next();
            const auto trim = output.next();
            const std::array<double, 2> wet{left, right};
            for (auto channel = 0; channel < channelCount; ++channel) {
                auto* const destination = block.output[channel];
                if (destination == nullptr) continue;
                const auto dry = block.drySample(channel, index);
                const auto blended =
                    dry + (wet[static_cast<std::size_t>(channel)] - dry) * wetAmount;
                destination[index] = static_cast<float>(blended * trim);
            }
        }
        offset += segment;
        phase = (phase + segment) % kControlGridSamples;
    }
}

void TapeSaturatorProcessor::advanceSilence(const int numSamples) noexcept {
    if (numSamples <= 0) return;
    driveDb.advance(numSamples);
    tilt.advance(numSamples);
    shape.advance(numSamples);
    flutter.advance(numSamples);
    flutterSpeed.advance(numSamples);
    bias.advance(numSamples);
    headBump.advance(numSamples);
    headBumpHz.advance(numSamples);
    mix.advance(numSamples);
    output.advanceSilence(numSamples);
    inputGainRamp.snapTo(decibelsToGain(driveDb.value()));
    mixAmount.snapTo(std::clamp(mix.value() * 0.01, 0.0, 1.0));
    updateCoefficients();
    clearSignalState();
    if (coefficients.flutDepth > 0.0) advanceFlutter(numSamples);
}

void TapeSaturatorProcessor::reset() noexcept {
    driveDb.snapToTarget();
    tilt.snapToTarget();
    shape.snapToTarget();
    flutter.snapToTarget();
    flutterSpeed.snapToTarget();
    bias.snapToTarget();
    headBump.snapToTarget();
    headBumpHz.snapToTarget();
    mix.snapToTarget();
    output.snapToTarget();
    inputGainRamp.snapTo(decibelsToGain(driveDb.value()));
    mixAmount.snapTo(std::clamp(mix.value() * 0.01, 0.0, 1.0));
    for (auto& channel : channels) channel.reset();
    headBumpA.clearState();
    headBumpB.clearState();
    gslew.fill(0.0);
    for (auto& buffer : flutterBuffer) buffer.fill(0.0);
    sweep = {std::numbers::pi, std::numbers::pi};
    nextMax = {0.5, 0.5};
    flutterCount = 0;
    rngLeft.reset();
    rngRight.reset();
    updateCoefficients();
}

}  // namespace riffra::effects
