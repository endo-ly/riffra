#include "ClipperProcessor.h"

#include <algorithm>
#include <cmath>
#include <numbers>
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

/// Delay of the filters that double the rate, in samples.
constexpr int kSharpDelay = 32;
/// Delay of the filters above the doubled rate, in samples of that rate.
constexpr int kWideDelay = 8;
/// Delay of the removed part behind the input, in samples.
constexpr int kFilterLatency = 2 * kSharpDelay + kWideDelay;
/// Time the ceiling gain moves ahead of a peak.
constexpr double kLookaheadSeconds = 0.001;
/// Step below which the mean between two positions is read at their midpoint.
constexpr double kMinimumStep = 1.0e-6;

/// Factor that follows the doubled rate, up to eight times 48 kHz in total.
[[nodiscard]] std::size_t wideFactor(const double sampleRate) noexcept {
    if (sampleRate < 96'000.0) return 4;
    if (sampleRate < 192'000.0) return 2;
    return 1;
}

/// Low-pass at half the rate, `distance` samples from the centre of a filter
/// that reaches `delay` samples to both sides.
[[nodiscard]] double lowPassResponse(const double distance, const int delay) noexcept {
    if (distance == 0.0) return 1.0;
    if (std::abs(distance) >= delay) return 0.0;
    const auto turn = std::numbers::pi * distance / delay;
    const auto window = 0.35875 + 0.48829 * std::cos(turn) + 0.14128 * std::cos(2.0 * turn) +
                        0.01168 * std::cos(3.0 * turn);
    const auto angle = std::numbers::pi * distance;
    return window * std::sin(angle) / angle;
}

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

void ClipperProcessor::RateFilter::prepare(const std::size_t factor, const int delay,
                                           const double lead) {
    const auto positions = static_cast<double>(factor);
    length = 2 * static_cast<std::size_t>(delay) + 1;
    const auto response = [&](const double offset, const double scale) {
        // An offset of zero reads the input itself.
        if (offset == 0.0) return Response{static_cast<std::size_t>(delay), {scale}};
        Response result{0, std::vector<double>(length)};
        for (std::size_t index = 0; index < length; ++index)
            result.taps[index] =
                scale * lowPassResponse(static_cast<double>(index) - delay + offset, delay);
        return result;
    };
    up.clear();
    down.clear();
    for (std::size_t position = 0; position < factor; ++position) {
        const auto offset = static_cast<double>(position);
        up.push_back(response(offset / positions, 1.0));
        down.push_back(response((lead - offset) / positions, 1.0 / positions));
    }
}

void ClipperProcessor::ResponseSum::prepare(const std::size_t responseLength) {
    length = responseLength;
    sums.resize(4 * responseLength);
    clear();
}

void ClipperProcessor::ResponseSum::clear() noexcept {
    std::fill(sums.begin(), sums.end(), 0.0);
    head = 0;
}

void ClipperProcessor::ResponseSum::add(const Response& response, const double scale) noexcept {
    auto* const reached = sums.data() + head + response.first;
    const auto* const taps = response.taps.data();
    const auto count = response.taps.size();
    for (std::size_t index = 0; index < count; ++index) reached[index] += scale * taps[index];
}

double ClipperProcessor::ResponseSum::take() noexcept {
    const auto oldest = sums[head++];
    if (head + length > sums.size()) {
        const auto kept =
            std::copy(sums.begin() + static_cast<std::ptrdiff_t>(head), sums.end(), sums.begin());
        std::fill(kept, sums.end(), 0.0);
        head = 0;
    }
    return oldest;
}

void ClipperProcessor::RateStage::prepare(const RateFilter& filter) {
    raised.resize(filter.up.size());
    for (auto& position : raised) position.prepare(filter.length);
    lowered.prepare(filter.length);
}

void ClipperProcessor::RateStage::clear() noexcept {
    for (auto& position : raised) position.clear();
    lowered.clear();
}

template <typename Inner>
double ClipperProcessor::RateStage::process(const RateFilter& filter, const double input,
                                            const Inner& inner) noexcept {
    for (std::size_t position = 0; position < raised.size(); ++position) {
        raised[position].add(filter.up[position], input);
        const auto value = inner(raised[position].take());
        if (value != 0.0) lowered.add(filter.down[position], value);
    }
    return lowered.take();
}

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

void ClipperProcessor::Channel::prepare(const RateFilter& sharp, const RateFilter& wide,
                                        const int lookahead) {
    sharpStage.prepare(sharp);
    wideStage.prepare(wide);
    input.prepare(kFilterLatency);
    clipped.prepare(lookahead);
    removed.prepare(lookahead);
    previous = 0.0;
}

void ClipperProcessor::Channel::clear() noexcept {
    sharpStage.clear();
    wideStage.clear();
    input.clear();
    clipped.clear();
    removed.clear();
    previous = 0.0;
}

double ClipperProcessor::Channel::overshoot(const double driven, const RateFilter& sharp,
                                            const RateFilter& wide) noexcept {
    return sharpStage.process(sharp, driven, [&](const double doubled) {
        return wideStage.process(wide, doubled, [&](const double current) {
            return meanOvershoot(std::exchange(previous, current), current);
        });
    });
}

void ClipperProcessor::prepare(const double value, const int) {
    const auto sampleRate = std::max(1.0, value);
    const auto lookahead =
        std::max(1, static_cast<int>(std::lround(kLookaheadSeconds * sampleRate)));
    const auto peakDistance = TruePeakDetector::kDelay + lookahead;
    latency = kFilterLatency + peakDistance;
    sharpFilter.prepare(2, kSharpDelay, 0.0);
    // The mean overshoot lies half a position behind; the filter makes up for it.
    wideFilter.prepare(wideFactor(sampleRate), kWideDelay, 0.5);
    for (auto& channel : channels) channel.prepare(sharpFilter, wideFilter, peakDistance);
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
            auto audible = false;
            for (auto channel = 0; channel < 2; ++channel) {
                const auto driven = block.inputSample(channel, index) * drive;
                audible = audible || std::abs(driven) > kDelaySignalFloor;
                auto& state = channels[static_cast<std::size_t>(channel)];
                removed[channel] = state.overshoot(driven, sharpFilter, wideFilter);
                clipped[channel] = state.input.process(driven) - removed[channel];
            }
            pendingSamples = audible ? latency : std::max(0, pendingSamples - 1);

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
    pendingSamples = 0;
}

}  // namespace riffra::effects
