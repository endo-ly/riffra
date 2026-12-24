#pragma once

#include <JuceHeader.h>
#include <gtest/gtest.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <initializer_list>
#include <memory>
#include <numbers>
#include <span>
#include <string>
#include <utility>
#include <vector>

#include "effects/InternalEffectRuntime.h"
#include "plugins/PluginTransportPosition.h"
#include "plugins/TimelineTimebase.h"

namespace riffra::effects::test {

/// Catalog identity of one catalog entry, in projection form.
[[nodiscard]] inline InternalEffectTypeSpec projectedType(const InternalEffectType& type) noexcept {
    InternalEffectTypeSpec projected;
    switch (type.kind) {
        case InternalEffectKind::eq:
            projected.kind = InternalEffectKindSpec::eq;
            break;
        case InternalEffectKind::compressor:
            projected.kind = InternalEffectKindSpec::compressor;
            break;
        case InternalEffectKind::gate:
            projected.kind = InternalEffectKindSpec::gate;
            break;
        case InternalEffectKind::limiter:
            projected.kind = InternalEffectKindSpec::limiter;
            break;
        case InternalEffectKind::utility:
            projected.kind = InternalEffectKindSpec::utility;
            break;
        case InternalEffectKind::transient_shaper:
            projected.kind = InternalEffectKindSpec::transient_shaper;
            break;
        case InternalEffectKind::filter:
            projected.kind = InternalEffectKindSpec::filter;
            break;
        case InternalEffectKind::delay:
            projected.kind = InternalEffectKindSpec::delay;
            break;
        case InternalEffectKind::phaser:
            projected.kind = InternalEffectKindSpec::phaser;
            break;
        case InternalEffectKind::flanger:
            projected.kind = InternalEffectKindSpec::flanger;
            break;
        case InternalEffectKind::tremolo:
            projected.kind = InternalEffectKindSpec::tremolo;
            break;
        case InternalEffectKind::clipper:
            projected.kind = InternalEffectKindSpec::clipper;
            break;
        case InternalEffectKind::saturator:
            projected.kind = InternalEffectKindSpec::saturator;
            break;
        case InternalEffectKind::bitcrusher:
            projected.kind = InternalEffectKindSpec::bitcrusher;
            break;
        case InternalEffectKind::reverb:
            projected.kind = InternalEffectKindSpec::reverb;
            break;
        case InternalEffectKind::chorus:
            projected.kind = InternalEffectKindSpec::chorus;
            break;
    }
    switch (type.mode) {
        case InternalEffectMode::none:
            projected.mode = InternalEffectModeSpec::none;
            break;
        case InternalEffectMode::clean:
            projected.mode = InternalEffectModeSpec::clean;
            break;
        case InternalEffectMode::character:
            projected.mode = InternalEffectModeSpec::character;
            break;
        case InternalEffectMode::tape:
            projected.mode = InternalEffectModeSpec::tape;
            break;
        case InternalEffectMode::drive:
            projected.mode = InternalEffectModeSpec::drive;
            break;
        case InternalEffectMode::wavefold:
            projected.mode = InternalEffectModeSpec::wavefold;
            break;
        case InternalEffectMode::plate:
            projected.mode = InternalEffectModeSpec::plate;
            break;
        case InternalEffectMode::room:
            projected.mode = InternalEffectModeSpec::room;
            break;
        case InternalEffectMode::ambient:
            projected.mode = InternalEffectModeSpec::ambient;
            break;
    }
    return projected;
}

/// Every catalog identity the engine registers.
[[nodiscard]] inline std::vector<InternalEffectTypeSpec> registeredEffectTypes() {
    std::vector<InternalEffectTypeSpec> types;
    types.reserve(internalEffectCatalog.size());
    for (const auto& spec : internalEffectCatalog) types.push_back(projectedType(spec.type));
    return types;
}

/// Default catalog identity of one catalog kind, in projection form: the
/// first catalog entry of the kind.
[[nodiscard]] inline InternalEffectTypeSpec effectType(const InternalEffectKind kind) {
    for (const auto& spec : internalEffectCatalog)
        if (spec.type.kind == kind) return projectedType(spec.type);
    jassert(false);
    return {};
}

[[nodiscard]] inline std::string effectName(const InternalEffectTypeSpec& type) {
    const auto* spec = findProjectedEffectSpec(type);
    return spec != nullptr ? std::string(spec->identifier) : std::string{};
}

[[nodiscard]] inline const InternalEffectSpec& effectSpec(const InternalEffectTypeSpec& type) {
    const auto* spec = findProjectedEffectSpec(type);
    jassert(spec != nullptr);
    return *spec;
}

/// Physical default values of one catalog identity, in projection index order.
[[nodiscard]] inline std::vector<double> defaultValues(const InternalEffectTypeSpec& type) {
    const auto& catalog = effectSpec(type);
    std::vector<double> values(catalog.parameters.size(), 0.0);
    for (std::size_t index = 0; index < values.size(); ++index)
        values[index] = catalog.parameters[index].defaultValue;
    return values;
}

[[nodiscard]] inline std::size_t parameterIndex(const InternalEffectTypeSpec& type,
                                                const std::string& id) {
    const auto& catalog = effectSpec(type);
    for (std::size_t index = 0; index < catalog.parameters.size(); ++index)
        if (catalog.parameters[index].id == id) return index;
    jassert(false);
    return catalog.parameters.size();
}

/// Projection value that selects the choice carrying `value`.
[[nodiscard]] inline double choiceForValue(const InternalEffectTypeSpec& type,
                                           const std::string& id, const double value) {
    const auto& parameter = effectSpec(type).parameters[parameterIndex(type, id)];
    for (std::size_t index = 0; index < parameter.choiceCount; ++index)
        if (parameter.choiceValues[index] == value) return static_cast<double>(index);
    jassert(false);
    return 0.0;
}

/// Projection values of one catalog identity with parameter overrides applied.
[[nodiscard]] inline std::vector<double> valuesWith(
    const InternalEffectTypeSpec& type,
    const std::initializer_list<std::pair<const char*, double>> overrides) {
    auto values = defaultValues(type);
    for (const auto& [id, value] : overrides) values[parameterIndex(type, id)] = value;
    return values;
}

[[nodiscard]] inline NativeEffectSpec nativeEffect(const juce::String& id,
                                                   const InternalEffectTypeSpec& type,
                                                   std::vector<double> values,
                                                   const bool bypassed = false) {
    return NativeEffectSpec{id, type, bypassed, std::move(values)};
}

[[nodiscard]] inline std::unique_ptr<InternalEffectRuntime> makeRuntime(
    const InternalEffectTypeSpec& type, const double sampleRate, const int maximumBlockSize,
    std::vector<double> values = {}, const bool bypassed = false) {
    if (values.empty()) values = defaultValues(type);
    juce::String error;
    auto runtime = InternalEffectRuntime::create(
        nativeEffect("effect:test", type, std::move(values), bypassed), sampleRate,
        maximumBlockSize, error);
    jassert(runtime != nullptr && error.isEmpty());
    return runtime;
}

/// Stereo buffer pair handed to a native effect.
struct StereoBuffer final {
    explicit StereoBuffer(const std::size_t size) : left(size, 0.0f), right(size, 0.0f) {}

