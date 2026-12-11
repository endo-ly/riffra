#include "TransientShaperProcessor.h"

#include <algorithm>
#include <array>
#include <cmath>

namespace riffra::effects {
namespace {

/// Window that holds the peak of the lowest supported note between its zero
/// crossings; one period of the rectified signal at 50 Hz is 10 ms.
constexpr double kDetectionWindowSeconds = 0.012;
/// Attack time of the fast envelope, and release time both attack envelopes
/// share so their difference only follows the attack of a sound.
constexpr double kAttackFastSeconds = 0.001;
constexpr double kAttackReleaseSeconds = 0.020;
/// Attack time both sustain envelopes share, and release time of the short one.
constexpr double kSustainAttackSeconds = 0.005;
constexpr double kSustainFastReleaseSeconds = 0.035;
/// Slowing of the detector gain, in seconds.
constexpr double kGainSmoothingSeconds = 0.0005;
/// Level at which a detector reading counts as silence.
constexpr double kLevelFloorDb = -100.0;
/// Maximum gain one pair may contribute.
constexpr double kMaximumDeltaGainDb = 18.0;
/// Conversion from an envelope difference in dB to the pair gain scale.
constexpr double kDeltaScale = 1.5;
/// Limits of the summed gain.
constexpr double kMinimumGainDb = -24.0;
constexpr double kMaximumGainDb = 24.0;
/// Boost gate knee of the sustain pair, in dBFS.
constexpr double kBoostGateFloorDb = -70.0;
constexpr double kBoostGateWidthDb = 15.0;
/// Cut gate knee of the sustain pair, in dBFS.
constexpr double kCutGateFloorDb = -75.0;
constexpr double kCutGateWidthDb = 5.0;
/// Longest span the skipped silence follows the detector before the gain law
/// necessarily rests at unity.
constexpr double kAdvanceSilenceHorizonSeconds = 0.5;
/// Step of the gain law while skipping silence. The envelope differences that
/// drive it move over tens of milliseconds, so one control grid keeps the
/// skipped state within floating-point noise of the rendered one.
constexpr int kAdvanceSilenceChunk = 32;

inline constexpr std::size_t kAttack = catalogIndex(transientShaperParameters, "attack");
inline constexpr std::size_t kSustain = catalogIndex(transientShaperParameters, "sustain");
inline constexpr std::size_t kAttackSpeedMs =
    catalogIndex(transientShaperParameters, "attack_speed_ms");
inline constexpr std::size_t kSustainReleaseMs =
    catalogIndex(transientShaperParameters, "sustain_release_ms");
inline constexpr std::size_t kMix = catalogIndex(transientShaperParameters, "mix");
inline constexpr std::size_t kOutputDb = catalogIndex(transientShaperParameters, "output_db");

[[nodiscard]] double levelToDecibels(const double level) noexcept {
    return std::max(kLevelFloorDb, gainToDecibels(level));
}

}  // namespace

void TransientShaperProcessor::PeakHold::prepare(const int windowSamples) {
    window = std::max(1, windowSamples);
    recent.assign(static_cast<std::size_t>(window), 0.0);
    queue.assign(static_cast<std::size_t>(window), 0);
    reset();
}

void TransientShaperProcessor::PeakHold::reset() noexcept {
    std::fill(recent.begin(), recent.end(), 0.0);
    written = 0;
    head = 0;
    size = 0;
}

double TransientShaperProcessor::PeakHold::process(const double input) noexcept {
    const auto index = written++;
    recent[static_cast<std::size_t>(index % window)] = input;
    while (size > 0) {
        const auto front = queue[static_cast<std::size_t>(head)];
        if (front > index - window) break;
        head = head + 1 == window ? 0 : head + 1;
        --size;
    }
    while (size > 0) {
        const auto last = (head + size - 1) % window;
        if (recent[static_cast<std::size_t>(queue[static_cast<std::size_t>(last)] % window)] >
            input)
            break;
        --size;
    }
    queue[static_cast<std::size_t>((head + size) % window)] = index;
    ++size;
    return recent[static_cast<std::size_t>(queue[static_cast<std::size_t>(head)] % window)];
}

void TransientShaperProcessor::prepare(const double value, const int) {
    sampleRate = std::max(1.0, value);
    gainExponent = -1.0 / (kGainSmoothingSeconds * sampleRate);
    gainCoefficient = std::exp(gainExponent);
    hold.prepare(static_cast<int>(std::lround(kDetectionWindowSeconds * sampleRate)));
    attack.prepare(sampleRate, ParameterSmoother::Domain::linear);
    sustain.prepare(sampleRate, ParameterSmoother::Domain::linear);
    attackSpeed.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    sustainRelease.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    mix.prepare(sampleRate, ParameterSmoother::Domain::linear);
    mixAmount.snapTo(1.0);
    output.prepare(sampleRate);
    attackFast.prepare(sampleRate, kAttackFastSeconds, kAttackReleaseSeconds);
    attackReference.prepare(sampleRate,
                            transientShaperParameters[kAttackSpeedMs].defaultValue * 0.001,
                            kAttackReleaseSeconds);
    sustainSlow.prepare(sampleRate, kSustainAttackSeconds,
                        transientShaperParameters[kSustainReleaseMs].defaultValue * 0.001);
    sustainFast.prepare(sampleRate, kSustainAttackSeconds, kSustainFastReleaseSeconds);
    std::array<double, kMaximumInternalParameters> defaults{};
    for (std::size_t index = 0; index < transientShaperParameters.size(); ++index)
        defaults[index] = transientShaperParameters[index].defaultValue;
    setParameterValues(std::span<const double>(defaults.data(), transientShaperParameters.size()),
                       ~0U);
    reset();
}

void TransientShaperProcessor::setParameterValues(const std::span<const double> values,
                                                  const std::uint32_t immediateMask) noexcept {
    if (values.size() < transientShaperParameters.size()) return;
    const auto apply = [&](ParameterSmoother& smoother, const std::size_t index) {
        if (isImmediate(immediateMask, index))
            smoother.snapTo(values[index]);
        else
            smoother.setTarget(values[index]);
    };
    apply(attack, kAttack);
    apply(sustain, kSustain);
    apply(attackSpeed, kAttackSpeedMs);
    apply(sustainRelease, kSustainReleaseMs);
    apply(mix, kMix);
    output.setTarget(values[kOutputDb], isImmediate(immediateMask, kOutputDb));
}

void TransientShaperProcessor::updateEnvelopeTimes() noexcept {
    attackReference.setTimeConstants(attackSpeed.value() * 0.001, kAttackReleaseSeconds);
    sustainSlow.setTimeConstants(kSustainAttackSeconds, sustainRelease.value() * 0.001);
}

void TransientShaperProcessor::beginSegment(const int samples) noexcept {
    attack.advance(samples);
    sustain.advance(samples);
    attackSpeed.advance(samples);
    sustainRelease.advance(samples);
    mix.advance(samples);
    updateEnvelopeTimes();
    mixAmount.moveTo(std::clamp(mix.value() * 0.01, 0.0, 1.0), samples);
    output.beginSegment(samples);
}

double TransientShaperProcessor::gainTargetDb(const double attackLevel, const double referenceLevel,
                                              const double sustainSlowLevel,
                                              const double sustainFastLevel) const noexcept {
    const auto attackDb = levelToDecibels(attackLevel);
    const auto referenceDb = levelToDecibels(referenceLevel);
    const auto sustainSlowDb = levelToDecibels(sustainSlowLevel);
    const auto sustainFastDb = levelToDecibels(sustainFastLevel);
    const auto deltaAttack = std::max(0.0, attackDb - referenceDb);
    const auto deltaSustain = std::max(0.0, sustainSlowDb - sustainFastDb);
    const auto attackGain =
        (attack.value() * 0.01) * std::min(deltaAttack * kDeltaScale, kMaximumDeltaGainDb);
    const auto sustainAmount = sustain.value() * 0.01;
    auto gate = 0.0;
    if (sustainAmount > 0.0)
        gate = std::clamp((sustainFastDb - kBoostGateFloorDb) / kBoostGateWidthDb, 0.0, 1.0);
    else if (sustainAmount < 0.0)
        gate = std::clamp((sustainFastDb - kCutGateFloorDb) / kCutGateWidthDb, 0.0, 1.0);
    const auto sustainGain =
        sustainAmount * std::min(deltaSustain * kDeltaScale, kMaximumDeltaGainDb) * gate;
    return std::clamp(attackGain + sustainGain, kMinimumGainDb, kMaximumGainDb);
}

void TransientShaperProcessor::followDetector(const double level) noexcept {
    const auto fast = attackFast.process(level);
    const auto reference = attackReference.process(level);
    const auto slow = sustainSlow.process(level);
    const auto fastSustain = sustainFast.process(level);
    const auto target = gainTargetDb(fast, reference, slow, fastSustain);
    gainDb = target + (gainDb - target) * gainCoefficient;
}

void TransientShaperProcessor::decayEnvelopes(const int samples) noexcept {
    attackFast.advanceSilence(samples);
    attackReference.advanceSilence(samples);
    sustainSlow.advanceSilence(samples);
    sustainFast.advanceSilence(samples);
}

void TransientShaperProcessor::process(const InternalEffectBlock& block) noexcept {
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
            auto source = std::array<double, 2>{};
            auto dry = std::array<double, 2>{};
            for (auto channel = 0; channel < 2; ++channel) {
                if (block.inputChannelCount > 0) {
                    const auto* const input =
                        block.input[std::min(channel, block.inputChannelCount - 1)];
                    if (input != nullptr) source[channel] = input[index];
                }
                if (block.delayedDry != nullptr) {
                    const auto* const delayed = block.delayedDry[channel];
                    if (delayed != nullptr) dry[channel] = delayed[index];
                }
            }
            followDetector(hold.process(std::max(std::abs(source[0]), std::abs(source[1]))));
            const auto gain = decibelsToGain(gainDb);
            const auto wet = mixAmount.next();
            const auto trim = output.next();
            for (auto channel = 0; channel < channelCount; ++channel) {
                auto* const destination = block.output[channel];
                if (destination == nullptr) continue;
                const auto blended = dry[channel] + (source[channel] * gain - dry[channel]) * wet;
                destination[index] = static_cast<float>(blended * trim);
            }
        }
        offset += segment;
        phase = (phase + segment) % kControlGridSamples;
    }
}

