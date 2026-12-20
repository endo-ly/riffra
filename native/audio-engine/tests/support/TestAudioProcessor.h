#pragma once

#include <JuceHeader.h>

#include <algorithm>
#include <cmath>
#include <functional>
#include <memory>
#include <stdexcept>
#include <utility>
#include <vector>

#include "plugins/BuildingPluginRack.h"
#include "plugins/LivePluginRack.h"
#include "plugins/PluginRackHelpers.h"

namespace riffra {

struct ProcessorTrace final {
    bool prepared = false;
    bool processed = false;
    bool released = false;
    bool failProgramChange = false;
    int processBlockCount = 0;
    int resetCount = 0;
    int currentProgram = 0;
    int programLatencySamples = 0;
    int stateLatencySamples = 0;
    int stateCaptureCount = 0;
    int opaqueState = 0;
    std::function<void()> onProcess;
    double sampleRate = 0.0;
    int blockSize = 0;
    float inputPeak = 0.0f;
    juce::Optional<juce::AudioPlayHead::PositionInfo> position;
};

class TestProcessor final : public juce::AudioProcessor {
public:
    explicit TestProcessor(ProcessorTrace& processorTrace,
                           bool includeHostedAutomationParameter = false,
                           bool provideEditor = false)
        : AudioProcessor(BusesProperties()
                             .withInput("Input", juce::AudioChannelSet::stereo(), true)
                             .withOutput("Output", juce::AudioChannelSet::stereo(), true)),
          trace(processorTrace),
          editorAvailable(provideEditor) {
        if (includeHostedAutomationParameter)
            addParameter(new juce::AudioParameterFloat(
                juce::ParameterID{"test.parameter", 1}, "Test Parameter",
                juce::NormalisableRange<float>{0.0f, 1.0f}, 0.5f));
    }

    void prepareToPlay(double sampleRate, int samplesPerBlock) override {
        trace.prepared = sampleRate > 0.0 && samplesPerBlock > 0;
        trace.sampleRate = sampleRate;
        trace.blockSize = samplesPerBlock;
    }
    void releaseResources() override { trace.released = true; }
    void reset() override { ++trace.resetCount; }
    bool isBusesLayoutSupported(const BusesLayout& layout) const override {
        return layout.getMainInputChannelSet() == juce::AudioChannelSet::stereo() &&
               layout.getMainOutputChannelSet() == juce::AudioChannelSet::stereo();
    }
    void processBlock(juce::AudioBuffer<float>& buffer, juce::MidiBuffer&) override {
        if (auto* head = getPlayHead()) trace.position = head->getPosition();
        if (trace.onProcess) trace.onProcess();
        trace.processed = trace.prepared;
        ++trace.processBlockCount;
        trace.inputPeak =
            std::max(trace.inputPeak, std::max(buffer.getMagnitude(0, 0, buffer.getNumSamples()),
                                               buffer.getMagnitude(1, 0, buffer.getNumSamples())));
        buffer.applyGain(2.0f);
    }
    juce::AudioProcessorEditor* createEditor() override {
        return editorAvailable ? new juce::GenericAudioProcessorEditor(*this) : nullptr;
    }
    bool hasEditor() const override { return editorAvailable; }
    const juce::String getName() const override { return "Riffra Test Processor"; }
    bool acceptsMidi() const override { return false; }
    bool producesMidi() const override { return false; }
    bool isMidiEffect() const override { return false; }
    double getTailLengthSeconds() const override { return 0.0; }
    int getNumPrograms() override { return 2; }
    int getCurrentProgram() override { return trace.currentProgram; }
    void setCurrentProgram(const int index) override {
        if (trace.failProgramChange) throw std::runtime_error("test program change failure");
        trace.currentProgram = index;
        if (trace.programLatencySamples > 0) setLatencySamples(trace.programLatencySamples);
    }
    const juce::String getProgramName(const int index) override {
        return "Program " + juce::String(index);
    }
    void changeProgramName(int, const juce::String&) override {}
    void getStateInformation(juce::MemoryBlock& state) override {
        ++trace.stateCaptureCount;
        if (trace.opaqueState != 0) state.append(&trace.opaqueState, sizeof(trace.opaqueState));
    }
    void setStateInformation(const void*, int) override {
        if (trace.stateLatencySamples > 0) setLatencySamples(trace.stateLatencySamples);
    }

private:
    ProcessorTrace& trace;
    bool editorAvailable;
};

struct InstrumentTrace final {
    bool prepared = false;
    bool processed = false;
    bool released = false;
    bool noteHeld = false;
    int processBlockCount = 0;
    int resetCount = 0;
    juce::MidiMessage lastMidiMessage;
    std::vector<juce::MidiMessage> midiMessages;
    std::vector<int> midiSamplePositions;
    int midiMessageCount = 0;
    juce::Optional<juce::AudioPlayHead::PositionInfo> position;
    int stoppedAllNotesOffCount = 0;
};

class TestInstrumentProcessor final : public juce::AudioProcessor {
public:
    explicit TestInstrumentProcessor(InstrumentTrace& processorTrace)
        : AudioProcessor(
              BusesProperties().withOutput("Output", juce::AudioChannelSet::stereo(), true)),
          trace(processorTrace) {}

