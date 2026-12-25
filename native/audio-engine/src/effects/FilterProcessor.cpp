#include "FilterProcessor.h"

#include <juce_dsp/juce_dsp.h>

#include <algorithm>
#include <array>
#include <cmath>

namespace riffra::effects {
namespace {

/// Oversampling factor of the drive and filter stages.
constexpr int kOversamplingFactor = 4;
/// Number of half-band stages that make the factor above.
constexpr int kOversamplingStages = 2;
/// Saturation below which the drive stage is a bit-exact pass-through.
constexpr double kDriveIdentity = 1.0e-6;
/// Junction ceiling of the cascade.
constexpr double kSoftLimitCeiling = 4.0;
/// Quality of a single 12 dB/oct stage at full resonance.
constexpr double kMaximumTwelveDecibelQ = 8.0;
/// Quality of the resonant stage of a 24 dB/oct cascade at full resonance.
constexpr double kMaximumTwentyFourDecibelQ = 15.0;
/// Tail of the filter, long enough for a low high-Q ring to die away.
constexpr double kTailSeconds = 1.5;

inline constexpr std::size_t kFilterType = catalogIndex(filterParameters, "filter_type");
inline constexpr std::size_t kSlope = catalogIndex(filterParameters, "slope");
inline constexpr std::size_t kCutoffHz = catalogIndex(filterParameters, "cutoff_hz");
inline constexpr std::size_t kResonance = catalogIndex(filterParameters, "resonance");
inline constexpr std::size_t kDriveDb = catalogIndex(filterParameters, "drive_db");
inline constexpr std::size_t kMix = catalogIndex(filterParameters, "mix");
inline constexpr std::size_t kOutputDb = catalogIndex(filterParameters, "output_db");

/// Coefficients of one shape at one quality.
[[nodiscard]] SvfCoefficients makeShape(const FilterShape shape, const double hz, const double rate,
                                        const double q) noexcept {
    if (shape == FilterShape::bandPass) return makeBandPass(hz, rate, q);
    if (shape == FilterShape::highPass) return makeHighPass(hz, rate, q);
    return makeLowPass(hz, rate, q);
}

}  // namespace

struct FilterProcessor::Oversampling final {
    explicit Oversampling(const int maximumBlockSize)
        : stage(2, kOversamplingStages,
                juce::dsp::Oversampling<double>::filterHalfBandFIREquiripple, true, true) {
        stage.initProcessing(static_cast<std::size_t>(maximumBlockSize));
    }

