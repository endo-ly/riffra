#include "GateProcessor.h"

#include <algorithm>
#include <cmath>
#include <cstddef>

namespace riffra::effects {
namespace {

inline constexpr std::size_t kThresholdDb = catalogIndex(gateParameters, "threshold_db");
inline constexpr std::size_t kHysteresisDb = catalogIndex(gateParameters, "hysteresis_db");
inline constexpr std::size_t kRangeDb = catalogIndex(gateParameters, "range_db");
inline constexpr std::size_t kRatio = catalogIndex(gateParameters, "ratio");
inline constexpr std::size_t kAttackMs = catalogIndex(gateParameters, "attack_ms");
inline constexpr std::size_t kHoldMs = catalogIndex(gateParameters, "hold_ms");
inline constexpr std::size_t kReleaseMs = catalogIndex(gateParameters, "release_ms");
inline constexpr std::size_t kSidechainMode = catalogIndex(gateParameters, "sc_mode");
inline constexpr std::size_t kSidechainHz = catalogIndex(gateParameters, "sc_freq_hz");
inline constexpr std::size_t kSidechainQ = catalogIndex(gateParameters, "sc_q");
inline constexpr std::size_t kOutputDb = catalogIndex(gateParameters, "output_db");

/// Time constant the detector falls with between two peaks.
constexpr double kDetectorReleaseMs = 10.0;
/// Lowest level the detector reads.
constexpr double kDetectorFloorDb = -200.0;

}  // namespace

void GateProcessor::prepare(const double value, const int) {
    sampleRate = std::max(1.0, value);
    detectorRelease = timestepCoefficient(kDetectorReleaseMs, sampleRate);
    thresholdDb.prepare(sampleRate, ParameterSmoother::Domain::linear);
    hysteresisDb.prepare(sampleRate, ParameterSmoother::Domain::linear);
    rangeDb.prepare(sampleRate, ParameterSmoother::Domain::linear);
    ratio.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    attackMs.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    holdMs.prepare(sampleRate, ParameterSmoother::Domain::linear);
    releaseMs.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    sidechainFilter.prepare(sampleRate);
    output.prepare(sampleRate);
    setCatalogDefaults(*this, gateParameters);
    reset();
}

void GateProcessor::setParameterValues(const std::span<const double> values,
                                       const std::uint32_t immediateMask) noexcept {
    if (values.size() < gateParameters.size()) return;
    applyParameter(thresholdDb, values, kThresholdDb, immediateMask);
    applyParameter(hysteresisDb, values, kHysteresisDb, immediateMask);
    applyParameter(rangeDb, values, kRangeDb, immediateMask);
    applyParameter(ratio, values, kRatio, immediateMask);
    applyParameter(attackMs, values, kAttackMs, immediateMask);
    applyParameter(holdMs, values, kHoldMs, immediateMask);
    applyParameter(releaseMs, values, kReleaseMs, immediateMask);
    sidechainFilter.setBandPass(values[kSidechainMode] >= 0.5);
    sidechainFilter.setFrequency(values[kSidechainHz], isImmediate(immediateMask, kSidechainHz));
    sidechainFilter.setQuality(values[kSidechainQ], isImmediate(immediateMask, kSidechainQ));
    output.setTarget(values[kOutputDb], isImmediate(immediateMask, kOutputDb));
}

void GateProcessor::beginSegment(const int samples) noexcept {
    thresholdDb.advance(samples);
    hysteresisDb.advance(samples);
    rangeDb.advance(samples);
    ratio.advance(samples);
    attackMs.advance(samples);
    holdMs.advance(samples);
    releaseMs.advance(samples);
    sidechainFilter.beginSegment(samples);
    output.beginSegment(samples);
    settings.openDb = thresholdDb.value();
    settings.closeDb = settings.openDb - hysteresisDb.value();
    settings.floorDb = -rangeDb.value();
    settings.slope = ratio.value() - 1.0;
    settings.attack = timestepCoefficient(attackMs.value(), sampleRate);
    settings.release = timestepCoefficient(releaseMs.value(), sampleRate);
    settings.holdSamples = static_cast<int>(std::lround(holdMs.value() * 0.001 * sampleRate));
}

void GateProcessor::followDetector(const double left, const double right) noexcept {
    const auto [filteredLeft, filteredRight] = sidechainFilter.process(left, right);
    const auto peak = std::max(std::abs(filteredLeft), std::abs(filteredRight));
    detectorLevel = peak >= detectorLevel
                        ? peak
                        : flushDenormal(peak + (detectorLevel - peak) * detectorRelease);
    const auto levelDb = std::max(kDetectorFloorDb, gainToDecibels(detectorLevel));

    if (!open) {
        open = levelDb >= settings.openDb;
        samplesBelowClose = 0;
    } else if (levelDb >= settings.closeDb) {
        samplesBelowClose = 0;
    } else if (++samplesBelowClose > settings.holdSamples) {
        open = false;
    }

    const auto expansionDb = std::min(0.0, (levelDb - settings.openDb) * settings.slope);
    const auto targetDb = open ? 0.0 : std::max(settings.floorDb, expansionDb);
    if (targetDb > gainDb) {
        const auto target = decibelsToGain(targetDb);
        gainDb = gainToDecibels(target + (decibelsToGain(gainDb) - target) * settings.attack);
    } else {
        gainDb = flushDenormal(targetDb + (gainDb - targetDb) * settings.release);
    }
}

void GateProcessor::process(const InternalEffectBlock& block) noexcept {
    if (block.numSamples <= 0 || block.output == nullptr) return;
    const auto channelCount = std::min(2, block.outputChannelCount);
    if (channelCount <= 0) return;
    const auto* const* const detector =
        block.sidechainChannelCount > 0 ? block.sidechain : block.input;
    auto offset = 0;
    auto phase = block.controlPhase;
    while (offset < block.numSamples) {
        const auto segment = std::min(block.numSamples - offset, kControlGridSamples - phase);
        if (phase == 0) beginSegment(kControlGridSamples);
        for (auto sample = 0; sample < segment; ++sample) {
            const auto index = offset + sample;
            followDetector(detector[0][index], detector[1][index]);
            reductionMeter.record(gainDb);
            const auto gain = decibelsToGain(gainDb) * output.next();
            for (auto channel = 0; channel < channelCount; ++channel) {
                auto* const destination = block.output[channel];
                if (destination == nullptr) continue;
                destination[index] = static_cast<float>(block.inputSample(channel, index) * gain);
            }
        }
        offset += segment;
        phase = (phase + segment) % kControlGridSamples;
    }
}

void GateProcessor::advanceSilence(const int numSamples) noexcept {
    beginSegment(numSamples);
    output.settleSegment();
    for (auto sample = 0; sample < numSamples; ++sample) followDetector(0.0, 0.0);
}

void GateProcessor::reset() noexcept {
    thresholdDb.snapToTarget();
    hysteresisDb.snapToTarget();
    rangeDb.snapToTarget();
    ratio.snapToTarget();
    attackMs.snapToTarget();
    holdMs.snapToTarget();
    releaseMs.snapToTarget();
    output.snapToTarget();
    beginSegment(0);
    sidechainFilter.reset();
    detectorLevel = 0.0;
    gainDb = settings.floorDb;
    samplesBelowClose = 0;
    open = false;
    reductionMeter.reset();
}

InternalGainReduction GateProcessor::consumeGainReduction() noexcept {
    return reductionMeter.consume();
}

}  // namespace riffra::effects