    void prepareToPlay(double sampleRate, int samplesPerBlock) override {
        trace.prepared = sampleRate > 0.0 && samplesPerBlock > 0;
    }
    void releaseResources() override { trace.released = true; }
    void reset() override { ++trace.resetCount; }
    bool isBusesLayoutSupported(const BusesLayout& layout) const override {
        return layout.getMainInputChannelSet() == (getBusCount(true) > 0
                                                       ? juce::AudioChannelSet::stereo()
                                                       : juce::AudioChannelSet::disabled()) &&
               layout.getMainOutputChannelSet() == juce::AudioChannelSet::stereo();
    }
    void processBlock(juce::AudioBuffer<float>& buffer, juce::MidiBuffer& midi) override {
        if (auto* head = getPlayHead()) trace.position = head->getPosition();
        const auto stopped = trace.position && !trace.position->getIsPlaying();
        trace.processed = trace.prepared;
        ++trace.processBlockCount;
        for (const auto metadata : midi) {
            trace.lastMidiMessage = metadata.getMessage();
            trace.midiMessages.push_back(trace.lastMidiMessage);
            trace.midiSamplePositions.push_back(metadata.samplePosition);
            ++trace.midiMessageCount;
            if (stopped && trace.lastMidiMessage.isAllNotesOff()) ++trace.stoppedAllNotesOffCount;
            if (trace.lastMidiMessage.isNoteOn())
                trace.noteHeld = true;
            else if (trace.lastMidiMessage.isNoteOff() || trace.lastMidiMessage.isAllNotesOff() ||
                     trace.lastMidiMessage.isAllSoundOff())
                trace.noteHeld = false;
        }
        buffer.clear();
        if (trace.noteHeld) {
            for (int channel = 0; channel < buffer.getNumChannels(); ++channel)
                juce::FloatVectorOperations::fill(buffer.getWritePointer(channel), 0.25f,
                                                  buffer.getNumSamples());
        }
    }
    juce::AudioProcessorEditor* createEditor() override { return nullptr; }
    bool hasEditor() const override { return false; }
    const juce::String getName() const override { return "Riffra Test Instrument"; }
    bool acceptsMidi() const override { return true; }
    bool producesMidi() const override { return false; }
    bool isMidiEffect() const override { return false; }
    double getTailLengthSeconds() const override { return 0.0; }
    int getNumPrograms() override { return 1; }
    int getCurrentProgram() override { return 0; }
    void setCurrentProgram(int) override {}
    const juce::String getProgramName(int) override { return {}; }
    void changeProgramName(int, const juce::String&) override {}
    void getStateInformation(juce::MemoryBlock&) override {}
    void setStateInformation(const void*, int) override {}

private:
    InstrumentTrace& trace;
};

struct SidechainTrace final {
    int bufferChannels = 0;
    int auxBusChannels = 0;
    float auxPeak = 0.0f;
};

class TestSidechainProcessor final : public juce::AudioProcessor {
public:
    TestSidechainProcessor(bool monoAuxSupported, bool stereoAuxSupported,
                           SidechainTrace& processorTrace)
        : AudioProcessor(BusesProperties()
                             .withInput("Input", juce::AudioChannelSet::stereo(), true)
                             .withInput("Sidechain", juce::AudioChannelSet::stereo(), false)
                             .withOutput("Output", juce::AudioChannelSet::stereo(), true)),
          trace(processorTrace),
          acceptsMonoAux(monoAuxSupported),
          acceptsStereoAux(stereoAuxSupported) {}

