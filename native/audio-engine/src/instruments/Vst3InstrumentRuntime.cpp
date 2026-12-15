#include "Vst3InstrumentRuntime.h"

#include <cmath>
#include <utility>

namespace riffra {

Vst3InstrumentRuntime::Vst3InstrumentRuntime(std::unique_ptr<PluginRack> rack) noexcept
    : rack(std::move(rack)) {}

std::unique_ptr<Vst3InstrumentRuntime> Vst3InstrumentRuntime::create(
    const juce::String& path, const juce::String& deviceId, const double sampleRate,
    const int blockSize, const PluginProcessingMode mode, const juce::String& pluginIdentifier,
    const PluginStateSpec& persistedState, juce::String& error, const PluginLoadObserver& observer,
    const PluginStepDispatch& pluginSteps, const CancellationToken* cancellation) {
    std::unique_ptr<Vst3InstrumentRuntime> runtime;
    juce::String failure;
    auto stepCancelled = false;
    runPluginStep(pluginSteps, [&] {
        auto rack = std::make_unique<PluginRack>();
        if (const auto loadError = rack->load(path, deviceId, sampleRate, blockSize, mode, false,
                                              pluginIdentifier, observer)) {
            failure = loadError->scope + ": " + loadError->message;
            return;
        }
        if (cancellation != nullptr && cancellation->cancelled()) {
            stepCancelled = true;
            return;
        }
        if (!rack->isInstrument()) {
            failure = "The selected VST3 is not an instrument.";
            return;
        }
        if (!rack->applyPersistedState(persistedState, failure, observer)) return;
        runtime =
            std::unique_ptr<Vst3InstrumentRuntime>(new Vst3InstrumentRuntime(std::move(rack)));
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
    std::unique_ptr<PluginRack> rack) noexcept {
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

PluginRack* Vst3InstrumentRuntime::vst3Rack() noexcept { return rack.get(); }

const PluginRack* Vst3InstrumentRuntime::vst3Rack() const noexcept { return rack.get(); }

}  // namespace riffra
