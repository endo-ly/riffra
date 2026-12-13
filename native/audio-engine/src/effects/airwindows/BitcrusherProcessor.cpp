/* ========================================
 *  DeRez3 - DeRez3.cpp
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#include "BitcrusherProcessor.h"

#include <algorithm>
#include <cmath>

namespace riffra::effects {
namespace {

inline constexpr std::size_t kRateHz = catalogIndex(bitcrusherParameters, "rate_hz");
inline constexpr std::size_t kBits = catalogIndex(bitcrusherParameters, "bits");
inline constexpr std::size_t kMix = catalogIndex(bitcrusherParameters, "mix");
inline constexpr std::size_t kOutputDb = catalogIndex(bitcrusherParameters, "output_db");

/// Slowest undersampling step the reconstruction accepts.
constexpr double kMinimumRez = 0.0005;

/// Quantizes one sample to `bitFactor` steps, rounding half up.
[[nodiscard]] double quantize(const double input, const double bitFactor) noexcept {
    return std::floor(input * bitFactor + (0.5 / bitFactor)) / bitFactor;
}

/// Bezier reconstruction of one channel at the current cycle position.
[[nodiscard]] double reconstruct(const double anchor, const double middle, const double far,
                                 const double cycle) noexcept {
    const auto farMid = far * (1.0 - cycle) + middle * cycle;
    const auto midAnchor = middle * (1.0 - cycle) + anchor * cycle;
    return (middle + farMid * (1.0 - cycle) + midAnchor * cycle) * 0.5;
}

}  // namespace

void BitcrusherProcessor::prepare(const double value, const int) {
    const auto rate = std::max(1.0, value);
    overallScale = rate / 44100.0;
    rateHz.prepare(rate, ParameterSmoother::Domain::logarithmic);
    bits.prepare(rate, ParameterSmoother::Domain::linear);
    mix.prepare(rate, ParameterSmoother::Domain::linear);
    output.prepare(rate);
    setCatalogDefaults(*this, bitcrusherParameters);
    reset();
}

void BitcrusherProcessor::setParameterValues(const std::span<const double> values,
                                             const std::uint32_t immediateMask) noexcept {
    if (values.size() < bitcrusherParameters.size()) return;
    applyParameter(rateHz, values, kRateHz, immediateMask);
    applyParameter(bits, values, kBits, immediateMask);
    applyParameter(mix, values, kMix, immediateMask);
    output.setTarget(values[kOutputDb], isImmediate(immediateMask, kOutputDb));
}

double BitcrusherProcessor::rezTarget() const noexcept {
    const auto scaled = std::cbrt(rateHz.value() / 44100.0);
    return std::pow(scaled, 3.0) / overallScale;
}

void BitcrusherProcessor::beginSegment(const int samples) noexcept {
    rateHz.advance(samples);
    bits.advance(samples);
    mix.advance(samples);
    output.beginSegment(samples);
    rezRamp.moveTo(rezTarget(), samples);
    bitRamp.moveTo(bits.value(), samples);
    mixAmount.moveTo(std::clamp(mix.value() * 0.01, 0.0, 1.0), samples);
}

void BitcrusherProcessor::process(const InternalEffectBlock& block) noexcept {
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
            const auto rez = std::max(rezRamp.next(), kMinimumRez);
            const auto bitFactor = std::pow(2.0, bitRamp.next());
            const auto wet = mixAmount.next();
            const auto trim = output.next();
            const auto quantizedLeft = quantize(block.inputSample(0, index), bitFactor);
            const auto quantizedRight = quantize(block.inputSample(1, index), bitFactor);
            cycle += rez;
            if (cycle > 1.0) {
                cycle -= 1.0;
                farLeft = midLeft;
                midLeft = anchorLeft;
                anchorLeft = flushDenormal(quantizedLeft);
                farRight = midRight;
                midRight = anchorRight;
                anchorRight = flushDenormal(quantizedRight);
            }
            const auto wetLeft = reconstruct(anchorLeft, midLeft, farLeft, cycle);
            const auto wetRight = reconstruct(anchorRight, midRight, farRight, cycle);
            for (auto channel = 0; channel < channelCount; ++channel) {
                auto* const destination = block.output[channel];
                if (destination == nullptr) continue;
                const auto core = channel == 0 ? wetLeft : wetRight;
                const auto dry = block.drySample(channel, index);
                destination[index] = static_cast<float>((dry + (core - dry) * wet) * trim);
            }
        }
        offset += segment;
        phase = (phase + segment) % kControlGridSamples;
    }
}

void BitcrusherProcessor::advanceSilence(const int numSamples) noexcept {
    if (numSamples <= 0) return;
    beginSegment(numSamples);
    rezRamp.snapToTarget();
    bitRamp.snapToTarget();
    mixAmount.snapToTarget();
    output.settleSegment();
    anchorLeft = 0.0;
    midLeft = 0.0;
    farLeft = 0.0;
    anchorRight = 0.0;
    midRight = 0.0;
    farRight = 0.0;
    const auto rez = std::max(rezRamp.next(), kMinimumRez);
    for (auto sample = 0; sample < numSamples; ++sample) {
        cycle += rez;
        if (cycle > 1.0) cycle -= 1.0;
    }
}

void BitcrusherProcessor::reset() noexcept {
    rateHz.snapToTarget();
    bits.snapToTarget();
    mix.snapToTarget();
    output.snapToTarget();
    beginSegment(0);
    rezRamp.snapToTarget();
    bitRamp.snapToTarget();
    mixAmount.snapToTarget();
    cycle = 1.0;
    anchorLeft = 0.0;
    midLeft = 0.0;
    farLeft = 0.0;
    anchorRight = 0.0;
    midRight = 0.0;
    farRight = 0.0;
}

}  // namespace riffra::effects
