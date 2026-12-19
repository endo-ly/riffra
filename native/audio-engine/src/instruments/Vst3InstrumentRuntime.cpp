#include "Vst3InstrumentRuntime.h"

#include <cmath>
#include <optional>
#include <utility>

#include "plugins/BuildingPluginRack.h"
#include "plugins/PluginRackHelpers.h"

namespace riffra {

Vst3InstrumentRuntime::Vst3InstrumentRuntime(std::shared_ptr<LivePluginRack> rack) noexcept
    : rack(std::move(rack)) {}

std::unique_ptr<Vst3InstrumentRuntime> Vst3InstrumentRuntime::create(
    const juce::String& path, const juce::String& deviceId, const double sampleRate,
    const int blockSize, const PluginProcessingMode mode, const juce::String& pluginIdentifier,
    const PluginStateSpec& persistedState, juce::String& error, const PluginLoadObserver& observer,
    const PluginStepDispatch& pluginSteps, const CancellationToken* cancellation,
    const std::optional<std::uint32_t> previousProgramIndex) {
    std::unique_ptr<Vst3InstrumentRuntime> runtime;
    juce::String failure;
    auto stepCancelled = false;
    runPluginStep(pluginSteps, [&] {
        PluginLoadRequest request;
        request.path = path;
        request.deviceId = deviceId;
        request.pluginIdentifier = pluginIdentifier;
        request.mode = mode;
        request.sidechainInput = false;
        request.observer = observer;
        auto building = BuildingPluginRack::load(request, sampleRate, blockSize, failure);
        if (!building.has_value()) return;
        if (cancellation != nullptr && cancellation->cancelled()) {
            stepCancelled = true;
            return;
        }
        if (!(*building).isInstrument()) {
            failure = "The selected VST3 is not an instrument.";
            return;
        }
        if (!applyBuildingPluginState(*building, persistedState, previousProgramIndex, failure))
            return;
        auto shared = std::move(*building).publish();
        runtime =
            std::unique_ptr<Vst3InstrumentRuntime>(new Vst3InstrumentRuntime(std::move(shared)));
    });
    if (stepCancelled)
        error = kLoadCancelledMessage;
    else if (runtime == nullptr)
        error = failure;
    return runtime;
}

void Vst3InstrumentRuntime::warmUp(const double sampleRate, const int blockSize) noexcept {
    if (!std::isfinite(sampleRate) || sampleRate <= 0.0 || blockSize <= 0 || !isLoaded()) return;
    constexpr int kWarmUpBlocks = 8;
    juce::AudioBuffer<float> scratch(2, blockSize);
    InstrumentProcessContext stopped;
    stopped.transport.sampleRate = sampleRate;
    juce::ScopedNoDenormals noDenormals;
    for (int block = 0; block < kWarmUpBlocks; ++block)
        process(scratch.getArrayOfWritePointers(), 2, blockSize, nullptr, stopped);
}

std::unique_ptr<Vst3InstrumentRuntime> Vst3InstrumentRuntime::fromRack(
    std::shared_ptr<LivePluginRack> rack) noexcept {
    return rack == nullptr
               ? nullptr
               : std::unique_ptr<Vst3InstrumentRuntime>(new Vst3InstrumentRuntime(std::move(rack)));
}

bool Vst3InstrumentRuntime::isLoaded() const noexcept {
    return rack != nullptr && rack->isLoaded() && rack->isInstrument();
}

void Vst3InstrumentRuntime::process(float* const* outputChannels, const int outputChannelCount,
                                    const int numSamples, const juce::MidiBuffer* const midi,
                                    const InstrumentProcessContext& context) noexcept {
    if (rack == nullptr) {
        if (outputChannels != nullptr)
            for (int channel = 0; channel < outputChannelCount; ++channel)
                if (outputChannels[channel] != nullptr)
                    juce::FloatVectorOperations::clear(outputChannels[channel], numSamples);
        return;
    }
    rack->process(nullptr, 0, nullptr, 0, outputChannels, outputChannelCount, numSamples, midi,
                  context.automation, context.timelineSample, context.playing, &context.transport);
}

bool Vst3InstrumentRuntime::enqueueMidi(const juce::MidiMessage& message) noexcept {
    if (!isLoaded()) return false;
    return rack->enqueueMidi(message);
}

bool Vst3InstrumentRuntime::prepareTimelineMidiCapacity(const std::size_t eventCapacity,
                                                        juce::String& error) noexcept {
    if (rack == nullptr) {
        error = "VST3 instrument runtime is not loaded.";
        return false;
    }
    return rack->prepareTimelineMidiCapacity(eventCapacity, error);
}

void Vst3InstrumentRuntime::allNotesOff() noexcept {
    if (rack != nullptr) rack->allNotesOff();
}

void Vst3InstrumentRuntime::resetForTransportDiscontinuity() noexcept { allNotesOff(); }

int Vst3InstrumentRuntime::latencySamples() const noexcept {
    return rack != nullptr ? rack->latencySamples() : 0;
}

int Vst3InstrumentRuntime::tailSamples() const noexcept {
    return rack != nullptr ? rack->tailSamples() : 0;
}

std::uint64_t Vst3InstrumentRuntime::droppedMidiEvents() const noexcept {
    return rack != nullptr ? rack->droppedMidiEvents() : 0;
}

void Vst3InstrumentRuntime::setBypassed(const bool shouldBypass) noexcept {
    if (rack != nullptr) rack->setBypassed(shouldBypass);
}

LivePluginRack* Vst3InstrumentRuntime::vst3Rack() noexcept { return rack.get(); }

const LivePluginRack* Vst3InstrumentRuntime::vst3Rack() const noexcept { return rack.get(); }

}  // namespace riffra
