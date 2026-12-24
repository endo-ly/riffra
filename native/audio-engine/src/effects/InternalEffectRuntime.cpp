#include "InternalEffectRuntime.h"

#include <algorithm>
#include <cmath>
#include <string_view>

#include "plugins/TimelineTimebase.h"

namespace riffra {
namespace {

/// Grid phase of one absolute sample position.
[[nodiscard]] int gridPhase(const std::int64_t timelineSample) noexcept {
    const auto remainder = timelineSample % effects::kControlGridSamples;
    return static_cast<int>(remainder < 0 ? remainder + effects::kControlGridSamples : remainder);
}

[[nodiscard]] bool isFinite(const float* const* channels, const int channelCount, const int offset,
                            const int count) noexcept {
    for (auto channel = 0; channel < channelCount; ++channel) {
        if (channels[channel] == nullptr) continue;
        for (auto index = 0; index < count; ++index)
            if (!std::isfinite(channels[channel][offset + index])) return false;
    }
    return true;
}

void clearRange(float* const* channels, const int channelCount, const int offset,
                const int count) noexcept {
    for (auto channel = 0; channel < channelCount; ++channel)
        if (channels[channel] != nullptr)
            juce::FloatVectorOperations::clear(channels[channel] + offset, count);
}

/// Whether a catalog parameter ID names `value`.
[[nodiscard]] bool matchesId(const std::string_view id, const juce::String& value) noexcept {
    return std::string_view(value.toRawUTF8(), static_cast<std::size_t>(value.length())) == id;
}

/// Channel of a source that serves output `channel`: a mono source feeds both
/// channels, and an absent source yields null.
[[nodiscard]] const float* sourceChannel(const float* const* channels, const int channelCount,
                                         const int channel) noexcept {
    return channelCount > 0 ? channels[std::min(channel, channelCount - 1)] : nullptr;
}

/// Copies `count` samples of `sourceChannels` into the output, filling a missing
/// source with silence.
void copySource(const float* const* sourceChannels, const int sourceChannelCount,
                float* const* outputChannels, const int channelCount, const int offset,
                const int count) noexcept {
    for (auto channel = 0; channel < channelCount; ++channel) {
        auto* const destination = outputChannels[channel];
        if (destination == nullptr) continue;
        const auto* const source = sourceChannel(sourceChannels, sourceChannelCount, channel);
        if (source != nullptr)
            juce::FloatVectorOperations::copy(destination + offset, source + offset, count);
        else
            juce::FloatVectorOperations::clear(destination + offset, count);
    }
}

}  // namespace

InternalEffectRuntime::InternalEffectRuntime(const NativeEffectSpec& device,
                                             const effects::InternalEffectSpec& catalogSpec,
                                             const double sampleRateValue,
                                             const int maximumBlockSize)
    : id(device.id), specification(&catalogSpec), sampleRate(std::max(1.0, sampleRateValue)) {
    processor = effects::createProcessor(catalogSpec);
    parameterCount = catalogSpec.parameters.size();
    processor->prepare(sampleRate, maximumBlockSize);
    latency = std::max(0, processor->latencySamples());
    if (latency > 0) {
        // One guard frame keeps the read slot distinct from the slot just written.
        dryDelayRing.setSize(2, latency + 1, false, true, false);
        dryDelayRing.clear();
        delayedDry.setSize(2, maximumBlockSize, false, true, false);
        delayedDry.clear();
    }
    wetBuffer.setSize(2, maximumBlockSize, false, true, false);
    silentInput.setSize(2, maximumBlockSize, false, true, false);
    silentInput.clear();
    wet.prepare(sampleRate);
    wet.snapTo(device.bypassed ? 0.0 : 1.0);
    wetMix.snapTo(wet.value());
    segmentWetStart = wet.value();
    segmentWetEnd = wet.value();
    applyProjection(device);
    processor->setParameterValues(device.parameterValues, ~0U);
    processor->reset();
}

std::unique_ptr<InternalEffectRuntime> InternalEffectRuntime::create(const NativeEffectSpec& device,
                                                                     const double sampleRate,
                                                                     const int maximumBlockSize,
                                                                     juce::String& error) {
    const auto* catalogSpec = effects::findProjectedEffectSpec(device.effectType);
    if (catalogSpec == nullptr) {
        error = "Native effect type is not registered: " + device.id;
        return nullptr;
    }
    if (device.parameterValues.size() != catalogSpec->parameters.size()) {
        error = "Native effect parameter count does not match its catalog: " + device.id;
        return nullptr;
    }
    if (!(sampleRate > 0.0) || maximumBlockSize <= 0) {
        error = "Native effect requires an active audio format: " + device.id;
        return nullptr;
    }
    return std::unique_ptr<InternalEffectRuntime>(
        new InternalEffectRuntime(device, *catalogSpec, sampleRate, maximumBlockSize));
}

bool InternalEffectRuntime::matches(const InternalEffectTypeSpec& type) const noexcept {
    return effects::findProjectedEffectSpec(type) == specification;
}

void InternalEffectRuntime::applyProjection(const NativeEffectSpec& device) noexcept {
    const auto count = std::min(parameterCount, device.parameterValues.size());
    for (std::size_t index = 0; index < count; ++index)
        projections[index].store(device.parameterValues[index], std::memory_order_relaxed);
    bypassedTarget.store(device.bypassed, std::memory_order_release);
}

void InternalEffectRuntime::applyPreviewValues(std::span<const double> values) noexcept {
    const auto count = std::min(parameterCount, values.size());
    for (std::size_t index = 0; index < count; ++index)
        projections[index].store(values[index], std::memory_order_relaxed);
}

std::optional<std::size_t> InternalEffectRuntime::findCatalogParameter(
    const juce::String& parameterId) const noexcept {
    const auto& parameters = specification->parameters;
    for (std::size_t index = 0; index < parameters.size(); ++index)
        if (matchesId(parameters[index].id, parameterId)) return index;
    return std::nullopt;
}

std::optional<PluginParameterAutomation> InternalEffectRuntime::bindAutomation(
    const juce::String& parameterId, AutomationRuntime lane, const bool stepped,
    AutomationBindingFailure& failure, juce::String& error) {
    failure = AutomationBindingFailure::invalidParameter;
    const auto resolved = findCatalogParameter(parameterId);
    if (!resolved.has_value()) {
        failure = AutomationBindingFailure::laneUnavailable;
        error = "automation parameter ID is not present: " + parameterId;
        return std::nullopt;
    }
    const auto& parameter = specification->parameters[*resolved];
    if (!parameter.automatable) {
        failure = AutomationBindingFailure::laneUnavailable;
        error = "automation parameter is not automatable: " + parameterId;
        return std::nullopt;
    }
    if (parameter.curve == effects::ParameterCurve::discrete && !stepped) {
        failure = AutomationBindingFailure::laneUnavailable;
        error = "automation parameter requires step interpolation: " + parameterId;
        return std::nullopt;
    }
    const auto staticValue = effects::normalizeParameter(
        parameter, projections[*resolved].load(std::memory_order_relaxed));
    return PluginParameterAutomation{this, *resolved, staticValue, nullptr, std::move(lane)};
}

bool InternalEffectRuntime::setAutomationPreview(const juce::String& parameterId,
                                                 const std::uint64_t previewToken,
                                                 const std::optional<float> value,
                                                 juce::String& error) {
    const auto resolved = findCatalogParameter(parameterId);
    if (!resolved.has_value()) {
        error = "automation parameter ID is not present: " + parameterId;
        return false;
    }
    if (!specification->parameters[*resolved].automatable) {
        error = "automation parameter is not automatable: " + parameterId;
        return false;
    }
    auto& preview = automationPreview[*resolved];
    if (value.has_value()) {
        if (!std::isfinite(*value) || *value < 0.0f || *value > 1.0f) {
            error = "automation preview value must be between 0 and 1";
            return false;
        }
        preview.set(previewToken, *value);
    } else {
        preview.clear(previewToken);
    }
    return true;
}

void InternalEffectRuntime::setBypassed(const bool bypassed) noexcept {
    bypassedTarget.store(bypassed, std::memory_order_release);
}

PluginSidechainCapability InternalEffectRuntime::sidechainCapability() const noexcept {
    PluginSidechainCapability capability;
    capability.available = specification->supportsSidechain;
    capability.mono = specification->supportsSidechain;
    capability.stereo = specification->supportsSidechain;
    capability.channels = specification->supportsSidechain ? 2 : 0;
    return capability;
}

void InternalEffectRuntime::applyControlGrid(std::span<PluginParameterAutomation> automation,
                                             const std::int64_t timelineSample,
                                             const bool playing) noexcept {
    auto targets = std::array<double, effects::kMaximumInternalParameters>{};
    for (std::size_t index = 0; index < parameterCount; ++index)
        targets[index] = projections[index].load(std::memory_order_relaxed);
    auto immediateMask = 0U;
    auto written = false;
    if (playing) {
        for (const auto& binding : automation) {
            const auto index = binding.parameterIndex;
            if (index >= parameterCount) continue;
            const auto position = timelineSample - binding.inputLatency;
            auto cursor = binding.lane.cursorAt(position);
            const auto preview = automationPreview[index].current();
            const auto normalized =
                preview.value_or(cursor.valueAt(position, static_cast<float>(binding.staticValue)));
            targets[index] =
                effects::denormalizeParameter(specification->parameters[index], normalized);
            if (!preview.has_value() && !binding.lane.stepped()) immediateMask |= 1U << index;
            written = true;
        }
    }
    driven.store(written, std::memory_order_release);
    processor->setParameterValues(std::span<const double>(targets.data(), targets.size()),
                                  immediateMask);
}

effects::EffectTransport InternalEffectRuntime::gridPositionAt(
    const std::int64_t sample, const bool playing,
    const PluginTransportPosition* transport) const noexcept {
    effects::EffectTransport position;
    position.samplePosition = sample;
    position.playing = playing;
    if (transport == nullptr) return position;
    jassert(transport->timebase != nullptr);
    position.hasTransport = true;
    const auto& timebase = *transport->timebase;
    if (sample < 0) {
        position.bpm = timebase.tempoAt(0);
        return position;
    }
    const auto tick = timebase.sampleToExactTick(sample, sampleRate);
    position.bpm = timebase.tempoAt(static_cast<std::uint64_t>(tick));
    position.ppqPosition = tick / static_cast<double>(timebase.ppq);
    return position;
}

void InternalEffectRuntime::delayDry(const float* const* inputChannels, const int inputChannelCount,
                                     const int offset, const int count) noexcept {
    auto* const* const ring = dryDelayRing.getArrayOfWritePointers();
    auto* const* const delayed = delayedDry.getArrayOfWritePointers();
    const auto ringSize = dryDelayRing.getNumSamples();
    for (auto index = 0; index < count; ++index) {
        const auto read = dryWriteIndex + 1 == ringSize ? 0 : dryWriteIndex + 1;
        for (auto channel = 0; channel < 2; ++channel) {
            const auto* const source = sourceChannel(inputChannels, inputChannelCount, channel);
            ring[channel][dryWriteIndex] = source != nullptr ? source[offset + index] : 0.0f;
            delayed[channel][offset + index] = ring[channel][read];
        }
        dryWriteIndex = read;
    }
}

void InternalEffectRuntime::clearDryDelay() noexcept {
    dryDelayRing.clear();
    delayedDry.clear();
    dryWriteIndex = 0;
}

void InternalEffectRuntime::process(const float* const* inputChannels, const int inputChannelCount,
                                    const float* const* auxChannels, const int auxChannelCount,
                                    float* const* outputChannels, const int outputChannelCount,
                                    const int numSamples, const juce::MidiBuffer* midi,
                                    std::span<PluginParameterAutomation> automation,
                                    const std::int64_t timelineSample, const bool playing,
                                    const PluginTransportPosition* transport) noexcept {
    juce::ignoreUnused(midi);
    if (numSamples <= 0 || outputChannels == nullptr || outputChannelCount <= 0) return;
    const juce::ScopedNoDenormals noDenormals;
    const auto channelCount = std::min(2, outputChannelCount);
    auto* const* const wetChannels = wetBuffer.getArrayOfWritePointers();
    const auto* const* const silentChannels = silentInput.getArrayOfReadPointers();
    const auto* const* const delayedChannels =
        latency > 0 ? delayedDry.getArrayOfReadPointers() : inputChannels;
    const auto dryChannelCount = latency > 0 ? 2 : inputChannelCount;
    auto offset = 0;
    auto phase = gridPhase(timelineSample);
    while (offset < numSamples) {
        const auto segment = std::min(numSamples - offset, effects::kControlGridSamples - phase);
        if (phase == 0) {
            wet.setGoal(bypassedTarget.load(std::memory_order_acquire) ? 0.0 : 1.0);
            segmentWetStart = wet.value();
            wet.advance(effects::kControlGridSamples);
            segmentWetEnd = wet.value();
            wetMix.moveTo(segmentWetEnd, effects::kControlGridSamples);
            applyControlGrid(automation, timelineSample + offset, playing);
        }
        const auto grid = gridPositionAt(timelineSample + offset, playing, transport);
        if (latency > 0) delayDry(inputChannels, inputChannelCount, offset, segment);
        const auto fullyWet = segmentWetStart == 1.0 && segmentWetEnd == 1.0;
        const auto fullyDry = segmentWetStart == 0.0 && segmentWetEnd == 0.0;
        float* const* const rendered = fullyWet ? outputChannels : wetChannels;
        const auto renderedChannels = fullyWet ? channelCount : 2;
        auto segmentInput = std::array<const float*, 2>{};
        auto segmentDry = std::array<const float*, 2>{};
        auto segmentAux = std::array<const float*, 2>{};
        auto segmentOutput = std::array<float*, 2>{};
        for (auto channel = 0; channel < 2; ++channel) {
            segmentOutput[channel] = channel < renderedChannels && rendered[channel] != nullptr
                                         ? rendered[channel] + offset
                                         : nullptr;
            // A source the block does not have reads as silence.
            const auto segmentOf = [&](const float* const* channels, const int count) {
                const auto* const source = sourceChannel(channels, count, channel);
                return (source != nullptr ? source : silentChannels[channel]) + offset;
            };
            segmentInput[channel] = segmentOf(inputChannels, inputChannelCount);
            segmentDry[channel] = segmentOf(delayedChannels, dryChannelCount);
            if (auxChannelCount > 0) segmentAux[channel] = segmentOf(auxChannels, auxChannelCount);
        }
        const effects::InternalEffectBlock block{segmentInput.data(),
                                                 segmentDry.data(),
                                                 segmentAux.data(),
                                                 auxChannelCount,
                                                 segmentOutput.data(),
                                                 renderedChannels,
                                                 segment,
                                                 phase,
                                                 grid};
        processor->process(block);
        const auto wetValid = isFinite(rendered, renderedChannels, offset, segment);
        const auto dryValid =
            fullyWet || isFinite(delayedChannels, dryChannelCount, offset, segment);
        if (!wetValid || !dryValid) {
            // A non-finite sample invalidates the processor state, so the whole
            // block is silenced and the processor restarts from rest.
            clearRange(outputChannels, channelCount, 0, numSamples);
            processor->reset();
            clearDryDelay();
            wet.snapToGoal();
            wetMix.snapTo(wet.value());
            segmentWetStart = wet.value();
            segmentWetEnd = wet.value();
            peakReductionDb.store(0.0f, std::memory_order_release);
            averageReductionDb.store(0.0f, std::memory_order_release);
            return;
        }
        if (gainReductionTrace != nullptr) {
            const auto reduction = processor->consumeGainReduction();
            // Segments a block boundary split share their grid position, so they reach one hop.
            if (playing)
                gainReductionTrace->record(timelineSample + offset - phase - traceContentLatency,
                                           segment, reduction);
        }
        if (fullyDry) {
            copySource(delayedChannels, dryChannelCount, outputChannels, channelCount, offset,
                       segment);
        } else if (!fullyWet) {
            for (auto index = 0; index < segment; ++index) {
                const auto mix = static_cast<float>(wetMix.next());
                for (auto channel = 0; channel < channelCount; ++channel) {
                    auto* const destination = outputChannels[channel];
                    if (destination == nullptr) continue;
                    const auto* const drySource =
                        sourceChannel(delayedChannels, dryChannelCount, channel);
                    const auto dry = drySource != nullptr ? drySource[offset + index] : 0.0f;
                    const auto wetSample = wetChannels[std::min(channel, 1)][offset + index];
                    destination[offset + index] = dry + (wetSample - dry) * mix;
                }
            }
        }
        offset += segment;
        phase = (phase + segment) % effects::kControlGridSamples;
    }
    if (gainReductionTrace != nullptr) return;
    const auto reduction = processor->consumeGainReduction();
    peakReductionDb.store(reduction.peakDb, std::memory_order_release);
    averageReductionDb.store(reduction.averageDb, std::memory_order_release);
}

void InternalEffectRuntime::advanceSilence(const int numSamples) noexcept {
    if (numSamples <= 0) return;
    wet.setGoal(bypassedTarget.load(std::memory_order_acquire) ? 0.0 : 1.0);
    wet.advance(numSamples);
    wetMix.snapTo(wet.value());
    segmentWetStart = wet.value();
    segmentWetEnd = wet.value();
    if (latency > 0) {
        if (numSamples >= latency) {
            dryDelayRing.clear();
            dryWriteIndex = 0;
        } else {
            auto* const* const ring = dryDelayRing.getArrayOfWritePointers();
            const auto ringSize = dryDelayRing.getNumSamples();
            for (auto index = 0; index < numSamples; ++index) {
                for (auto channel = 0; channel < 2; ++channel) ring[channel][dryWriteIndex] = 0.0f;
                dryWriteIndex = dryWriteIndex + 1 == ringSize ? 0 : dryWriteIndex + 1;
            }
        }
    }
    processor->advanceSilence(numSamples);
}

void InternalEffectRuntime::reset() noexcept {
    processor->reset();
    clearDryDelay();
    driven.store(false, std::memory_order_release);
    wet.setGoal(bypassedTarget.load(std::memory_order_acquire) ? 0.0 : 1.0);
    wet.snapToGoal();
    wetMix.snapTo(wet.value());
    segmentWetStart = wet.value();
    segmentWetEnd = wet.value();
    peakReductionDb.store(0.0f, std::memory_order_release);
    averageReductionDb.store(0.0f, std::memory_order_release);
}

effects::InternalGainReduction InternalEffectRuntime::consumeGainReduction() noexcept {
    return {peakReductionDb.load(std::memory_order_acquire),
            averageReductionDb.load(std::memory_order_acquire)};
}

void InternalEffectRuntime::attachGainReductionTrace(effects::GainReductionTrace* const trace,
                                                     const std::int64_t contentLatency) noexcept {
    gainReductionTrace = trace;
    traceContentLatency = contentLatency;
}

}  // namespace riffra
