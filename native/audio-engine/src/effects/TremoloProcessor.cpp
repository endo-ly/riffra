#include "TremoloProcessor.h"

#include <algorithm>
#include <cmath>
#include <numbers>

namespace riffra::effects {
namespace {

inline constexpr std::size_t kSync = catalogIndex(tremoloParameters, "sync");
inline constexpr std::size_t kRateHz = catalogIndex(tremoloParameters, "rate_hz");
inline constexpr std::size_t kNoteDivision = catalogIndex(tremoloParameters, "note_division");
inline constexpr std::size_t kDepth = catalogIndex(tremoloParameters, "depth");
inline constexpr std::size_t kStereoPhaseDegrees =
    catalogIndex(tremoloParameters, "stereo_phase_deg");
inline constexpr std::size_t kOutputDb = catalogIndex(tremoloParameters, "output_db");

/// Length of the linear gain ramp a snap starts, in seconds.
constexpr double kSnapRampSeconds = 0.005;

}  // namespace

void TremoloProcessor::prepare(const double value, const int) {
    const auto sampleRate = std::max(1.0, value);
    rateHz.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    depth.prepare(sampleRate, ParameterSmoother::Domain::linear);
    stereoPhaseDegrees.prepare(sampleRate, ParameterSmoother::Domain::linear);
    lfo.prepare(sampleRate);
    snapFade.prepare(sampleRate, kSnapRampSeconds);
    output.prepare(sampleRate);
    setCatalogDefaults(*this, tremoloParameters);
    reset();
}

void TremoloProcessor::setParameterValues(const std::span<const double> values,
                                          const std::uint32_t immediateMask) noexcept {
    if (values.size() < tremoloParameters.size()) return;
    applyParameter(rateHz, values, kRateHz, immediateMask);
    applyParameter(depth, values, kDepth, immediateMask);
    applyParameter(stereoPhaseDegrees, values, kStereoPhaseDegrees, immediateMask);
    output.setTarget(values[kOutputDb], isImmediate(immediateMask, kOutputDb));
    syncTarget = values[kSync] >= 0.5;
    divisionTarget = choiceIndex(tremoloParameters[kNoteDivision], values[kNoteDivision]);
}

void TremoloProcessor::beginSegment(const EffectTransport& transport, const int samples) noexcept {
    rateHz.advance(samples);
    depth.advance(samples);
    stereoPhaseDegrees.advance(samples);
    output.beginSegment(samples);
    depthAmount.moveTo(depth.value() * 0.01, samples);
    lfo.setTargets(syncTarget, choiceValue(tremoloParameters[kNoteDivision], divisionTarget),
                   rateHz.value(), stereoPhaseDegrees.value());
    lfo.advanceControlGrid(transport);
    if (!lfoInitialized) {
        lfoInitialized = true;
    } else if (lfo.snapped()) {
        gainBeforeSnap = gain;
        snapFade.snapTo(0.0);
        snapFade.setGoal(1.0);
    }
}

void TremoloProcessor::process(const InternalEffectBlock& block) noexcept {
    if (block.numSamples <= 0 || block.output == nullptr) return;
    const auto channelCount = std::min(2, block.outputChannelCount);
    if (channelCount <= 0) return;
    auto offset = 0;
    auto phase = block.controlPhase;
    while (offset < block.numSamples) {
        const auto segment = std::min(block.numSamples - offset, kControlGridSamples - phase);
        if (phase == 0) beginSegment(block.transport, kControlGridSamples);
        for (auto sample = 0; sample < segment; ++sample) {
            const auto index = offset + sample;
            const auto amount = depthAmount.next();
            const auto fade = snapFade.advance(1);
            const auto trim = output.next();
            for (auto channel = 0; channel < 2; ++channel) {
                const auto dip =
                    0.5 - 0.5 * std::cos(2.0 * std::numbers::pi * lfo.cyclePosition(channel));
                const auto live = 1.0 - amount * dip;
                gain[channel] = gainBeforeSnap[channel] + (live - gainBeforeSnap[channel]) * fade;
            }
            lfo.advanceFrame();
            for (auto channel = 0; channel < channelCount; ++channel) {
                auto* const destination = block.output[channel];
                if (destination == nullptr) continue;
                destination[index] =
                    static_cast<float>(block.inputSample(channel, index) * gain[channel] * trim);
            }
        }
        offset += segment;
        phase = (phase + segment) % kControlGridSamples;
    }
}

void TremoloProcessor::advanceSilence(const int numSamples) noexcept {
    rateHz.advance(numSamples);
    depth.advance(numSamples);
    stereoPhaseDegrees.advance(numSamples);
    output.advanceSilence(numSamples);
    depthAmount.snapTo(depth.value() * 0.01);
    lfo.advanceSilence(numSamples);
    snapFade.snapTo(1.0);
}

void TremoloProcessor::reset() noexcept {
    rateHz.snapToTarget();
    depth.snapToTarget();
    stereoPhaseDegrees.snapToTarget();
    output.snapToTarget();
    depthAmount.snapTo(depth.value() * 0.01);
    lfo.reset();
    snapFade.snapTo(1.0);
    gain = {1.0, 1.0};
    gainBeforeSnap = gain;
    lfoInitialized = false;
}

}  // namespace riffra::effects
