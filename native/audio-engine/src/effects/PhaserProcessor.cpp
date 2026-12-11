#include "PhaserProcessor.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <numbers>

namespace riffra::effects {
namespace {

inline constexpr std::size_t kStages = catalogIndex(phaserParameters, "stages");
inline constexpr std::size_t kSync = catalogIndex(phaserParameters, "sync");
inline constexpr std::size_t kRateHz = catalogIndex(phaserParameters, "rate_hz");
inline constexpr std::size_t kNoteDivision = catalogIndex(phaserParameters, "note_division");
inline constexpr std::size_t kDepth = catalogIndex(phaserParameters, "depth");
inline constexpr std::size_t kCenterHz = catalogIndex(phaserParameters, "center_hz");
inline constexpr std::size_t kFeedback = catalogIndex(phaserParameters, "feedback");
inline constexpr std::size_t kStereoPhaseDegrees =
    catalogIndex(phaserParameters, "stereo_phase_deg");
inline constexpr std::size_t kMix = catalogIndex(phaserParameters, "mix");
inline constexpr std::size_t kOutputDb = catalogIndex(phaserParameters, "output_db");

/// Sweep of the full modulation depth, in octaves.
constexpr double kSweepOctaves = 2.5;
/// Lowest and highest all pass centre the sweep reaches, in Hz.
constexpr double kMinimumSweepHz = 40.0;
constexpr double kMaximumSweepHz = 18'000.0;
/// Length of the logarithmic centre ramp a snap starts, in seconds.
constexpr double kSnapRampSeconds = 0.005;
/// Ceiling the feedback loop saturates at.
constexpr double kLoopCeiling = 4.0;
/// Tail the effect keeps producing signal for, in seconds.
constexpr double kTailSeconds = 0.3;

/// Stage count of one projection value of the stage parameter.
[[nodiscard]] std::size_t stageCount(const double value) noexcept {
    const auto values = phaserParameters[kStages].choiceValues;
    const auto index =
        std::clamp<long>(std::lround(value), 0, static_cast<long>(values.size()) - 1);
    return static_cast<std::size_t>(std::llround(values[static_cast<std::size_t>(index)]));
}

/// Beats of one LFO note division label.
[[nodiscard]] double noteDivisionBeats(const std::size_t index) noexcept {
    const auto values = phaserParameters[kNoteDivision].choiceValues;
    return values[std::min(index, values.size() - 1)];
}

/// Label index of one projection value of the note division.
[[nodiscard]] std::size_t noteDivisionIndex(const double value) noexcept {
    const auto choices = phaserParameters[kNoteDivision].choiceCount;
    return static_cast<std::size_t>(
        std::clamp<long>(std::lround(value), 0, static_cast<long>(choices) - 1));
}

}  // namespace

void PhaserProcessor::prepare(const double value, const int) {
    sampleRate = std::max(1.0, value);
    tail = static_cast<int>(std::ceil(kTailSeconds * sampleRate));
    rampLength = std::max(1, static_cast<int>(std::lround(kSnapRampSeconds * sampleRate)));
    logMinimumHz = std::log(kMinimumSweepHz);
    logMaximumHz = std::log(std::min(kMaximumSweepHz, 0.45 * sampleRate));
    rateHz.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    centerHz.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    depth.prepare(sampleRate, ParameterSmoother::Domain::linear);
    feedback.prepare(sampleRate, ParameterSmoother::Domain::linear);
    stereoPhaseDegrees.prepare(sampleRate, ParameterSmoother::Domain::linear);
    mix.prepare(sampleRate, ParameterSmoother::Domain::linear);
    lfo.prepare(sampleRate);
    stageFade.prepare(sampleRate);
    output.prepare(sampleRate);
    std::array<double, kMaximumInternalParameters> defaults{};
    for (std::size_t index = 0; index < phaserParameters.size(); ++index)
        defaults[index] = phaserParameters[index].defaultValue;
    setParameterValues(std::span<const double>(defaults.data(), phaserParameters.size()), ~0U);
    reset();
}

void PhaserProcessor::setParameterValues(const std::span<const double> values,
                                         const std::uint32_t immediateMask) noexcept {
    if (values.size() < phaserParameters.size()) return;
    const auto apply = [&](ParameterSmoother& smoother, const std::size_t index) {
        if (isImmediate(immediateMask, index))
            smoother.snapTo(values[index]);
        else
            smoother.setTarget(values[index]);
    };
    apply(rateHz, kRateHz);
    apply(centerHz, kCenterHz);
    apply(depth, kDepth);
    apply(feedback, kFeedback);
    apply(stereoPhaseDegrees, kStereoPhaseDegrees);
    apply(mix, kMix);
    output.setTarget(values[kOutputDb], isImmediate(immediateMask, kOutputDb));
    stageTarget = stageCount(values[kStages]);
    syncTarget = values[kSync] >= 0.5;
    divisionTarget = noteDivisionIndex(values[kNoteDivision]);
}

void PhaserProcessor::beginSegment(const EffectTransport& transport, const int samples) noexcept {
    adoptStages(stageTarget);
    rateHz.advance(samples);
    centerHz.advance(samples);
    depth.advance(samples);
    feedback.advance(samples);
    stereoPhaseDegrees.advance(samples);
    mix.advance(samples);
    output.beginSegment(samples);
    logCenter.moveTo(std::log(centerHz.value()), samples);
    sweepAmount.moveTo(kSweepOctaves * depth.value() * 0.01, samples);
    feedbackAmount.moveTo(feedback.value() * 0.01, samples);
    mixAmount.moveTo(mix.value() * 0.01, samples);
    lfo.setTargets(syncTarget, noteDivisionBeats(divisionTarget), rateHz.value(),
                   stereoPhaseDegrees.value());
    lfo.advanceControlGrid(transport);
    if (!lfoInitialized) {
        lfoInitialized = true;
        rampRemaining = {0, 0};
    } else if (lfo.snapped()) {
        for (std::size_t channel = 0; channel < rampStart.size(); ++channel) {
            rampStart[channel] = logFrequency[channel];
            rampRemaining[channel] = rampLength;
        }
    }
}

void PhaserProcessor::adoptStages(const std::size_t stages) noexcept {
    if (stages == activeStages) return;
    if (stageFade.value() < 0.5) activeStages = outgoingStages;
    outgoingStages = activeStages;
    activeStages = stages;
    stageFade.snapTo(0.0);
    stageFade.setGoal(1.0);
}

void PhaserProcessor::process(const InternalEffectBlock& block) noexcept {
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
            const auto stageAmount = stageFade.advance(1);
            const auto feedbackGain = feedbackAmount.next();
            const auto wetAmount = mixAmount.next();
            const auto logCenterHz = logCenter.next();
            const auto sweep = sweepAmount.next();
            const auto trim = output.next();
            const auto dryLeft =
                dryLeftSource != nullptr ? static_cast<double>(dryLeftSource[index]) : 0.0;
            const auto dryRight =
                dryRightSource != nullptr ? static_cast<double>(dryRightSource[index]) : 0.0;
            const auto inputLeft =
                inputLeftSource != nullptr ? static_cast<double>(inputLeftSource[index]) : 0.0;
            const auto inputRight =
                inputRightSource != nullptr ? static_cast<double>(inputRightSource[index]) : 0.0;
            const std::array<double, 2> input{inputLeft, inputRight};
            auto tapped = std::array<double, 2>{};
            for (auto channel = 0; channel < 2; ++channel) {
                const auto sweepValue = lfo.value(channel);
                const auto logLive =
                    std::clamp(logCenterHz + sweep * sweepValue * std::numbers::ln2, logMinimumHz,
                               logMaximumHz);
                auto logOutput = logLive;
                if (rampRemaining[channel] > 0) {
                    const auto blend = 1.0 - static_cast<double>(rampRemaining[channel]) /
                                                 static_cast<double>(rampLength);
                    logOutput = rampStart[channel] + (logLive - rampStart[channel]) * blend;
                    --rampRemaining[channel];
                }
                logFrequency[channel] = logOutput;
                const auto coefficient = onePoleAllpassCoefficient(std::exp(logOutput), sampleRate);
                for (auto& stage : allpasses[static_cast<std::size_t>(channel)])
                    stage.setCoefficient(coefficient);
                auto value = input[static_cast<std::size_t>(channel)] +
                             feedbackInput[static_cast<std::size_t>(channel)];
                auto activeTap = 0.0;
                auto outgoingTap = 0.0;
                for (std::size_t stage = 0; stage < kMaximumPhaserStages; ++stage) {
                    value = allpasses[static_cast<std::size_t>(channel)][stage].process(value);
                    if (stage + 1 == activeStages) activeTap = value;
                    if (stage + 1 == outgoingStages) outgoingTap = value;
                }
                const auto tap = outgoingTap + (activeTap - outgoingTap) * stageAmount;
                tapped[static_cast<std::size_t>(channel)] = tap;
                feedbackInput[static_cast<std::size_t>(channel)] =
                    softLimit(tap, kLoopCeiling) * feedbackGain;
            }
            lfo.advanceFrame();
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

void PhaserProcessor::advanceSilence(const int numSamples) noexcept {
    if (numSamples <= 0) return;
    rateHz.advance(numSamples);
    centerHz.advance(numSamples);
    depth.advance(numSamples);
    feedback.advance(numSamples);
    stereoPhaseDegrees.advance(numSamples);
    mix.advance(numSamples);
    output.advanceSilence(numSamples);
    logCenter.snapTo(std::log(centerHz.value()));
    sweepAmount.snapTo(kSweepOctaves * depth.value() * 0.01);
    feedbackAmount.snapTo(feedback.value() * 0.01);
    mixAmount.snapTo(mix.value() * 0.01);
    lfo.advanceSilence(numSamples);
    stageFade.snapTo(1.0);
    outgoingStages = activeStages;
    rampRemaining = {0, 0};
    feedbackInput = {0.0, 0.0};
    for (auto& channel : allpasses)
        for (auto& stage : channel) stage.reset();
}

void PhaserProcessor::reset() noexcept {
    rateHz.snapToTarget();
    centerHz.snapToTarget();
    depth.snapToTarget();
    feedback.snapToTarget();
    stereoPhaseDegrees.snapToTarget();
    mix.snapToTarget();
    output.snapToTarget();
    logCenter.snapTo(std::log(centerHz.value()));
    sweepAmount.snapTo(kSweepOctaves * depth.value() * 0.01);
    feedbackAmount.snapTo(feedback.value() * 0.01);
    mixAmount.snapTo(mix.value() * 0.01);
    lfo.reset();
    stageFade.snapTo(1.0);
    activeStages = stageTarget;
    outgoingStages = stageTarget;
    logFrequency = {0.0, 0.0};
    rampStart = logFrequency;
    rampRemaining = {0, 0};
    feedbackInput = {0.0, 0.0};
    lfoInitialized = false;
    for (auto& channel : allpasses)
        for (auto& stage : channel) stage.reset();
}

}  // namespace riffra::effects
