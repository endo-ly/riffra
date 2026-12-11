#include "DelayProcessor.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>

namespace riffra::effects {
namespace {

inline constexpr std::size_t kRouting = catalogIndex(delayParameters, "routing");
inline constexpr std::size_t kSync = catalogIndex(delayParameters, "sync");
inline constexpr std::size_t kNoteDivision = catalogIndex(delayParameters, "note_division");
inline constexpr std::size_t kTimeMs = catalogIndex(delayParameters, "time_ms");
inline constexpr std::size_t kStereoOffsetMs = catalogIndex(delayParameters, "stereo_offset_ms");
inline constexpr std::size_t kFeedback = catalogIndex(delayParameters, "feedback");
inline constexpr std::size_t kHighPassHz = catalogIndex(delayParameters, "hp_hz");
inline constexpr std::size_t kLowPassHz = catalogIndex(delayParameters, "lp_hz");
inline constexpr std::size_t kDucking = catalogIndex(delayParameters, "ducking");
inline constexpr std::size_t kMix = catalogIndex(delayParameters, "mix");
inline constexpr std::size_t kOutputDb = catalogIndex(delayParameters, "output_db");

/// Range the effective delay time is clamped into, in seconds.
constexpr double kMinimumDelaySeconds = 0.001;
constexpr double kMaximumDelaySeconds = 4.0;
/// Time constant of the delay time and the stereo offset.
constexpr double kDelaySmoothingSeconds = 0.02;
/// Length of the tap and routing crossfades.
constexpr double kSwitchCrossfadeSeconds = 0.02;
/// Window of the dry-linked ducking detector.
constexpr double kDuckingAttackSeconds = 0.005;
constexpr double kDuckingReleaseSeconds = 0.150;
/// Dry level at which ducking starts and the attenuation it reaches there.
constexpr double kDuckingThresholdDb = -36.0;
constexpr double kDuckingDepthDb = 24.0;
/// Ceiling the feedback loop saturates at.
constexpr double kLoopCeiling = 4.0;
/// Tail the line keeps producing signal for, in seconds.
constexpr double kTailSeconds = 2.0;
/// Frames between the tap of a sample and the line read that serves it: the
/// line is read before the frame of the sample is written.
constexpr double kTapFrameOffset = 1.0;

/// Read distance of one tap.
[[nodiscard]] double tapDistance(const double samples) noexcept {
    return samples - kTapFrameOffset;
}

/// Beats of one note division label.
[[nodiscard]] double noteDivisionBeats(const std::size_t index) noexcept {
    const auto values = delayParameters[kNoteDivision].choiceValues;
    return values[std::min(index, values.size() - 1)];
}

/// Label index of one projection value of the note division.
[[nodiscard]] std::size_t noteDivisionIndex(const double value) noexcept {
    const auto choices = delayParameters[kNoteDivision].choiceCount;
    return static_cast<std::size_t>(
        std::clamp<long>(std::lround(value), 0, static_cast<long>(choices) - 1));
}

}  // namespace

void DelayProcessor::prepare(const double value, const int) {
    sampleRate = std::max(1.0, value);
    tail = static_cast<int>(std::ceil(kTailSeconds * sampleRate));
    timeMs.prepare(sampleRate, ParameterSmoother::Domain::logarithmic, kDelaySmoothingSeconds);
    stereoOffsetMs.prepare(sampleRate, ParameterSmoother::Domain::linear, kDelaySmoothingSeconds);
    syncedSeconds.prepare(sampleRate, ParameterSmoother::Domain::linear, kDelaySmoothingSeconds);
    feedback.prepare(sampleRate, ParameterSmoother::Domain::linear);
    highPassHz.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    lowPassHz.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    ducking.prepare(sampleRate, ParameterSmoother::Domain::linear);
    mix.prepare(sampleRate, ParameterSmoother::Domain::linear);
    output.prepare(sampleRate);
    routing.prepare(sampleRate, kSwitchCrossfadeSeconds);
    tapFade.prepare(sampleRate, kSwitchCrossfadeSeconds);
    highPass.prepare();
    lowPass.prepare();
    duckingEnvelope.prepare(sampleRate, kDuckingAttackSeconds, kDuckingReleaseSeconds);
    line.prepare(static_cast<int>(std::ceil(kMaximumDelaySeconds * sampleRate)));
    std::array<double, kMaximumInternalParameters> defaults{};
    for (std::size_t index = 0; index < delayParameters.size(); ++index)
        defaults[index] = delayParameters[index].defaultValue;
    setParameterValues(std::span<const double>(defaults.data(), delayParameters.size()), ~0U);
    reset();
}

void DelayProcessor::setParameterValues(const std::span<const double> values,
                                        const std::uint32_t immediateMask) noexcept {
    if (values.size() < delayParameters.size()) return;
    const auto apply = [&](ParameterSmoother& smoother, const std::size_t index) {
        if (isImmediate(immediateMask, index))
            smoother.snapTo(values[index]);
        else
            smoother.setTarget(values[index]);
    };
    apply(timeMs, kTimeMs);
    apply(stereoOffsetMs, kStereoOffsetMs);
    apply(feedback, kFeedback);
    apply(highPassHz, kHighPassHz);
    apply(lowPassHz, kLowPassHz);
    apply(ducking, kDucking);
    apply(mix, kMix);
    output.setTarget(values[kOutputDb], isImmediate(immediateMask, kOutputDb));
    const auto routingGoal = values[kRouting] >= 0.5 ? 1.0 : 0.0;
    if (isImmediate(immediateMask, kRouting))
        routing.snapTo(routingGoal);
    else
        routing.setGoal(routingGoal);
    syncTarget = values[kSync] >= 0.5;
    divisionTarget = noteDivisionIndex(values[kNoteDivision]);
}

void DelayProcessor::beginSegment(const EffectTransport& transport, const int samples) noexcept {
    const auto sync = syncTarget;
    const auto division = divisionTarget;
    // A note division only defines the delay time while the effect follows the
    // transport, so it is not a switch of its own in free time mode.
    const auto switched =
        tapInitialized && (sync != syncActive || (sync && division != divisionActive));
    syncActive = sync;
    divisionActive = division;

    timeMs.advance(samples);
    stereoOffsetMs.advance(samples);
    feedback.advance(samples);
    highPassHz.advance(samples);
    lowPassHz.advance(samples);
    ducking.advance(samples);
    mix.advance(samples);
    output.beginSegment(samples);
    routing.advance(samples);
    routingAmount.moveTo(routing.value(), samples);
    feedbackAmount.moveTo(feedback.value() * 0.01, samples);
    duckingAmount.moveTo(ducking.value() * 0.01, samples);
    mixAmount.moveTo(mix.value() * 0.01, samples);
    highPass.moveTo(makeHighPass(highPassHz.value(), sampleRate, kButterworthQ), samples);
    lowPass.moveTo(makeLowPass(lowPassHz.value(), sampleRate, kButterworthQ), samples);

    const auto bpm = std::max(transport.bpm, 1.0);
    const auto noteSeconds = std::clamp(noteDivisionBeats(division) * 60.0 / bpm,
                                        kMinimumDelaySeconds, kMaximumDelaySeconds);
    if (!tapInitialized || switched)
        syncedSeconds.snapTo(noteSeconds);
    else {
        syncedSeconds.setTarget(noteSeconds);
        syncedSeconds.advance(samples);
    }
    const auto baseSeconds = sync ? syncedSeconds.value() : timeMs.value() * 0.001;
    const auto offsetSeconds = stereoOffsetMs.value() * 0.001;
    const auto leftSeconds = std::clamp(baseSeconds, kMinimumDelaySeconds, kMaximumDelaySeconds);
    const auto rightSeconds =
        std::clamp(baseSeconds + offsetSeconds, kMinimumDelaySeconds, kMaximumDelaySeconds);
    if (!tapInitialized) {
        tapSamples = {leftSeconds * sampleRate, rightSeconds * sampleRate};
        tapRamp[0].snapTo(tapSamples[0]);
        tapRamp[1].snapTo(tapSamples[1]);
        tapFade.snapTo(1.0);
        tapInitialized = true;
    } else if (switched) {
        switchTap(leftSeconds, rightSeconds);
    } else {
        tapSamples = {leftSeconds * sampleRate, rightSeconds * sampleRate};
        tapRamp[0].moveTo(tapSamples[0], samples);
        tapRamp[1].moveTo(tapSamples[1], samples);
    }
}

void DelayProcessor::switchTap(const double leftSeconds, const double rightSeconds) noexcept {
    if (tapFade.value() < 1.0) {
        // A running crossfade keeps only its dominant tap; the other one is
        // dropped in favour of the new delay time.
        if (tapFade.value() < 0.5) {
            tapSamples = outgoingSamples;
            tapRamp[0].snapTo(tapSamples[0]);
            tapRamp[1].snapTo(tapSamples[1]);
        }
        tapFade.snapTo(1.0);
    }
    outgoingSamples = tapSamples;
    tapSamples = {leftSeconds * sampleRate, rightSeconds * sampleRate};
    tapRamp[0].snapTo(tapSamples[0]);
    tapRamp[1].snapTo(tapSamples[1]);
    tapFade.snapTo(0.0);
    tapFade.setGoal(1.0);
}

void DelayProcessor::process(const InternalEffectBlock& block) noexcept {
    if (block.numSamples <= 0 || block.output == nullptr) return;
    const auto channelCount = std::min(2, block.outputChannelCount);
    if (channelCount <= 0) return;
    auto offset = 0;
    auto phase = block.controlPhase;
    while (offset < block.numSamples) {
        const auto segment = std::min(block.numSamples - offset, kControlGridSamples - phase);
        if (phase == 0) beginSegment(block.transport, kControlGridSamples);
        const auto* const leftInput = block.inputChannelCount > 0 ? block.input[0] : nullptr;
        const auto* const rightInput = block.inputChannelCount > 1 ? block.input[1] : leftInput;
        const auto* const leftDry = block.inputChannelCount > 0 ? block.delayedDry[0] : nullptr;
        const auto* const rightDry = block.inputChannelCount > 1 ? block.delayedDry[1] : leftDry;
        for (auto sample = 0; sample < segment; ++sample) {
            const auto index = offset + sample;
            const auto inputLeft =
                leftInput != nullptr ? static_cast<double>(leftInput[index]) : 0.0;
            const auto inputRight =
                rightInput != nullptr ? static_cast<double>(rightInput[index]) : 0.0;
            const auto dryLeft = leftDry != nullptr ? static_cast<double>(leftDry[index]) : 0.0;
            const auto dryRight = rightDry != nullptr ? static_cast<double>(rightDry[index]) : 0.0;

            const auto amount = tapFade.advance(1);
            auto tapLeft = static_cast<double>(line.read(0, tapDistance(tapRamp[0].next())));
            auto tapRight = static_cast<double>(line.read(1, tapDistance(tapRamp[1].next())));
            if (amount < 1.0) {
                const auto outgoingLeft =
                    static_cast<double>(line.read(0, tapDistance(outgoingSamples[0])));
                const auto outgoingRight =
                    static_cast<double>(line.read(1, tapDistance(outgoingSamples[1])));
                tapLeft = outgoingLeft + (tapLeft - outgoingLeft) * amount;
                tapRight = outgoingRight + (tapRight - outgoingRight) * amount;
            }

            const auto detector = std::max(std::abs(dryLeft), std::abs(dryRight));
            const auto level = duckingEnvelope.process(detector);
            const auto excess = std::clamp(
                (gainToDecibels(level) - kDuckingThresholdDb) / -kDuckingThresholdDb, 0.0, 1.0);
            const auto duckGain = decibelsToGain(-kDuckingDepthDb * duckingAmount.next() * excess);

            const auto route = routingAmount.next();
            const auto loopGain = feedbackAmount.next();
            const auto wetAmount = mixAmount.next();
            const auto trim = output.next();
            const auto loopLeft = (1.0 - 0.5 * route) * inputLeft + 0.5 * route * inputRight +
                                  loopGain * ((1.0 - route) * tapLeft + route * tapRight);
            const auto loopRight = (1.0 - route) * inputRight +
                                   loopGain * (route * tapLeft + (1.0 - route) * tapRight);
            highPass.advance();
            lowPass.advance();
            const auto filteredLeft = lowPass.process(highPass.process(loopLeft, 0), 0);
            const auto filteredRight = lowPass.process(highPass.process(loopRight, 1), 1);
            line.write(static_cast<float>(softLimit(filteredLeft, kLoopCeiling)),
                       static_cast<float>(softLimit(filteredRight, kLoopCeiling)));

            if (block.output[0] != nullptr) {
                const auto wet = tapLeft * duckGain;
                block.output[0][index] =
                    static_cast<float>((dryLeft + (wet - dryLeft) * wetAmount) * trim);
            }
            if (channelCount > 1 && block.output[1] != nullptr) {
                const auto wet = tapRight * duckGain;
                block.output[1][index] =
                    static_cast<float>((dryRight + (wet - dryRight) * wetAmount) * trim);
            }
        }
        offset += segment;
        phase = (phase + segment) % kControlGridSamples;
    }
}

void DelayProcessor::advanceSilence(const int numSamples) noexcept {
    if (numSamples <= 0) return;
    timeMs.advance(numSamples);
    stereoOffsetMs.advance(numSamples);
    syncedSeconds.advance(numSamples);
    feedback.advance(numSamples);
    highPassHz.advance(numSamples);
    lowPassHz.advance(numSamples);
    ducking.advance(numSamples);
    mix.advance(numSamples);
    output.advanceSilence(numSamples);
    routing.advance(numSamples);
    routingAmount.snapTo(routing.value());
    feedbackAmount.snapTo(feedback.value() * 0.01);
    duckingAmount.snapTo(ducking.value() * 0.01);
    mixAmount.snapTo(mix.value() * 0.01);
    tapRamp[0].snapToTarget();
    tapRamp[1].snapToTarget();
    tapFade.snapTo(1.0);
    duckingEnvelope.advanceSilence(numSamples);
    highPass.reset();
    lowPass.reset();
    line.clear();
}

void DelayProcessor::reset() noexcept {
    timeMs.snapToTarget();
    stereoOffsetMs.snapToTarget();
    syncedSeconds.snapToTarget();
    feedback.snapToTarget();
    highPassHz.snapToTarget();
    lowPassHz.snapToTarget();
    ducking.snapToTarget();
    mix.snapToTarget();
    output.snapToTarget();
    routing.snapToGoal();
    routingAmount.snapTo(routing.value());
    feedbackAmount.snapTo(feedback.value() * 0.01);
    duckingAmount.snapTo(ducking.value() * 0.01);
    mixAmount.snapTo(mix.value() * 0.01);
    syncActive = syncTarget;
    divisionActive = divisionTarget;
    tapSamples = {0.0, 0.0};
    outgoingSamples = tapSamples;
    tapRamp[0].snapTo(tapSamples[0]);
    tapRamp[1].snapTo(tapSamples[1]);
    tapFade.snapTo(1.0);
    tapInitialized = false;
    duckingEnvelope.reset();
    highPass.reset();
    highPass.snapTo(makeHighPass(highPassHz.value(), sampleRate, kButterworthQ));
    lowPass.reset();
    lowPass.snapTo(makeLowPass(lowPassHz.value(), sampleRate, kButterworthQ));
    line.clear();
}

}  // namespace riffra::effects
