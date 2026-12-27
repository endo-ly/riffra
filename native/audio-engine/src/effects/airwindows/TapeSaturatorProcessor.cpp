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
/// Reciprocal of the bias hold factor.
constexpr double kInvBiasHold = 1.0 / 0.975;
/// Reciprocal of the dubly log-compression denominator.
constexpr double kInvDublyLogScale = 1.0 / 2.40823996531;

}  // namespace

void TapeSaturatorProcessor::Channel::clear() noexcept {
    stage.clear();
    positions = {};
    std::fill(flutterLine.begin(), flutterLine.end(), 0.0);
    flutterDelay = 0.0;
    previousFlutterDelay = 0.0;
}

void TapeSaturatorProcessor::prepare(const double value, const int) {
    sampleRate = std::max(1.0, value);
    overallScale = sampleRate / 44100.0;
    tail = static_cast<int>(std::ceil(kTailSeconds * sampleRate)) + Oversampler::kDelay;
    oversampler.prepare(sampleRate);
    for (auto& channel : channels) {
        channel.stage.prepare(oversampler);
        channel.flutterLine.resize(kFlutterBufferLength * oversampler.factor());
    }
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
    const CoefficientParameters current{
        tilt.value(), shape.value(),    flutter.value(),    flutterSpeed.value(),
        bias.value(), headBump.value(), headBumpHz.value(),
    };
    if (coefficientsValid && current == cachedCoefficientParameters) return;
    cachedCoefficientParameters = current;
    coefficientsValid = true;
    const auto tiltNorm = current.tilt * 0.01;
    coefficients.dublyAmount = tiltNorm * 2.0;
    coefficients.outlyAmount = std::max((1.0 - tiltNorm) * -2.0, -1.0);
    const auto shapeNorm = current.shape * 0.01;
    coefficients.encFreq = (1.0 - shapeNorm) / overallScale;
    coefficients.decFreq = shapeNorm / overallScale;
    coefficients.midFreq = ((shapeNorm * 0.618) + 0.382) / overallScale;
    const auto flutterNorm = current.flutter * 0.01;
    const auto flutterCubed = flutterNorm * flutterNorm * flutterNorm;
    coefficients.flutDepth =
        std::min(flutterCubed * flutterCubed * overallScale * 50.0, kMaximumFlutterDepth);
    const auto speedNorm = current.flutterSpeed * 0.01;
    coefficients.flutFreq = (0.02 * (speedNorm * speedNorm * speedNorm)) / overallScale;
    coefficients.bias = current.bias * 0.01;
    const auto biasSquared = coefficients.bias * coefficients.bias;
    auto underBias = (biasSquared * biasSquared * 0.25) / overallScale;
    const auto inverseBias = 1.0 - coefficients.bias;
    auto overBias = (inverseBias * inverseBias * inverseBias) / overallScale;
    if (coefficients.bias > 0.0) underBias = 0.0;
    if (coefficients.bias < 0.0) overBias = 1.0 / overallScale;
    coefficients.invUnderBias = underBias > 0.0 ? 1.0 / underBias : 0.0;
    auto scaled = overBias;
    for (auto stage = kBiasStages; stage-- > 0;) {
        coefficients.biasSlew[stage] = scaled;
        scaled *= kGoldenRatio;
    }
    const auto headNorm = current.headBump * 0.01;
    coefficients.headBumpDrive = (headNorm * 0.1) / overallScale;
    coefficients.headBumpDecay = 0.0618 / std::sqrt(overallScale);
    coefficients.headBumpMix = headNorm * 0.5;
    coefficients.subFreq = (std::sin(headNorm * std::numbers::pi) * 0.008) / overallScale;
    const auto bumpFrequency = current.headBumpHz / sampleRate;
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

double TapeSaturatorProcessor::encodeDubly(TapeState& state, double sample) const noexcept {
    state.iirEnc = state.iirEnc * (1.0 - coefficients.encFreq) + sample * coefficients.encFreq;
    auto highPart = (sample - state.iirEnc) * 2.848;
    highPart += state.avgEnc;
    state.avgEnc = (sample - state.iirEnc) * 1.152;
    highPart = std::clamp(highPart, -1.0, 1.0);
    auto dubly = std::abs(highPart);
    if (dubly > 0.0) {
        const auto adjust = std::log(1.0 + 255.0 * dubly) * kInvDublyLogScale;
        if (adjust > 0.0) dubly /= adjust;
        state.compEnc = state.compEnc * (1.0 - coefficients.encFreq) + dubly * coefficients.encFreq;
        sample += highPart * state.compEnc * coefficients.dublyAmount;
    }
    return sample;
}

double TapeSaturatorProcessor::decodeDubly(TapeState& state, double sample) const noexcept {
    state.iirDec = state.iirDec * (1.0 - coefficients.decFreq) + sample * coefficients.decFreq;
    auto highPart = (sample - state.iirDec) * 2.628;
    highPart += state.avgDec;
    state.avgDec = (sample - state.iirDec) * 1.372;
    highPart = std::clamp(highPart, -1.0, 1.0);
    auto dubly = std::abs(highPart);
    if (dubly > 0.0) {
        const auto adjust = std::log(1.0 + 255.0 * dubly) * kInvDublyLogScale;
        if (adjust > 0.0) dubly /= adjust;
        state.compDec = state.compDec * (1.0 - coefficients.decFreq) + dubly * coefficients.decFreq;
        sample += highPart * state.compDec * coefficients.outlyAmount;
    }
    return sample;
}

TapeSaturatorProcessor::TapeSample TapeSaturatorProcessor::processTapeCore(
    TapeState& state, const double sample) const noexcept {
    state.midRoller =
        state.midRoller * (1.0 - coefficients.midFreq) + sample * coefficients.midFreq;
    auto highs = sample - state.midRoller;
    auto lows = state.midRoller;
    if (coefficients.subFreq > 0.0) {
        state.lowCutoff =
            state.lowCutoff * (1.0 - coefficients.subFreq) + lows * coefficients.subFreq;
        lows -= state.lowCutoff;
    }
    lows = std::sin(std::clamp(lows, -1.57079633, 1.57079633));
    auto thinned = std::min(std::abs(highs) * 1.57079633, 1.57079633);
    thinned = 1.0 - std::cos(thinned);
    if (highs < 0.0) thinned = -thinned;
    highs -= thinned;
    return {lows, highs};
}

double TapeSaturatorProcessor::applyBias(TapeState& state, double sample) const noexcept {
    if (std::abs(coefficients.bias) <= 0.001) return sample;
    for (std::size_t stage = 0; stage < kBiasStages; ++stage) {
        auto& held = state.bias[stage];
        if (coefficients.invUnderBias > 0.0) {
            const auto unheld = held * kInvBiasHold;
            const auto stuck = std::abs(sample - unheld) * coefficients.invUnderBias;
            if (stuck < 1.0) sample = sample * stuck + unheld * (1.0 - stuck);
        }
        const auto slew = coefficients.biasSlew[stage];
        sample = std::clamp(sample, held - slew, held + slew);
        held = sample * 0.975;
    }
    return sample;
}

double TapeSaturatorProcessor::nextFlutterRate(const std::size_t channel) noexcept {
    const auto random = channel == 0 ? rngLeft.nextUInt32() : rngRight.nextUInt32();
    return 0.24 + (static_cast<double>(random) /
                   static_cast<double>(std::numeric_limits<std::uint32_t>::max())) *
                      0.74;
}

void TapeSaturatorProcessor::advanceSweep(const std::size_t channel) noexcept {
    auto& state = channels[channel];
    state.sweep += state.nextMax * coefficients.flutFreq;
    if (state.sweep > 2.0 * std::numbers::pi) {
        state.sweep -= 2.0 * std::numbers::pi;
        const auto first = nextFlutterRate(channel);
        const auto second = nextFlutterRate(channel);
        const auto& other = channels[1 - channel];
        const auto reference = std::sin(other.sweep + other.nextMax);
        state.nextMax = std::abs(first - reference) < std::abs(second - reference) ? first : second;
    }
}

void TapeSaturatorProcessor::advanceFlutter() noexcept {
    flutterCount = flutterCount == 0 ? kFlutterBufferLength - 1 : flutterCount - 1;
    for (std::size_t channel = 0; channel < channels.size(); ++channel) {
        auto& state = channels[channel];
        state.previousFlutterDelay = state.flutterDelay;
        state.flutterDelay = coefficients.flutDepth * (1.0 + std::sin(state.sweep));
        advanceSweep(channel);
    }
}

double TapeSaturatorProcessor::processFlutter(Channel& channel, const std::size_t position,
                                              const double sample) noexcept {
    const auto factor = oversampler.factor();
    const auto frame = [&](const int delay) -> double& {
        auto index = flutterCount + delay;
        if (index >= kFlutterBufferLength) index -= kFlutterBufferLength;
        return channel.flutterLine[static_cast<std::size_t>(index) * factor + position];
    };
    frame(0) = sample;
    const auto progress = static_cast<double>(position + 1) / static_cast<double>(factor);
    const auto delay = channel.previousFlutterDelay +
                       (channel.flutterDelay - channel.previousFlutterDelay) * progress;
    const auto whole = static_cast<int>(delay);
    const auto fraction = delay - whole;
    return frame(whole) * (1.0 - fraction) + frame(whole + 1) * fraction;
}

double TapeSaturatorProcessor::processTape(Channel& channel, const std::size_t position,
                                           double sample) noexcept {
    auto& state = channel.positions[position];
    sample = encodeDubly(state, sample);
    if (coefficients.flutDepth > 0.0) sample = processFlutter(channel, position, sample);
    sample = applyBias(state, sample);
    const auto core = processTapeCore(state, sample);
    sample = core.lows + core.highs;
    if (coefficients.headBumpMix > 0.0) {
        auto& bump = state.headBump;
        bump += core.lows * coefficients.headBumpDrive;
        bump -= bump * bump * bump * coefficients.headBumpDecay;
        sample += headBumpB.process(state.headBumpB, headBumpA.process(state.headBumpA, bump)) *
                  coefficients.headBumpMix;
    }
    return decodeDubly(state, sample);
}

void TapeSaturatorProcessor::clearSignalState() noexcept {
    for (auto& channel : channels) channel.clear();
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
            const auto wetAmount = mixAmount.next();
            const auto trim = output.next();
            if (coefficients.flutDepth > 0.0) advanceFlutter();
            for (auto channel = 0; channel < 2; ++channel) {
                auto& state = channels[static_cast<std::size_t>(channel)];
                const auto wet =
                    state.stage.process(oversampler, block.inputSample(channel, index) * inputGain,
                                        [&](const std::size_t position, const double value) {
                                            return processTape(state, position, value);
                                        });
                if (channel >= channelCount || block.output[channel] == nullptr) continue;
                const auto dry = block.drySample(channel, index);
                block.output[channel][index] =
                    static_cast<float>((dry + (wet - dry) * wetAmount) * trim);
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
    clearSignalState();
    updateCoefficients();
    if (coefficients.flutDepth > 0.0)
        for (auto sample = 0; sample < numSamples; ++sample) advanceFlutter();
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
    clearSignalState();
    for (auto& channel : channels) {
        channel.sweep = std::numbers::pi;
        channel.nextMax = 0.5;
    }
    flutterCount = 0;
    rngLeft.reset();
    rngRight.reset();
    coefficientsValid = false;
    updateCoefficients();
}

}  // namespace riffra::effects
