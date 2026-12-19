#include <gtest/gtest.h>

#include <optional>
#include <vector>

#include "support/TimelineTestSupport.h"
#include "timeline/TimelineSnapshotBuilder.h"

namespace riffra {

TEST(TimelineEngineTest, KeepsCanonicalTrackStateWhenDeviceRuntimeIsReused) {
    EXPECT_TRUE(TimelineEngineTestPeer::canonicalTrackStateSurvivesReusableDeviceCommit());

    const Vst3EffectSpec original{
        "device:test", "C:\\test\\Effect.vst3", {std::nullopt, {0.1f, 0.2f}, false}};
    const Vst3EffectSpec edited{
        "device:test", "C:\\test\\Effect.vst3", {std::nullopt, {0.8f, 0.9f}, true}};
    EXPECT_TRUE(sameEffectTopology(std::vector<EffectDeviceSpec>{original},
                                   std::vector<EffectDeviceSpec>{edited}));
}
TEST(TimelineEngineTest, AppliesEditorEditsToTheInstrumentRuntime) {
    // Act
    const auto parameter = TimelineEngineTestPeer::editorParameterUpdatesInstrumentRuntime();

    // Assert: a projected parameter change reaches the reused instrument runtime.
    EXPECT_TRUE(parameter);
}
TEST(TimelineEngineTest, WarmsUpAndResetsPluginDevices) {
    // Arrange
    // Act
    const auto passed = TimelineEngineTestPeer::pluginDevicesWarmUpAndReset();

    // Assert
    EXPECT_TRUE(passed);
}
TEST(TimelineEngineTest, SendsEmergencyPanicToTheInstrumentRuntime) {
    // Arrange
    // Act
    const auto passed = TimelineEngineTestPeer::panicClosesInstrumentRuntime();

    // Assert
    EXPECT_TRUE(passed);
}
TEST(TimelineEngineTest, GraphPublicationRestoresCanonicalMasterGainAfterPreview) {
    // Arrange
    juce::AudioFormatManager formatManager;
    formatManager.registerBasicFormats();
    TimelineEngine timeline;
    AudioRenderPipeline pipeline(timeline);
    pipeline.prepare(nullptr);
    auto snapshot = makeTestSnapshot();
    snapshot.graph.masterGainDb = -12.0;
    juce::String error;
    ASSERT_EQ(timeline.loadSnapshot(snapshot, formatManager, 48'000.0, 32, error, false),
              SnapshotLoadResult::prepared)
        << error;

    // Act
    pipeline.setMasterGainDb(-3.0f);
    EXPECT_FLOAT_EQ(pipeline.getMasterGainDb(), -3.0f);
    EXPECT_EQ(timeline.commitPreparedSnapshot(error), RealtimeRequest::accepted) << error;
    std::array<float, 32> left{};
    std::array<float, 32> right{};
    const std::array<float*, 2> outputs{left.data(), right.data()};
    pipeline.processBlock(nullptr, 0, outputs.data(), 2, static_cast<int>(left.size()), {});
    pipeline.deviceStopped();

    // Assert
    EXPECT_FLOAT_EQ(pipeline.getMasterGainDb(), -12.0f);
}

TEST(TimelineDeviceTest, DroppingTheInstrumentKeepsTheSharedEffectChain) {
    // Arrange
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    TimelineEngine engine;
    juce::String error;
    auto snapshot = makeBuiltInInstrumentSnapshot("track:parked");
    snapshot.graph.tracks.front().effects.push_back(
        vst3Effect("fx:parked", RIFFRA_TEST_EFFECT_BUNDLE_PATH));
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, 48'000.0, 512, error)) << error;
    const auto* first = TimelineEngineTestPeer::committedGraph(engine);
    auto* firstRack = first->tracks.front()->runtime->effects().findDevice("fx:parked");

    // Act: a bypassed instrument holds no instance, so the parked graph
    // carries no instrument at all.
    auto parked = snapshot;
    parked.graph.tracks.front().instrument.reset();
    ASSERT_TRUE(loadTestSnapshot(engine, parked, formats, 48'000.0, 512, error)) << error;
    const auto* second = TimelineEngineTestPeer::committedGraph(engine);

    // Assert: only the instrument left; the effect instances are shared.
    EXPECT_TRUE(second->tracks.front()->reuseEffects);
    EXPECT_EQ(second->tracks.front()->runtime->effects().findDevice("fx:parked"), firstRack);
    EXPECT_TRUE(second->tracks.front()->instrumentDeviceId.isEmpty());

    // Waking the instrument rebuilds only the instrument.
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, 48'000.0, 512, error)) << error;
    const auto* third = TimelineEngineTestPeer::committedGraph(engine);
    EXPECT_EQ(third->tracks.front()->runtime->effects().findDevice("fx:parked"), firstRack);
    EXPECT_NE(third->tracks.front()->runtime->instrument(), nullptr);
}

TEST(TimelineDeviceTest, AProjectionStatesWhetherASharedDevicePlays) {
    // Arrange
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    TimelineEngine engine;
    juce::String error;
    auto snapshot = makeBuiltInInstrumentSnapshot("track:bypass");
    snapshot.graph.tracks.front().effects.push_back(
        vst3Effect("fx:bypass", RIFFRA_TEST_EFFECT_BUNDLE_PATH));
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, 48'000.0, 512, error)) << error;
    const auto trackOwner = EffectOwnerSpec{EffectOwnerKindSpec::track, "track:bypass"};
    auto* firstGraph = TimelineEngineTestPeer::committedGraph(engine);
    auto* firstRack = firstGraph->tracks.front()->runtime->effects().findDevice("fx:bypass");
    ASSERT_NE(firstRack, nullptr);

    // Act: a projection carrying the bypassed state reuses the live instance.
    auto bypassed = snapshot;
    bypassed.revision = 2;
    std::get<Vst3EffectSpec>(bypassed.graph.tracks.front().effects.front()).state.bypassed = true;
    ASSERT_TRUE(loadTestSnapshot(engine, bypassed, formats, 48'000.0, 512, error)) << error;

    // Assert
    auto* graph = TimelineEngineTestPeer::committedGraph(engine);
    ASSERT_TRUE(graph->tracks.front()->reuseEffects);
    EXPECT_EQ(graph->tracks.front()->runtime->effects().findDevice("fx:bypass"), firstRack);
    const auto bypassedState = engine.devicePersistedState(trackOwner, "fx:bypass", error);
    ASSERT_TRUE(bypassedState.has_value()) << error;
    EXPECT_TRUE(bypassedState->state.bypassed);

    // Act: the device playing again keeps the same instance with bypass released.
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, 48'000.0, 512, error)) << error;
    graph = TimelineEngineTestPeer::committedGraph(engine);
    EXPECT_EQ(graph->tracks.front()->runtime->effects().findDevice("fx:bypass"), firstRack);
    const auto playingState = engine.devicePersistedState(trackOwner, "fx:bypass", error);
    ASSERT_TRUE(playingState.has_value()) << error;
    EXPECT_FALSE(playingState->state.bypassed);
}

}  // namespace riffra