    juce::dsp::Oversampling<double> stage;
};

FilterProcessor::FilterProcessor() = default;

FilterProcessor::~FilterProcessor() = default;

void FilterProcessor::prepare(const double value, const int maximumBlockSize) {
    sampleRate = std::max(1.0, value);
    const auto blockSize = std::max(1, maximumBlockSize);
    for (auto& channel : inputBuffer) channel.assign(static_cast<std::size_t>(blockSize), 0.0);
    for (auto& channel : outputBuffer) channel.assign(static_cast<std::size_t>(blockSize), 0.0);
    cutoff.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
    resonance.prepare(sampleRate, ParameterSmoother::Domain::linear);
    driveDb.prepare(sampleRate, ParameterSmoother::Domain::linear);
    mix.prepare(sampleRate, ParameterSmoother::Domain::linear);
    shapeBlend.prepare(sampleRate);
    output.prepare(sampleRate);
    for (auto& stage : stages) stage.prepare();
    oversampling = std::make_unique<Oversampling>(blockSize);
    latency = static_cast<int>(std::lround(oversampling->stage.getLatencyInSamples()));
    setCatalogDefaults(*this, filterParameters);
    reset();
}

void FilterProcessor::setParameterValues(const std::span<const double> values,
                                         const std::uint32_t immediateMask) noexcept {
    if (values.size() < filterParameters.size()) return;
    const auto nextShape =
        static_cast<FilterShape>(choiceIndex(filterParameters[kFilterType], values[kFilterType]));
    const auto nextSlope =
        static_cast<FilterSlope>(choiceIndex(filterParameters[kSlope], values[kSlope]));
    if (nextShape != shape || nextSlope != slope) {
        fromCoefficients = activeCoefficients;
        shape = nextShape;
        slope = nextSlope;
        shapeChanging = true;
        shapeBlend.snapTo(0.0);
        shapeBlend.setGoal(1.0);
    }
    applyParameter(cutoff, values, kCutoffHz, immediateMask);
    applyParameter(resonance, values, kResonance, immediateMask);
    applyParameter(driveDb, values, kDriveDb, immediateMask);
    applyParameter(mix, values, kMix, immediateMask);
    output.setTarget(values[kOutputDb], isImmediate(immediateMask, kOutputDb));
}

void FilterProcessor::updateCoefficients() noexcept {
    const auto amount = resonance.value() * 0.01;
    const auto firstQ =
        slope == FilterSlope::twelveDecibels
            ? kButterworthQ * std::pow(kMaximumTwelveDecibelQ / kButterworthQ, amount)
            : kButterworthFirstQ;
    const auto rate = static_cast<double>(kOversamplingFactor) * sampleRate;
    const auto hz = cutoff.value();
    const auto first = makeShape(shape, hz, rate, firstQ);
    const auto second =
        usesSecondStage()
            ? makeShape(shape, hz, rate,
                        kButterworthSecondQ *
                            std::pow(kMaximumTwentyFourDecibelQ / kButterworthSecondQ, amount))
            : withPassThroughMix(first);
    const std::array<SvfCoefficients, 2> targets{first, second};
    const auto blend = shapeChanging ? shapeBlend.value() : 1.0;
    for (std::size_t index = 0; index < stages.size(); ++index) {
        const auto blended = shapeChanging
                                 ? blendSvf(fromCoefficients[index], targets[index], blend)
                                 : targets[index];
        activeCoefficients[index] = blended;
        stages[index].moveTo(blended, kOversamplingFactor * kControlGridSamples);
    }
}

void FilterProcessor::beginSegment(const int samples) noexcept {
    cutoff.advance(samples);
    resonance.advance(samples);
    driveDb.advance(samples);
    mix.advance(samples);
    shapeBlend.advance(samples);
    if (shapeChanging && shapeBlend.value() == 1.0) shapeChanging = false;
    updateCoefficients();
    driveRamp.moveTo(decibelsToGain(driveDb.value()) - 1.0,
                     kOversamplingFactor * kControlGridSamples);
    mixAmount.moveTo(mix.value() * 0.01, samples);
    output.beginSegment(samples);
}

void FilterProcessor::process(const InternalEffectBlock& block) noexcept {
    if (block.numSamples <= 0 || block.output == nullptr) return;
    const auto channelCount = std::min(2, block.outputChannelCount);
    if (channelCount <= 0) return;
    auto offset = 0;
    auto phase = block.controlPhase;
    while (offset < block.numSamples) {
        const auto segment = std::min(block.numSamples - offset, kControlGridSamples - phase);
        if (phase == 0) beginSegment(kControlGridSamples);
        for (auto channel = 0; channel < 2; ++channel) {
            auto& buffer = inputBuffer[static_cast<std::size_t>(channel)];
            for (auto sample = 0; sample < segment; ++sample)
                buffer[static_cast<std::size_t>(sample)] =
                    block.inputSample(channel, offset + sample);
        }
        const double* inputs[2]{inputBuffer[0].data(), inputBuffer[1].data()};
        auto upsampled = oversampling->stage.processSamplesUp(
            juce::dsp::AudioBlock<const double>(inputs, 2, 0, static_cast<std::size_t>(segment)));
        auto* const left = upsampled.getChannelPointer(0);
        auto* const right = upsampled.getChannelPointer(1);
        // The junction limiter guards the cascade only; a single stage keeps its
        // full resonance peak.
        const auto limited = usesSecondStage();
        for (std::size_t frame = 0; frame < upsampled.getNumSamples(); ++frame) {
            const auto drive = driveRamp.next();
            const auto driven = drive >= kDriveIdentity;
            const auto normalizer =
                driven ? driveNormalizer.of(drive,
                                            [](const double amount) { return std::tanh(amount); })
                       : 1.0;
            stages[0].advance();
            stages[1].advance();
            const auto processChannel = [&](double value, const int channel) {
                if (driven) value = std::tanh(drive * value) / normalizer;
                value = stages[0].process(value, channel);
                if (limited) value = softLimit(value, kSoftLimitCeiling);
                return stages[1].process(value, channel);
            };
            left[frame] = processChannel(left[frame], 0);
            right[frame] = processChannel(right[frame], 1);
        }
        double* outputs[2]{outputBuffer[0].data(), outputBuffer[1].data()};
        auto downsampled =
            juce::dsp::AudioBlock<double>(outputs, 2, 0, static_cast<std::size_t>(segment));
        oversampling->stage.processSamplesDown(downsampled);
        for (auto sample = 0; sample < segment; ++sample) {
            const auto blend = mixAmount.next();
            const auto trim = output.next();
            for (auto channel = 0; channel < channelCount; ++channel) {
                auto* const destination = block.output[channel];
                if (destination == nullptr) continue;
                const auto dry = block.drySample(channel, offset + sample);
                const auto wet = outputBuffer[static_cast<std::size_t>(channel)]
                                             [static_cast<std::size_t>(sample)];
                destination[offset + sample] =
                    static_cast<float>((dry + (wet - dry) * blend) * trim);
            }
        }
        offset += segment;
        phase = (phase + segment) % kControlGridSamples;
    }
}

void FilterProcessor::advanceSilence(const int numSamples) noexcept {
    if (numSamples <= 0) return;
    cutoff.advance(numSamples);
    resonance.advance(numSamples);
    driveDb.advance(numSamples);
    mix.advance(numSamples);
    shapeBlend.advance(numSamples);
    if (shapeChanging && shapeBlend.value() == 1.0) shapeChanging = false;
    output.advanceSilence(numSamples);
    mixAmount.snapTo(mix.value() * 0.01);
    updateCoefficients();
    for (auto& stage : stages) {
        stage.advanceSilence();
        stage.reset();
    }
    oversampling->stage.reset();
    driveRamp.snapTo(decibelsToGain(driveDb.value()) - 1.0);
}

void FilterProcessor::reset() noexcept {
    cutoff.snapToTarget();
    resonance.snapToTarget();
    driveDb.snapToTarget();
    mix.snapToTarget();
    shapeBlend.snapToGoal();
    shapeChanging = false;
    updateCoefficients();
    for (auto& stage : stages) stage.reset();
    oversampling->stage.reset();
    driveRamp.snapTo(decibelsToGain(driveDb.value()) - 1.0);
    mixAmount.snapTo(mix.value() * 0.01);
    output.snapToTarget();
}

int FilterProcessor::tailSamples() const noexcept {
    return static_cast<int>(std::ceil(kTailSeconds * sampleRate));
}

}  // namespace riffra::effects
