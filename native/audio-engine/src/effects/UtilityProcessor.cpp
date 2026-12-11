#include "UtilityProcessor.h"

#include <algorithm>
#include <array>
#include <cmath>

namespace riffra::effects {
namespace {

inline constexpr std::size_t kInputDb = catalogIndex(utilityParameters, "input_db");
inline constexpr std::size_t kWidth = catalogIndex(utilityParameters, "width");
inline constexpr std::size_t kMonoBassEnabled =
    catalogIndex(utilityParameters, "mono_bass_enabled");
inline constexpr std::size_t kMonoBelowHz = catalogIndex(utilityParameters, "mono_below_hz");
inline constexpr std::size_t kInvertLeft = catalogIndex(utilityParameters, "invert_left");
inline constexpr std::size_t kInvertRight = catalogIndex(utilityParameters, "invert_right");
inline constexpr std::size_t kOutputDb = catalogIndex(utilityParameters, "output_db");

}  // namespace

void UtilityProcessor::prepare(const double value, const int) {
    sampleRate = std::max(1.0, value);
    inputDb.prepare(sampleRate, ParameterSmoother::Domain::linear);
    width.prepare(sampleRate, ParameterSmoother::Domain::linear);
    monoBelowHz.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    outputDb.prepare(sampleRate, ParameterSmoother::Domain::linear);
    monoBass.prepare(sampleRate);
    invertLeft.prepare(sampleRate);
    invertRight.prepare(sampleRate);
    sideFirst.prepare();
    sideSecond.prepare();
    std::array<double, kMaximumInternalParameters> defaults{};
    for (std::size_t index = 0; index < utilityParameters.size(); ++index)
        defaults[index] = utilityParameters[index].defaultValue;
    setParameterValues(std::span<const double>(defaults.data(), utilityParameters.size()), ~0U);
    reset();
}

void UtilityProcessor::setParameterValues(std::span<const double> values,
                                          const std::uint32_t immediateMask) noexcept {
    if (values.size() < utilityParameters.size()) return;
    const auto apply = [&](ParameterSmoother& smoother, const std::size_t index) {
        if (isImmediate(immediateMask, index))
            smoother.snapTo(values[index]);
        else
            smoother.setTarget(values[index]);
    };
    apply(inputDb, kInputDb);
    apply(width, kWidth);
    apply(monoBelowHz, kMonoBelowHz);
    apply(outputDb, kOutputDb);
    monoBass.setGoal(values[kMonoBassEnabled] >= 0.5 ? 1.0 : 0.0);
    invertLeft.setGoal(values[kInvertLeft] >= 0.5 ? 1.0 : 0.0);
    invertRight.setGoal(values[kInvertRight] >= 0.5 ? 1.0 : 0.0);
}

void UtilityProcessor::beginSegment(const int samples) noexcept {
    inputDb.advance(samples);
    width.advance(samples);
    monoBelowHz.advance(samples);
    outputDb.advance(samples);
    monoBass.advance(samples);
    invertLeft.advance(samples);
    invertRight.advance(samples);
    const auto cutoff = monoBelowHz.value();
    sideFirst.moveTo(makeHighPass(cutoff, sampleRate, kButterworthFirstQ), samples);
    sideSecond.moveTo(makeHighPass(cutoff, sampleRate, kButterworthSecondQ), samples);
    inputGain.moveTo(decibelsToGain(inputDb.value()), samples);
    outputGain.moveTo(decibelsToGain(outputDb.value()), samples);
    widthAmount.moveTo(width.value() * 0.01, samples);
    monoBlend.moveTo(monoBass.value(), samples);
    leftPolarity.moveTo(1.0 - 2.0 * invertLeft.value(), samples);
    rightPolarity.moveTo(1.0 - 2.0 * invertRight.value(), samples);
}

void UtilityProcessor::process(const InternalEffectBlock& block) noexcept {
    if (block.numSamples <= 0 || block.output == nullptr) return;
    auto offset = 0;
    auto phase = block.controlPhase;
    while (offset < block.numSamples) {
        const auto segment = std::min(block.numSamples - offset, kControlGridSamples - phase);
        if (phase == 0) beginSegment(kControlGridSamples);
        const auto* const leftSource = block.inputChannelCount > 0 ? block.input[0] : nullptr;
        const auto* const rightSource = block.inputChannelCount > 1 ? block.input[1] : leftSource;
        for (auto sample = 0; sample < segment; ++sample) {
            const auto index = offset + sample;
            sideFirst.advance();
            sideSecond.advance();
            const auto trim = inputGain.next();
            const auto width_ = widthAmount.next();
            const auto blend = monoBlend.next();
            const auto leftPolarity_ = leftPolarity.next();
            const auto rightPolarity_ = rightPolarity.next();
            const auto trimGain = outputGain.next();
            auto left = (leftSource != nullptr ? static_cast<double>(leftSource[index]) : 0.0) *
                        trim * leftPolarity_;
            auto right = (rightSource != nullptr ? static_cast<double>(rightSource[index]) : 0.0) *
                         trim * rightPolarity_;
            const auto mid = 0.5 * (left + right);
            const auto side = 0.5 * (left - right);
            auto filtered = sideSecond.process(sideFirst.process(side, 0), 0);
            const auto shaped = side + (filtered - side) * blend;
            const auto scaled = shaped * width_;
            const auto gain = trimGain;
            left = (mid + scaled) * gain;
            right = (mid - scaled) * gain;
            if (block.output[0] != nullptr) block.output[0][index] = static_cast<float>(left);
            if (block.outputChannelCount > 1 && block.output[1] != nullptr)
                block.output[1][index] = static_cast<float>(right);
        }
        offset += segment;
        phase = (phase + segment) % kControlGridSamples;
    }
}

void UtilityProcessor::advanceSilence(const int numSamples) noexcept {
    beginSegment(numSamples);
    sideFirst.advanceSilence();
    sideSecond.advanceSilence();
    sideFirst.reset();
    sideSecond.reset();
    inputGain.snapToTarget();
    outputGain.snapToTarget();
    widthAmount.snapToTarget();
    monoBlend.snapToTarget();
    leftPolarity.snapToTarget();
    rightPolarity.snapToTarget();
}

void UtilityProcessor::reset() noexcept {
    inputDb.snapToTarget();
    width.snapToTarget();
    monoBelowHz.snapToTarget();
    outputDb.snapToTarget();
    monoBass.snapToGoal();
    invertLeft.snapToGoal();
    invertRight.snapToGoal();
    beginSegment(0);
    inputGain.snapToTarget();
    outputGain.snapToTarget();
    widthAmount.snapToTarget();
    monoBlend.snapToTarget();
    leftPolarity.snapToTarget();
    rightPolarity.snapToTarget();
    sideFirst.reset();
    sideSecond.reset();
}

}  // namespace riffra::effects
