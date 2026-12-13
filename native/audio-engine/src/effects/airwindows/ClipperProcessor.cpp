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

inline constexpr std::size_t kOutputDb = catalogIndex(clipperParameters, "output_db");

}  // namespace

void ClipperProcessor::prepare(const double value, const int) {
    output.prepare(std::max(1.0, value));
    setCatalogDefaults(*this, clipperParameters);
    reset();
}

void ClipperProcessor::setParameterValues(const std::span<const double> values,
                                          const std::uint32_t immediateMask) noexcept {
    if (values.size() < clipperParameters.size()) return;
    output.setTarget(values[kOutputDb], isImmediate(immediateMask, kOutputDb));
}

void ClipperProcessor::process(const InternalEffectBlock& block) noexcept {
    if (block.numSamples <= 0 || block.output == nullptr) return;
    const auto channelCount = std::min(2, block.outputChannelCount);
    if (channelCount <= 0) return;
    auto offset = 0;
    auto phase = block.controlPhase;
    while (offset < block.numSamples) {
        const auto segment = std::min(block.numSamples - offset, kControlGridSamples - phase);
        if (phase == 0) output.beginSegment(kControlGridSamples);
        for (auto sample = 0; sample < segment; ++sample) {
            const auto index = offset + sample;
            const auto trim = output.next();
            const std::array<double, 2> source{block.inputSample(0, index),
                                               block.inputSample(1, index)};
            const auto delayed = ring[ringIndex];
            ring[ringIndex] = source;
            ringIndex = ringIndex + 1 == ring.size() ? 0 : ringIndex + 1;
            for (auto channel = 0; channel < channelCount; ++channel) {
                auto* const destination = block.output[channel];
                if (destination == nullptr) continue;
                destination[index] = static_cast<float>(delayed[channel] * trim);
            }
        }
        offset += segment;
        phase = (phase + segment) % kControlGridSamples;
    }
}

void ClipperProcessor::advanceSilence(const int numSamples) noexcept {
    if (numSamples <= 0) return;
    output.advanceSilence(numSamples);
    for (auto& frame : ring) frame = {};
    ringIndex = 0;
}

void ClipperProcessor::reset() noexcept {
    output.snapToTarget();
    for (auto& frame : ring) frame = {};
    ringIndex = 0;
}

}  // namespace riffra::effects