    void prepareToPlay(double, int) override {}
    void releaseResources() override {}
    bool isBusesLayoutSupported(const BusesLayout& layout) const override {
        if (layout.getMainInputChannelSet() != juce::AudioChannelSet::stereo() ||
            layout.getMainOutputChannelSet() != juce::AudioChannelSet::stereo())
            return false;
        const auto& aux = layout.inputBuses[1];
        if (aux.isDisabled()) return true;
        if (aux == juce::AudioChannelSet::mono()) return acceptsMonoAux;
        if (aux == juce::AudioChannelSet::stereo()) return acceptsStereoAux;
        return false;
    }
    void processBlock(juce::AudioBuffer<float>& buffer, juce::MidiBuffer&) override {
        trace.bufferChannels = buffer.getNumChannels();
        trace.auxBusChannels = getChannelCountOfBus(true, 1);
        trace.auxPeak = 0.0f;
        if (trace.auxBusChannels <= 0) return;
        auto auxBus = getBusBuffer(buffer, true, 1);
        trace.auxPeak = auxBus.getMagnitude(0, 0, buffer.getNumSamples());
        auto outputBus = getBusBuffer(buffer, false, 0);
        for (int channel = 0; channel < outputBus.getNumChannels(); ++channel)
            outputBus.addFrom(channel, 0, auxBus, juce::jmin(channel, trace.auxBusChannels - 1), 0,
                              buffer.getNumSamples());
    }
    juce::AudioProcessorEditor* createEditor() override { return nullptr; }
    bool hasEditor() const override { return false; }
    const juce::String getName() const override { return "Riffra Sidechain Test Processor"; }
    bool acceptsMidi() const override { return false; }
    bool producesMidi() const override { return false; }
    bool isMidiEffect() const override { return false; }
    double getTailLengthSeconds() const override { return 0.0; }
    int getNumPrograms() override { return 1; }
    int getCurrentProgram() override { return 0; }
    void setCurrentProgram(int) override {}
    const juce::String getProgramName(int) override { return {}; }
    void changeProgramName(int, const juce::String&) override {}
    void getStateInformation(juce::MemoryBlock&) override {}
    void setStateInformation(const void*, int) override {}

private:
    SidechainTrace& trace;
    bool acceptsMonoAux = false;
    bool acceptsStereoAux = false;
};

struct ChainTrace final {
    int id = 0;
    float gain = 1.0f;
    double tailSeconds = 0.0;
    std::vector<int>* order = nullptr;
};

class TestChainProcessor final : public juce::AudioProcessor {
public:
    TestChainProcessor(int processorId, float processorGain, int latency,
                       std::vector<int>& processorOrder, double processorTailSeconds = 0.0)
        : AudioProcessor(BusesProperties()
                             .withInput("Input", juce::AudioChannelSet::stereo(), true)
                             .withOutput("Output", juce::AudioChannelSet::stereo(), true)),
          trace{processorId, processorGain, processorTailSeconds, &processorOrder} {
        setLatencySamples(latency);
    }

