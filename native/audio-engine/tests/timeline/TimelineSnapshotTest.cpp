#include <gtest/gtest.h>

#include <array>
#include <atomic>
#include <thread>
#include <vector>

#include "support/TimelineTestSupport.h"

namespace riffra {

TEST(TimelineEngineTest, RebuildsTimelineForTheCurrentAudioDeviceFormat) {
    // Arrange
    // Act
    const auto passed = TimelineEngineTestPeer::audioDeviceRestartRebuildsRuntimeFormat();

    // Assert
    EXPECT_TRUE(passed);
}

TEST(TimelineEngineTest, KeepsUnavailableAutomationLanesAsGraphDiagnostics) {
    // Arrange
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    TimelineEngine engine;
    juce::String error;
    ASSERT_TRUE(loadTestSnapshot(engine, makeInstrumentSnapshot("track:automation"), formats,
                                 48'000.0, 32, error))
        << error;

    ProcessorTrace trace;
    auto processor = std::make_unique<TestProcessor>(trace, true);
    processor->addParameter(new juce::AudioParameterFloat(
        juce::ParameterID{"test.manual", 1}, "Manual Parameter",
        juce::NormalisableRange<float>{0.0f, 1.0f}, 0.5f,
        juce::AudioParameterFloatAttributes().withAutomatable(false)));
    processor->addParameter(
        new juce::AudioParameterFloat(juce::ParameterID{"test.parameter", 1}, "Duplicate Parameter",
                                      juce::NormalisableRange<float>{0.0f, 1.0f}, 0.25f));
    auto rack = PluginRackTestPeer::installInstrument(std::move(processor), 48'000.0, 32, error);
    ASSERT_NE(rack, nullptr) << error;
    ASSERT_TRUE(TimelineEngineTestPeer::installTrackInstrument(
        engine, "track:automation", "instrument:automation", std::move(rack)));

    auto candidate = makeInstrumentSnapshot("track:automation");
    candidate.revision = 2;
    candidate.graph.tracks.front().instrument =
        Vst3InstrumentSpec{"instrument:automation", "test-instrument.vst3", {}, {}};
    candidate.graph.automation = {
        {AutomationTargetKind::deviceParameter,
         "instrument:automation",
         "test.manual",
         AutomationInterpolationSpec::linear,
         {{0, 0.5}}},
        {AutomationTargetKind::deviceParameter,
         "instrument:automation",
         "test.parameter",
         AutomationInterpolationSpec::linear,
         {{0, 0.5}}},
        {AutomationTargetKind::deviceParameter,
         "instrument:automation",
         "removed",
         AutomationInterpolationSpec::linear,
         {{0, 0.5}}},
    };

    // Act
    ASSERT_EQ(engine.loadSnapshot(candidate, formats, 48'000.0, 32, error, false),
              SnapshotLoadResult::prepared)
        << error;

    // Assert
    auto* const pending = TimelineEngineTestPeer::pendingGraph(engine);
    ASSERT_NE(pending, nullptr);
    EXPECT_EQ(pending->summary.automationWarnings,
              (std::vector<juce::String>{
                  "instrument:automation/test.manual: automation parameter is not automatable "
                  "with this interpolation: test.manual",
                  "instrument:automation/test.parameter: automation parameter ID is ambiguous: "
                  "test.parameter",
                  "instrument:automation/removed: automation parameter ID is not present: removed",
              }));
    ASSERT_EQ(pending->tracks.size(), 1u);
    EXPECT_TRUE(pending->tracks.front()->runtime->deviceAutomation.empty());
}

TEST(TimelineSnapshotTest, KeepsInstrumentAndEffectAutomationInTheirOwnTargets) {
    // Arrange
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    TimelineEngine engine;
    juce::String error;
    ASSERT_TRUE(loadTestSnapshot(engine, makeInstrumentSnapshot("track:automation"), formats,
                                 48'000.0, 32, error))
        << error;

    ProcessorTrace trace;
    auto processor = std::make_unique<TestProcessor>(trace, true);
    ASSERT_EQ(processor->getParameters().size(), 1);
    auto* const parameter = processor->getParameters()[0];
    auto rack = PluginRackTestPeer::installInstrument(std::move(processor), 48'000.0, 32, error);
    ASSERT_NE(rack, nullptr) << error;
    ASSERT_TRUE(TimelineEngineTestPeer::installTrackInstrument(
        engine, "track:automation", "instrument:automation", std::move(rack)));

    auto candidate = makeInstrumentSnapshot("track:automation");
    candidate.revision = 2;
    candidate.graph.tracks.front().instrument =
        Vst3InstrumentSpec{"instrument:automation", "test-instrument.vst3", {}, {}};
    candidate.graph.tracks.front().effects.push_back(
        NativeEffectSpec{"fx:trim",
                         {InternalEffectKindSpec::utility, InternalEffectModeSpec::none},
                         false,
                         {0.0, 100.0, 0.0, 120.0, 0.0, 0.0, 0.0}});
    candidate.graph.automation = {
        {AutomationTargetKind::deviceParameter,
         "instrument:automation",
         "test.parameter",
         AutomationInterpolationSpec::linear,
         {{0, 0.75}}},
        {AutomationTargetKind::deviceParameter,
         "fx:trim",
         "output_db",
         AutomationInterpolationSpec::linear,
         {{0, 0.5}}},
    };

    // Act
    ASSERT_EQ(engine.loadSnapshot(candidate, formats, 48'000.0, 32, error),
              SnapshotLoadResult::prepared)
        << error;
    ASSERT_TRUE(engine.play());
    std::array<float, 32> left{};
    std::array<float, 32> right{};
    const std::array<float*, 2> outputs{left.data(), right.data()};
    engine.mix(outputs.data(), 2, static_cast<int>(left.size()));

    // Assert
    auto* const graph = TimelineEngineTestPeer::committedGraph(engine);
    ASSERT_NE(graph, nullptr);
    EXPECT_TRUE(graph->summary.automationWarnings.empty())
        << graph->summary.automationWarnings.front();
    const auto& runtime = *graph->tracks.front()->runtime;
    ASSERT_EQ(runtime.instrumentAutomation.size(), 1u);
    EXPECT_EQ(runtime.instrumentAutomation.front().effect, nullptr);
    EXPECT_NE(runtime.instrumentAutomation.front().parameter, nullptr);
    ASSERT_EQ(runtime.deviceAutomation.size(), 1u);
    EXPECT_NE(runtime.deviceAutomation.front().effect, nullptr);
    EXPECT_EQ(runtime.deviceAutomation.front().parameter, nullptr);
    EXPECT_NEAR(parameter->getValue(), 0.75f, 1.0e-6f);
}

namespace {

TimelineSnapshotSpec makeEffectChainSnapshot(const juce::String& trackId,
                                             const std::vector<juce::String>& deviceIds) {
    auto snapshot = makeTestSnapshot();
    auto track = makeAudioTrack(trackId);
    for (const auto& deviceId : deviceIds)
        track.effects.push_back(Vst3EffectSpec{deviceId, RIFFRA_TEST_EFFECT_BUNDLE_PATH, {}});
    snapshot.graph.tracks.push_back(std::move(track));
    return snapshot;
}

}  // namespace

TEST(TimelineSnapshotTest, CancellationStopsBetweenDeviceStepsAndKeepsTheCommittedGraph) {
    // Arrange
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    TimelineEngine engine;
    juce::String error;
    ASSERT_EQ(engine.loadSnapshot(makeTestSnapshot(), formats, 48'000.0, 32, error),
              SnapshotLoadResult::prepared)
        << error;
    auto* const committed = TimelineEngineTestPeer::committedGraph(engine);
    ASSERT_NE(committed, nullptr);
    auto candidate = makeEffectChainSnapshot("track:cancelled",
                                             {"device:1", "device:2", "device:3", "device:4"});
    candidate.revision = 2;
    std::vector<juce::String> loadedDevices;
    auto steps = 0;
    engine.setPluginStepDispatch([&](PluginStep step) {
        step();
        if (++steps == 1) engine.cancelSnapshotLoad();
    });

    // Act
    const auto result = engine.loadSnapshot(candidate, formats, 48'000.0, 32, error, false,
                                            [&](const LoadProgressSpec& progress) {
                                                if (progress.phase == LoadPhase::deviceReady)
                                                    loadedDevices.push_back(progress.deviceId);
                                            });

    // Assert: cancellation stops before the second device and nothing reaches
    // the committed graph.
    EXPECT_EQ(result, SnapshotLoadResult::cancelled);
    EXPECT_EQ(loadedDevices, (std::vector<juce::String>{"device:1"}));
    EXPECT_EQ(TimelineEngineTestPeer::committedGraph(engine), committed);
    EXPECT_EQ(TimelineEngineTestPeer::pendingGraph(engine), nullptr);
    EXPECT_EQ(committed->revision, 1u);
}

TEST(TimelineSnapshotTest, DispatchesEachDeviceLoadWhileTheMessageLoopKeepsRunning) {
    // Arrange
    juce::ScopedJuceInitialiser_GUI initialiser;
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    TimelineEngine engine;
    const auto snapshot = makeEffectChainSnapshot("track:message-thread",
                                                  {"device:1", "device:2", "device:3", "device:4"});
    std::atomic<int> steps{0};
    std::atomic<int> interleavedWork{0};
    std::atomic<bool> ranOutsideMessageThread{false};
    juce::String error;
    auto result = SnapshotLoadResult::failed;
    engine.setPluginStepDispatch([&](PluginStep step) {
        juce::MessageManager::callSync([&] {
            if (!juce::MessageManager::getInstance()->isThisTheMessageThread())
                ranOutsideMessageThread.store(true, std::memory_order_release);
            step();
            // Posted between device steps, so it only runs before the load
            // finishes when each step returns to the message loop.
            if (++steps < 4)
                juce::MessageManager::callAsync(
                    [&] { interleavedWork.fetch_add(1, std::memory_order_acq_rel); });
        });
    });

    std::thread load([&] {
        result = engine.loadSnapshot(snapshot, formats, 48'000.0, 32, error, false);
        juce::MessageManager::callAsync(
            [] { juce::MessageManager::getInstance()->stopDispatchLoop(); });
    });
    juce::MessageManager::getInstance()->runDispatchLoop();
    load.join();

    // Assert
    EXPECT_EQ(result, SnapshotLoadResult::prepared) << error;
    EXPECT_FALSE(ranOutsideMessageThread.load(std::memory_order_acquire));
    EXPECT_EQ(steps.load(std::memory_order_acquire), 4);
    EXPECT_GT(interleavedWork.load(std::memory_order_acquire), 0);
}

TEST(TimelineSnapshotTest, AppliesClipPanAsALinearBalanceAroundUnityCentre) {
    // Arrange
    constexpr std::size_t kFrames = 64;
    test::TemporaryDirectory directory;
    const auto source = directory.get().getChildFile("clip.wav");
    ASSERT_TRUE(writePcmWave(source, 48'000, 1, kFrames, 1000));
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    struct Case final {
        double gainDb;
        double pan;
        float left;
        float right;
    };
    const std::array<Case, 4> cases{{
        {0.0, 0.0, 1.0f, 1.0f},
        {0.0, 1.0, 0.0f, 1.0f},
        {0.0, -0.5, 1.0f, 0.5f},
        {-6.0, 0.0, 0.501187f, 0.501187f},
    }};
    auto snapshot = makeTestSnapshot();
    auto track = makeAudioTrack("track:pan");
    for (std::size_t index = 0; index < cases.size(); ++index) {
        AudioClipSpec clip;
        clip.id = "clip:" + juce::String(static_cast<int>(index));
        clip.path = source.getFullPathName();
        clip.sourceSampleRate = 48'000;
        clip.sourceEndFrame = kFrames;
        clip.durationFrames = kFrames;
        clip.durationSampleRate = 48'000;
        clip.startTick = 240 * index;
        clip.gainDb = cases[index].gainDb;
        clip.pan = cases[index].pan;
        track.audioClips.push_back(clip);
    }
    snapshot.graph.tracks.push_back(std::move(track));
    TimelineEngine engine;
    juce::String error;

    // Act
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, 48'000.0, 1024, error)) << error;

    // Assert
    const auto* const graph = TimelineEngineTestPeer::committedGraph(engine);
    ASSERT_NE(graph, nullptr);
    ASSERT_EQ(graph->tracks.size(), 1u);
    const auto& clips = graph->tracks.front()->clips;
    ASSERT_EQ(clips.size(), cases.size());
    for (std::size_t index = 0; index < cases.size(); ++index) {
        SCOPED_TRACE(index);
        EXPECT_NEAR(clips[index]->leftGain, cases[index].left, 1.0e-3f);
        EXPECT_NEAR(clips[index]->rightGain, cases[index].right, 1.0e-3f);
    }
}

}  // namespace riffra
