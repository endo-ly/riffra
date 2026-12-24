#include "LimiterProcessor.h"

#include <algorithm>
#include <cmath>

namespace riffra::effects {
namespace {

inline constexpr std::size_t kBoostDb = catalogIndex(limiterParameters, "boost_db");
inline constexpr std::size_t kCeilingDb = catalogIndex(limiterParameters, "ceiling_db");
inline constexpr std::size_t kReleaseMs = catalogIndex(limiterParameters, "release_ms");

/// Time the gain moves ahead of a peak.
constexpr double kLookaheadSeconds = 0.005;
/// Distance kept below the ceiling for the interpolated overshoot a moving
/// gain adds.
constexpr double kCeilingMarginDb = 0.1;

}  // namespace

void LimiterProcessor::prepare(const double value, const int) {
    sampleRate = std::max(1.0, value);
    detector.prepare(sampleRate);
    const auto lookahead = static_cast<int>(std::lround(kLookaheadSeconds * sampleRate));
    latency = lookahead + TruePeakDetector::kDelay;
    for (auto& channel : line) channel.assign(static_cast<std::size_t>(latency) + 1, 0.0);
    overshootHold.prepare(lookahead + 1);
    gainAverage.prepare(lookahead + 1);
    boostDb.prepare(sampleRate, ParameterSmoother::Domain::linear);
    ceilingDb.prepare(sampleRate, ParameterSmoother::Domain::linear);
    releaseMs.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    setCatalogDefaults(*this, limiterParameters);
    reset();
}

void LimiterProcessor::setParameterValues(const std::span<const double> values,
                                          const std::uint32_t immediateMask) noexcept {
    if (values.size() < limiterParameters.size()) return;
    applyParameter(boostDb, values, kBoostDb, immediateMask);
    applyParameter(ceilingDb, values, kCeilingDb, immediateMask);
    applyParameter(releaseMs, values, kReleaseMs, immediateMask);
}

void LimiterProcessor::beginSegment(const int samples) noexcept {
    boostDb.advance(samples);
    ceilingDb.advance(samples);
    releaseMs.advance(samples);
    boostGain.moveTo(decibelsToGain(boostDb.value()), samples);
    ceilingGain.moveTo(decibelsToGain(ceilingDb.value() - kCeilingMarginDb), samples);
    release = timestepCoefficient(releaseMs.value(), sampleRate);
}

void LimiterProcessor::clearLine() noexcept {
    for (auto& channel : line) std::fill(channel.begin(), channel.end(), 0.0);
    newestFrame = 0;
    pendingSamples = 0;
    detector.reset();
}

std::size_t LimiterProcessor::frameIndex(const int distance) const noexcept {
    const auto index = newestFrame - distance;
    return static_cast<std::size_t>(index < 0 ? index + latency + 1 : index);
}

double LimiterProcessor::followGain(const double overshoot) noexcept {
    const auto required = 1.0 / overshootHold.process(overshoot);
    if (required <= envelope) {
        envelope = required;
    } else {
        envelope = required + (envelope - required) * release;
        if (required - envelope <= kSettleEpsilon) envelope = required;
    }
    return gainAverage.process(envelope);
}

void LimiterProcessor::process(const InternalEffectBlock& block) noexcept {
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
            const auto boost = boostGain.next();
            newestFrame = newestFrame == latency ? 0 : newestFrame + 1;
            const auto newest = frameIndex(0);
            line[0][newest] = block.inputSample(0, index) * boost;
            line[1][newest] = block.inputSample(1, index) * boost;
            if (std::max(std::abs(line[0][newest]), std::abs(line[1][newest])) > kDelaySignalFloor)
                pendingSamples = latency;
            else if (pendingSamples > 0)
                --pendingSamples;

            const auto peak = detector.process(line[0][newest], line[1][newest]);
            const auto gain = followGain(std::max(1.0, peak / ceilingGain.next()));
            reductionMeter.record(gainToDecibels(gain));

            const auto delayed = frameIndex(latency);
            for (auto channel = 0; channel < channelCount; ++channel) {
                auto* const destination = block.output[channel];
                if (destination == nullptr) continue;
                destination[index] = static_cast<float>(line[channel][delayed] * gain);
            }
        }
        offset += segment;
        phase = (phase + segment) % kControlGridSamples;
    }
}

void LimiterProcessor::advanceSilence(const int numSamples) noexcept {
    beginSegment(numSamples);
    boostGain.snapToTarget();
    ceilingGain.snapToTarget();
    clearLine();
    for (auto sample = 0; sample < numSamples; ++sample) static_cast<void>(followGain(1.0));
}

void LimiterProcessor::reset() noexcept {
    boostDb.snapToTarget();
    ceilingDb.snapToTarget();
    releaseMs.snapToTarget();
    beginSegment(0);
    clearLine();
    overshootHold.reset();
    envelope = 1.0;
    gainAverage.reset();
    reductionMeter.reset();
}

InternalGainReduction LimiterProcessor::consumeGainReduction() noexcept {
    return reductionMeter.consume();
}

}  // namespace riffra::effects
