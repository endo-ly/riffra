#include "ClipperProcessor.h"

#include <algorithm>
#include <cmath>
#include <utility>

namespace riffra::effects {
namespace {

inline constexpr std::size_t kBoostDb = catalogIndex(clipperParameters, "boost_db");
inline constexpr std::size_t kCeilingDb = catalogIndex(clipperParameters, "ceiling_db");
inline constexpr std::size_t kOutputMode = catalogIndex(clipperParameters, "output_mode");
inline constexpr std::size_t kStages = catalogIndex(clipperParameters, "stages");
inline constexpr std::size_t kMix = catalogIndex(clipperParameters, "mix");
inline constexpr std::size_t kOutputDb = catalogIndex(clipperParameters, "output_db");

/// Output the `output_mode` parameter selects, in its label order.
enum class OutputMode : std::size_t { normal = 0, gainMatched = 1, overshoot = 2 };

/// Time the ceiling gain moves ahead of a peak.
constexpr double kLookaheadSeconds = 0.001;
/// Step below which the mean between two positions is read at their midpoint.
constexpr double kMinimumStep = 1.0e-6;

/// Signed part of one sample above full scale.
[[nodiscard]] double overshootOf(const double sample) noexcept {
    return std::copysign(std::max(0.0, std::abs(sample) - 1.0), sample);
}

/// Mean overshoot along the line between two samples, which holds back the
/// harmonics the oversampled rate would still fold.
[[nodiscard]] double meanOvershoot(const double from, const double to) noexcept {
    if (std::abs(to - from) < kMinimumStep) return overshootOf(0.5 * (from + to));
    const auto integral = [](const double sample) {
        const auto excess = overshootOf(sample);
        return 0.5 * excess * excess;
    };
    return (integral(to) - integral(from)) / (to - from);
}

/// Total gain of `stages` equal gains that share the boost.
[[nodiscard]] double cascadeGainDb(const double boostDb, const double stages) noexcept {
    return stages * gainToDecibels((decibelsToGain(boostDb) - 1.0) / stages + 1.0);
}

}  // namespace

void ClipperProcessor::SampleDelay::prepare(const int samples) {
    buffer.resize(static_cast<std::size_t>(samples));
    clear();
}

void ClipperProcessor::SampleDelay::clear() noexcept {
    std::fill(buffer.begin(), buffer.end(), 0.0);
    index = 0;
}

double ClipperProcessor::SampleDelay::process(const double input) noexcept {
    const auto delayed = std::exchange(buffer[index], input);
    if (++index == buffer.size()) index = 0;
    return delayed;
}

void ClipperProcessor::Channel::prepare(const Oversampler& oversampler, const int lookahead) {
    stage.prepare(oversampler);
    input.prepare(Oversampler::kDelay);
    clipped.prepare(lookahead);
    removed.prepare(lookahead);
    previous = 0.0;
}

void ClipperProcessor::Channel::clear() noexcept {
    stage.clear();
    input.clear();
    clipped.clear();
    removed.clear();
    previous = 0.0;
}

double ClipperProcessor::Channel::overshoot(const double driven,
                                            const Oversampler& oversampler) noexcept {
    return stage.process(oversampler, driven, [&](std::size_t, const double current) {
        return meanOvershoot(std::exchange(previous, current), current);
    });
}

void ClipperProcessor::prepare(const double value, const int) {
    const auto sampleRate = std::max(1.0, value);
    const auto lookahead =
        std::max(1, static_cast<int>(std::lround(kLookaheadSeconds * sampleRate)));
    const auto peakDistance = TruePeakDetector::kDelay + lookahead;
    latency = Oversampler::kDelay + peakDistance;
    // The mean overshoot lies half a position behind; the filter makes up for it.
    oversampler.prepare(sampleRate, 0.5);
    for (auto& channel : channels) channel.prepare(oversampler, peakDistance);
    signalTail.prepare(latency);
    detector.prepare(sampleRate);
    peakHold.prepare(lookahead + 1);
    gainAverages[0].prepare(lookahead / 2 + 1);
    gainAverages[1].prepare(lookahead - lookahead / 2 + 1);
    for (auto* smoother : {&driveDb, &ceilingDb, &gainMatch, &overshootShare, &mix})
        smoother->prepare(sampleRate, ParameterSmoother::Domain::linear);
    output.prepare(sampleRate);
    setCatalogDefaults(*this, clipperParameters);
    reset();
}

void ClipperProcessor::setParameterValues(const std::span<const double> values,
                                          const std::uint32_t immediateMask) noexcept {
    if (values.size() < clipperParameters.size()) return;
    const auto stages = selectedChoiceValue(clipperParameters[kStages], values[kStages]);
    driveDb.setTarget(cascadeGainDb(values[kBoostDb], stages));
    if (isImmediate(immediateMask, kBoostDb)) driveDb.snapToTarget();
    applyParameter(ceilingDb, values, kCeilingDb, immediateMask);
    applyParameter(mix, values, kMix, immediateMask);
    output.setTarget(values[kOutputDb], isImmediate(immediateMask, kOutputDb));
    const auto mode =
        static_cast<OutputMode>(choiceIndex(clipperParameters[kOutputMode], values[kOutputMode]));
    gainMatch.setTarget(mode == OutputMode::gainMatched ? 1.0 : 0.0);
    overshootShare.setTarget(mode == OutputMode::overshoot ? 1.0 : 0.0);
}

void ClipperProcessor::updateGains(const int samples) noexcept {
    const auto ceiling = decibelsToGain(ceilingDb.value());
    const auto share = overshootShare.value();
    driveGain.moveTo(decibelsToGain(driveDb.value()), samples);
    clippedGain.moveTo(
        (1.0 - share) * ceiling * decibelsToGain(-driveDb.value() * gainMatch.value()), samples);
    overshootGain.moveTo(share * ceiling, samples);
    mixAmount.moveTo(mix.value() * 0.01, samples);
}

void ClipperProcessor::process(const InternalEffectBlock& block) noexcept {
    if (block.numSamples <= 0 || block.output == nullptr) return;
    const auto channelCount = std::min(2, block.outputChannelCount);
    if (channelCount <= 0) return;
    auto offset = 0;
    auto phase = block.controlPhase;
    while (offset < block.numSamples) {
        const auto segment = std::min(block.numSamples - offset, kControlGridSamples - phase);
        if (phase == 0) {
            for (auto* smoother : {&driveDb, &ceilingDb, &gainMatch, &overshootShare, &mix})
                smoother->advance(kControlGridSamples);
            updateGains(kControlGridSamples);
            output.beginSegment(kControlGridSamples);
        }
        for (auto sample = 0; sample < segment; ++sample) {
            const auto index = offset + sample;
            const auto drive = driveGain.next();
            std::array<double, 2> clipped{};
            std::array<double, 2> removed{};
            auto level = 0.0;
            for (auto channel = 0; channel < 2; ++channel) {
                const auto driven = block.inputSample(channel, index) * drive;
                level = std::max(level, std::abs(driven));
                auto& state = channels[static_cast<std::size_t>(channel)];
                removed[channel] = state.overshoot(driven, oversampler);
                clipped[channel] = state.input.process(driven) - removed[channel];
            }
            signalTail.track(level);

            const auto peak = std::max(1.0, detector.process(clipped[0], clipped[1]));
            const auto ceilingHold =
                gainAverages[1].process(gainAverages[0].process(1.0 / peakHold.process(peak)));
            const auto keptGain = clippedGain.next() * ceilingHold;
            const auto removedGain = overshootGain.next();
            const auto wetAmount = mixAmount.next();
            const auto trim = output.next();
            for (auto channel = 0; channel < 2; ++channel) {
                auto& state = channels[static_cast<std::size_t>(channel)];
                const auto wet = state.clipped.process(clipped[channel]) * keptGain +
                                 state.removed.process(removed[channel]) * removedGain;
                if (channel >= channelCount || block.output[channel] == nullptr) continue;
                const auto dry = block.drySample(channel, index);
                block.output[channel][index] =
                    static_cast<float>((dry + (wet - dry) * wetAmount) * trim);
            }
        }
        offset += segment;
        phase = (phase + segment) % kControlGridSamples;
    }
}

void ClipperProcessor::advanceSilence(const int numSamples) noexcept {
    if (numSamples <= 0) return;
    for (auto* smoother : {&driveDb, &ceilingDb, &gainMatch, &overshootShare, &mix})
        smoother->advance(numSamples);
    updateGains(0);
    output.advanceSilence(numSamples);
    clearSignal();
}

void ClipperProcessor::reset() noexcept {
    for (auto* smoother : {&driveDb, &ceilingDb, &gainMatch, &overshootShare, &mix})
        smoother->snapToTarget();
    updateGains(0);
    output.snapToTarget();
    clearSignal();
}

void ClipperProcessor::clearSignal() noexcept {
    for (auto& channel : channels) channel.clear();
    detector.reset();
    peakHold.reset();
    for (auto& average : gainAverages) average.reset();
    signalTail.reset();
}

}  // namespace riffra::effects