    [[nodiscard]] std::size_t size() const noexcept { return left.size(); }
    [[nodiscard]] const float* leftChannel() const noexcept { return left.data(); }
    [[nodiscard]] float peak() const noexcept {
        auto result = 0.0f;
        for (const auto* channel : {&left, &right})
            for (const auto value : *channel) result = std::max(result, std::abs(value));
        return result;
    }
    [[nodiscard]] bool isFinite() const noexcept {
        for (const auto* channel : {&left, &right})
            for (const auto value : *channel)
                if (!std::isfinite(value)) return false;
        return true;
    }

    std::vector<float> left;
    std::vector<float> right;
};

[[nodiscard]] inline StereoBuffer silence(const std::size_t size) { return StereoBuffer(size); }

/// One range of a buffer, copied out.
[[nodiscard]] inline StereoBuffer take(const StereoBuffer& source, const std::size_t offset,
                                       const std::size_t count) {
    StereoBuffer result(count);
    std::copy_n(source.left.begin() + static_cast<std::ptrdiff_t>(offset), count,
                result.left.begin());
    std::copy_n(source.right.begin() + static_cast<std::ptrdiff_t>(offset), count,
                result.right.begin());
    return result;
}

/// Writes a whole buffer into a range of a larger one.
inline void place(const StereoBuffer& source, StereoBuffer& destination, const std::size_t offset) {
    std::copy(source.left.begin(), source.left.end(),
              destination.left.begin() + static_cast<std::ptrdiff_t>(offset));
    std::copy(source.right.begin(), source.right.end(),
              destination.right.begin() + static_cast<std::ptrdiff_t>(offset));
}

/// Identical sine on both channels.
[[nodiscard]] inline StereoBuffer sine(const std::size_t size, const double sampleRate,
                                       const double hz, const double amplitude) {
    StereoBuffer buffer(size);
    const auto omega = 2.0 * std::numbers::pi * hz / sampleRate;
    for (std::size_t index = 0; index < size; ++index) {
        const auto value =
            static_cast<float>(amplitude * std::sin(omega * static_cast<double>(index)));
        buffer.left[index] = value;
        buffer.right[index] = value;
    }
    return buffer;
}

/// Identical sine on both channels with the right channel inverted.
[[nodiscard]] inline StereoBuffer antiPhaseSine(const std::size_t size, const double sampleRate,
                                                const double hz, const double amplitude) {
    auto buffer = sine(size, sampleRate, hz, amplitude);
    for (auto& value : buffer.right) value = -value;
    return buffer;
}

[[nodiscard]] inline StereoBuffer unitImpulse(const std::size_t size) {
    StereoBuffer buffer(size);
    buffer.left[0] = 1.0f;
    buffer.right[0] = 1.0f;
    return buffer;
}

/// Deterministic uniform noise at the requested peak amplitude.
[[nodiscard]] inline StereoBuffer whiteNoise(const std::size_t size, const double amplitude,
                                             std::uint32_t seed) {
    StereoBuffer buffer(size);
    const auto next = [&seed]() {
        seed = seed * 1664525U + 1013904223U;
        return static_cast<double>((seed >> 8) & 0xFFFFU) / 32767.5 - 1.0;
    };
    for (std::size_t index = 0; index < size; ++index) {
        buffer.left[index] = static_cast<float>(amplitude * next());
        buffer.right[index] = static_cast<float>(amplitude * next());
    }
    return buffer;
}

/// Transport of one sample on a prepared timeline.
[[nodiscard]] inline PluginTransportPosition timelineTransport(const TimelineTimebase& timebase,
                                                               const double sampleRate,
                                                               const std::int64_t sample,
                                                               const bool playing) {
    return timebase.transportAt(sample, sampleRate, playing, false, false, 0.0, 0.0);
}

/// Renders `input` through one effect in blocks of `blockSize`.
[[nodiscard]] inline StereoBuffer render(InternalEffectRuntime& effect, const StereoBuffer& input,
                                         const int blockSize,
                                         const std::span<PluginParameterAutomation> automation = {},
                                         const std::int64_t startSample = 0,
                                         const PluginTransportPosition* transport = nullptr) {
    StereoBuffer output(input.size());
    const auto renderRange = [&](const std::size_t from, const std::size_t to) {
        for (auto offset = from; offset < to;) {
            const auto count = static_cast<int>(std::min<std::size_t>(blockSize, to - offset));
            const std::array<const float*, 2> inputs{input.left.data() + offset,
                                                     input.right.data() + offset};
            const std::array<float*, 2> outputs{output.left.data() + offset,
                                                output.right.data() + offset};
            effect.process(inputs.data(), 2, nullptr, 0, outputs.data(), 2, count, nullptr,
                           automation, startSample + static_cast<std::int64_t>(offset), true,
                           transport);
            offset += static_cast<std::size_t>(count);
        }
    };
    renderRange(0, input.size());
    return output;
}

/// Renders `input` while the parameters jump to `changed` at `change`, a
/// multiple of 256 samples.
[[nodiscard]] inline StereoBuffer renderSwitch(InternalEffectRuntime& effect,
                                               const std::vector<double>& changed,
                                               const std::size_t change,
                                               const StereoBuffer& input) {
    constexpr std::size_t kChunk = 256;
    StereoBuffer output(input.size());
    for (std::size_t offset = 0; offset < input.size(); offset += kChunk) {
        if (offset == change) effect.applyPreviewValues(changed);
        const auto chunk = take(input, offset, std::min(kChunk, input.size() - offset));
        place(
            render(effect, chunk, static_cast<int>(kChunk), {}, static_cast<std::int64_t>(offset)),
            output, offset);
    }
    return output;
}

/// Largest absolute sample difference of two buffers.
[[nodiscard]] inline double maximumDifference(const StereoBuffer& left, const StereoBuffer& right) {
    auto difference = 0.0;
    for (std::size_t index = 0; index < left.size(); ++index) {
        difference = std::max(difference, std::abs(static_cast<double>(left.left[index]) -
                                                   static_cast<double>(right.left[index])));
        difference = std::max(difference, std::abs(static_cast<double>(left.right[index]) -
                                                   static_cast<double>(right.right[index])));
    }
    return difference;
}

/// Expects `output` to equal `input` behind a fixed latency.
inline void expectDelayedInput(const StereoBuffer& output, const StereoBuffer& input,
                               const int latency) {
    const auto delay = static_cast<std::size_t>(latency);
    for (std::size_t index = delay; index < input.size(); ++index) {
        ASSERT_EQ(output.left[index], input.left[index - delay]) << index;
        ASSERT_EQ(output.right[index], input.right[index - delay]) << index;
    }
}

/// Mean of one channel.
[[nodiscard]] inline double meanValue(const std::vector<float>& samples) {
    auto total = 0.0;
    for (const auto value : samples) total += static_cast<double>(value);
    return samples.empty() ? 0.0 : total / static_cast<double>(samples.size());
}

/// RT60 extrapolated from the 5 dB to 35 dB span of the backward-integrated
/// energy decay.
[[nodiscard]] inline double reverberationSeconds(const std::vector<float>& response,
                                                 const double sampleRate) {
    std::vector<double> remaining(response.size() + 1, 0.0);
    for (auto index = response.size(); index-- > 0;) {
        const auto value = static_cast<double>(response[index]);
        remaining[index] = remaining[index + 1] + value * value;
    }
    const auto reached = [&remaining](const double decibels) {
        const auto threshold = remaining.front() * std::pow(10.0, decibels / 10.0);
        return std::ranges::find_if(remaining,
                                    [threshold](const double value) { return value < threshold; }) -
               remaining.begin();
    };
    return 2.0 * static_cast<double>(reached(-35.0) - reached(-5.0)) / sampleRate;
}

/// Root mean square of one range of a channel.
[[nodiscard]] inline double rootMeanSquare(const std::vector<float>& samples,
                                           const std::size_t begin, const std::size_t end) {
    auto power = 0.0;
    const auto last = std::min(end, samples.size());
    for (auto index = begin; index < last; ++index) {
        const auto value = static_cast<double>(samples[index]);
        power += value * value;
    }
    const auto count = last > begin ? last - begin : 0;
    return count > 0 ? std::sqrt(power / static_cast<double>(count)) : 0.0;
}

/// Largest absolute sample of one range of a channel.
[[nodiscard]] inline double peakBetween(const std::vector<float>& samples, const std::size_t begin,
                                        const std::size_t end) {
    auto peak = 0.0;
    const auto last = std::min(end, samples.size());
    for (auto index = begin; index < last; ++index)
        peak = std::max(peak, std::abs(static_cast<double>(samples[index])));
    return peak;
}

/// Sine magnitude at `hz` over `[begin, end)`.
[[nodiscard]] inline double magnitudeAt(const std::vector<float>& samples, const double sampleRate,
                                        const double hz, const std::size_t begin,
                                        const std::size_t end) {
    double real = 0.0;
    double imaginary = 0.0;
    const auto omega = 2.0 * std::numbers::pi * hz / sampleRate;
    const auto last = std::min(end, samples.size());
    for (auto index = begin; index < last; ++index) {
        real += static_cast<double>(samples[index]) * std::cos(omega * static_cast<double>(index));
        imaginary +=
            static_cast<double>(samples[index]) * std::sin(omega * static_cast<double>(index));
    }
    const auto count = last - begin;
    if (count == 0) return 0.0;
    return 2.0 * std::sqrt(real * real + imaginary * imaginary) / static_cast<double>(count);
}

/// End of the whole-period window that starts at `begin`.
[[nodiscard]] inline std::size_t periodAlignedEnd(const std::size_t size, const double sampleRate,
                                                  const double hz, const std::size_t begin) {
    const auto period = sampleRate / hz;
    const auto count = static_cast<double>(size > begin ? size - begin : 0);
    return begin + static_cast<std::size_t>(std::llround(std::floor(count / period) * period));
}

/// Gain of one channel in dB over the whole periods following `begin`.
[[nodiscard]] inline double steadyGainDecibels(const std::vector<float>& input,
                                               const std::vector<float>& output,
                                               const double sampleRate, const double hz,
                                               const std::size_t begin) {
    const auto end = periodAlignedEnd(input.size(), sampleRate, hz, begin);
    const auto source = magnitudeAt(input, sampleRate, hz, begin, end);
    const auto rendered = magnitudeAt(output, sampleRate, hz, begin, end);
    jassert(source > 0.0);
    return 20.0 * std::log10(std::max(rendered, 1.0e-12) / std::max(source, 1.0e-12));
}

/// Applies a prepared 24 dB/oct Butterworth filter chain to one channel in place.
inline void applyFilter(std::vector<float>& samples, std::array<SvfStage, 2>& stages) {
    for (auto& value : samples) {
        auto sample = static_cast<double>(value);
        for (auto& stage : stages) {
            stage.advance();
            sample = stage.process(sample, 0);
        }
        value = static_cast<float>(sample);
    }
}

/// Applies a 24 dB/oct Butterworth high pass to one channel in place.
inline void applyHighPass(std::vector<float>& samples, const double sampleRate, const double hz) {
    std::array<SvfStage, 2> stages;
    for (auto& stage : stages) stage.prepare();
    stages[0].snapTo(makeHighPass(hz, sampleRate, kButterworthFirstQ));
    stages[1].snapTo(makeHighPass(hz, sampleRate, kButterworthSecondQ));
    applyFilter(samples, stages);
}

/// Applies a 24 dB/oct Butterworth low pass to one channel in place.
inline void applyLowPass(std::vector<float>& samples, const double sampleRate, const double hz) {
    std::array<SvfStage, 2> stages;
    for (auto& stage : stages) stage.prepare();
    stages[0].snapTo(makeLowPass(hz, sampleRate, kButterworthFirstQ));
    stages[1].snapTo(makeLowPass(hz, sampleRate, kButterworthSecondQ));
    applyFilter(samples, stages);
}

/// Peak of the residual above `hz` inside `[begin, end)`.
[[nodiscard]] inline double residualPeakAbove(const std::vector<float>& samples,
                                              const double sampleRate, const double hz,
                                              const std::size_t begin, const std::size_t end) {
    auto filtered = samples;
    applyHighPass(filtered, sampleRate, hz);
    auto peak = 0.0;
    for (auto index = begin; index < std::min(end, filtered.size()); ++index)
        peak = std::max(peak, std::abs(static_cast<double>(filtered[index])));
    return peak;
}

[[nodiscard]] inline double decibels(const double amplitude) noexcept {
    return 20.0 * std::log10(std::max(amplitude, 1.0e-12));
}

/// Level of the fifth harmonic of a full-scale 9 kHz sine that 48 kHz folds
/// onto 3 kHz, relative to the sine.
[[nodiscard]] inline double foldedHarmonicDecibels(InternalEffectRuntime& effect) {
    constexpr auto kRate = 48'000.0;
    const auto output = render(effect, sine(48'000, kRate, 9000.0, 1.0), 256);
    return decibels(magnitudeAt(output.left, kRate, 3000.0, 24'000, 48'000)) -
           decibels(magnitudeAt(output.left, kRate, 9000.0, 24'000, 48'000));
}

/// One automation lane over a native effect parameter.
[[nodiscard]] inline PluginParameterAutomation internalAutomation(
    InternalEffectRuntime& effect, const InternalEffectTypeSpec& type, const std::string& id,
    std::vector<AutomationRuntime::Point> points, const bool stepped = false) {
    const auto index = parameterIndex(type, id);
    const auto& parameter = effect.catalog().parameters[index];
    AutomationRuntime lane;
    lane.setPoints(std::move(points), stepped);
    return PluginParameterAutomation{
        &effect, index,           normalizeParameter(parameter, parameter.defaultValue),
        nullptr, std::move(lane), 0};
}

}  // namespace riffra::effects::test
