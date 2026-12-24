/* ========================================
 *  ADClip8 - ADClip8.cpp
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#include "ClipperProcessor.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <utility>

namespace riffra::effects {
namespace {

inline constexpr std::size_t kBoostDb = catalogIndex(clipperParameters, "boost_db");
inline constexpr std::size_t kCeilingDb = catalogIndex(clipperParameters, "ceiling_db");
inline constexpr std::size_t kOutputMode = catalogIndex(clipperParameters, "output_mode");
inline constexpr std::size_t kStages = catalogIndex(clipperParameters, "stages");
inline constexpr std::size_t kMix = catalogIndex(clipperParameters, "mix");
inline constexpr std::size_t kOutputDb = catalogIndex(clipperParameters, "output_db");

/// Signed part of one boosted sample above full scale.
[[nodiscard]] double overshootOf(const double sample) noexcept {
    return std::copysign(std::max(0.0, std::abs(sample) - 1.0), sample);
}

}  // namespace

void ClipperProcessor::prepare(const double value, const int) {
    const auto rate = std::max(1.0, value);
    boostDb.prepare(rate, ParameterSmoother::Domain::linear);
    ceilingDb.prepare(rate, ParameterSmoother::Domain::linear);
    mix.prepare(rate, ParameterSmoother::Domain::linear);
    output.prepare(rate);
    voiceFade.prepare(rate);
    voiceFade.snapTo(1.0);
    setCatalogDefaults(*this, clipperParameters);
    reset();
}

void ClipperProcessor::setParameterValues(const std::span<const double> values,
                                          const std::uint32_t immediateMask) noexcept {
    if (values.size() < clipperParameters.size()) return;
    applyParameter(boostDb, values, kBoostDb, immediateMask);
    applyParameter(ceilingDb, values, kCeilingDb, immediateMask);
    applyParameter(mix, values, kMix, immediateMask);
    output.setTarget(values[kOutputDb], isImmediate(immediateMask, kOutputDb));
    const Configuration next{
        static_cast<OutputMode>(choiceIndex(clipperParameters[kOutputMode], values[kOutputMode])),
        static_cast<std::size_t>(selectedChoiceValue(clipperParameters[kStages], values[kStages]))};
    if (next != voices[activeVoice].configuration) {
        activeVoice = 1 - activeVoice;
        voices[activeVoice].reset();
        voices[activeVoice].configuration = next;
        voiceFade.snapTo(0.0);
        voiceFade.setGoal(1.0);
    }
}

void ClipperProcessor::beginSegment(const int samples) noexcept {
    boostDb.advance(samples);
    ceilingDb.advance(samples);
    mix.advance(samples);
    output.beginSegment(samples);
    boostGain.moveTo(decibelsToGain(boostDb.value()), samples);
    ceilingGain.moveTo(decibelsToGain(ceilingDb.value()), samples);
    mixAmount.moveTo(std::clamp(mix.value() * 0.01, 0.0, 1.0), samples);
}

std::array<double, 2> ClipperProcessor::Voice::process(const double left, const double right,
                                                       const double totalGain,
                                                       const double ceiling) noexcept {
    if (configuration.outputMode == OutputMode::overshoot)
        return delay(
            {overshootOf(left * totalGain) * ceiling, overshootOf(right * totalGain) * ceiling},
            kLatencyFrames);
    const auto stageGain = (totalGain - 1.0) / static_cast<double>(configuration.stages) + 1.0;
    auto cascadeGain = 1.0;
    std::array<double, 2> frame{left * kAdClipThreshold, right * kAdClipThreshold};
    for (std::size_t stage = 0; stage < configuration.stages; ++stage) {
        frame = stages[stage].process(frame[0] * stageGain, frame[1] * stageGain);
        cascadeGain *= stageGain;
    }
    auto outputGain = ceiling / kAdClipThreshold;
    if (configuration.outputMode == OutputMode::gainMatched) outputGain /= cascadeGain;
    return delay({frame[0] * outputGain, frame[1] * outputGain},
                 kLatencyFrames - configuration.stages);
}

std::array<double, 2> ClipperProcessor::Voice::delay(const std::array<double, 2>& frame,
                                                     const std::size_t frames) noexcept {
    if (frames == 0) return frame;
    const auto delayed = std::exchange(padding[paddingHead], frame);
    paddingHead = paddingHead + 1 == frames ? 0 : paddingHead + 1;
    return delayed;
}

void ClipperProcessor::process(const InternalEffectBlock& block) noexcept {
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
            const auto totalGain = boostGain.next();
            const auto ceiling = ceilingGain.next();
            const auto wetAmount = mixAmount.next();
            const auto trim = output.next();
            const auto inputLeft = block.inputSample(0, index);
            const auto inputRight = block.inputSample(1, index);
            auto wet = voices[activeVoice].process(inputLeft, inputRight, totalGain, ceiling);
            const auto blend = voiceFade.advance(1);
            if (blend < 1.0) {
                const auto outgoing =
                    voices[1 - activeVoice].process(inputLeft, inputRight, totalGain, ceiling);
                wet = {outgoing[0] + (wet[0] - outgoing[0]) * blend,
                       outgoing[1] + (wet[1] - outgoing[1]) * blend};
            }
            for (auto channel = 0; channel < channelCount; ++channel) {
                auto* const destination = block.output[channel];
                if (destination == nullptr) continue;
                const auto dry = block.drySample(channel, index);
                const auto blended = dry + (wet[channel] - dry) * wetAmount;
                destination[index] = static_cast<float>(blended * trim);
            }
        }
        offset += segment;
        phase = (phase + segment) % kControlGridSamples;
    }
}

void ClipperProcessor::advanceSilence(const int numSamples) noexcept {
    if (numSamples <= 0) return;
    boostDb.advance(numSamples);
    ceilingDb.advance(numSamples);
    mix.advance(numSamples);
    output.advanceSilence(numSamples);
    boostGain.snapTo(decibelsToGain(boostDb.value()));
    ceilingGain.snapTo(decibelsToGain(ceilingDb.value()));
    mixAmount.snapTo(std::clamp(mix.value() * 0.01, 0.0, 1.0));
    for (auto& voice : voices) voice.reset();
    voiceFade.advance(numSamples);
}

void ClipperProcessor::reset() noexcept {
    boostDb.snapToTarget();
    ceilingDb.snapToTarget();
    mix.snapToTarget();
    output.snapToTarget();
    boostGain.snapTo(decibelsToGain(boostDb.value()));
    ceilingGain.snapTo(decibelsToGain(ceilingDb.value()));
    mixAmount.snapTo(std::clamp(mix.value() * 0.01, 0.0, 1.0));
    for (auto& voice : voices) voice.reset();
    voiceFade.snapToGoal();
}

}  // namespace riffra::effects
