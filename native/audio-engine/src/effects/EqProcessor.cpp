#include "EqProcessor.h"

#include <algorithm>
#include <array>
#include <cmath>

namespace riffra::effects {
namespace {

/// Range the effective quality is clamped to for a shelving band.
constexpr double kShelfMinimumQ = 0.3;
constexpr double kShelfMaximumQ = 2.0;

/// Gain below which a band is indistinguishable from a pass-through.
constexpr double kSilentBandDb = 1.0e-6;

inline constexpr std::size_t kHpfEnabled = catalogIndex(eqParameters, "hpf_enabled");
inline constexpr std::size_t kHpfHz = catalogIndex(eqParameters, "hpf_hz");
inline constexpr std::size_t kHpfSlope = catalogIndex(eqParameters, "hpf_slope");
inline constexpr std::size_t kLpfEnabled = catalogIndex(eqParameters, "lpf_enabled");
inline constexpr std::size_t kLpfHz = catalogIndex(eqParameters, "lpf_hz");
inline constexpr std::size_t kLpfSlope = catalogIndex(eqParameters, "lpf_slope");
inline constexpr std::size_t kOutputDb = catalogIndex(eqParameters, "output_db");
inline constexpr std::size_t kFirstBandParameter = catalogIndex(eqParameters, "band1_enabled");
inline constexpr std::size_t kBandParameterStride = 5;

[[nodiscard]] SvfCoefficients makeShape(const int shapeIndex, const double hz,
                                        const double sampleRate, const double q,
                                        const double gainDb) noexcept {
    switch (shapeIndex) {
        case 1:
            return makeLowShelf(hz, sampleRate, std::clamp(q, kShelfMinimumQ, kShelfMaximumQ),
                                gainDb);
        case 2:
            return makeHighShelf(hz, sampleRate, std::clamp(q, kShelfMinimumQ, kShelfMaximumQ),
                                 gainDb);
        default:
            return makeBell(hz, sampleRate, q, gainDb);
    }
}

[[nodiscard]] std::array<SvfCoefficients, 2> makeEdge(const bool lowPass, const int slopeIndex,
                                                      const double hz,
                                                      const double sampleRate) noexcept {
    const auto firstQ = slopeIndex == 0 ? kButterworthQ : kButterworthFirstQ;
    const auto first =
        lowPass ? makeLowPass(hz, sampleRate, firstQ) : makeHighPass(hz, sampleRate, firstQ);
    if (slopeIndex == 0) return {first, withPassThroughMix(first)};
    return {first, lowPass ? makeLowPass(hz, sampleRate, kButterworthSecondQ)
                           : makeHighPass(hz, sampleRate, kButterworthSecondQ)};
}

}  // namespace

void EqProcessor::EdgeFilter::prepare(const double sampleRate) noexcept {
    hz.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    enabled.prepare(sampleRate);
    slope.prepare(sampleRate);
    for (auto& stage : stages) stage.prepare();
}

void EqProcessor::EdgeFilter::setTarget(const int nextSlopeIndex, const bool nextEnabled) noexcept {
    if (nextSlopeIndex != slopeIndex) {
        previousSlopeIndex = slopeIndex;
        slopeIndex = nextSlopeIndex;
        slope.snapTo(0.0);
        slope.setGoal(1.0);
        sloping = true;
    }
    enabled.setGoal(nextEnabled ? 1.0 : 0.0);
}

void EqProcessor::EdgeFilter::snapToTargets() noexcept {
    hz.snapToTarget();
    enabled.snapToGoal();
    slope.snapToGoal();
    previousSlopeIndex = slopeIndex;
    sloping = false;
}

void EqProcessor::EdgeFilter::advance(const int samples) noexcept {
    hz.advance(samples);
    enabled.advance(samples);
    if (sloping && slope.advance(samples) == 1.0) {
        previousSlopeIndex = slopeIndex;
        sloping = false;
    }
}

void EqProcessor::EdgeFilter::reset() noexcept {
    for (auto& stage : stages) stage.reset();
}

void EqProcessor::Band::prepare(const double sampleRate) noexcept {
    hz.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    q.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    gainDb.prepare(sampleRate, ParameterSmoother::Domain::linear);
    enabled.prepare(sampleRate);
    shapeBlend.prepare(sampleRate);
    stage.prepare();
}

void EqProcessor::Band::setTarget(const int nextShapeIndex, const bool nextEnabled) noexcept {
    if (nextShapeIndex != shapeIndex) {
        previousShapeIndex = shapeIndex;
        shapeIndex = nextShapeIndex;
        shapeBlend.snapTo(0.0);
        shapeBlend.setGoal(1.0);
        shaping = true;
    }
    enabled.setGoal(nextEnabled ? 1.0 : 0.0);
}

void EqProcessor::Band::snapToTargets() noexcept {
    hz.snapToTarget();
    q.snapToTarget();
    gainDb.snapToTarget();
    enabled.snapToGoal();
    shapeBlend.snapToGoal();
    previousShapeIndex = shapeIndex;
    shaping = false;
}

void EqProcessor::Band::advance(const int samples) noexcept {
    hz.advance(samples);
    q.advance(samples);
    gainDb.advance(samples);
    enabled.advance(samples);
    if (shaping && shapeBlend.advance(samples) == 1.0) {
        previousShapeIndex = shapeIndex;
        shaping = false;
    }
}

void EqProcessor::Band::reset() noexcept { stage.reset(); }

void EqProcessor::prepare(const double value, const int) {
    sampleRate = std::max(1.0, value);
    highPass.lowPass = false;
    lowPass.lowPass = true;
    highPass.prepare(sampleRate);
    lowPass.prepare(sampleRate);
    for (auto& band : bands) band.prepare(sampleRate);
    outputDb.prepare(sampleRate, ParameterSmoother::Domain::linear);
    std::array<double, kMaximumInternalParameters> defaults{};
    for (std::size_t index = 0; index < eqParameters.size(); ++index)
        defaults[index] = eqParameters[index].defaultValue;
    setParameterValues(std::span<const double>(defaults.data(), eqParameters.size()), ~0U);
    reset();
}

void EqProcessor::setParameterValues(std::span<const double> values,
                                     const std::uint32_t immediateMask) noexcept {
    if (values.size() < eqParameters.size()) return;
    const auto apply = [&](ParameterSmoother& smoother, const std::size_t index) {
        if (isImmediate(immediateMask, index))
            smoother.snapTo(values[index]);
        else
            smoother.setTarget(values[index]);
    };
    apply(highPass.hz, kHpfHz);
    apply(lowPass.hz, kLpfHz);
    apply(outputDb, kOutputDb);
    highPass.setTarget(static_cast<int>(std::lround(values[kHpfSlope])),
                       values[kHpfEnabled] >= 0.5);
    lowPass.setTarget(static_cast<int>(std::lround(values[kLpfSlope])), values[kLpfEnabled] >= 0.5);
    for (std::size_t index = 0; index < bands.size(); ++index) {
        const auto base = kFirstBandParameter + index * kBandParameterStride;
        auto& band = bands[index];
        band.setTarget(static_cast<int>(std::lround(values[base + 1])), values[base] >= 0.5);
        apply(band.hz, base + 2);
        apply(band.gainDb, base + 3);
        apply(band.q, base + 4);
    }
}

void EqProcessor::beginSegment(const int samples) noexcept {
    highPass.advance(samples);
    lowPass.advance(samples);
    for (auto& band : bands) band.advance(samples);
    outputDb.advance(samples);
    for (auto* filter : {&highPass, &lowPass}) {
        const auto from =
            makeEdge(filter->lowPass, filter->previousSlopeIndex, filter->hz.value(), sampleRate);
        const auto to =
            makeEdge(filter->lowPass, filter->slopeIndex, filter->hz.value(), sampleRate);
        const auto slopeAmount = filter->slope.value();
        const auto opened = filter->enabled.value();
        for (std::size_t stage = 0; stage < 2; ++stage) {
            auto coefficients = blendSvf(from[stage], to[stage], slopeAmount);
            coefficients = blendSvf(withPassThroughMix(coefficients), coefficients, opened);
            filter->stages[stage].moveTo(coefficients, samples);
        }
    }
    for (auto& band : bands) {
        const auto amount = band.shapeBlend.value();
        const auto gain = band.gainDb.value() * band.enabled.value();
        const auto hz = band.hz.value();
        const auto q = band.q.value();
        auto coefficients = blendSvf(makeShape(band.previousShapeIndex, hz, sampleRate, q, gain),
                                     makeShape(band.shapeIndex, hz, sampleRate, q, gain), amount);
        if (std::abs(gain) < kSilentBandDb) coefficients = withPassThroughMix(coefficients);
        band.stage.moveTo(coefficients, samples);
    }
    outputGain.moveTo(decibelsToGain(outputDb.value()), samples);
}

void EqProcessor::process(const InternalEffectBlock& block) noexcept {
    if (block.numSamples <= 0 || block.output == nullptr) return;
    const auto channelCount = std::min(2, block.outputChannelCount);
    if (channelCount <= 0) return;
    auto offset = 0;
    auto phase = block.controlPhase;
    while (offset < block.numSamples) {
        const auto segment = std::min(block.numSamples - offset, kControlGridSamples - phase);
        if (phase == 0) beginSegment(kControlGridSamples);
        for (auto sample = 0; sample < segment; ++sample) {
            highPass.stages[0].advance();
            highPass.stages[1].advance();
            for (auto& band : bands) band.stage.advance();
            lowPass.stages[0].advance();
            lowPass.stages[1].advance();
            const auto gain = outputGain.next();
            for (auto channel = 0; channel < channelCount; ++channel) {
                auto* const output = block.output[channel];
                if (output == nullptr) continue;
                const auto* const source =
                    block.inputChannelCount > 0
                        ? block.input[std::min(channel, block.inputChannelCount - 1)]
                        : nullptr;
                auto value = source != nullptr ? static_cast<double>(source[offset + sample]) : 0.0;
                value = highPass.stages[0].process(value, channel);
                value = highPass.stages[1].process(value, channel);
                for (auto& band : bands) value = band.stage.process(value, channel);
                value = lowPass.stages[0].process(value, channel);
                value = lowPass.stages[1].process(value, channel);
                output[offset + sample] = static_cast<float>(value * gain);
            }
        }
        offset += segment;
        phase = (phase + segment) % kControlGridSamples;
    }
}

void EqProcessor::advanceSilence(const int numSamples) noexcept {
    beginSegment(numSamples);
    for (auto* filter : {&highPass, &lowPass}) {
        for (auto& stage : filter->stages) stage.advanceSilence();
        filter->reset();
    }
    for (auto& band : bands) {
        band.stage.advanceSilence();
        band.reset();
    }
    outputGain.snapToTarget();
}

void EqProcessor::reset() noexcept {
    highPass.snapToTargets();
    lowPass.snapToTargets();
    for (auto& band : bands) band.snapToTargets();
    outputDb.snapToTarget();
    beginSegment(0);
    highPass.reset();
    lowPass.reset();
    for (auto& band : bands) band.reset();
}

int EqProcessor::tailSamples() const noexcept {
    if (highPass.enabled.goalValue() != 0.0 || lowPass.enabled.goalValue() != 0.0)
        return static_cast<int>(std::ceil(0.5 * sampleRate));
    for (const auto& band : bands) {
        if (band.enabled.goalValue() == 0.0) continue;
        if (std::abs(band.gainDb.targetValue()) >= kSilentBandDb)
            return static_cast<int>(std::ceil(0.5 * sampleRate));
    }
    return 0;
}

}  // namespace riffra::effects
