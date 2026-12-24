/* ========================================
 *  Fracture2 - Fracture2.cpp
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#include "WavefoldSaturatorProcessor.h"

#include <algorithm>
#include <numbers>

namespace riffra::effects {
namespace {

inline constexpr std::size_t kDriveDb = catalogIndex(saturatorWavefoldParameters, "drive_db");
inline constexpr std::size_t kStages = catalogIndex(saturatorWavefoldParameters, "stages");
inline constexpr std::size_t kThreshold = catalogIndex(saturatorWavefoldParameters, "threshold");
inline constexpr std::size_t kMix = catalogIndex(saturatorWavefoldParameters, "mix");
inline constexpr std::size_t kOutputDb = catalogIndex(saturatorWavefoldParameters, "output_db");

/// Largest magnitude a fold stage enters, keeping every sine argument finite.
constexpr double kFoldClamp = 1.0e6;

/// One wavefold channel: density scaling, fold stages, and the sine law whose
/// overshoot branches blend toward the rails by `threshold`.
[[nodiscard]] double fold(const double input, const double density, const int stageCount,
                          const double foldThreshold) noexcept {
    auto sample = input * density;
    for (auto stage = 0; stage < stageCount; ++stage) {
        sample = std::clamp(sample, -kFoldClamp, kFoldClamp);
        sample *= std::abs(sample) + 1.0;
    }
    if (sample > std::numbers::pi * 0.5)
        return std::sin(sample) * foldThreshold + (1.0 - foldThreshold);
    if (sample < -std::numbers::pi * 0.5)
        return std::sin(sample) * foldThreshold - (1.0 - foldThreshold);
    return std::sin(sample);
}

}  // namespace

void WavefoldSaturatorProcessor::prepare(const double value, const int) {
    const auto rate = std::max(1.0, value);
    driveDb.prepare(rate, ParameterSmoother::Domain::linear);
    threshold.prepare(rate, ParameterSmoother::Domain::linear);
    mix.prepare(rate, ParameterSmoother::Domain::linear);
    stageBlend.prepare(rate);
    output.prepare(rate);
    oversampler.prepare(rate);
    for (auto& channel : channels) channel.prepare(oversampler);
    signalTail.prepare(Oversampler::kDelay);
    setCatalogDefaults(*this, saturatorWavefoldParameters);
    reset();
}

void WavefoldSaturatorProcessor::setParameterValues(const std::span<const double> values,
                                                    const std::uint32_t immediateMask) noexcept {
    if (values.size() < saturatorWavefoldParameters.size()) return;
    applyParameter(driveDb, values, kDriveDb, immediateMask);
    applyParameter(threshold, values, kThreshold, immediateMask);
    applyParameter(mix, values, kMix, immediateMask);
    output.setTarget(values[kOutputDb], isImmediate(immediateMask, kOutputDb));
    const auto nextStages = static_cast<int>(
        selectedChoiceValue(saturatorWavefoldParameters[kStages], values[kStages]));
    if (nextStages != stages) {
        previousStages = stages;
        stages = nextStages;
        stageBlend.snapTo(0.0);
        stageBlend.setGoal(1.0);
    }
}

void WavefoldSaturatorProcessor::beginSegment(const int samples) noexcept {
    driveDb.advance(samples);
    threshold.advance(samples);
    mix.advance(samples);
    output.beginSegment(samples);
    densityRamp.moveTo(decibelsToGain(driveDb.value()), samples);
    thresholdRamp.moveTo(std::clamp(threshold.value() * 0.01, 0.0, 1.0), samples);
    mixAmount.moveTo(std::clamp(mix.value() * 0.01, 0.0, 1.0), samples);
}

void WavefoldSaturatorProcessor::process(const InternalEffectBlock& block) noexcept {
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
            const auto density = densityRamp.next();
            const auto foldThreshold = thresholdRamp.next();
            const auto wet = mixAmount.next();
            const auto trim = output.next();
            const auto blend = stageBlend.advance(1);
            const auto blending = previousStages != stages && blend < 1.0;
            signalTail.track(std::max(std::abs(block.inputSample(0, index)),
                                      std::abs(block.inputSample(1, index))));
            for (auto channel = 0; channel < 2; ++channel) {
                const auto shaped = channels[static_cast<std::size_t>(channel)].process(
                    oversampler, block.inputSample(channel, index),
                    [&](std::size_t, const double value) {
                        const auto folded = fold(value, density, stages, foldThreshold);
                        if (!blending) return folded;
                        const auto previous = fold(value, density, previousStages, foldThreshold);
                        return previous + (folded - previous) * blend;
                    });
                if (channel >= channelCount || block.output[channel] == nullptr) continue;
                const auto dry = block.drySample(channel, index);
                block.output[channel][index] =
                    static_cast<float>((dry + (shaped - dry) * wet) * trim);
            }
        }
        offset += segment;
        phase = (phase + segment) % kControlGridSamples;
    }
}

void WavefoldSaturatorProcessor::advanceSilence(const int numSamples) noexcept {
    if (numSamples <= 0) return;
    beginSegment(numSamples);
    stageBlend.advance(numSamples);
    densityRamp.snapToTarget();
    thresholdRamp.snapToTarget();
    mixAmount.snapToTarget();
    output.settleSegment();
    clearSignal();
}

void WavefoldSaturatorProcessor::reset() noexcept {
    driveDb.snapToTarget();
    threshold.snapToTarget();
    mix.snapToTarget();
    output.snapToTarget();
    stageBlend.snapToGoal();
    previousStages = stages;
    beginSegment(0);
    densityRamp.snapToTarget();
    thresholdRamp.snapToTarget();
    mixAmount.snapToTarget();
    clearSignal();
}

void WavefoldSaturatorProcessor::clearSignal() noexcept {
    for (auto& channel : channels) channel.clear();
    signalTail.reset();
}

}  // namespace riffra::effects