    void prepareToPlay(double, int) override {}
    void releaseResources() override {}
    bool isBusesLayoutSupported(const BusesLayout& layout) const override {
        return layout.getMainInputChannelSet() == juce::AudioChannelSet::stereo() &&
               layout.getMainOutputChannelSet() == juce::AudioChannelSet::stereo();
    }
    void processBlock(juce::AudioBuffer<float>& buffer, juce::MidiBuffer&) override {
        trace.order->push_back(trace.id);
        buffer.applyGain(trace.gain);
    }
    juce::AudioProcessorEditor* createEditor() override { return nullptr; }
    bool hasEditor() const override { return false; }
    const juce::String getName() const override { return "Riffra Chain Test Processor"; }
    bool acceptsMidi() const override { return false; }
    bool producesMidi() const override { return false; }
    bool isMidiEffect() const override { return false; }
    double getTailLengthSeconds() const override { return trace.tailSeconds; }
    int getNumPrograms() override { return 1; }
    int getCurrentProgram() override { return 0; }
    void setCurrentProgram(int) override {}
    const juce::String getProgramName(int) override { return {}; }
    void changeProgramName(int, const juce::String&) override {}
    void getStateInformation(juce::MemoryBlock&) override {}
    void setStateInformation(const void*, int) override {}

private:
    ChainTrace trace;
};

class StateTestProcessor final : public juce::AudioProcessor {
public:
    StateTestProcessor()
        : AudioProcessor(BusesProperties()
                             .withInput("Input", juce::AudioChannelSet::stereo(), true)
                             .withOutput("Output", juce::AudioChannelSet::stereo(), true)) {
        parameters.reserve(700);
        for (int index = 0; index < 700; ++index) {
            auto* parameter = new juce::AudioParameterFloat(
                "state" + juce::String(index), "State " + juce::String(index), 0.0f, 1.0f, 0.0f);
            parameters.push_back(parameter);
            addParameter(parameter);
        }
    }

    void prepareToPlay(double, int) override {}
    void releaseResources() override {}
    bool isBusesLayoutSupported(const BusesLayout& layout) const override {
        return layout.getMainInputChannelSet() == juce::AudioChannelSet::stereo() &&
               layout.getMainOutputChannelSet() == juce::AudioChannelSet::stereo();
    }
    void processBlock(juce::AudioBuffer<float>&, juce::MidiBuffer&) override {}
    juce::AudioProcessorEditor* createEditor() override { return nullptr; }
    bool hasEditor() const override { return false; }
    const juce::String getName() const override { return "State Test Processor"; }
    bool acceptsMidi() const override { return false; }
    bool producesMidi() const override { return false; }
    bool isMidiEffect() const override { return false; }
    double getTailLengthSeconds() const override { return 0.0; }
    int getNumPrograms() override { return 1; }
    int getCurrentProgram() override { return 0; }
    void setCurrentProgram(int) override {}
    const juce::String getProgramName(int) override { return {}; }
    void changeProgramName(int, const juce::String&) override {}
    void getStateInformation(juce::MemoryBlock& state) override {
        for (const auto* parameter : getParameters()) {
            const auto normalized = parameter->getValue();
            state.append(&normalized, sizeof(normalized));
        }
    }
    void setStateInformation(const void* data, int size) override {
        if (data == nullptr || size != static_cast<int>(parameters.size() * sizeof(float))) return;
        const auto* values = static_cast<const float*>(data);
        for (std::size_t index = 0; index < parameters.size(); ++index)
            parameters[index]->setValueNotifyingHost(values[index]);
    }

private:
    std::vector<juce::AudioParameterFloat*> parameters;
};

class PluginRackTestPeer final {
public:
    static std::optional<float> parameterValueForText(const LivePluginRack& rack, int index,
                                                      const juce::String& text, bool nearest,
                                                      juce::String& error) {
        return rack.parameterValueForText(index, text, nearest, error);
    }
    static std::optional<juce::String> parameterDisplayValue(const LivePluginRack& rack, int index,
                                                             float value, juce::String& error) {
        return rack.parameterDisplayValue(index, value, error);
    }
    static void addParameterAndPublishCount(LivePluginRack& rack,
                                            juce::AudioProcessorParameter* parameter) {
        rack.plugin->addParameter(parameter);
        (void)rack.updateParameterCount();
    }

