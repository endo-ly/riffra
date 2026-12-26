#include <gtest/gtest.h>

#include <algorithm>
#include <array>
#include <atomic>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <thread>
#include <vector>

#if defined(_MSC_VER) && defined(_DEBUG)
#include <crtdbg.h>
#endif

#if defined(RIFFRA_TRACK_MALLOC)
namespace riffra::test {
std::atomic<std::uint64_t>* trackedMallocCounter = nullptr;
}

extern "C" void* __real_malloc(std::size_t size);

extern "C" void* __wrap_malloc(const std::size_t size) noexcept {
    if (riffra::test::trackedMallocCounter != nullptr)
        riffra::test::trackedMallocCounter->fetch_add(1, std::memory_order_relaxed);
    return __real_malloc(size);
}
#endif

#include "instruments/SonalloyInstrumentRuntime.h"
#include "support/SonalloyTestSupport.h"

namespace riffra {
namespace {

class ScopedAllocationCounter final {
public:
    ScopedAllocationCounter() noexcept {
#if defined(RIFFRA_TRACK_MALLOC)
        previousMallocCounter = test::trackedMallocCounter;
        test::trackedMallocCounter = &allocations;
#elif defined(_MSC_VER) && defined(_DEBUG)
        activeCrtCounter = &allocations;
        previousCrtHook = _CrtSetAllocHook(&allocationHook);
#endif
    }

    ~ScopedAllocationCounter() {
#if defined(RIFFRA_TRACK_MALLOC)
        test::trackedMallocCounter = previousMallocCounter;
#elif defined(_MSC_VER) && defined(_DEBUG)
        activeCrtCounter = nullptr;
        _CrtSetAllocHook(previousCrtHook);
#endif
    }

    [[nodiscard]] std::uint64_t count() const noexcept {
        return allocations.load(std::memory_order_relaxed);
    }

private:
#if defined(_MSC_VER) && defined(_DEBUG)
    static int __cdecl allocationHook(const int allocationType, void*, const std::size_t, const int,
                                      const long, const unsigned char*, const int) {
        if (activeCrtCounter != nullptr &&
            (allocationType == _HOOK_ALLOC || allocationType == _HOOK_REALLOC))
            activeCrtCounter->fetch_add(1, std::memory_order_relaxed);
        return 1;
    }

    static inline std::atomic<std::uint64_t>* activeCrtCounter = nullptr;
    _CRT_ALLOC_HOOK previousCrtHook = nullptr;
#endif

