/* ========================================
 *  Fracture2 - Fracture2.cpp
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#include "WavefoldSaturatorProcessor.h"

#include <algorithm>
#include <array>
#include <cmath>

namespace riffra::effects {
namespace {

inline constexpr std::size_t kOutputDb = catalogIndex(saturatorWavefoldParameters, "output_db");

}  // namespace

void WavefoldSaturatorProcessor::prepare(const double value, const int) {
    output.prepare(std::max(1.0, value));
    setCatalogDefaults(*this, saturatorWavefoldParameters);
    reset();
}

void WavefoldSaturatorProcessor::setParameterValues(const std::span<const double> values,
                                                    const std::uint32_t immediateMask) noexcept {
    if (values.size() < saturatorWavefoldParameters.size()) return;
    output.setTarget(values[kOutputDb], isImmediate(immediateMask, kOutputDb));
}

void WavefoldSaturatorProcessor::process(const InternalEffectBlock& block) noexcept {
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
            for (auto channel = 0; channel < channelCount; ++channel) {
                auto* const destination = block.output[channel];
                if (destination == nullptr) continue;
                destination[index] = static_cast<float>(source[channel] * trim);
            }
        }
        offset += segment;
        phase = (phase + segment) % kControlGridSamples;
    }
}

void WavefoldSaturatorProcessor::advanceSilence(const int numSamples) noexcept {
    if (numSamples <= 0) return;
    output.advanceSilence(numSamples);
}

void WavefoldSaturatorProcessor::reset() noexcept { output.snapToTarget(); }

}  // namespace riffra::effects
