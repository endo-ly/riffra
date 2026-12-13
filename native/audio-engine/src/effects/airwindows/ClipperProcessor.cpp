/* ========================================
 *  ADClip8 - ADClip8.cpp
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#include "ClipperProcessor.h"

#include <algorithm>
#include <array>
#include <cmath>

namespace riffra::effects {
namespace {

inline constexpr std::size_t kBoostDb = catalogIndex(clipperParameters, "boost_db");
inline constexpr std::size_t kCeilingDb = catalogIndex(clipperParameters, "ceiling_db");
inline constexpr std::size_t kClipMode = catalogIndex(clipperParameters, "clip_mode");
inline constexpr std::size_t kMix = catalogIndex(clipperParameters, "mix");
inline constexpr std::size_t kOutputDb = catalogIndex(clipperParameters, "output_db");

/// Index of the clip-only mode, whose output is the overshoot taken before
/// the cascade instead of the cascade output.
constexpr int kClipOnlyMode = 2;
/// Index of the gain-matched mode, which divides the cascade gain back out.
constexpr int kGainMatchedMode = 1;

/// Number of cascade stages one mode runs; every stage delays one sample.
[[nodiscard]] int stageCountForMode(const int mode) noexcept { return std::max(1, mode - 1); }

/// Padding frames that bring one mode to the fixed six-sample latency. The
/// clip-only overshoot is taken before the cascade, so it pads all six.
[[nodiscard]] int paddingForMode(const int mode) noexcept {
    return mode == kClipOnlyMode ? 6 : 6 - stageCountForMode(mode);
}

}  // namespace

void ClipperProcessor::prepare(const double value, const int) {
    boostDb.prepare(std::max(1.0, value), ParameterSmoother::Domain::linear);
    ceilingDb.prepare(std::max(1.0, value), ParameterSmoother::Domain::linear);
    mix.prepare(std::max(1.0, value), ParameterSmoother::Domain::linear);
    output.prepare(std::max(1.0, value));
    fadeTotal = std::max(1, static_cast<int>(std::ceil(kCrossfadeSeconds * std::max(1.0, value))));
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
    const auto nextMode =
        static_cast<int>(choiceIndex(clipperParameters[kClipMode], values[kClipMode]));
    if (nextMode != voices[static_cast<std::size_t>(activeVoice)].mode) {
        const auto incoming = 1 - activeVoice;
        auto& voice = voices[static_cast<std::size_t>(incoming)];
        voice.reset();
        voice.mode = nextMode;
        activeVoice = incoming;
        modeFading = true;
        fadeElapsed = 0;
    }
}

void ClipperProcessor::beginSegment(const int samples) noexcept {
    boostDb.advance(samples);
    ceilingDb.advance(samples);
    mix.advance(samples);
    output.beginSegment(samples);
    boostGain.moveTo(decibelsToGain(boostDb.value()), samples);
    ceilingGain.moveTo(decibelsToGain(ceilingDb.value()) / kAdClipThreshold, samples);
    mixAmount.moveTo(std::clamp(mix.value() * 0.01, 0.0, 1.0), samples);
}

std::array<double, 2> ClipperProcessor::processVoice(Voice& voice, const double left,
                                                     const double right, const double totalGain,
                                                     const double ceiling) noexcept {
    const auto stages = stageCountForMode(voice.mode);
    const auto stageGain = (totalGain - 1.0) / static_cast<double>(stages) + 1.0;
    auto sampleLeft = left * kAdClipThreshold;
    auto sampleRight = right * kAdClipThreshold;
    auto overshootLeft = 0.0;
    auto overshootRight = 0.0;
    for (auto stage = 0; stage < stages; ++stage) {
        if (stageGain != 1.0) {
            sampleLeft *= stageGain;
            sampleRight *= stageGain;
        }
        if (stage == 0) {
            overshootLeft = std::max(0.0, std::abs(sampleLeft) - kAdClipThreshold);
            overshootRight = std::max(0.0, std::abs(sampleRight) - kAdClipThreshold);
        }
        const auto processed =
            voice.stages[static_cast<std::size_t>(stage)].process(sampleLeft, sampleRight);
        sampleLeft = processed[0];
        sampleRight = processed[1];
    }
    if (voice.mode == kGainMatchedMode) {
        sampleLeft /= stageGain;
        sampleRight /= stageGain;
    } else if (voice.mode == kClipOnlyMode) {
        sampleLeft = overshootLeft;
        sampleRight = overshootRight;
    }
    sampleLeft *= ceiling;
    sampleRight *= ceiling;
    const auto padding = paddingForMode(voice.mode);
    if (padding == 0) return {sampleLeft, sampleRight};
    const auto head = voice.paddingHead;
    const auto delayed = voice.padding[head];
    voice.padding[head] = {sampleLeft, sampleRight};
    voice.paddingHead = head + 1 == static_cast<std::size_t>(padding) ? 0 : head + 1;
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
            auto wet = processVoice(voices[static_cast<std::size_t>(activeVoice)], inputLeft,
                                    inputRight, totalGain, ceiling);
            if (modeFading) {
                const auto blend = std::min(
                    1.0, static_cast<double>(fadeElapsed) / static_cast<double>(fadeTotal));
                ++fadeElapsed;
                if (fadeElapsed >= fadeTotal) modeFading = false;
                const auto outgoing =
                    processVoice(voices[static_cast<std::size_t>(1 - activeVoice)], inputLeft,
                                 inputRight, totalGain, ceiling);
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
    ceilingGain.snapTo(decibelsToGain(ceilingDb.value()) / kAdClipThreshold);
    mixAmount.snapTo(std::clamp(mix.value() * 0.01, 0.0, 1.0));
    for (auto& voice : voices) voice.reset();
    modeFading = false;
    fadeElapsed = 0;
}

void ClipperProcessor::reset() noexcept {
    boostDb.snapToTarget();
    ceilingDb.snapToTarget();
    mix.snapToTarget();
    output.snapToTarget();
    boostGain.snapTo(decibelsToGain(boostDb.value()));
    ceilingGain.snapTo(decibelsToGain(ceilingDb.value()) / kAdClipThreshold);
    mixAmount.snapTo(std::clamp(mix.value() * 0.01, 0.0, 1.0));
    for (auto& voice : voices) voice.reset();
    modeFading = false;
    fadeElapsed = 0;
}

}  // namespace riffra::effects
