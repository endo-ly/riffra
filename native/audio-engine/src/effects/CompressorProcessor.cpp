#include "CompressorProcessor.h"

#include <algorithm>
#include <array>
#include <cmath>

namespace riffra::effects {
namespace {

/// Window of the RMS detector.
constexpr double kRmsWindowSeconds = 0.005;
/// Level below which a detector reading is treated as silence.
constexpr double kLevelFloor = 1.0e-10;
constexpr double kDecibelFloor = -200.0;
/// Knee width at or below which the compressor uses the hard knee law.
constexpr double kHardKneeDb = 1.0e-6;

inline constexpr std::size_t kDetector = catalogIndex(compressorCleanParameters, "detector");
inline constexpr std::size_t kThresholdDb = catalogIndex(compressorCleanParameters, "threshold_db");
inline constexpr std::size_t kRatio = catalogIndex(compressorCleanParameters, "ratio");
inline constexpr std::size_t kAttackMs = catalogIndex(compressorCleanParameters, "attack_ms");
inline constexpr std::size_t kReleaseMs = catalogIndex(compressorCleanParameters, "release_ms");
inline constexpr std::size_t kKneeDb = catalogIndex(compressorCleanParameters, "knee_db");
inline constexpr std::size_t kSidechainHz = catalogIndex(compressorCleanParameters, "sc_hpf_hz");
inline constexpr std::size_t kMakeupDb = catalogIndex(compressorCleanParameters, "makeup_db");
inline constexpr std::size_t kMix = catalogIndex(compressorCleanParameters, "mix");
inline constexpr std::size_t kOutputDb = catalogIndex(compressorCleanParameters, "output_db");

/// One-pole coefficient reaching 63.2% of a step after `milliseconds`.
[[nodiscard]] double timestepCoefficient(const double milliseconds,
                                         const double sampleRate) noexcept {
    const auto seconds = std::max(milliseconds, 1.0e-4) * 0.001;
    return std::exp(-1.0 / (seconds * sampleRate));
}

[[nodiscard]] double levelToDecibels(const double level) noexcept {
    return level > kLevelFloor ? std::max(kDecibelFloor, gainToDecibels(level)) : kDecibelFloor;
}

}  // namespace

void CompressorProcessor::prepare(const double value, const int) {
    sampleRate = std::max(1.0, value);
    rmsExponent = -1.0 / (kRmsWindowSeconds * sampleRate);
    rmsDecay = std::exp(rmsExponent);
    thresholdDb.prepare(sampleRate, ParameterSmoother::Domain::linear);
    ratio.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    attackMs.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    releaseMs.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    kneeDb.prepare(sampleRate, ParameterSmoother::Domain::linear);
    sidechainHz.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    makeupDb.prepare(sampleRate, ParameterSmoother::Domain::linear);
    mix.prepare(sampleRate, ParameterSmoother::Domain::linear);
    outputDb.prepare(sampleRate, ParameterSmoother::Domain::linear);
    rmsDetector.prepare(sampleRate);
    sidechainFilter.prepare();
    std::array<double, kMaximumInternalParameters> defaults{};
    for (std::size_t index = 0; index < compressorCleanParameters.size(); ++index)
        defaults[index] = compressorCleanParameters[index].defaultValue;
    setParameterValues(std::span<const double>(defaults.data(), compressorCleanParameters.size()),
                       ~0U);
    reset();
}

void CompressorProcessor::setParameterValues(std::span<const double> values,
                                             const std::uint32_t immediateMask) noexcept {
    if (values.size() < compressorCleanParameters.size()) return;
    const auto apply = [&](ParameterSmoother& smoother, const std::size_t index) {
        if (isImmediate(immediateMask, index))
            smoother.snapTo(values[index]);
        else
            smoother.setTarget(values[index]);
    };
    apply(thresholdDb, kThresholdDb);
    apply(ratio, kRatio);
    apply(attackMs, kAttackMs);
    apply(releaseMs, kReleaseMs);
    apply(kneeDb, kKneeDb);
    apply(sidechainHz, kSidechainHz);
    apply(makeupDb, kMakeupDb);
    apply(mix, kMix);
    apply(outputDb, kOutputDb);
    rmsDetector.setGoal(values[kDetector] >= 0.5 ? 1.0 : 0.0);
}

void CompressorProcessor::beginSegment(const int samples) noexcept {
    thresholdDb.advance(samples);
    ratio.advance(samples);
    attackMs.advance(samples);
    releaseMs.advance(samples);
    kneeDb.advance(samples);
    sidechainHz.advance(samples);
    makeupDb.advance(samples);
    mix.advance(samples);
    outputDb.advance(samples);
    rmsDetector.advance(samples);
    curve.thresholdDb = thresholdDb.value();
    curve.ratio = std::max(ratio.value(), 1.0);
    curve.kneeDb = std::max(0.0, kneeDb.value());
    attackCoefficient = timestepCoefficient(attackMs.value(), sampleRate);
    releaseCoefficient = timestepCoefficient(releaseMs.value(), sampleRate);
    sidechainFilter.moveTo(makeHighPass(sidechainHz.value(), sampleRate, kButterworthQ), samples);
    makeupGain.moveTo(decibelsToGain(makeupDb.value()), samples);
    mixAmount.moveTo(std::clamp(mix.value() * 0.01, 0.0, 1.0), samples);
    outputGain.moveTo(decibelsToGain(outputDb.value()), samples);
}

double CompressorProcessor::staticGainReduction(const double levelDb,
                                                const Curve& settings) noexcept {
    const auto slope = 1.0 - 1.0 / settings.ratio;
    const auto difference = levelDb - settings.thresholdDb;
    if (settings.kneeDb <= kHardKneeDb) return -slope * std::max(difference, 0.0);
    if (2.0 * difference < -settings.kneeDb) return 0.0;
    if (2.0 * std::abs(difference) <= settings.kneeDb) {
        const auto shifted = difference + settings.kneeDb * 0.5;
        return -slope * shifted * shifted / (2.0 * settings.kneeDb);
    }
    return -slope * difference;
}

void CompressorProcessor::process(const InternalEffectBlock& block) noexcept {
    if (block.numSamples <= 0 || block.output == nullptr) return;
    const auto channelCount = std::min(2, block.outputChannelCount);
    if (channelCount <= 0) return;
    const auto detectorChannels =
        block.sidechainChannelCount > 0 ? block.sidechainChannelCount : block.inputChannelCount;
    const auto* const* detector = block.sidechainChannelCount > 0 ? block.sidechain : block.input;
    auto offset = 0;
    auto phase = block.controlPhase;
    while (offset < block.numSamples) {
        const auto segment = std::min(block.numSamples - offset, kControlGridSamples - phase);
        if (phase == 0) beginSegment(kControlGridSamples);
        for (auto sample = 0; sample < segment; ++sample) {
            const auto index = offset + sample;
            sidechainFilter.advance();
            auto detectorLeft = 0.0;
            auto detectorRight = 0.0;
            if (detectorChannels > 0) {
                detectorLeft =
                    static_cast<double>(detector[0] != nullptr ? detector[0][index] : 0.0f);
                detectorRight =
                    static_cast<double>(detector[std::min(1, detectorChannels - 1)] != nullptr
                                            ? detector[std::min(1, detectorChannels - 1)][index]
                                            : 0.0f);
            }
            detectorLeft = sidechainFilter.process(detectorLeft, 0);
            detectorRight = sidechainFilter.process(detectorRight, 1);
            const auto peak = std::max(std::abs(detectorLeft), std::abs(detectorRight));
            const auto square = 0.5 * (detectorLeft * detectorLeft + detectorRight * detectorRight);
            rmsMeanSquare = flushDenormal(square + (rmsMeanSquare - square) * rmsDecay);
            const auto linked = rmsDetector.value();
            const auto level = peak * (1.0 - linked) + std::sqrt(rmsMeanSquare) * linked;
            const auto target = staticGainReduction(levelToDecibels(level), curve);
            const auto coefficient = target < envelopeDb ? attackCoefficient : releaseCoefficient;
            envelopeDb = target + (envelopeDb - target) * coefficient;
            if (envelopeDb > 0.0) envelopeDb = 0.0;
            peakReductionDb = std::min(peakReductionDb, envelopeDb);
            sumReductionDb += envelopeDb;
            const auto wetGain = decibelsToGain(flushDenormal(envelopeDb)) * makeupGain.next();
            const auto wet = mixAmount.next();
            const auto outputTrim = outputGain.next();
            const auto gain = ((1.0 - wet) + wet * wetGain) * outputTrim;
            for (auto channel = 0; channel < channelCount; ++channel) {
                auto* const output = block.output[channel];
                if (output == nullptr) continue;
                const auto* const source =
                    block.inputChannelCount > 0
                        ? block.input[std::min(channel, block.inputChannelCount - 1)]
                        : nullptr;
                const auto value = source != nullptr ? static_cast<double>(source[index]) : 0.0;
                output[index] = static_cast<float>(value * gain);
            }
        }
        measuredSamples += segment;
        offset += segment;
        phase = (phase + segment) % kControlGridSamples;
    }
}

void CompressorProcessor::decayDetector(const int samples) noexcept {
    if (samples <= 0) return;
    rmsMeanSquare =
        flushDenormal(rmsMeanSquare * std::exp(rmsExponent * static_cast<double>(samples)));
    envelopeDb = envelopeDb * std::exp(-static_cast<double>(samples) /
                                       (std::max(releaseMs.value(), 1.0e-4) * 0.001 * sampleRate));
    peakReductionDb = std::min(peakReductionDb, envelopeDb);
}

void CompressorProcessor::advanceSilence(const int numSamples) noexcept {
    beginSegment(numSamples);
    decayDetector(numSamples);
    makeupGain.snapToTarget();
    mixAmount.snapToTarget();
    outputGain.snapToTarget();
    sidechainFilter.advanceSilence();
    sidechainFilter.reset();
}

void CompressorProcessor::reset() noexcept {
    thresholdDb.snapToTarget();
    ratio.snapToTarget();
    attackMs.snapToTarget();
    releaseMs.snapToTarget();
    kneeDb.snapToTarget();
    sidechainHz.snapToTarget();
    makeupDb.snapToTarget();
    mix.snapToTarget();
    outputDb.snapToTarget();
    rmsDetector.snapToGoal();
    beginSegment(0);
    makeupGain.snapToTarget();
    mixAmount.snapToTarget();
    outputGain.snapToTarget();
    sidechainFilter.reset();
    sidechainFilter.snapTo(makeHighPass(sidechainHz.value(), sampleRate, kButterworthQ));
    rmsMeanSquare = 0.0;
    envelopeDb = 0.0;
    peakReductionDb = 0.0;
    sumReductionDb = 0.0;
    measuredSamples = 0;
}

InternalGainReduction CompressorProcessor::consumeGainReduction() noexcept {
    InternalGainReduction reduction;
    if (measuredSamples > 0) {
        reduction.peakDb = static_cast<float>(peakReductionDb);
        reduction.averageDb = static_cast<float>(sumReductionDb / measuredSamples);
    }
    peakReductionDb = 0.0;
    sumReductionDb = 0.0;
    measuredSamples = 0;
    return reduction;
}

}  // namespace riffra::effects
