#include "FlangerProcessor.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>

namespace riffra::effects {
namespace {

inline constexpr std::size_t kSync = catalogIndex(flangerParameters, "sync");
inline constexpr std::size_t kRateHz = catalogIndex(flangerParameters, "rate_hz");
inline constexpr std::size_t kNoteDivision = catalogIndex(flangerParameters, "note_division");
inline constexpr std::size_t kDelayMs = catalogIndex(flangerParameters, "delay_ms");
inline constexpr std::size_t kDepth = catalogIndex(flangerParameters, "depth");
inline constexpr std::size_t kFeedback = catalogIndex(flangerParameters, "feedback");
inline constexpr std::size_t kStereoPhaseDegrees =
    catalogIndex(flangerParameters, "stereo_phase_deg");
inline constexpr std::size_t kMix = catalogIndex(flangerParameters, "mix");
inline constexpr std::size_t kOutputDb = catalogIndex(flangerParameters, "output_db");

/// Sweep of the full modulation depth, in octaves.
constexpr double kModulationOctaves = 1.5;
/// Shortest and longest modulated delay the tap reaches, in milliseconds.
constexpr double kMinimumDelayMs = 0.2;
constexpr double kMaximumDelayMs = 20.0;
/// Length the line is prepared for, in milliseconds.
constexpr double kLineMilliseconds = 25.0;
/// Length of the tap crossfade a phase snap starts.
constexpr double kSnapCrossfadeSeconds = 0.005;
/// Ceiling the feedback loop saturates at.
constexpr double kLoopCeiling = 4.0;
/// Tail the effect keeps producing signal for, in seconds.
constexpr double kTailSeconds = 0.5;
/// Frames between the tap of a sample and the line read that serves it: the
/// line is read before the frame of the sample is written.
constexpr double kTapFrameOffset = 1.0;

/// Read distance of one tap.
[[nodiscard]] double tapDistance(const double samples) noexcept {
    return samples - kTapFrameOffset;
}

/// Beats of one LFO note division label.
[[nodiscard]] double noteDivisionBeats(const std::size_t index) noexcept {
    const auto values = flangerParameters[kNoteDivision].choiceValues;
    return values[std::min(index, values.size() - 1)];
}

/// Label index of one projection value of the note division.
[[nodiscard]] std::size_t noteDivisionIndex(const double value) noexcept {
    const auto choices = flangerParameters[kNoteDivision].choiceCount;
    return static_cast<std::size_t>(
        std::clamp<long>(std::lround(value), 0, static_cast<long>(choices) - 1));
}

}  // namespace

void FlangerProcessor::prepare(const double value, const int) {
    sampleRate = std::max(1.0, value);
    tail = static_cast<int>(std::ceil(kTailSeconds * sampleRate));
    rateHz.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    delayMs.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    depth.prepare(sampleRate, ParameterSmoother::Domain::linear);
    feedback.prepare(sampleRate, ParameterSmoother::Domain::linear);
    stereoPhaseDegrees.prepare(sampleRate, ParameterSmoother::Domain::linear);
    mix.prepare(sampleRate, ParameterSmoother::Domain::linear);
    lfo.prepare(sampleRate);
    tapFade.prepare(sampleRate, kSnapCrossfadeSeconds);
    output.prepare(sampleRate);
    line.prepare(static_cast<int>(std::ceil(kLineMilliseconds * 0.001 * sampleRate)));
    for (auto& blocker : dcBlockers) blocker.prepare(sampleRate);
    std::array<double, kMaximumInternalParameters> defaults{};
    for (std::size_t index = 0; index < flangerParameters.size(); ++index)
        defaults[index] = flangerParameters[index].defaultValue;
    setParameterValues(std::span<const double>(defaults.data(), flangerParameters.size()), ~0U);
    reset();
}

void FlangerProcessor::setParameterValues(const std::span<const double> values,
                                          const std::uint32_t immediateMask) noexcept {
    if (values.size() < flangerParameters.size()) return;
    const auto apply = [&](ParameterSmoother& smoother, const std::size_t index) {
        if (isImmediate(immediateMask, index))
            smoother.snapTo(values[index]);
        else
            smoother.setTarget(values[index]);
    };
    apply(rateHz, kRateHz);
    apply(delayMs, kDelayMs);
    apply(depth, kDepth);
    apply(feedback, kFeedback);
    apply(stereoPhaseDegrees, kStereoPhaseDegrees);
    apply(mix, kMix);
    output.setTarget(values[kOutputDb], isImmediate(immediateMask, kOutputDb));
    syncTarget = values[kSync] >= 0.5;
    divisionTarget = noteDivisionIndex(values[kNoteDivision]);
}

void FlangerProcessor::beginSegment(const EffectTransport& transport, const int samples) noexcept {
    rateHz.advance(samples);
    delayMs.advance(samples);
    depth.advance(samples);
    feedback.advance(samples);
    stereoPhaseDegrees.advance(samples);
    mix.advance(samples);
    output.beginSegment(samples);
    logBaseMs.moveTo(std::log(delayMs.value()), samples);
    depthAmount.moveTo(kModulationOctaves * depth.value() * 0.01, samples);
    feedbackAmount.moveTo(feedback.value() * 0.01, samples);
    mixAmount.moveTo(mix.value() * 0.01, samples);
    lfo.setTargets(syncTarget, noteDivisionBeats(divisionTarget), rateHz.value(),
                   stereoPhaseDegrees.value());
    lfo.advanceControlGrid(transport);
    if (!lfoInitialized) {
        lfoInitialized = true;
        tapFade.snapTo(1.0);
    } else if (lfo.snapped()) {
        switchTap();
    }
}

void FlangerProcessor::switchTap() noexcept {
    // A running crossfade keeps its dominant tap as the source of the next one.
    if (tapFade.value() >= 0.5) outgoingSamples = tapSamples;
    tapFade.snapTo(0.0);
    tapFade.setGoal(1.0);
}

void FlangerProcessor::process(const InternalEffectBlock& block) noexcept {
    if (block.numSamples <= 0 || block.output == nullptr) return;
    const auto channelCount = std::min(2, block.outputChannelCount);
    if (channelCount <= 0) return;
    auto offset = 0;
    auto phase = block.controlPhase;
    while (offset < block.numSamples) {
        const auto segment = std::min(block.numSamples - offset, kControlGridSamples - phase);
        if (phase == 0) beginSegment(block.transport, kControlGridSamples);
        const auto* const inputLeftSource = block.inputChannelCount > 0 ? block.input[0] : nullptr;
        const auto* const inputRightSource =
            block.inputChannelCount > 1 ? block.input[1] : inputLeftSource;
        const auto* const dryLeftSource =
            block.inputChannelCount > 0 ? block.delayedDry[0] : nullptr;
        const auto* const dryRightSource =
            block.inputChannelCount > 1 ? block.delayedDry[1] : dryLeftSource;
        for (auto sample = 0; sample < segment; ++sample) {
            const auto index = offset + sample;
            const auto amount = tapFade.advance(1);
            const auto baseMs = std::exp(logBaseMs.next());
            const auto sweep = depthAmount.next();
            const auto feedbackGain = feedbackAmount.next();
            const auto wetAmount = mixAmount.next();
            const auto trim = output.next();
            const auto inputLeft =
                inputLeftSource != nullptr ? static_cast<double>(inputLeftSource[index]) : 0.0;
            const auto inputRight =
                inputRightSource != nullptr ? static_cast<double>(inputRightSource[index]) : 0.0;
            const auto dryLeft =
                dryLeftSource != nullptr ? static_cast<double>(dryLeftSource[index]) : 0.0;
            const auto dryRight =
                dryRightSource != nullptr ? static_cast<double>(dryRightSource[index]) : 0.0;
            const std::array<double, 2> input{inputLeft, inputRight};
            auto tapped = std::array<double, 2>{};
            auto returned = std::array<double, 2>{};
            for (auto channel = 0; channel < 2; ++channel) {
                const auto position = static_cast<std::size_t>(channel);
                const auto distance = std::clamp(baseMs * std::exp2(sweep * lfo.value(channel)),
                                                 kMinimumDelayMs, kMaximumDelayMs) *
                                      0.001 * sampleRate;
                tapSamples[position] = distance;
                const auto live = static_cast<double>(line.read(channel, tapDistance(distance)));
                auto tap = live;
                if (amount < 1.0) {
                    const auto outgoing = static_cast<double>(
                        line.read(channel, tapDistance(outgoingSamples[position])));
                    tap = outgoing + (live - outgoing) * amount;
                }
                tapped[position] = tap;
                returned[position] =
                    input[position] +
                    softLimit(dcBlockers[position].process(tap), kLoopCeiling) * feedbackGain;
            }
            lfo.advanceFrame();
            line.write(static_cast<float>(returned[0]), static_cast<float>(returned[1]));
            if (block.output[0] != nullptr)
                block.output[0][index] =
                    static_cast<float>((dryLeft + (tapped[0] - dryLeft) * wetAmount) * trim);
            if (channelCount > 1 && block.output[1] != nullptr)
                block.output[1][index] =
                    static_cast<float>((dryRight + (tapped[1] - dryRight) * wetAmount) * trim);
        }
        offset += segment;
        phase = (phase + segment) % kControlGridSamples;
    }
}

void FlangerProcessor::advanceSilence(const int numSamples) noexcept {
    if (numSamples <= 0) return;
    rateHz.advance(numSamples);
    delayMs.advance(numSamples);
    depth.advance(numSamples);
    feedback.advance(numSamples);
    stereoPhaseDegrees.advance(numSamples);
    mix.advance(numSamples);
    output.advanceSilence(numSamples);
    logBaseMs.snapTo(std::log(delayMs.value()));
    depthAmount.snapTo(kModulationOctaves * depth.value() * 0.01);
    feedbackAmount.snapTo(feedback.value() * 0.01);
    mixAmount.snapTo(mix.value() * 0.01);
    lfo.advanceSilence(numSamples);
    tapFade.snapTo(1.0);
    outgoingSamples = tapSamples;
    for (auto& blocker : dcBlockers) blocker.reset();
    line.clear();
}

void FlangerProcessor::reset() noexcept {
    rateHz.snapToTarget();
    delayMs.snapToTarget();
    depth.snapToTarget();
    feedback.snapToTarget();
    stereoPhaseDegrees.snapToTarget();
    mix.snapToTarget();
    output.snapToTarget();
    logBaseMs.snapTo(std::log(delayMs.value()));
    depthAmount.snapTo(kModulationOctaves * depth.value() * 0.01);
    feedbackAmount.snapTo(feedback.value() * 0.01);
    mixAmount.snapTo(mix.value() * 0.01);
    lfo.reset();
    tapFade.snapTo(1.0);
    tapSamples = {0.0, 0.0};
    outgoingSamples = tapSamples;
    lfoInitialized = false;
    for (auto& blocker : dcBlockers) blocker.reset();
    line.clear();
}

}  // namespace riffra::effects
