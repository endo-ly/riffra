#include "DelayProcessor.h"

#include <algorithm>
#include <array>

namespace riffra::effects {
namespace {

inline constexpr std::size_t kOutputDb = catalogIndex(delayParameters, "output_db");

}  // namespace

void DelayProcessor::prepare(const double sampleRate, const int) {
    output.prepare(std::max(1.0, sampleRate));
    auto defaults = std::array<double, kMaximumInternalParameters>{};
    for (std::size_t index = 0; index < delayParameters.size(); ++index)
        defaults[index] = delayParameters[index].defaultValue;
    setParameterValues(std::span<const double>(defaults.data(), delayParameters.size()), ~0U);
    reset();
}

void DelayProcessor::setParameterValues(const std::span<const double> values,
                                        const std::uint32_t immediateMask) noexcept {
    if (values.size() < delayParameters.size()) return;
    output.setTarget(values[kOutputDb], isImmediate(immediateMask, kOutputDb));
}

void DelayProcessor::process(const InternalEffectBlock& block) noexcept {
    if (block.numSamples <= 0 || block.output == nullptr) return;
    const auto channelCount = std::min(2, block.outputChannelCount);
    if (channelCount <= 0) return;
    auto offset = 0;
    auto phase = block.controlPhase;
    while (offset < block.numSamples) {
        const auto segment = std::min(block.numSamples - offset, kControlGridSamples - phase);
        if (phase == 0) output.beginSegment(kControlGridSamples);
        for (auto sample = 0; sample < segment; ++sample) {
            const auto gain = output.next();
            for (auto channel = 0; channel < channelCount; ++channel) {
                auto* const destination = block.output[channel];
                if (destination == nullptr) continue;
                const auto* const source =
                    block.inputChannelCount > 0
                        ? block.input[std::min(channel, block.inputChannelCount - 1)]
                        : nullptr;
                const auto value = source != nullptr ? source[offset + sample] : 0.0f;
                destination[offset + sample] = static_cast<float>(value * gain);
            }
        }
        offset += segment;
        phase = (phase + segment) % kControlGridSamples;
    }
}

void DelayProcessor::advanceSilence(const int numSamples) noexcept {
    if (numSamples <= 0) return;
    output.advanceSilence(numSamples);
}

void DelayProcessor::reset() noexcept { output.snapToTarget(); }

}  // namespace riffra::effects
