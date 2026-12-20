#include <gtest/gtest.h>

#include <array>
#include <cmath>
#include <functional>
#include <memory>
#include <optional>

#include "plugins/BuildingPluginRack.h"
#include "plugins/LivePluginRack.h"
#include "plugins/PluginRackHelpers.h"
#include "plugins/TimelineTimebase.h"
#include "protocol/AudioProtocol.h"
#include "support/TestAudioProcessor.h"
#include "support/TestSupport.h"

namespace riffra {
namespace {

constexpr double kSampleRate = 48'000.0;
constexpr int kBlockSize = 32;

std::shared_ptr<LivePluginRack> makeRack(ProcessorTrace& trace, juce::String& error) {
    return PluginRackTestPeer::install(std::make_unique<TestProcessor>(trace), kSampleRate,
                                       kBlockSize, error);
}

/// Parameter that queues a follow-up edit while the audio thread applies its value, so a change
/// queued for a parameter the scan already passed only lands in the next block.
class ReentrantParameter final : public juce::AudioParameterFloat {
public:
    ReentrantParameter(const juce::String& id, std::function<void()>& appliedHook)
        : juce::AudioParameterFloat(juce::ParameterID{id, 1}, id,
                                    juce::NormalisableRange<float>{0.0f, 1.0f}, 0.5f),
          hook(appliedHook) {}

protected:
    void valueChanged(float) override {
        if (!hook) return;
        const auto resume = std::move(hook);
        resume();
    }

private:
    std::function<void()>& hook;
};

}  // namespace

TEST(PluginRackTest, SelectsTheRequestedComponentOfAMultiComponentBundle) {
    juce::OwnedArray<juce::PluginDescription> descriptions;
    auto* first = descriptions.add(new juce::PluginDescription());
    first->name = "First";
    first->pluginFormatName = "VST3";
    first->uniqueId = 0x1111;
    first->fileOrIdentifier = "C:/Bundle.vst3";
    auto* second = descriptions.add(new juce::PluginDescription());
    second->name = "Second";
    second->pluginFormatName = "VST3";
    second->uniqueId = 0x2222;
    second->fileOrIdentifier = "C:/Bundle.vst3";

    const auto selectedFirst = selectPluginComponent(descriptions, first->createIdentifierString());
    const auto selectedSecond =
        selectPluginComponent(descriptions, second->createIdentifierString());
    ASSERT_TRUE(selectedFirst.has_value());
    ASSERT_TRUE(selectedSecond.has_value());
    EXPECT_EQ(selectedFirst->name, "First");
    EXPECT_EQ(selectedSecond->name, "Second");
    EXPECT_EQ(selectPluginComponent(descriptions, {})->name, "First");
    EXPECT_FALSE(selectPluginComponent(descriptions, "VST3-Missing-3333").has_value());

    const auto firstIdentifier = first->createIdentifierString();
    const auto secondIdentifier = second->createIdentifierString();
    first->fileOrIdentifier = "\\\\?\\C:\\Bundle.vst3";
    second->fileOrIdentifier = "\\\\?\\C:\\Bundle.vst3";
    const auto reselectedFirst = selectPluginComponent(descriptions, firstIdentifier);
    const auto reselectedSecond = selectPluginComponent(descriptions, secondIdentifier);
    ASSERT_TRUE(reselectedFirst.has_value());
    ASSERT_TRUE(reselectedSecond.has_value());
    EXPECT_EQ(reselectedFirst->name, "First");
    EXPECT_EQ(reselectedSecond->name, "Second");
}

TEST(PluginRackTest, LoadsOnlyTheRequestedComponentIdentifier) {
    juce::ScopedJuceInitialiser_GUI initialiser;
    juce::VST3PluginFormat format;
    juce::OwnedArray<juce::PluginDescription> descriptions;
    format.findAllTypesForFile(descriptions, RIFFRA_TEST_EFFECT_BUNDLE_PATH);
    ASSERT_FALSE(descriptions.isEmpty());
    const auto identifier = descriptions[0]->createIdentifierString();

    PluginLoadRequest request;
    request.path = RIFFRA_TEST_EFFECT_BUNDLE_PATH;
    request.pluginIdentifier = identifier;
    request.mode = PluginProcessingMode::offline;
    juce::String error;
    const auto loaded = BuildingPluginRack::load(request, kSampleRate, kBlockSize, error);
    ASSERT_TRUE(loaded.has_value()) << error;
    EXPECT_TRUE(loaded->isInstrument() == false);

    request.pluginIdentifier = "VST3-Missing-0";
    error.clear();
    const auto failed = BuildingPluginRack::load(request, kSampleRate, kBlockSize, error);
    ASSERT_FALSE(failed.has_value());
    EXPECT_TRUE(error.contains("pluginDescription"));
}

TEST(PluginRackTest, ProcessesMonoInputToStereoOutput) {
    ProcessorTrace trace;
    juce::String error;
    auto rack = makeRack(trace, error);
    ASSERT_NE(rack, nullptr) << error;

    std::array<float, kBlockSize> input{};
    std::array<float, kBlockSize> outputLeft{};
    std::array<float, kBlockSize> outputRight{};
    input.fill(0.25f);
    const std::array<const float*, 1> inputs{input.data()};
    const std::array<float*, 2> outputs{outputLeft.data(), outputRight.data()};
    rack->process(inputs.data(), 1, nullptr, 0, outputs.data(), 2, kBlockSize);

    EXPECT_FLOAT_EQ(outputLeft.front(), 0.5f);
    EXPECT_FLOAT_EQ(outputRight.back(), 0.5f);
}

TEST(PluginRackTest, SendsTransportAndStoppedBlockToProcessor) {
    ProcessorTrace trace;
    juce::String error;
    auto rack = makeRack(trace, error);
    ASSERT_NE(rack, nullptr) << error;
    std::array<float, kBlockSize> left{}, right{};
    const std::array<float*, 2> outputs{left.data(), right.data()};
    const TimelineTimebase timebase;
    PluginTransportPosition position{48'000, 48'000.0, 2.0,  90.0, 0.0, 3,        4,
                                     true,   false,    true, 0.0,  6.0, &timebase};
    rack->process(nullptr, 0, nullptr, 0, outputs.data(), 2, kBlockSize, nullptr, {},
                  position.samplePosition, true, &position);
    ASSERT_TRUE(trace.position.hasValue());
    EXPECT_EQ(*trace.position->getTimeInSamples(), 48'000);
    EXPECT_DOUBLE_EQ(*trace.position->getPpqPosition(), 2.0);
    EXPECT_DOUBLE_EQ(*trace.position->getBpm(), 90.0);
    EXPECT_EQ(trace.position->getTimeSignature()->numerator, 3);
    EXPECT_TRUE(trace.position->getIsPlaying());
    position.playing = false;
    rack->notifyTransportStopped(position, kBlockSize);
    ASSERT_TRUE(trace.position.hasValue());
    EXPECT_FALSE(trace.position->getIsPlaying());
    const auto processedBeforeBypass = trace.processBlockCount;
    rack->setBypassed(true);
    rack->notifyTransportStopped(position, kBlockSize);
    EXPECT_EQ(trace.processBlockCount, processedBeforeBypass);
}

TEST(PluginRackTest, ReturnsDrySignalWhenBypassed) {
    ProcessorTrace trace;
    juce::String error;
    auto rack = makeRack(trace, error);
    ASSERT_NE(rack, nullptr) << error;
    rack->setBypassed(true);
    std::array<float, kBlockSize> input{};
    std::array<float, kBlockSize> outputLeft{};
    std::array<float, kBlockSize> outputRight{};
    input.fill(0.25f);
    const std::array<const float*, 1> inputs{input.data()};
    const std::array<float*, 2> outputs{outputLeft.data(), outputRight.data()};
    rack->process(inputs.data(), 1, nullptr, 0, outputs.data(), 2, kBlockSize);

    EXPECT_FLOAT_EQ(outputLeft.front(), 0.25f);
    EXPECT_FLOAT_EQ(outputRight.back(), 0.25f);
}

TEST(PluginRackTest, ChangesAndReportsPluginPrograms) {
    ProcessorTrace trace;
    juce::String error;
    auto building = PluginRackTestPeer::makeBuilding(std::make_unique<TestProcessor>(trace),
                                                     kSampleRate, kBlockSize, error);
    ASSERT_TRUE(building.has_value()) << error;
    EXPECT_FALSE(building->applyProgram(2, error));
    EXPECT_EQ(trace.currentProgram, 0);
    EXPECT_TRUE(building->applyProgram(1, error)) << error;
    EXPECT_EQ(trace.currentProgram, 1);
    auto rack = std::move(*building).publish();

    const auto changed = rack->programStatus();
    EXPECT_EQ(changed.currentIndex, 1);
    ASSERT_EQ(changed.names.size(), 2u);
    EXPECT_EQ(changed.names[1], "Program 1");
}

TEST(PluginRackTest, RebuildRestoresStoredStateUnlessTheProgramChangedSinceTheReplacedRack) {
    // Arrange
    test::TemporaryDirectory directory;
    const auto stateFile = directory.get().getChildFile("program.vststate");
    ASSERT_TRUE(stateFile.replaceWithData("state", 5));
    juce::MemoryBlock storedState;
    storedState.append("state", 5);
    PluginStateSpec state;
    state.stateFilePath = stateFile.getFullPathName();
    state.programIndex = 1u;
    const auto rebuild = [&](const std::optional<ReplacedPluginRack>& replaced,
                             ProcessorTrace& trace, juce::String& error) {
        auto building = PluginRackTestPeer::makeBuilding(
            std::make_unique<TestProcessor>(trace, true), kSampleRate, kBlockSize, error);
        if (!building.has_value() || !applyBuildingPluginState(*building, state, replaced, error))
            return std::shared_ptr<LivePluginRack>{};
        return std::move(*building).publish();
    };
    juce::String error;
    ProcessorTrace loadedTrace;
    ProcessorTrace sameProgramTrace;
    ProcessorTrace changedProgramTrace;

    // Act
    const auto loaded = rebuild(std::nullopt, loadedTrace, error);
    const auto sameProgram = rebuild(ReplacedPluginRack{1u}, sameProgramTrace, error);
    const auto changedProgram = rebuild(ReplacedPluginRack{0u}, changedProgramTrace, error);

    // Assert
    ASSERT_NE(loaded, nullptr) << error;
    ASSERT_NE(sameProgram, nullptr) << error;
    ASSERT_NE(changedProgram, nullptr) << error;
    EXPECT_EQ(loadedTrace.currentProgram, 0);
    EXPECT_EQ(loaded->captureState(error)->stateData, storedState);
    EXPECT_EQ(sameProgramTrace.currentProgram, 0);
    EXPECT_EQ(sameProgram->captureState(error)->stateData, storedState);
    EXPECT_EQ(changedProgramTrace.currentProgram, 1);
    EXPECT_NE(changedProgram->captureState(error)->stateData, storedState);
    EXPECT_EQ(changedProgram->persistedProgramIndex(), std::optional<std::uint32_t>{1u});
}

TEST(PluginRackTest, GrowsTheParameterChangeQueueWhenThePluginAddsParameters) {
    ProcessorTrace trace;
    juce::String error;
    auto rack = makeRack(trace, error);
    ASSERT_NE(rack, nullptr) << error;

    PluginRackTestPeer::addParameterAndPublishCount(
        *rack, new juce::AudioParameterFloat("added", "Added", 0.0f, 1.0f, 0.5f));
    ASSERT_EQ(rack->parameterCount(), 1u);

    EXPECT_TRUE(rack->enqueueParameterUpdate(0, 0.75f));
    const auto state = rack->captureState(error);
    ASSERT_TRUE(state.has_value()) << error;
    ASSERT_EQ(state->parameterValues.size(), 1u);
    EXPECT_FLOAT_EQ(state->parameterValues[0], 0.75f);
}

TEST(PluginRackTest, AppliesLatestQueuedValuesAcrossDirtyWordBoundary) {
    ProcessorTrace trace;
    auto processor = std::make_unique<TestProcessor>(trace);
    const auto& parameters = processor->getParameters();
    for (int index = 0; index < 66; ++index)
        processor->addParameter(new juce::AudioParameterFloat(
            juce::ParameterID{"queued-" + juce::String(index), 1}, "Queued Parameter",
            juce::NormalisableRange<float>{0.0f, 1.0f}, 0.5f));
    juce::String error;
    auto rack = PluginRackTestPeer::install(std::move(processor), kSampleRate, kBlockSize, error);
    ASSERT_NE(rack, nullptr) << error;
    rack->enqueueParameterUpdate(63, 0.25f);
    rack->enqueueParameterUpdate(64, 0.75f);
    rack->enqueueParameterUpdate(63, 0.125f);
    std::array<float, kBlockSize> left{}, right{};
    const std::array<float*, 2> outputs{left.data(), right.data()};

    rack->process(nullptr, 0, nullptr, 0, outputs.data(), 2, kBlockSize);

    EXPECT_FLOAT_EQ(parameters[63]->getValue(), 0.125f);
    EXPECT_FLOAT_EQ(parameters[64]->getValue(), 0.75f);
    EXPECT_FLOAT_EQ(parameters[65]->getValue(), 0.5f);
}

TEST(PluginRackTest, AppliesParametersQueuedDuringTheParameterScan) {
    // Arrange
    ProcessorTrace trace;
    std::function<void()> onApplied;
    auto processor = std::make_unique<TestProcessor>(trace);
    juce::AudioProcessorParameter* queued = new juce::AudioParameterFloat(
        juce::ParameterID{"queued", 1}, "Queued", juce::NormalisableRange<float>{0.0f, 1.0f}, 0.5f);
    processor->addParameter(queued);
    processor->addParameter(new ReentrantParameter("reentrant", onApplied));
    juce::String error;
    auto rack = PluginRackTestPeer::install(std::move(processor), kSampleRate, kBlockSize, error);
    ASSERT_NE(rack, nullptr) << error;
    onApplied = [rack = rack.get()] { rack->enqueueParameterUpdate(0, 0.75f); };
    rack->enqueueParameterUpdate(0, 0.25f);
    rack->enqueueParameterUpdate(1, 1.0f);
    std::array<float, kBlockSize> left{}, right{};
    const std::array<float*, 2> outputs{left.data(), right.data()};

    // Act
    rack->process(nullptr, 0, nullptr, 0, outputs.data(), 2, kBlockSize);
    const auto afterFirstBlock = queued->getValue();
    rack->process(nullptr, 0, nullptr, 0, outputs.data(), 2, kBlockSize);

    // Assert
    EXPECT_FLOAT_EQ(afterFirstBlock, 0.25f);
    EXPECT_FLOAT_EQ(queued->getValue(), 0.75f);
}

TEST(PluginRackTest, RestoresParameterValuesWithoutGeneratingDisplayText) {
    ProcessorTrace trace;
    auto processor = std::make_unique<TestProcessor>(trace);
    int displayCalls = 0;
    const auto attributes = juce::AudioParameterFloatAttributes().withStringFromValueFunction(
        [&displayCalls](float value, int) {
            ++displayCalls;
            return juce::String(value);
        });
    processor->addParameter(new juce::AudioParameterFloat(
        juce::ParameterID{"restore", 1}, "Restore", juce::NormalisableRange<float>{0.0f, 1.0f},
        0.5f, attributes));
    juce::String error;
    auto building =
        PluginRackTestPeer::makeBuilding(std::move(processor), kSampleRate, kBlockSize, error);
    ASSERT_TRUE(building.has_value()) << error;
    PluginStateSpec state;
    state.parameterValues = {0.75f};

    ASSERT_TRUE(building->applyPersistedState(state, error)) << error;
    auto rack = std::move(*building).publish();

    EXPECT_EQ(displayCalls, 0);
    const auto saved = rack->captureState(error);
    ASSERT_TRUE(saved.has_value()) << error;
    EXPECT_FLOAT_EQ(saved->parameterValues[0], 0.75f);
}

TEST(PluginRackTest, ApproximatesOnlyStableMonotonicNumericDisplays) {
    ProcessorTrace trace;
    auto processor = std::make_unique<TestProcessor>(trace);
    const auto makeParameter = [](const char* id, int precision, bool descending,
                                  bool nonmonotonic) {
        const auto attributes =
            juce::AudioParameterFloatAttributes()
                .withLabel("dB")
                .withStringFromValueFunction([=](float value, int) {
                    const auto shown =
                        nonmonotonic ? std::abs(value) : (descending ? -value : value);
                    return juce::String(shown, precision) + " dB";
                })
                .withValueFromStringFunction([](const juce::String&) { return 0.0f; });
        return new juce::AudioParameterFloat(juce::ParameterID{id, 1}, id,
                                             juce::NormalisableRange<float>{-10.0f, 10.0f}, 0.0f,
                                             attributes);
    };
    processor->addParameter(makeParameter("one-decimal", 1, false, false));
    processor->addParameter(makeParameter("two-decimal", 2, true, false));
    processor->addParameter(makeParameter("nonmonotonic", 2, false, true));
    processor->addParameter(
        new juce::AudioParameterChoice(juce::ParameterID{"discrete", 1}, "Discrete",
                                       juce::StringArray{"-10.00 dB", "-4.12 dB", "0.00 dB"}, 0));
    processor->addParameter(new juce::AudioParameterChoice(juce::ParameterID{"choice", 1}, "Choice",
                                                           juce::StringArray{"Cold", "Warm"}, 0));
    const auto counter = std::make_shared<int>(0);
    const auto unstable =
        juce::AudioParameterFloatAttributes()
            .withStringFromValueFunction([counter](float value, int) {
                return juce::String(value + static_cast<float>((*counter)++ % 2), 2) + " dB";
            })
            .withValueFromStringFunction([](const juce::String&) { return 0.0f; });
    processor->addParameter(
        new juce::AudioParameterFloat(juce::ParameterID{"unstable", 1}, "Unstable",
                                      juce::NormalisableRange<float>{0.0f, 10.0f}, 0.0f, unstable));
    const auto gain =
        juce::AudioParameterFloatAttributes()
            .withStringFromValueFunction([](float value, int) {
                return value <= -10.0f ? juce::String("-inf") : juce::String(value, 2) + " dB";
            })
            .withValueFromStringFunction([](const juce::String&) { return 0.0f; });
    processor->addParameter(
        new juce::AudioParameterFloat(juce::ParameterID{"gain", 1}, "Gain",
                                      juce::NormalisableRange<float>{-10.0f, 10.0f}, 0.0f, gain));
    juce::String error;
    auto rack = PluginRackTestPeer::install(std::move(processor), kSampleRate, kBlockSize, error);
    ASSERT_NE(rack, nullptr) << error;
    const auto convert = [&](int index, const juce::String& value, bool nearest) {
        error.clear();
        return PluginRackTestPeer::parameterValueForText(*rack, index, value, nearest, error);
    };

    EXPECT_FALSE(convert(0, "-4.06 dB", false).has_value());
    const auto rounded = convert(0, "-4.06 dB", true);
    ASSERT_TRUE(rounded.has_value()) << error;
    EXPECT_EQ(PluginRackTestPeer::parameterDisplayValue(*rack, 0, *rounded, error), "-4.1 dB");
    const auto decreasing = convert(1, "-4.006 dB", true);
    ASSERT_TRUE(decreasing.has_value()) << error;
    EXPECT_EQ(PluginRackTestPeer::parameterDisplayValue(*rack, 1, *decreasing, error), "-4.01 dB");
    const auto discrete = convert(3, "-4.00 dB", true);
    ASSERT_TRUE(discrete.has_value()) << error;
    EXPECT_FLOAT_EQ(*discrete, 0.5f);
    EXPECT_FALSE(convert(2, "4.51 dB", true).has_value());
    EXPECT_TRUE(error.contains("not monotonic"));
    EXPECT_FALSE(convert(0, "-4.06 Hz", true).has_value());
    EXPECT_FALSE(convert(0, "-11 dB", true).has_value());
    EXPECT_FALSE(convert(4, "Warm", true).has_value());
    EXPECT_TRUE(convert(4, "Warm", false).has_value());
    EXPECT_FALSE(convert(5, "4.56 dB", true).has_value());
    EXPECT_TRUE(error.contains("unstable"));
    const auto gainResult = convert(6, "-4.006 dB", true);
    ASSERT_TRUE(gainResult.has_value()) << error;
    EXPECT_EQ(PluginRackTestPeer::parameterDisplayValue(*rack, 6, *gainResult, error), "-4.01 dB");
}

TEST(PluginRackTest, RestoresPersistedPluginState) {
    juce::String error;
    auto building = PluginRackTestPeer::makeBuilding(std::make_unique<StateTestProcessor>(),
                                                     kSampleRate, kBlockSize, error);
    ASSERT_TRUE(building.has_value()) << error;
    PluginStateSpec initial;
    initial.parameterValues = {0.75f};
    ASSERT_TRUE(building->applyPersistedState(initial, error)) << error;
    auto rack = std::move(*building).publish();

    juce::AudioBuffer<float> output(2, kBlockSize);
    const auto process = [&] {
        rack->process(nullptr, 0, nullptr, 0, output.getArrayOfWritePointers(), 2, kBlockSize);
    };
    process();
    const auto saved = rack->captureState(error);
    ASSERT_TRUE(saved.has_value()) << error;
    auto opaqueState = *saved;
    opaqueState.parameterValues.clear();

    for (const auto& state : {*saved, opaqueState}) {
        auto restoredBuilding = PluginRackTestPeer::makeBuilding(
            std::make_unique<StateTestProcessor>(), kSampleRate, kBlockSize, error);
        ASSERT_TRUE(restoredBuilding.has_value()) << error;
        ASSERT_TRUE(PluginRackTestPeer::applyStateData(*restoredBuilding, state, error)) << error;
        auto restored = std::move(*restoredBuilding).publish();
        const auto captured = restored->captureState(error);
        ASSERT_TRUE(captured.has_value()) << error;
        EXPECT_NEAR(captured->parameterValues[0], 0.75f, 0.0001f);
        std::array<float, kBlockSize> left{}, right{};
        const std::array<float*, 2> outputs{left.data(), right.data()};
        restored->process(nullptr, 0, nullptr, 0, outputs.data(), 2, kBlockSize);
        const auto parameters = restored->parameters();
        ASSERT_FALSE(parameters.empty());
        EXPECT_NEAR(parameters[0].value, 0.75f, 0.0001f);
    }
}

TEST(PluginRackTest, PassesMidiToInstrumentProcessor) {
    InstrumentTrace trace;
    juce::String error;
    auto rack = PluginRackTestPeer::installInstrument(
        std::make_unique<TestInstrumentProcessor>(trace), kSampleRate, kBlockSize, error);
    ASSERT_NE(rack, nullptr) << error;

    EXPECT_TRUE(rack->isInstrument());
    EXPECT_EQ(rack->status().inputChannels, 0);
    EXPECT_EQ(rack->status().outputChannels, 2);

    std::array<float, kBlockSize> outputLeft{};
    std::array<float, kBlockSize> outputRight{};
    const std::array<float*, 2> outputs{outputLeft.data(), outputRight.data()};
    juce::MidiBuffer midi;
    midi.addEvent(juce::MidiMessage::noteOn(1, 60, 0.8f), 0);
    rack->process(nullptr, 0, nullptr, 0, outputs.data(), 2, kBlockSize, &midi);

    ASSERT_EQ(trace.midiMessageCount, 1);
    EXPECT_TRUE(trace.lastMidiMessage.isNoteOn());
    EXPECT_EQ(trace.lastMidiMessage.getNoteNumber(), 60);
    EXPECT_EQ(trace.lastMidiMessage.getVelocity(), static_cast<juce::uint8>(102));

    midi.clear();
    midi.addEvent(juce::MidiMessage::noteOff(1, 60), 0);
    rack->process(nullptr, 0, nullptr, 0, outputs.data(), 2, kBlockSize, &midi);
    ASSERT_EQ(trace.midiMessageCount, 2);
    EXPECT_TRUE(trace.lastMidiMessage.isNoteOff());
    EXPECT_EQ(trace.lastMidiMessage.getNoteNumber(), 60);
}

TEST(PluginRackTest, EnforcesMidiCapacityForTimelineAndQueuedEvents) {
    {
        InstrumentTrace trace;
        juce::String error;
        auto rack = PluginRackTestPeer::installInstrument(
            std::make_unique<TestInstrumentProcessor>(trace), kSampleRate, kBlockSize, error);
        ASSERT_NE(rack, nullptr) << error;
        ASSERT_TRUE(rack->prepareTimelineMidiCapacity(257, error)) << error;

        juce::MidiBuffer timeline;
        for (int index = 0; index < 257; ++index)
            ASSERT_TRUE(
                timeline.addEvent(juce::MidiMessage::noteOn(1, 60, static_cast<juce::uint8>(100)),
                                  index % kBlockSize));
        std::array<float, kBlockSize> outputLeft{};
        std::array<float, kBlockSize> outputRight{};
        const std::array<float*, 2> outputs{outputLeft.data(), outputRight.data()};

        rack->process(nullptr, 0, nullptr, 0, outputs.data(), 2, kBlockSize, &timeline);

        EXPECT_EQ(trace.midiMessageCount, 257);
        EXPECT_EQ(rack->status().droppedMidiEvents, 0);
    }

    {
        InstrumentTrace trace;
        juce::String error;
        auto rack = PluginRackTestPeer::installInstrument(
            std::make_unique<TestInstrumentProcessor>(trace), kSampleRate, kBlockSize, error);
        ASSERT_NE(rack, nullptr) << error;

        std::array<std::uint8_t, 257> raw{};
        raw.front() = 0xf0;
        raw.back() = 0xf7;
        juce::MidiBuffer timeline;
        ASSERT_TRUE(
            timeline.addEvent(juce::MidiMessage(raw.data(), static_cast<int>(raw.size())), 0));
        std::array<float, kBlockSize> outputLeft{};
        std::array<float, kBlockSize> outputRight{};
        const std::array<float*, 2> outputs{outputLeft.data(), outputRight.data()};

        rack->process(nullptr, 0, nullptr, 0, outputs.data(), 2, kBlockSize, &timeline);

        EXPECT_EQ(trace.midiMessageCount, 0);
        EXPECT_EQ(rack->status().droppedMidiEvents, 1);
    }

    {
        InstrumentTrace trace;
        juce::String error;
        auto rack = PluginRackTestPeer::installInstrument(
            std::make_unique<TestInstrumentProcessor>(trace), kSampleRate, kBlockSize, error);
        ASSERT_NE(rack, nullptr) << error;

        for (int index = 0; index < 257; ++index) {
            const bool accepted =
                rack->enqueueMidi(juce::MidiMessage::noteOn(1, 60, static_cast<juce::uint8>(100)));
            EXPECT_EQ(accepted, index < 256);
        }

        EXPECT_EQ(rack->status().droppedMidiEvents, 1);
    }

    {
        InstrumentTrace trace;
        juce::String error;
        auto rack = PluginRackTestPeer::installInstrument(
            std::make_unique<TestInstrumentProcessor>(trace), kSampleRate, kBlockSize, error);
        ASSERT_NE(rack, nullptr) << error;

        std::array<float, kBlockSize> outputLeft{};
        std::array<float, kBlockSize> outputRight{};
        const std::array<float*, 2> outputs{outputLeft.data(), outputRight.data()};
        ASSERT_TRUE(rack->enqueueMidi(juce::MidiMessage::noteOn(1, 64, 0.5f)));
        rack->process(nullptr, 0, nullptr, 0, outputs.data(), 2, kBlockSize);

        ASSERT_EQ(trace.midiMessageCount, 1);
        EXPECT_TRUE(trace.lastMidiMessage.isNoteOn());
        EXPECT_EQ(trace.lastMidiMessage.getNoteNumber(), 64);
    }

    {
        InstrumentTrace trace;
        juce::String error;
        auto rack = PluginRackTestPeer::installInstrument(
            std::make_unique<TestInstrumentProcessor>(trace), kSampleRate, kBlockSize, error);
        ASSERT_NE(rack, nullptr) << error;

        std::array<std::uint8_t, 256> raw{};
        raw.front() = 0xf0;
        raw.back() = 0xf7;
        for (int index = 0; index < 256; ++index)
            ASSERT_TRUE(
                rack->enqueueMidi(juce::MidiMessage(raw.data(), static_cast<int>(raw.size()))));

        std::array<float, kBlockSize> outputLeft{};
        std::array<float, kBlockSize> outputRight{};
        const std::array<float*, 2> outputs{outputLeft.data(), outputRight.data()};
        rack->process(nullptr, 0, nullptr, 0, outputs.data(), 2, kBlockSize);

        EXPECT_EQ(trace.midiMessageCount, 256);
        EXPECT_EQ(rack->status().droppedMidiEvents, 0);
    }

    {
        InstrumentTrace trace;
        juce::String error;
        auto rack = PluginRackTestPeer::installInstrument(
            std::make_unique<TestInstrumentProcessor>(trace), kSampleRate, kBlockSize, error);
        ASSERT_NE(rack, nullptr) << error;
        std::array<float, kBlockSize> outputLeft{};
        std::array<float, kBlockSize> outputRight{};
        const std::array<float*, 2> outputs{outputLeft.data(), outputRight.data()};

        rack->allNotesOff();
        ASSERT_TRUE(rack->enqueueMidi(juce::MidiMessage::noteOn(1, 60, 0.8f)));
        rack->process(nullptr, 0, nullptr, 0, outputs.data(), 2, kBlockSize);

        ASSERT_EQ(trace.midiMessages.size(), 49u);
        EXPECT_TRUE(trace.midiMessages.front().isController());
        EXPECT_TRUE(trace.midiMessages.back().isNoteOn());
        EXPECT_TRUE(trace.noteHeld);
    }
}

TEST(PluginRackTest, SendsPanicControllersOnEveryMidiChannel) {
    // Arrange
    InstrumentTrace trace;
    juce::String error;
    auto rack = PluginRackTestPeer::installInstrument(
        std::make_unique<TestInstrumentProcessor>(trace), kSampleRate, kBlockSize, error);
    ASSERT_NE(rack, nullptr) << error;
    std::array<float, kBlockSize> outputLeft{};
    std::array<float, kBlockSize> outputRight{};
    const std::array<float*, 2> outputs{outputLeft.data(), outputRight.data()};

    // Act
    rack->allNotesOff();
    rack->process(nullptr, 0, nullptr, 0, outputs.data(), 2, kBlockSize);

    // Assert
    ASSERT_EQ(trace.midiMessages.size(), 48u);
    for (int channel = 1; channel <= 16; ++channel) {
        const auto offset = static_cast<std::size_t>((channel - 1) * 3);
        EXPECT_TRUE(trace.midiMessages[offset].isController());
        EXPECT_EQ(trace.midiMessages[offset].getChannel(), channel);
        EXPECT_EQ(trace.midiMessages[offset].getControllerNumber(), 123);
        EXPECT_EQ(trace.midiMessages[offset].getControllerValue(), 0);

        EXPECT_TRUE(trace.midiMessages[offset + 1].isController());
        EXPECT_EQ(trace.midiMessages[offset + 1].getChannel(), channel);
        EXPECT_EQ(trace.midiMessages[offset + 1].getControllerNumber(), 120);
        EXPECT_EQ(trace.midiMessages[offset + 1].getControllerValue(), 0);

        EXPECT_TRUE(trace.midiMessages[offset + 2].isController());
        EXPECT_EQ(trace.midiMessages[offset + 2].getChannel(), channel);
        EXPECT_EQ(trace.midiMessages[offset + 2].getControllerNumber(), 64);
        EXPECT_EQ(trace.midiMessages[offset + 2].getControllerValue(), 0);
    }
}

TEST(PluginRackTest, BindsStableParameterIdsAndAppliesAutomationBeforeRealVstProcessing) {
    // Arrange
    juce::ScopedJuceInitialiser_GUI initialiser;
    PluginLoadRequest request;
    request.path = RIFFRA_TEST_EFFECT_BUNDLE_PATH;
    request.mode = PluginProcessingMode::offline;
    juce::String error;
    auto building = BuildingPluginRack::load(request, kSampleRate, kBlockSize, error);
    ASSERT_TRUE(building.has_value()) << error;
    auto rack = std::move(*building).publish();
    const auto parameters = rack->parameters();
    ASSERT_FALSE(parameters.empty());
    ASSERT_TRUE(parameters[0].parameterId.has_value());
    const auto state = rack->captureState(error);
    ASSERT_TRUE(state.has_value()) << error;
    PluginStateSpec projectedState;
    projectedState.parameterValues = state->parameterValues;
    if (!state->stateData.isEmpty()) projectedState.stateFilePath = juce::String("state.vststate");
    AutomationRuntime lane;
    lane.setPoints({{0, 0.25f}, {32, 0.75f}}, true);
    AutomationBindingFailure failure = AutomationBindingFailure::invalidParameter;
    auto binding = rack->bindAutomation(*parameters[0].parameterId, lane, projectedState, true,
                                        failure, error);
    ASSERT_TRUE(binding.has_value()) << error;
    EXPECT_FLOAT_EQ(binding->staticValue, state->parameterValues[0]);
    std::array<PluginParameterAutomation, 1> bindings{std::move(*binding)};
    std::array<float, 32> input, left{}, right{};
    input.fill(0.25f);
    const std::array<const float*, 1> inputs{input.data()};
    const std::array<float*, 2> outputs{left.data(), right.data()};

    // Act / Assert
    rack->process(inputs.data(), 1, nullptr, 0, outputs.data(), 2, 32, nullptr, bindings, 0, true);
    EXPECT_NEAR(left.back(), 0.0625f, 0.0001f);
    rack->process(inputs.data(), 1, nullptr, 0, outputs.data(), 2, 32, nullptr, bindings, 32, true);
    EXPECT_NEAR(left.back(), 0.1875f, 0.0001f);
    EXPECT_TRUE(rack->isAutomationActive());
    rack->process(inputs.data(), 1, nullptr, 0, outputs.data(), 2, 32, nullptr, {}, 48, true);
    const auto restoredState = rack->captureState(error);
    ASSERT_TRUE(restoredState.has_value()) << error;
    EXPECT_NEAR(restoredState->parameterValues[0], state->parameterValues[0], 0.0001f);
    EXPECT_NEAR(rack->parameters()[0].value, state->parameterValues[0], 0.0001f);
    rack->process(inputs.data(), 1, nullptr, 0, outputs.data(), 2, 32, nullptr, bindings, 64,
                  false);
    EXPECT_NEAR(rack->parameters()[0].value, state->parameterValues[0], 0.0001f);
    EXPECT_FALSE(
        rack->bindAutomation("absent-parameter", lane, projectedState, true, failure, error)
            .has_value());
    EXPECT_EQ(failure, AutomationBindingFailure::laneUnavailable);
    EXPECT_EQ(error, "automation parameter ID is not present: absent-parameter");
    const auto discrete =
        std::find_if(parameters.begin(), parameters.end(), [](const auto& parameter) {
            return parameter.discrete && parameter.parameterId.has_value();
        });
    ASSERT_NE(discrete, parameters.end());
    EXPECT_FALSE(
        rack->bindAutomation(*discrete->parameterId, lane, projectedState, false, failure, error)
            .has_value());
    EXPECT_EQ(failure, AutomationBindingFailure::laneUnavailable);
    EXPECT_TRUE(
        rack->bindAutomation(*discrete->parameterId, lane, projectedState, true, failure, error)
            .has_value());
}

TEST(PluginRackTest, PersistedStateCapturesUnreadPluginAndCachesUntilChanged) {
    // Arrange: a freshly inserted device has no persisted state to restore.
    ProcessorTrace trace;
    trace.opaqueState = 7;
    juce::String error;
    auto building = PluginRackTestPeer::makeBuilding(std::make_unique<TestProcessor>(trace, true),
                                                     kSampleRate, kBlockSize, error);
    ASSERT_TRUE(building.has_value()) << error;
    ASSERT_TRUE(building->applyPersistedState({}, error)) << error;
    auto rack = std::move(*building).publish();
    test::TemporaryDirectory directory;

    // Act
    const auto captured = rack->captureState(error);
    const auto cached = rack->captureState(error);

    // Assert
    ASSERT_TRUE(captured.has_value()) << error;
    EXPECT_FALSE(captured->stateData.isEmpty());
    EXPECT_EQ(cached, captured);
    EXPECT_EQ(trace.stateCaptureCount, 1);

    ASSERT_TRUE(rack->enqueueParameterUpdate(0, 0.9f));
    juce::AudioBuffer<float> scratch(2, kBlockSize);
    rack->process(nullptr, 0, nullptr, 0, scratch.getArrayOfWritePointers(), 2, kBlockSize);
    ASSERT_TRUE(rack->captureState(error).has_value()) << error;
    EXPECT_EQ(trace.stateCaptureCount, 2);

    // A plugin reporting no state is a valid capture, not a reason to ask again.
    trace.opaqueState = 0;
    auto emptyBuilding = PluginRackTestPeer::makeBuilding(
        std::make_unique<TestProcessor>(trace, true), kSampleRate, kBlockSize, error);
    ASSERT_TRUE(emptyBuilding.has_value()) << error;
    ASSERT_TRUE(emptyBuilding->applyPersistedState({}, error)) << error;
    auto emptyRack = std::move(*emptyBuilding).publish();
    const auto empty = emptyRack->captureState(error);
    const auto emptyAgain = emptyRack->captureState(error);
    ASSERT_TRUE(empty.has_value()) << error;
    EXPECT_TRUE(empty->stateData.isEmpty());
    EXPECT_EQ(emptyAgain, empty);
    EXPECT_EQ(trace.stateCaptureCount, 3);

    // A plugin's serializer need not reproduce all inputs needed for restoration.
    const auto restoredFile = directory.get().getChildFile("restored.vststate");
    ASSERT_TRUE(restoredFile.replaceWithData("state", 5));
    auto restoredBuilding = PluginRackTestPeer::makeBuilding(
        std::make_unique<TestProcessor>(trace, true), kSampleRate, kBlockSize, error);
    ASSERT_TRUE(restoredBuilding.has_value()) << error;
    PluginStateSpec restoredSpec;
    restoredSpec.stateFilePath = restoredFile.getFullPathName();
    ASSERT_TRUE(restoredBuilding->applyPersistedState(restoredSpec, error)) << error;
    auto restoredRack = std::move(*restoredBuilding).publish();
    const auto accepted = restoredRack->captureState(error);
    ASSERT_TRUE(accepted.has_value()) << error;
    juce::MemoryBlock expectedState;
    expectedState.append("state", 5);
    EXPECT_EQ(accepted->stateData, expectedState);
    ASSERT_EQ(accepted->parameterValues.size(), 1u);
    EXPECT_FLOAT_EQ(accepted->parameterValues[0], 0.5f);
    EXPECT_EQ(trace.stateCaptureCount, 3);

    // Host bypass must not rewrite the plugin's opaque data.
    for (const auto bypass : {true, false}) {
        restoredRack->setBypassed(bypass);
        const auto bypassed = restoredRack->captureState(error);
        ASSERT_TRUE(bypassed.has_value()) << error;
        EXPECT_EQ(bypassed->stateData, expectedState);
        EXPECT_EQ(bypassed->bypassed, bypass);
    }
    auto invalidBuilding = PluginRackTestPeer::makeBuilding(
        std::make_unique<TestProcessor>(trace, true), kSampleRate, kBlockSize, error);
    ASSERT_TRUE(invalidBuilding.has_value()) << error;
    auto invalid = restoredSpec;
    invalid.stateFilePath = directory.get().getChildFile("missing.vststate").getFullPathName();
    EXPECT_FALSE(invalidBuilding->applyPersistedState(invalid, error));
    EXPECT_TRUE(error.contains("could not be read"));
    EXPECT_EQ(trace.stateCaptureCount, 3);

    // Editing the restored device still captures its new state.
    ASSERT_TRUE(restoredRack->enqueueParameterUpdate(0, 0.25f));
    restoredRack->process(nullptr, 0, nullptr, 0, scratch.getArrayOfWritePointers(), 2, kBlockSize);
    const auto edited = restoredRack->captureState(error);
    ASSERT_TRUE(edited.has_value()) << error;
    EXPECT_NE(edited->stateData, expectedState);
    EXPECT_FLOAT_EQ(edited->parameterValues[0], 0.25f);
    EXPECT_EQ(trace.stateCaptureCount, 4);
}

TEST(PluginRackTest, WritesAndRestoresPluginStateThroughStateFiles) {
    // Arrange
    juce::ScopedJuceInitialiser_GUI initialiser;
    juce::String error;
    auto rack = PluginRackTestPeer::install(std::make_unique<StateTestProcessor>(), kSampleRate,
                                            kBlockSize, error);
    ASSERT_NE(rack, nullptr) << error;
    juce::AudioBuffer<float> output(2, kBlockSize);
    ASSERT_TRUE(rack->enqueueParameterUpdate(0, 0.75f));
    rack->process(nullptr, 0, nullptr, 0, output.getArrayOfWritePointers(), 2, kBlockSize);
    const auto captured = rack->captureState(error);
    ASSERT_TRUE(captured.has_value()) << error;
    ASSERT_FALSE(captured->stateData.isEmpty());
    test::TemporaryDirectory directory;
    ProtocolOutput protocolOutput;
    protocolOutput.setStateDirectory(directory.get().getFullPathName());

    // Act: the IPC output layer writes the raw state and a rebuilt rack restores it.
    PluginStateSpec wireState;
    ASSERT_TRUE(protocolOutput.publishPluginState(*captured, wireState, error)) << error;
    ASSERT_TRUE(wireState.stateFilePath.has_value());
    const juce::File stateFile(*wireState.stateFilePath);
    juce::MemoryBlock fileContents;
    ASSERT_TRUE(stateFile.loadFileAsData(fileContents));
    auto building = PluginRackTestPeer::makeBuilding(std::make_unique<StateTestProcessor>(),
                                                     kSampleRate, kBlockSize, error);
    ASSERT_TRUE(building.has_value()) << error;
    ASSERT_TRUE(building->applyPersistedState(wireState, error)) << error;
    auto restoredRack = std::move(*building).publish();
    const auto restored = restoredRack->captureState(error);
    ASSERT_TRUE(restored.has_value()) << error;
    const auto repeated = restoredRack->captureState(error);

    // Assert
    EXPECT_EQ(fileContents, captured->stateData);
    ASSERT_FALSE(restored->parameterValues.empty());
    EXPECT_NEAR(restored->parameterValues[0], 0.75f, 0.0001f);
    EXPECT_EQ(repeated, restored);
}

TEST(PluginRackTest, AutomationBindingUsesProjectedStateWithoutCapturingPluginState) {
    // Arrange
    ProcessorTrace trace;
    juce::String error;
    auto rack = PluginRackTestPeer::install(std::make_unique<TestProcessor>(trace, true),
                                            kSampleRate, kBlockSize, error);
    ASSERT_NE(rack, nullptr) << error;
    const auto parameters = rack->parameters();
    ASSERT_EQ(parameters.size(), 1u);
    ASSERT_TRUE(parameters[0].parameterId.has_value());
    PluginStateSpec projected;
    projected.parameterValues = {0.4f};
    AutomationRuntime lane;
    lane.setPoints({{0, 0.25f}, {32, 0.75f}}, true);

    // Act
    AutomationBindingFailure failure = AutomationBindingFailure::invalidParameter;
    const auto binding =
        rack->bindAutomation(*parameters[0].parameterId, lane, projected, true, failure, error);

    // Assert
    ASSERT_TRUE(binding.has_value()) << error;
    EXPECT_FLOAT_EQ(binding->staticValue, projected.parameterValues[0]);
    EXPECT_EQ(trace.stateCaptureCount, 0);

    // An installed plugin may retain an old lane whose parameter is no longer automatable.
    PluginRackTestPeer::addParameterAndPublishCount(
        *rack, new juce::AudioParameterFloat(
                   juce::ParameterID{"test.manual", 1}, "Manual Parameter",
                   juce::NormalisableRange<float>{0.0f, 1.0f}, 0.5f,
                   juce::AudioParameterFloatAttributes().withAutomatable(false)));
    const auto unavailable =
        rack->bindAutomation("test.manual", lane, projected, true, failure, error);
    EXPECT_FALSE(unavailable.has_value());
    EXPECT_EQ(failure, AutomationBindingFailure::laneUnavailable);
    EXPECT_EQ(error,
              "automation parameter is not automatable with this interpolation: test.manual");

    // A newly duplicated stable ID must never bind to its first matching parameter.
    PluginRackTestPeer::addParameterAndPublishCount(
        *rack,
        new juce::AudioParameterFloat(juce::ParameterID{"test.parameter", 1}, "Duplicate Parameter",
                                      juce::NormalisableRange<float>{0.0f, 1.0f}, 0.25f));
    const auto parametersAfterDuplicate = rack->parameters();
    ASSERT_EQ(parametersAfterDuplicate.size(), 3u);
    EXPECT_FALSE(parametersAfterDuplicate[0].parameterId.has_value());
    EXPECT_FALSE(parametersAfterDuplicate[2].parameterId.has_value());
    const auto ambiguous =
        rack->bindAutomation("test.parameter", lane, projected, true, failure, error);
    EXPECT_FALSE(ambiguous.has_value());
    EXPECT_EQ(failure, AutomationBindingFailure::laneUnavailable);
    EXPECT_EQ(error, "automation parameter ID is ambiguous: test.parameter");
    EXPECT_FALSE(rack->setAutomationPreview("test.parameter", 7, 0.5f, error));
    EXPECT_EQ(error, "automation parameter ID is ambiguous: test.parameter");
}

TEST(PluginRackTest, ReportsAuxiliaryInputCapabilityWithoutEnablingIt) {
    // Arrange
    SidechainTrace trace;
    juce::String error;

    // Act
    auto rack =
        PluginRackTestPeer::install(std::make_unique<TestSidechainProcessor>(true, true, trace),
                                    kSampleRate, kBlockSize, error);

    // Assert
    ASSERT_NE(rack, nullptr) << error;
    const auto status = rack->status();
    EXPECT_TRUE(status.sidechain.available);
    EXPECT_TRUE(status.sidechain.mono);
    EXPECT_TRUE(status.sidechain.stereo);
    EXPECT_EQ(status.sidechain.channels, 0);
    EXPECT_FALSE(status.sidechain.reason.has_value());

    std::array<float, kBlockSize> left{};
    std::array<float, kBlockSize> right{};
    std::array<float, kBlockSize> outputLeft{};
    std::array<float, kBlockSize> outputRight{};
    left.fill(0.25f);
    right.fill(-0.25f);
    const std::array<const float*, 2> inputs{left.data(), right.data()};
    const std::array<float*, 2> outputs{outputLeft.data(), outputRight.data()};
    rack->process(inputs.data(), 2, nullptr, 0, outputs.data(), 2, kBlockSize);
    EXPECT_EQ(trace.bufferChannels, 2);
    EXPECT_EQ(trace.auxBusChannels, 0);
    EXPECT_FLOAT_EQ(outputLeft[0], 0.25f);
    EXPECT_FLOAT_EQ(outputRight[0], -0.25f);
}

TEST(PluginRackTest, ProcessesStereoAuxiliaryInputAtItsBufferOffsets) {
    // Arrange
    SidechainTrace trace;
    juce::String error;
    auto rack =
        PluginRackTestPeer::install(std::make_unique<TestSidechainProcessor>(true, true, trace),
                                    kSampleRate, kBlockSize, error, false, true);
    ASSERT_NE(rack, nullptr) << error;
    const auto status = rack->status();
    EXPECT_EQ(status.sidechain.channels, 2);
    EXPECT_FALSE(status.sidechain.reason.has_value());

    std::array<float, kBlockSize> left{};
    std::array<float, kBlockSize> right{};
    std::array<float, kBlockSize> auxLeft{};
    std::array<float, kBlockSize> auxRight{};
    std::array<float, kBlockSize> outputLeft{};
    std::array<float, kBlockSize> outputRight{};
    left.fill(0.25f);
    right.fill(-0.25f);
    auxLeft.fill(0.5f);
    auxRight.fill(0.125f);
    const std::array<const float*, 2> inputs{left.data(), right.data()};
    const std::array<const float*, 2> aux{auxLeft.data(), auxRight.data()};
    const std::array<float*, 2> outputs{outputLeft.data(), outputRight.data()};

    // Act
    rack->process(inputs.data(), 2, aux.data(), 2, outputs.data(), 2, kBlockSize);

    // Assert
    EXPECT_EQ(trace.bufferChannels, 4);
    EXPECT_EQ(trace.auxBusChannels, 2);
    EXPECT_FLOAT_EQ(trace.auxPeak, 0.5f);
    EXPECT_FLOAT_EQ(outputLeft[0], 0.75f);
    EXPECT_FLOAT_EQ(outputRight[0], -0.125f);
}

TEST(PluginRackTest, FoldsStereoAuxiliaryAudioIntoAMonoBus) {
    // Arrange
    SidechainTrace trace;
    juce::String error;
    auto rack =
        PluginRackTestPeer::install(std::make_unique<TestSidechainProcessor>(true, false, trace),
                                    kSampleRate, kBlockSize, error, false, true);
    ASSERT_NE(rack, nullptr) << error;
    const auto status = rack->status();
    EXPECT_TRUE(status.sidechain.mono);
    EXPECT_FALSE(status.sidechain.stereo);
    EXPECT_EQ(status.sidechain.channels, 1);

    std::array<float, kBlockSize> left{};
    std::array<float, kBlockSize> right{};
    std::array<float, kBlockSize> auxLeft{};
    std::array<float, kBlockSize> auxRight{};
    std::array<float, kBlockSize> outputLeft{};
    std::array<float, kBlockSize> outputRight{};
    left.fill(0.4f);
    right.fill(0.2f);
    auxLeft.fill(1.0f);
    auxRight.fill(0.2f);
    const std::array<const float*, 2> inputs{left.data(), right.data()};
    const std::array<const float*, 2> aux{auxLeft.data(), auxRight.data()};
    const std::array<float*, 2> outputs{outputLeft.data(), outputRight.data()};

    // Act
    rack->process(inputs.data(), 2, aux.data(), 2, outputs.data(), 2, kBlockSize);

    // Assert
    EXPECT_EQ(trace.bufferChannels, 3);
    EXPECT_EQ(trace.auxBusChannels, 1);
    EXPECT_FLOAT_EQ(trace.auxPeak, 0.6f);
    EXPECT_FLOAT_EQ(outputLeft[0], 1.0f);
    EXPECT_FLOAT_EQ(outputRight[0], 0.8f);
}

TEST(PluginRackTest, FeedsSilenceWhenNoSidechainAudioIsConnected) {
    // Arrange
    SidechainTrace trace;
    juce::String error;
    auto rack =
        PluginRackTestPeer::install(std::make_unique<TestSidechainProcessor>(true, true, trace),
                                    kSampleRate, kBlockSize, error, false, true);
    ASSERT_NE(rack, nullptr) << error;
    std::array<float, kBlockSize> left{};
    std::array<float, kBlockSize> right{};
    std::array<float, kBlockSize> outputLeft{};
    std::array<float, kBlockSize> outputRight{};
    left.fill(0.25f);
    right.fill(-0.25f);
    const std::array<const float*, 2> inputs{left.data(), right.data()};
    const std::array<float*, 2> outputs{outputLeft.data(), outputRight.data()};

    // Act
    rack->process(inputs.data(), 2, nullptr, 0, outputs.data(), 2, kBlockSize);

    // Assert
    EXPECT_EQ(trace.auxBusChannels, 2);
    EXPECT_FLOAT_EQ(trace.auxPeak, 0.0f);
    EXPECT_FLOAT_EQ(outputLeft[0], 0.25f);
    EXPECT_FLOAT_EQ(outputRight[0], -0.25f);
}

TEST(PluginRackTest, KeepsAnEffectUsableWithoutAnAuxiliaryInputBus) {
    // Arrange
    ProcessorTrace trace;
    juce::String error;
    auto rack = PluginRackTestPeer::install(std::make_unique<TestProcessor>(trace), kSampleRate,
                                            kBlockSize, error);

    // Act / Assert
    ASSERT_NE(rack, nullptr) << error;
    const auto status = rack->status();
    EXPECT_FALSE(status.sidechain.available);
    EXPECT_EQ(status.sidechain.channels, 0);
    ASSERT_TRUE(status.sidechain.reason.has_value());
    EXPECT_EQ(*status.sidechain.reason, "The VST3 does not expose an auxiliary input bus.");
    const auto prepared = PluginRackTestPeer::install(std::make_unique<TestProcessor>(trace),
                                                      kSampleRate, kBlockSize, error, false, true);
    ASSERT_NE(prepared, nullptr) << error;
    EXPECT_FALSE(prepared->status().sidechain.available);
}

TEST(PluginRackTest, KeepsAnEffectUsableWhenItsSidechainLayoutIsUnsupported) {
    // Arrange
    SidechainTrace trace;
    juce::String error;
    auto rack =
        PluginRackTestPeer::install(std::make_unique<TestSidechainProcessor>(false, false, trace),
                                    kSampleRate, kBlockSize, error);

    // Act / Assert
    ASSERT_NE(rack, nullptr) << error;
    const auto status = rack->status();
    EXPECT_TRUE(status.sidechain.available);
    EXPECT_FALSE(status.sidechain.mono);
    EXPECT_FALSE(status.sidechain.stereo);
    ASSERT_TRUE(status.sidechain.reason.has_value());
    EXPECT_EQ(*status.sidechain.reason,
              "The VST3 does not support a mono or stereo auxiliary input.");
    const auto prepared =
        PluginRackTestPeer::install(std::make_unique<TestSidechainProcessor>(false, false, trace),
                                    kSampleRate, kBlockSize, error, false, true);
    ASSERT_NE(prepared, nullptr) << error;
    EXPECT_EQ(prepared->status().sidechain.channels, 0);
}

TEST(PluginRackTest, RefreshesPreparedLatencyAfterStateAndProgramBeforePublish) {
    ProcessorTrace programTrace;
    programTrace.programLatencySamples = 128;
    juce::String error;
    auto programBuilding = PluginRackTestPeer::makeBuilding(
        std::make_unique<TestProcessor>(programTrace), kSampleRate, kBlockSize, error);
    ASSERT_TRUE(programBuilding.has_value()) << error;
    ASSERT_TRUE(programBuilding->applyProgram(1, error)) << error;
    auto programmed = std::move(*programBuilding).publish();
    EXPECT_EQ(programmed->latencySamples(), 128);

    test::TemporaryDirectory directory;
    const auto stateFile = directory.get().getChildFile("latency.vststate");
    ASSERT_TRUE(stateFile.replaceWithData("state", 5));
    ProcessorTrace stateTrace;
    stateTrace.stateLatencySamples = 96;
    auto stateBuilding = PluginRackTestPeer::makeBuilding(
        std::make_unique<TestProcessor>(stateTrace), kSampleRate, kBlockSize, error);
    ASSERT_TRUE(stateBuilding.has_value()) << error;
    PluginStateSpec state;
    state.stateFilePath = stateFile.getFullPathName();
    ASSERT_TRUE(stateBuilding->applyPersistedState(state, error)) << error;
    auto restored = std::move(*stateBuilding).publish();
    EXPECT_EQ(restored->latencySamples(), 96);
}

}  // namespace riffra