    std::atomic<std::uint64_t> allocations{0};
#if defined(RIFFRA_TRACK_MALLOC)
    std::atomic<std::uint64_t>* previousMallocCounter = nullptr;
#endif
};

juce::File presetRoot() { return juce::File(RIFFRA_SONALLOY_TEST_PRESET_ROOT); }

std::unique_ptr<SonalloyInstrumentRuntime> loadPreset(const juce::File& directory,
                                                      juce::String& error) {
    const auto definition = directory.getChildFile("definition.json");
    return SonalloyInstrumentRuntime::create(definition.loadFileAsString(),
                                             directory.getFullPathName(), 48'000.0, 256, error);
}

InstrumentProcessContext playingContext() {
    InstrumentProcessContext context;
    context.playing = true;
    return context;
}

void expectFinite(const juce::AudioBuffer<float>& output) {
    for (int channel = 0; channel < output.getNumChannels(); ++channel)
        for (int sample = 0; sample < output.getNumSamples(); ++sample)
            EXPECT_TRUE(std::isfinite(output.getSample(channel, sample)));
}

float maximumMagnitude(const juce::AudioBuffer<float>& output) {
    float magnitude = 0.0f;
    for (int channel = 0; channel < output.getNumChannels(); ++channel)
        magnitude = std::max(magnitude, output.getMagnitude(channel, 0, output.getNumSamples()));
    return magnitude;
}

void processBlock(SonalloyInstrumentRuntime& runtime, juce::AudioBuffer<float>& output,
                  const juce::MidiBuffer* midi = nullptr,
                  const InstrumentProcessContext& context = playingContext()) {
    output.clear();
    runtime.process(output.getArrayOfWritePointers(), output.getNumChannels(),
                    output.getNumSamples(), midi, context);
}

}  // namespace

TEST(SonalloyInstrumentRuntimeTest, CompilesAndPlaysEveryReleasedPreset) {
    const auto manifest =
        juce::JSON::parse(presetRoot().getChildFile("manifest.json").loadFileAsString());
    ASSERT_TRUE(manifest.isObject());
    EXPECT_EQ(manifest.getProperty("sourceRelease", {}).toString(),
              RIFFRA_SONALLOY_TEST_SOURCE_RELEASE);
    const auto manifestPresets = manifest.getProperty("presets", {});
    ASSERT_TRUE(manifestPresets.isArray());

    const auto definitionFiles =
        presetRoot().findChildFiles(juce::File::findFiles, true, "definition.json");
    ASSERT_FALSE(definitionFiles.isEmpty());
    std::vector<juce::String> stagedDefinitionPaths;
    for (const auto& definition : definitionFiles) {
        const auto directory = definition.getParentDirectory();
        stagedDefinitionPaths.push_back(definition.getRelativePathFrom(presetRoot()));
        const auto parsedDefinition = juce::JSON::parse(definition.loadFileAsString());
        ASSERT_TRUE(parsedDefinition.isObject()) << definition.getFullPathName().toStdString();
        const auto recommendedRange =
            parsedDefinition.getProperty("metadata", {}).getProperty("recommended_range", {});
        ASSERT_TRUE(recommendedRange.isObject()) << definition.getFullPathName().toStdString();
        const auto minimumMidi = recommendedRange.getProperty("min_midi", {});
        ASSERT_TRUE(minimumMidi.isInt() || minimumMidi.isInt64())
            << definition.getFullPathName().toStdString();
        const auto note = static_cast<int>(minimumMidi);
        ASSERT_GE(note, 0) << definition.getFullPathName().toStdString();
        ASSERT_LE(note, 127) << definition.getFullPathName().toStdString();
        juce::String error;
        auto runtime = loadPreset(directory, error);
        ASSERT_NE(runtime, nullptr)
            << definition.getFullPathName().toStdString() << ": " << error.toStdString();

        juce::AudioBuffer<float> output(2, 256);
        juce::MidiBuffer midi;
        midi.addEvent(juce::MidiMessage::noteOn(1, note, 0.8f), 0);
        runtime->process(output.getArrayOfWritePointers(), 2, 256, &midi, playingContext());
        expectFinite(output);
        ASSERT_GT(maximumMagnitude(output), 0.0f) << definition.getFullPathName().toStdString();
        ASSERT_EQ(runtime->faultCode(), 0u) << definition.getFullPathName().toStdString();
    }
    std::vector<juce::String> manifestDefinitionPaths;
    for (const auto& preset : *manifestPresets.getArray()) {
        const auto* presetObject = preset.getDynamicObject();
        ASSERT_NE(presetObject, nullptr);
        const auto presetId = presetObject->getProperty("id").toString();
        const auto definitionPath = presetObject->getProperty("definitionPath").toString();
        const auto resourceBasePath = presetObject->getProperty("resourceBasePath").toString();
        ASSERT_FALSE(presetId.isEmpty());
        ASSERT_TRUE(presetRoot().getChildFile(definitionPath).existsAsFile())
            << presetId.toStdString();
        ASSERT_TRUE(presetRoot().getChildFile(resourceBasePath).isDirectory())
            << presetId.toStdString();
        manifestDefinitionPaths.push_back(
            presetRoot().getChildFile(definitionPath).getRelativePathFrom(presetRoot()));
    }
    const auto comparePresetIds = [](const juce::String& left, const juce::String& right) {
        return left.compare(right) < 0;
    };
    std::sort(stagedDefinitionPaths.begin(), stagedDefinitionPaths.end(), comparePresetIds);
    std::sort(manifestDefinitionPaths.begin(), manifestDefinitionPaths.end(), comparePresetIds);
    ASSERT_EQ(manifestDefinitionPaths, stagedDefinitionPaths);
}

TEST(SonalloyInstrumentRuntimeTest, CompilesAndPlaysRepresentativePresets) {
    constexpr std::array representativePresetIds{
        "BASS-001", "LEAD-002", "PAD-001", "MALLET-001", "SEQ-001",
    };

    for (const auto* presetId : representativePresetIds) {
        SCOPED_TRACE(presetId);
        juce::String error;
        auto runtime = loadPreset(test::builtInPresetDirectory(presetId), error);
        ASSERT_NE(runtime, nullptr) << error.toStdString();

        juce::AudioBuffer<float> output(2, 256);
        juce::MidiBuffer midi;
        midi.addEvent(juce::MidiMessage::noteOn(1, 60, 0.8f), 0);
        processBlock(*runtime, output, &midi);

        expectFinite(output);
        EXPECT_GT(maximumMagnitude(output), 0.0f);
        EXPECT_EQ(runtime->faultCode(), 0u);
    }
}

TEST(SonalloyInstrumentRuntimeTest, NoteOffReleasesTheNewestVoice) {
    juce::String error;
    auto runtime = loadPreset(test::builtInPresetDirectory("BASS-001"), error);
    ASSERT_NE(runtime, nullptr) << error.toStdString();

    juce::AudioBuffer<float> output(2, 256);
    juce::MidiBuffer midi;
    midi.addEvent(juce::MidiMessage::noteOn(1, 60, 0.8f), 0);
    processBlock(*runtime, output, &midi);
    const auto soundingMagnitude = maximumMagnitude(output);
    ASSERT_GT(soundingMagnitude, 0.0f);

    midi.clear();
    midi.addEvent(juce::MidiMessage::noteOff(1, 60), 0);
    processBlock(*runtime, output, &midi);
    for (int block = 0; block < 64; ++block) processBlock(*runtime, output);

    expectFinite(output);
    EXPECT_LT(maximumMagnitude(output), soundingMagnitude * 0.1f);
    EXPECT_EQ(runtime->faultCode(), 0u);
}

TEST(SonalloyInstrumentRuntimeTest, SustainPedalDefersAndThenReleasesNoteOff) {
    juce::String error;
    auto runtime = loadPreset(test::builtInPresetDirectory("BASS-001"), error);
    ASSERT_NE(runtime, nullptr) << error.toStdString();

    juce::AudioBuffer<float> output(2, 256);
    juce::MidiBuffer midi;
    midi.addEvent(juce::MidiMessage::noteOn(1, 60, 0.8f), 0);
    processBlock(*runtime, output, &midi);

    midi.clear();
    midi.addEvent(juce::MidiMessage::controllerEvent(1, 64, 127), 0);
    midi.addEvent(juce::MidiMessage::noteOff(1, 60), 1);
    processBlock(*runtime, output, &midi);
    const auto heldMagnitude = maximumMagnitude(output);
    expectFinite(output);
    EXPECT_GT(heldMagnitude, 0.0f);
    EXPECT_EQ(runtime->faultCode(), 0u);

    midi.clear();
    midi.addEvent(juce::MidiMessage::controllerEvent(1, 64, 0), 0);
    processBlock(*runtime, output, &midi);
    for (int block = 0; block < 64; ++block) processBlock(*runtime, output);

    expectFinite(output);
    EXPECT_LT(maximumMagnitude(output), heldMagnitude * 0.1f);
    EXPECT_EQ(runtime->faultCode(), 0u);
}

TEST(SonalloyInstrumentRuntimeTest, ChannelExpressionEventsAreAccepted) {
    juce::String error;
    auto runtime = loadPreset(test::builtInPresetDirectory("BASS-001"), error);
    ASSERT_NE(runtime, nullptr) << error.toStdString();

    juce::AudioBuffer<float> output(2, 256);
    const std::array<juce::MidiMessage, 3> expressions{
        juce::MidiMessage::pitchWheel(1, 12'288),
        juce::MidiMessage::controllerEvent(1, 1, 96),
        juce::MidiMessage::channelPressureChange(1, 72),
    };
    for (const auto& expression : expressions) {
        juce::MidiBuffer midi;
        midi.addEvent(juce::MidiMessage::noteOn(1, 60, 0.8f), 0);
        midi.addEvent(expression, 32);
        processBlock(*runtime, output, &midi);

        expectFinite(output);
        EXPECT_GT(maximumMagnitude(output), 0.0f);
        EXPECT_EQ(runtime->faultCode(), 0u);
        output.clear();
    }
}

TEST(SonalloyInstrumentRuntimeTest, RepeatedNotesReleaseNewestVoiceFirst) {
    juce::String error;
    auto runtime = loadPreset(test::builtInPresetDirectory("BASS-001"), error);
    ASSERT_NE(runtime, nullptr) << error.toStdString();

    juce::AudioBuffer<float> output(2, 256);
    juce::MidiBuffer midi;
    midi.addEvent(juce::MidiMessage::noteOn(1, 60, 0.8f), 0);
    midi.addEvent(juce::MidiMessage::noteOn(1, 60, 0.7f), 1);
    runtime->process(output.getArrayOfWritePointers(), 2, 256, &midi, playingContext());

    output.clear();
    midi.clear();
    midi.addEvent(juce::MidiMessage::noteOff(1, 60), 0);
    runtime->process(output.getArrayOfWritePointers(), 2, 256, &midi, playingContext());
    ASSERT_EQ(runtime->faultCode(), 0u);
    expectFinite(output);
}

TEST(SonalloyInstrumentRuntimeTest, SameOffsetNoteOffPrecedesNewNoteOn) {
    juce::String error;
    auto runtime = loadPreset(test::builtInPresetDirectory("BASS-001"), error);
    ASSERT_NE(runtime, nullptr) << error.toStdString();

    juce::AudioBuffer<float> output(2, 256);
    juce::MidiBuffer midi;
    midi.addEvent(juce::MidiMessage::noteOn(1, 60, 0.8f), 0);
    processBlock(*runtime, output, &midi);
    const auto soundingMagnitude = maximumMagnitude(output);
    ASSERT_GT(soundingMagnitude, 0.0f);

    // The input order intentionally places Note On before Note Off. The
    // adapter must still release the voice that existed before this block,
    // because same-offset output order puts Note Off first.
    midi.clear();
    midi.addEvent(juce::MidiMessage::noteOn(1, 60, 0.7f), 0);
    midi.addEvent(juce::MidiMessage::noteOff(1, 60), 0);
    processBlock(*runtime, output, &midi);

    midi.clear();
    midi.addEvent(juce::MidiMessage::noteOff(1, 60), 0);
    processBlock(*runtime, output, &midi);
    for (int block = 0; block < 64; ++block) processBlock(*runtime, output);

    expectFinite(output);
    EXPECT_LT(maximumMagnitude(output), soundingMagnitude * 0.1f);
    EXPECT_EQ(runtime->faultCode(), 0u);
}

TEST(SonalloyInstrumentRuntimeTest, ResetAndBypassRemainRealtimeSafe) {
    juce::String error;
    auto runtime = loadPreset(test::builtInPresetDirectory("BASS-001"), error);
    ASSERT_NE(runtime, nullptr) << error.toStdString();

    juce::AudioBuffer<float> output(2, 256);
    juce::MidiBuffer midi;
    midi.addEvent(juce::MidiMessage::noteOn(1, 60, 0.8f), 0);
    runtime->process(output.getArrayOfWritePointers(), 2, 256, &midi, playingContext());
    runtime->setBypassed(true);
    output.clear();
    runtime->process(output.getArrayOfWritePointers(), 2, 256, nullptr, playingContext());
    EXPECT_FLOAT_EQ(output.getMagnitude(0, 0, output.getNumSamples()), 0.0f);
    EXPECT_FLOAT_EQ(output.getMagnitude(1, 0, output.getNumSamples()), 0.0f);
    runtime->resetForTransportDiscontinuity();
    runtime->setBypassed(false);
    output.clear();
    runtime->process(output.getArrayOfWritePointers(), 2, 256, nullptr, playingContext());
    expectFinite(output);
    EXPECT_FLOAT_EQ(maximumMagnitude(output), 0.0f);
    EXPECT_EQ(runtime->faultCode(), 0u);

    midi.clear();
    midi.addEvent(juce::MidiMessage::noteOn(1, 60, 0.8f), 0);
    processBlock(*runtime, output, &midi);
    expectFinite(output);
    EXPECT_GT(maximumMagnitude(output), 0.0f);
    EXPECT_EQ(runtime->faultCode(), 0u);
}

TEST(SonalloyInstrumentRuntimeTest, ResetRestartsRuntimeLocalFrameAndPreservesContinuity) {
    juce::String error;
    auto runtime = loadPreset(test::builtInPresetDirectory("BASS-001"), error);
    ASSERT_NE(runtime, nullptr) << error.toStdString();

    juce::AudioBuffer<float> output(2, 256);
    juce::MidiBuffer midi;
    midi.addEvent(juce::MidiMessage::noteOn(1, 60, 0.8f), 0);
    for (int block = 0; block < 4; ++block)
        processBlock(*runtime, output, block == 0 ? &midi : nullptr);

    runtime->resetForTransportDiscontinuity();
    processBlock(*runtime, output);
    expectFinite(output);
    EXPECT_FLOAT_EQ(maximumMagnitude(output), 0.0f);
    EXPECT_EQ(runtime->faultCode(), 0u);

    midi.clear();
    midi.addEvent(juce::MidiMessage::noteOn(1, 64, 0.7f), 0);
    processBlock(*runtime, output, &midi);
    expectFinite(output);
    EXPECT_GT(maximumMagnitude(output), 0.0f);
    EXPECT_EQ(runtime->faultCode(), 0u);
}

TEST(SonalloyInstrumentRuntimeTest, ProcessContextRemainsContinuousAcrossBlocks) {
    juce::String error;
    auto runtime = loadPreset(test::builtInPresetDirectory("BASS-001"), error);
    ASSERT_NE(runtime, nullptr) << error.toStdString();

    juce::AudioBuffer<float> output(2, 256);
    juce::MidiBuffer midi;
    midi.addEvent(juce::MidiMessage::noteOn(1, 60, 0.8f), 0);
    auto context = playingContext();
    for (int block = 0; block < 8; ++block) {
        context.absoluteFrame = static_cast<std::uint64_t>(block * output.getNumSamples());
        context.beatPosition = static_cast<double>(block) * 0.5;
        context.barPosition = static_cast<double>(block) / 4.0;
        processBlock(*runtime, output, block == 0 ? &midi : nullptr, context);
        expectFinite(output);
        EXPECT_EQ(runtime->faultCode(), 0u);
    }
}

TEST(SonalloyInstrumentRuntimeTest, AcceptsMonoAndStereoExternalInput) {
    EXPECT_TRUE(SonalloyInstrumentRuntime::acceptsRequiredInputChannels(0));
    EXPECT_TRUE(SonalloyInstrumentRuntime::acceptsRequiredInputChannels(1));
    EXPECT_TRUE(SonalloyInstrumentRuntime::acceptsRequiredInputChannels(2));
    EXPECT_FALSE(SonalloyInstrumentRuntime::acceptsRequiredInputChannels(3));
}

TEST(SonalloyInstrumentRuntimeTest, MalformedDefinitionsReturnReadableErrors) {
    juce::String error;
    auto runtime = SonalloyInstrumentRuntime::create(
        "{", test::builtInPresetDirectory("BASS-001").getFullPathName(), 48'000.0, 256, error);
    EXPECT_EQ(runtime, nullptr);
    EXPECT_NE(error.indexOf("Instrument definition compilation failed"), -1);
    EXPECT_FALSE(error.isEmpty());
}

TEST(SonalloyInstrumentRuntimeTest, EnforcesRealtimeMidiCapacityContracts) {
    {
        juce::String error;
        auto runtime = loadPreset(test::builtInPresetDirectory("BASS-001"), error);
        ASSERT_NE(runtime, nullptr) << error.toStdString();

        juce::AudioBuffer<float> output(2, 256);
        juce::MidiBuffer midi;
        for (int index = 0; index < 1'281; ++index)
            midi.addEvent(juce::MidiMessage::noteOn(1, 60 + (index % 12), 0.5f), 0);

        processBlock(*runtime, output, &midi);

        expectFinite(output);
        EXPECT_NE(runtime->faultCode(), 0u);
        EXPECT_FLOAT_EQ(maximumMagnitude(output), 0.0f);
    }

    {
        juce::String error;
        auto runtime = loadPreset(test::builtInPresetDirectory("BASS-001"), error);
        ASSERT_NE(runtime, nullptr) << error.toStdString();
        ASSERT_TRUE(runtime->prepareTimelineMidiCapacity(768, error)) << error.toStdString();
        EXPECT_FALSE(runtime->prepareTimelineMidiCapacity(769, error));

        for (int index = 0; index < 256; ++index)
            ASSERT_TRUE(runtime->enqueueMidi(juce::MidiMessage::pitchWheel(1, 8'192 + index)));

        juce::AudioBuffer<float> output(2, 256);
        juce::MidiBuffer timelineMidi;
        for (int index = 0; index < 768; ++index)
            ASSERT_TRUE(timelineMidi.addEvent(juce::MidiMessage::pitchWheel(1, 8'192 + index), 0));

        processBlock(*runtime, output, &timelineMidi);

        expectFinite(output);
        EXPECT_EQ(runtime->faultCode(), 0u);
    }

    {
        juce::String error;
        auto runtime = loadPreset(test::builtInPresetDirectory("BASS-001"), error);
        ASSERT_NE(runtime, nullptr) << error.toStdString();

        for (int index = 0; index < 257; ++index)
            (void)runtime->enqueueMidi(juce::MidiMessage::noteOn(1, 60, 0.5f));

        EXPECT_EQ(runtime->droppedMidiEvents(), 1u);
    }
}

TEST(SonalloyInstrumentRuntimeTest, IgnoresMaximumSizedSysExWithoutCallbackAllocation) {
    juce::String error;
    auto runtime = loadPreset(test::builtInPresetDirectory("BASS-001"), error);
    ASSERT_NE(runtime, nullptr) << error.toStdString();

    juce::AudioBuffer<float> output(2, 256);
    processBlock(*runtime, output);

    std::array<std::uint8_t, 256> raw{};
    raw.front() = 0xf0;
    raw.back() = 0xf7;
    const juce::MidiMessage liveMessage(raw.data(), static_cast<int>(raw.size()));
    ASSERT_TRUE(runtime->enqueueMidi(liveMessage));

    juce::MidiBuffer timelineMidi;
    ASSERT_TRUE(timelineMidi.addEvent(raw.data(), static_cast<int>(raw.size()), 0));

    ScopedAllocationCounter allocationCounter;
    processBlock(*runtime, output, &timelineMidi);

#if defined(RIFFRA_TRACK_MALLOC) || (defined(_MSC_VER) && defined(_DEBUG))
    EXPECT_EQ(allocationCounter.count(), 0u);
#endif
    EXPECT_EQ(runtime->faultCode(), 0u);
}

TEST(SonalloyInstrumentRuntimeTest, ResolvesNativeParameterValuesAndRejectsStaleCatalogEvents) {
    juce::String error;
    auto runtime = loadPreset(test::builtInPresetDirectory("BASS-001"), error);
    ASSERT_NE(runtime, nullptr) << error;
    SonalloyEvent event{};
    event.event_type = SONALLOY_EVENT_PARAMETER_CHANGE;
    event.value = -12.0f;
    EXPECT_FALSE(runtime->prepareParameterEvent(event, "missing.parameter", error));
    event.value = -100.0f;
    EXPECT_FALSE(runtime->prepareParameterEvent(event, "layer.sub.gain", error));
    event.value = -12.0f;
    ASSERT_TRUE(runtime->prepareParameterEvent(event, "layer.sub.gain", error)) << error;
    EXPECT_GE(event.value, 0.0f);
    EXPECT_LE(event.value, 1.0f);
    juce::AudioBuffer<float> output(2, 256);
    auto context = playingContext();
    context.timelineEvents = &event;
    context.timelineEventCount = 1;
    processBlock(*runtime, output, nullptr, context);
    EXPECT_EQ(runtime->faultCode(), 0u);
    const auto changeValue = event.value;
    event.event_type = SONALLOY_EVENT_PARAMETER_RAMP;
    event.start_value = -36.0f;
    event.value = -24.0f;
    event.duration_frames = 1024;
    ASSERT_TRUE(runtime->prepareParameterEvent(event, "layer.sub.gain", error)) << error;
    EXPECT_GT(event.start_value, 0.0f);
    EXPECT_LT(event.start_value, event.value);
    EXPECT_LT(event.value, changeValue);
    processBlock(*runtime, output, nullptr, context);
    context.timelineEventCount = 0;
    for (int block = 0; block < 5; ++block) processBlock(*runtime, output, nullptr, context);
    EXPECT_EQ(runtime->faultCode(), 0u);
    context.timelineEventCount = 1;
    ++event.parameter_catalog_revision;
    processBlock(*runtime, output, nullptr, context);
    EXPECT_NE(runtime->faultCode(), 0u);
    EXPECT_FLOAT_EQ(maximumMagnitude(output), 0.0f);
}

TEST(SonalloyInstrumentRuntimeTest, RetainsLiveCompiledInstrumentsWhenTrimmingStaleEnvironments) {
    // Arrange
    const auto directory = test::builtInPresetDirectory("BASS-001");
    const auto definition = directory.getChildFile("definition.json").loadFileAsString();
    SonalloyInstrumentRuntime::CompiledCache cache;
    juce::String error;
    auto staleLive = SonalloyInstrumentRuntime::create(definition, directory.getFullPathName(),
                                                       44'100, 256, error, &cache);
    ASSERT_NE(staleLive, nullptr) << error;
    {
        auto staleUnused = SonalloyInstrumentRuntime::create(
            definition + " ", directory.getFullPathName(), 44'100, 256, error, &cache);
        ASSERT_NE(staleUnused, nullptr) << error;
    }
    {
        auto currentUnused = SonalloyInstrumentRuntime::create(
            definition, directory.getFullPathName(), 48'000, 256, error, &cache);
        ASSERT_NE(currentUnused, nullptr) << error;
    }

    // Act
    cache.trim();

    // Assert: unreferenced entries from the old environment are dropped while live and current
    // environment entries stay.
    EXPECT_EQ(cache.size(), 2u);
    EXPECT_TRUE(staleLive->isLoaded());
    staleLive.reset();
    cache.trim();
    EXPECT_EQ(cache.size(), 1u);
}

TEST(SonalloyInstrumentRuntimeTest, CompilesOneDefinitionForConcurrentRuntimes) {
    // Arrange
    const auto directory = test::builtInPresetDirectory("BASS-001");
    const auto definition = directory.getChildFile("definition.json").loadFileAsString();
    SonalloyInstrumentRuntime::CompiledCache cache;
    std::vector<std::unique_ptr<SonalloyInstrumentRuntime>> runtimes(8);
    std::vector<juce::String> errors(8);
    std::vector<std::thread> workers;
    workers.reserve(runtimes.size());

    // Act
    for (std::size_t slot = 0; slot < runtimes.size(); ++slot)
        workers.emplace_back([&, slot] {
            runtimes[slot] = SonalloyInstrumentRuntime::create(
                definition, directory.getFullPathName(), 48'000, 256, errors[slot], &cache);
        });
    for (auto& worker : workers) worker.join();

    // Assert
    for (std::size_t slot = 0; slot < runtimes.size(); ++slot) {
        ASSERT_NE(runtimes[slot], nullptr) << errors[slot];
        EXPECT_TRUE(runtimes[slot]->isLoaded());
    }
    EXPECT_EQ(cache.size(), 1u);
}

TEST(SonalloyInstrumentRuntimeTest, AveragesStereoExternalInputForMonoWithoutOutputAliasing) {
    // Arrange
    const auto directory = juce::File(RIFFRA_CONTRACT_FIXTURE_DIR)
                               .getSiblingFile("sonalloy-instruments")
                               .getChildFile("duck");
    auto definition =
        juce::JSON::parse(directory.getChildFile("definition.json").loadFileAsString());
    auto* external = definition.getProperty("external_audio", {}).getDynamicObject();
    ASSERT_NE(external, nullptr);
    external->setProperty("channels", "mono");
    juce::String error;
    const auto text = juce::JSON::toString(definition);
    SonalloyInstrumentRuntime::CompiledCache cache;
    auto averaged = SonalloyInstrumentRuntime::create(text, directory.getFullPathName(), 48'000,
                                                      256, error, &cache);
    auto silent = SonalloyInstrumentRuntime::create(text, directory.getFullPathName(), 48'000, 256,
                                                    error, &cache);
    auto driven = SonalloyInstrumentRuntime::create(text, directory.getFullPathName(), 48'000, 256,
                                                    error, &cache);
    ASSERT_NE(averaged, nullptr) << error;
    ASSERT_NE(silent, nullptr) << error;
    ASSERT_NE(driven, nullptr) << error;
    ASSERT_EQ(cache.size(), 1u);
    auto differentBlockSize = SonalloyInstrumentRuntime::create(text, directory.getFullPathName(),
                                                                48'000, 512, error, &cache);
    ASSERT_NE(differentBlockSize, nullptr) << error;
    ASSERT_EQ(cache.size(), 2u);
    ASSERT_EQ(averaged->requiredInputChannels(), 1u);
    juce::AudioBuffer<float> input(2, 256), zero(2, 256), coherent(2, 256);
    for (int sample = 0; sample < 256; ++sample) {
        input.setSample(0, sample, 0.25f);
        input.setSample(1, sample, -0.25f);
        coherent.setSample(0, sample, 0.25f);
        coherent.setSample(1, sample, 0.25f);
    }
    zero.clear();
    juce::AudioBuffer<float> actual(2, 256), expected(2, 256), compressed(2, 256);
    juce::MidiBuffer midi;
    midi.addEvent(juce::MidiMessage::noteOn(1, 60, static_cast<juce::uint8>(100)), 0);
    auto context = playingContext();
    context.externalInputChannelCount = 2;
    float difference = 0.0f;

    // Act / Assert: opposite inputs average to silence, rather than either channel.
    for (int block = 0; block < 32; ++block) {
        const auto* events = block == 0 ? &midi : nullptr;
        context.externalInput = input.getArrayOfReadPointers();
        processBlock(*averaged, actual, events, context);
        context.externalInput = zero.getArrayOfReadPointers();
        processBlock(*silent, expected, events, context);
        context.externalInput = coherent.getArrayOfReadPointers();
        processBlock(*driven, compressed, events, context);
        for (int channel = 0; channel < 2; ++channel)
            for (int sample = 0; sample < 256; ++sample) {
                EXPECT_FLOAT_EQ(actual.getSample(channel, sample),
                                expected.getSample(channel, sample));
                difference = std::max(difference, std::abs(actual.getSample(channel, sample) -
                                                           compressed.getSample(channel, sample)));
            }
    }
    EXPECT_EQ(averaged->faultCode(), 0u);
    EXPECT_GT(difference, 0.001f);
    EXPECT_FLOAT_EQ(input.getSample(0, 0), 0.25f);
    EXPECT_FLOAT_EQ(input.getSample(1, 0), -0.25f);
}

}  // namespace riffra
