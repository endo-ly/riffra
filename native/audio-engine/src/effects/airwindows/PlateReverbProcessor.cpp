/* ========================================
 *  kPlateA - kPlateA.cpp
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#include "PlateReverbProcessor.h"

#include <algorithm>
#include <array>
#include <cmath>

namespace riffra::effects {
namespace {

inline constexpr std::size_t kOutputDb = catalogIndex(reverbPlateParameters, "output_db");

/// Tail the processor keeps producing signal for, in seconds.
constexpr double kTailSeconds = 2.0;

}  // namespace

void PlateReverbProcessor::prepare(const double value, const int) {
    sampleRate = std::max(1.0, value);
    tail = static_cast<int>(std::ceil(kTailSeconds * sampleRate));
    output.prepare(std::max(1.0, value));
    setCatalogDefaults(*this, reverbPlateParameters);
    reset();
}

void PlateReverbProcessor::setParameterValues(const std::span<const double> values,
                                              const std::uint32_t immediateMask) noexcept {
    if (values.size() < reverbPlateParameters.size()) return;
    output.setTarget(values[kOutputDb], isImmediate(immediateMask, kOutputDb));
}

void PlateReverbProcessor::process(const InternalEffectBlock& block) noexcept {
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

void PlateReverbProcessor::advanceSilence(const int numSamples) noexcept {
    if (numSamples <= 0) return;
    output.advanceSilence(numSamples);
}

void PlateReverbProcessor::reset() noexcept { output.snapToTarget(); }

}  // namespace riffra::effects