    static void setParameterNotifyingHost(LivePluginRack& rack, int index, float value) {
        const auto& parameters = rack.plugin->getParameters();
        if (index < 0 || index >= parameters.size() || parameters[index] == nullptr) return;
        parameters[index]->setValueNotifyingHost(value);
    }

    static void setProcessorLatency(LivePluginRack& rack, int latency) {
        rack.plugin->setLatencySamples(latency);
    }

    static std::shared_ptr<LivePluginRack> install(std::unique_ptr<juce::AudioProcessor> processor,
                                                   double sampleRate, int blockSize,
                                                   juce::String& error, bool isInstrument = false,
                                                   bool sidechain = false) {
        auto rack =
            makeLive(std::move(processor), sampleRate, blockSize, error, isInstrument, sidechain);
        if (rack == nullptr) return {};
        return std::shared_ptr<LivePluginRack>(std::move(rack));
    }

    static bool applyStateData(BuildingPluginRack& building, const PluginStateData& state,
                               juce::String& error) {
        return building.applyStateData(state, std::nullopt, error);
    }

    static std::optional<BuildingPluginRack> makeBuilding(
        std::unique_ptr<juce::AudioProcessor> processor, double sampleRate, int blockSize,
        juce::String& error, bool isInstrument = false, bool sidechain = false) {
        auto rack =
            makeLive(std::move(processor), sampleRate, blockSize, error, isInstrument, sidechain);
        if (rack == nullptr) return std::nullopt;
        return BuildingPluginRack(std::move(rack));
    }

    static std::shared_ptr<LivePluginRack> installInstrument(
        std::unique_ptr<juce::AudioProcessor> processor, double sampleRate, int blockSize,
        juce::String& error) {
        return install(std::move(processor), sampleRate, blockSize, error, true);
    }

private:
    static std::unique_ptr<LivePluginRack> makeLive(std::unique_ptr<juce::AudioProcessor> processor,
                                                    double sampleRate, int blockSize,
                                                    juce::String& error, bool isInstrument,
                                                    bool sidechain) {
        if (processor == nullptr) {
            error = "Test processor was null.";
            return {};
        }
        LivePluginRack::ProcessorLayout layout;
        if (const auto configurationError = LivePluginRack::configureProcessor(
                *processor, sampleRate, blockSize, PluginProcessingMode::realtime, sidechain,
                layout)) {
            error = configurationError->message;
            return {};
        }
        std::unique_ptr<LivePluginRack> rack(new LivePluginRack());
        processor->setPlayHead(&rack->playHead);
        rack->plugin = std::move(processor);
        (void)rack->updateParameterCount();
        if (!rack->allocateParameterQueue(
                static_cast<std::size_t>(rack->plugin->getParameters().size()), error))
            return {};
        rack->pendingMidi.reset();
        rack->preparedSampleRate.store(sampleRate, std::memory_order_release);
        rack->preparedBlockSize.store(blockSize, std::memory_order_release);
        rack->pluginInputChannels.store(rack->plugin->getMainBusNumInputChannels(),
                                        std::memory_order_release);
        rack->pluginOutputChannels.store(rack->plugin->getMainBusNumOutputChannels(),
                                         std::memory_order_release);
        rack->pluginIsInstrument.store(isInstrument, std::memory_order_release);
        rack->cachedProgramCount.store(std::max(0, rack->plugin->getNumPrograms()),
                                       std::memory_order_release);
        rack->cachedHasEditor.store(rack->plugin->hasEditor(), std::memory_order_release);
        rack->adoptProcessorLayout(layout, blockSize);
        rack->controlBuffer.setSize(rack->processChannelCount, blockSize);
        rack->preparedLatencySamples = std::max(0, rack->plugin->getLatencySamples());
        const auto tail = rack->plugin->getTailLengthSeconds();
        rack->preparedTailSamples =
            std::isfinite(tail) && tail > 0.0
                ? static_cast<int>(std::min(sampleRate * 30.0, std::ceil(tail * sampleRate)))
                : 0;
        rack->loaded.store(true, std::memory_order_release);
        rack->loadCount.store(1, std::memory_order_release);
        return rack;
    }
};

}  // namespace riffra