void TransientShaperProcessor::advanceSilence(const int numSamples) noexcept {
    if (numSamples <= 0) return;
    attack.advance(numSamples);
    sustain.advance(numSamples);
    attackSpeed.advance(numSamples);
    sustainRelease.advance(numSamples);
    mix.advance(numSamples);
    updateEnvelopeTimes();
    mixAmount.snapTo(std::clamp(mix.value() * 0.01, 0.0, 1.0));
    output.advanceSilence(numSamples);
    const auto replay = std::min(numSamples, hold.windowSamples());
    for (auto index = 0; index < replay; ++index) followDetector(hold.process(0.0));
    if (numSamples <= replay) return;
    hold.reset();
    auto remaining = numSamples - replay;
    const auto horizon = std::min(
        remaining, static_cast<int>(std::ceil(kAdvanceSilenceHorizonSeconds * sampleRate)));
    auto elapsed = 0;
    while (elapsed < horizon) {
        const auto chunk = std::min(kAdvanceSilenceChunk, horizon - elapsed);
        const auto startTarget = gainTargetDb(attackFast.value(), attackReference.value(),
                                              sustainSlow.value(), sustainFast.value());
        decayEnvelopes(chunk);
        const auto endTarget = gainTargetDb(attackFast.value(), attackReference.value(),
                                            sustainSlow.value(), sustainFast.value());
        // The gain follows a first-order smoother whose target moves linearly
        // across the chunk; the closed form keeps its state equal to rendering
        // the same samples one by one.
        const auto decay = std::exp(gainExponent * static_cast<double>(chunk));
        const auto step = (endTarget - startTarget) / static_cast<double>(chunk);
        const auto sequence = startTarget + step;
        const auto residual =
            decay * (gainDb - sequence) - step * (1.0 - decay) / (1.0 - gainCoefficient);
        gainDb = endTarget + step + residual;
        elapsed += chunk;
    }
    remaining -= horizon;
    if (remaining > 0) {
        gainDb *= std::exp(gainExponent * static_cast<double>(remaining));
        decayEnvelopes(remaining);
    }
}

void TransientShaperProcessor::reset() noexcept {
    attack.snapToTarget();
    sustain.snapToTarget();
    attackSpeed.snapToTarget();
    sustainRelease.snapToTarget();
    mix.snapToTarget();
    updateEnvelopeTimes();
    mixAmount.snapTo(std::clamp(mix.value() * 0.01, 0.0, 1.0));
    output.snapToTarget();
    hold.reset();
    attackFast.reset();
    attackReference.reset();
    sustainSlow.reset();
    sustainFast.reset();
    gainDb = 0.0;
}

}  // namespace riffra::effects
