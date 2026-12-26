#include <gtest/gtest.h>

#include "effects/InternalEffectTestSupport.h"
#include "support/TimelineTestSupport.h"

namespace riffra {

TEST(MixerRoutingTest, AutomationFollowsMixerRoutesAndRestoresStaticValuesOnStop) {
    // Arrange
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    auto snapshot = makeAudioTrackSnapshot(1, true, false);
    const auto trackId = snapshot.graph.tracks.front().id;
    snapshot.graph.tracks.front().outputBusId = "group";
    snapshot.graph.tracks.front().panLaw = "unityCenterStereo";
    snapshot.graph.mixer.buses = {
        {"group", MixBusKindSpec::group, 0.0, 0.0, "unityCenterStereo", false, false, {}},
        {"return", MixBusKindSpec::returnBus, 0.0, 0.0, "unityCenterStereo", false, false, {}}};
    snapshot.graph.mixer.sends = {
        {"send", trackId, "return", 0.0, SendPositionSpec::preFader, true}};
    snapshot.graph.automation = {{AutomationTargetKind::trackVolume,
                                  trackId,
                                  {},
                                  AutomationInterpolationSpec::step,
                                  {{0, -6.0}, {20, -12.0}}},
                                 {AutomationTargetKind::trackPan,
                                  trackId,
                                  {},
                                  AutomationInterpolationSpec::step,
                                  {{0, 0.0}, {20, 1.0}}},
                                 {AutomationTargetKind::busGain,
                                  "group",
                                  {},
                                  AutomationInterpolationSpec::step,
                                  {{0, -6.0}, {20, -12.0}}},
                                 {AutomationTargetKind::busPan,
                                  "group",
                                  {},
                                  AutomationInterpolationSpec::step,
                                  {{0, -1.0}, {20, 0.0}}},
                                 {AutomationTargetKind::busGain,
                                  "return",
                                  {},
                                  AutomationInterpolationSpec::step,
                                  {{0, -6.0}, {20, -12.0}}},
                                 {AutomationTargetKind::busPan,
                                  "return",
                                  {},
                                  AutomationInterpolationSpec::step,
                                  {{0, 1.0}, {20, 0.0}}},
                                 {AutomationTargetKind::sendLevel,
                                  "send",
                                  {},
                                  AutomationInterpolationSpec::step,
                                  {{0, -6.0}, {20, -12.0}}},
                                 {AutomationTargetKind::masterGain,
                                  {},
                                  {},
                                  AutomationInterpolationSpec::step,
                                  {{0, -6.0}, {20, -12.0}}}};
    TimelineEngine engine;
    juce::String error;
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, 48'000.0, 1024, error))
        << error.toStdString();
    std::array<float, 1024> input, left{}, right{};
    input.fill(0.25f);
    const std::array<const float*, 1> inputs{input.data()};
    const std::array<float*, 2> outputs{left.data(), right.data()};

    // Act
    ASSERT_TRUE(engine.play());
    engine.mix(inputs.data(), 1, outputs.data(), 2, 1024);
    engine.applyMasterGain(outputs.data(), 2, 1024, 0.0f);

    // Assert: exact Step boundary at tick 20 (sample 500), after the transport fade.
    const auto first = 0.25f * std::pow(10.0f, -18.0f / 20.0f);
    EXPECT_NEAR(left[499], first, 0.00001f);
    EXPECT_NEAR(right[499], first, 0.00001f);
    const auto late = 0.25f * std::pow(10.0f, -36.0f / 20.0f);
    EXPECT_NEAR(left[500], late, 0.00001f);
    EXPECT_NEAR(right[500], 2.0f * late, 0.00001f);
    ASSERT_TRUE(engine.stop());
    for (int block = 0; block < 2; ++block) {
        left.fill(0.0f);
        right.fill(0.0f);
        engine.mix(inputs.data(), 1, outputs.data(), 2, 1024);
        engine.applyMasterGain(outputs.data(), 2, 1024, 0.0f);
    }
    EXPECT_NEAR(left.back(), 0.5f, 0.00001f);
    EXPECT_NEAR(right.back(), 0.5f, 0.00001f);
    auto looped = snapshot;
    looped.graph.loopRange = {true, 0, 2};
    looped.graph.automation.back().points = {{0, -6.0}, {1, -12.0}};
    TimelineEngine loopEngine;
    ASSERT_TRUE(loadTestSnapshot(loopEngine, looped, formats, 48'000.0, 4096, error)) << error;
    ASSERT_TRUE(loopEngine.play());
    std::array<float, 4096> loopInput, loopLeft{}, loopRight{};
    loopInput.fill(0.25f);
    const std::array<const float*, 1> loopInputs{loopInput.data()};
    const std::array<float*, 2> loopOutputs{loopLeft.data(), loopRight.data()};
    loopEngine.mix(loopInputs.data(), 1, loopOutputs.data(), 2, 4096);
    loopEngine.applyMasterGain(loopOutputs.data(), 2, 4096, 0.0f);
    EXPECT_NEAR(loopLeft[4000], first, 0.00001f);
    EXPECT_NEAR(loopLeft[4025], first * std::pow(10.0f, -6.0f / 20.0f), 0.00001f);
}

TimelineSnapshotSpec makeRealVstMixerSnapshot(const juce::File& source) {
    auto snapshot = makeTestSnapshot();
    AudioClipSpec clip;
    clip.id = "clip:source";
    clip.path = source.getFullPathName();
    clip.startTick = 20;
    clip.sourceSampleRate = 48'000;
    clip.sourceEndFrame = 128;
    clip.durationFrames = 128;
    clip.durationSampleRate = 48'000;
    auto first = makeAudioTrack("track:first");
    first.panLaw = "unityCenterStereo";
    first.outputBusId = "bus:group";
    first.audioClips.push_back(clip);
    first.effects.push_back(vst3Effect("fx:first", RIFFRA_TEST_EFFECT_BUNDLE_PATH));
    auto second = makeAudioTrack("track:second");
    second.panLaw = "unityCenterStereo";
    clip.id = "clip:second";
    second.audioClips.push_back(clip);
    second.effects = {vst3Effect("fx:second:1", RIFFRA_TEST_EFFECT_BUNDLE_PATH),
                      vst3Effect("fx:second:2", RIFFRA_TEST_EFFECT_BUNDLE_PATH)};
    snapshot.graph.tracks = {first, second};
    MixBusSpec group;
    group.id = "bus:group";
    group.effects = {vst3Effect("fx:group", RIFFRA_TEST_EFFECT_BUNDLE_PATH)};
    auto returnBus = group;
    returnBus.id = "bus:return";
    returnBus.kind = MixBusKindSpec::returnBus;
    std::get<Vst3EffectSpec>(returnBus.effects.front()).id = "fx:return";
    snapshot.graph.mixer.buses = {group, returnBus};
    snapshot.graph.mixer.sends = {
        {"send:first", first.id, returnBus.id, 0.0, SendPositionSpec::preFader, true}};
    snapshot.graph.mixer.masterEffects = {vst3Effect("fx:master", RIFFRA_TEST_EFFECT_BUNDLE_PATH)};
    return snapshot;
}

TEST(MixerRoutingTest, AlignsRealVstPathsAndDeliversOutputAdjustedForMasterBypass) {
    // Arrange
    juce::ScopedJuceInitialiser_GUI initialiser;
    test::TemporaryDirectory directory;
    const auto source = directory.get().getChildFile("mixer.wav");
    ASSERT_TRUE(writePcmWave(source, 48'000, 1, 128, 8'192));
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    const auto snapshot = makeRealVstMixerSnapshot(source);

    for (const bool masterBypassed : {false, true}) {
        auto candidate = snapshot;
        std::get<Vst3EffectSpec>(candidate.graph.mixer.masterEffects.front()).state.bypassed =
            masterBypassed;
        TimelineEngine engine(true);
        juce::String error;
        ASSERT_TRUE(loadTestSnapshot(engine, candidate, formats, 48'000.0, 64, error)) << error;
        auto* graph = TimelineEngineTestPeer::committedGraph(engine);
        ASSERT_NE(graph, nullptr);
        const auto latency = masterBypassed ? 16 : 24;
        EXPECT_EQ(graph->summary.maximumLatencySamples, latency);
        ASSERT_TRUE(engine.prepareOutputCapture({{OfflineCaptureKind::track, "track:first"},
                                                 {OfflineCaptureKind::bus, "bus:group"},
                                                 {OfflineCaptureKind::bus, "bus:return"}},
                                                error))
            << error;
        ASSERT_TRUE(engine.play());
        juce::AudioBuffer<float> output(2, 704);
        output.clear();
        std::array<std::vector<float>, 3> captures;

        // Act
        juce::AudioBuffer<float> block(2, 64);
        for (int offset = 0; offset < 704; offset += 64) {
            block.clear();
            engine.mix(block.getArrayOfWritePointers(), 2, 64);
            for (int channel = 0; channel < 2; ++channel)
                output.copyFrom(channel, offset, block, channel, 0, 64);
            for (std::size_t i = 0; i < captures.size(); ++i) {
                const auto& captured = engine.captureBuffer(i);
                captures[i].insert(captures[i].end(), captured.getReadPointer(0),
                                   captured.getReadPointer(0) + 64);
            }
        }

        // Assert: all dry and parallel paths arrive together, once.
        const auto signal = 0.25f;
        const auto expected = signal * (masterBypassed ? 0.75f : 0.375f);
        EXPECT_NEAR(output.getSample(0, 500 + latency - 1), 0.0f, 0.0001f);
        EXPECT_NEAR(output.getSample(0, 500 + latency), expected, 0.002f);
        EXPECT_NEAR(output.getSample(1, 500 + latency + 32), expected, 0.002f);
        for (const auto& captured : captures) {
            EXPECT_NEAR(captured[500 + latency - 1], 0.0f, 0.0001f);
            EXPECT_GT(std::abs(captured[500 + latency]), 0.001f);
        }
        const auto meters = engine.busMeterSnapshot();
        ASSERT_EQ(meters.size(), 2u);
        EXPECT_GT(meters[0].peakLeft, 0.01);
    }
}

TEST(MixerRoutingTest, ReusesProjectedDevicesAcrossParameterStateAndBypassChanges) {
    // Arrange
    juce::ScopedJuceInitialiser_GUI initialiser;
    test::TemporaryDirectory directory;
    const auto source = directory.get().getChildFile("mixer-reuse.wav");
    ASSERT_TRUE(writePcmWave(source, 48'000, 1, 128, 8'192));
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    auto candidate = makeRealVstMixerSnapshot(source);
    TimelineEngine engine(true);
    juce::String error;
    ASSERT_TRUE(loadTestSnapshot(engine, candidate, formats, 48'000.0, 64, error)) << error;
    auto* graph = TimelineEngineTestPeer::committedGraph(engine);
    ASSERT_NE(graph, nullptr);
    const auto groupEffects = graph->mixer.buses[0]->effects;
    const auto masterEffects = graph->mixer.masterEffects;
    const auto groupRack = groupEffects->findDevice("fx:group");
    const auto masterRack = masterEffects->findDevice("fx:master");
    ASSERT_NE(groupRack, nullptr);
    ASSERT_NE(masterRack, nullptr);
    const auto automatedOwner = EffectOwnerSpec{EffectOwnerKindSpec::bus, "bus:group"};
    const auto staticState = engine.devicePersistedState(automatedOwner, "fx:group", error);
    ASSERT_TRUE(staticState.has_value()) << error;
    const auto parameterInfo = groupEffects->findDevice("fx:group")->parameters();
    ASSERT_TRUE(parameterInfo[0].parameterId.has_value());
    candidate.graph.automation = {{AutomationTargetKind::deviceParameter,
                                   "fx:group",
                                   *parameterInfo[0].parameterId,
                                   AutomationInterpolationSpec::step,
                                   {{0, 0.25}}}};
    candidate.graph.mixer.buses[0].gainDb = -3.0;
    candidate.graph.mixer.sends[0].levelDb = -6.0;
    ASSERT_TRUE(loadTestSnapshot(engine, candidate, formats, 48'000.0, 64, error)) << error;
    graph = TimelineEngineTestPeer::committedGraph(engine);
    EXPECT_EQ(graph->mixer.buses[0]->effects->findDevice("fx:group"), groupRack);
    EXPECT_EQ(graph->mixer.masterEffects->findDevice("fx:master"), masterRack);
    ASSERT_EQ(graph->mixer.buses[0]->deviceAutomation.size(), 1u);
    juce::AudioBuffer<float> output(2, 64);
    ASSERT_TRUE(engine.play());
    engine.mix(output.getArrayOfWritePointers(), 2, 64);
    EXPECT_EQ(engine.devicePersistedState(automatedOwner, "fx:group", error), staticState);
    EXPECT_FALSE(engine.previewDeviceParameter(automatedOwner, "fx:group", 0, 0.9f, error));
    candidate.graph.automation.clear();
    ASSERT_TRUE(loadTestSnapshot(engine, candidate, formats, 48'000.0, 64, error)) << error;
    EXPECT_EQ(TimelineEngineTestPeer::committedGraph(engine)->mixer.buses[0]->effects->findDevice(
                  "fx:group"),
              groupRack);
    EXPECT_NEAR(groupRack->parameters()[0].value, staticState->state.parameterValues[0], 0.0001f);

    const auto findSpec = [&candidate](const EffectOwnerSpec& owner,
                                       const juce::String& id) -> Vst3EffectSpec* {
        const auto findIn = [&](std::vector<EffectDeviceSpec>& effects) -> Vst3EffectSpec* {
            for (auto& effect : effects) {
                auto* plugin = std::get_if<Vst3EffectSpec>(&effect);
                if (plugin != nullptr && plugin->id == id) return plugin;
            }
            return nullptr;
        };
        if (owner.kind == EffectOwnerKindSpec::master)
            return findIn(candidate.graph.mixer.masterEffects);
        if (owner.kind == EffectOwnerKindSpec::bus) {
            for (auto& bus : candidate.graph.mixer.buses)
                if (bus.id == owner.id) return findIn(bus.effects);
            return nullptr;
        }
        for (auto& track : candidate.graph.tracks)
            if (track.id == owner.id) return findIn(track.effects);
        return nullptr;
    };
    const auto reload = [&] {
        ++candidate.revision;
        return loadTestSnapshot(engine, candidate, formats, 48'000.0, 64, error);
    };
    const std::array<std::pair<EffectOwnerSpec, juce::String>, 3> owners{
        std::pair{EffectOwnerSpec{EffectOwnerKindSpec::bus, "bus:group"}, juce::String("fx:group")},
        std::pair{EffectOwnerSpec{EffectOwnerKindSpec::bus, "bus:return"},
                  juce::String("fx:return")},
        std::pair{EffectOwnerSpec{EffectOwnerKindSpec::master, {}}, juce::String("fx:master")}};
    for (const auto& [owner, id] : owners) {
        const auto originalState = engine.devicePersistedState(owner, id, error);
        ASSERT_TRUE(originalState.has_value()) << error;
        auto* spec = findSpec(owner, id);
        ASSERT_NE(spec, nullptr);
        auto parameterValues = originalState->state.parameterValues;
        ASSERT_FALSE(parameterValues.empty());
        parameterValues[0] = 0.75f;
        spec->state.parameterValues = parameterValues;
        spec->state.acknowledgedEditToken.reset();
        ASSERT_TRUE(reload()) << error;
        output.clear();
        engine.mix(output.getArrayOfWritePointers(), 2, 64);
        auto state = engine.devicePersistedState(owner, id, error);
        ASSERT_TRUE(state.has_value()) << error;
        ASSERT_EQ(state->state.parameterValues.size(), originalState->state.parameterValues.size());
        for (std::size_t index = 1; index < state->state.parameterValues.size(); ++index)
            EXPECT_NEAR(state->state.parameterValues[index],
                        originalState->state.parameterValues[index], 0.001f);
        EXPECT_NEAR(state->state.parameterValues[0], 0.75f, 0.001f);
        ASSERT_FALSE(state->state.stateData.isEmpty());

        spec->state = persistedStateSpec(state->state, directory.get());
        spec->state.acknowledgedEditToken.reset();
        ASSERT_TRUE(reload()) << error;
        output.clear();
        engine.mix(output.getArrayOfWritePointers(), 2, 64);
        const auto restoredState = engine.devicePersistedState(owner, id, error);
        ASSERT_TRUE(restoredState.has_value()) << error;
        EXPECT_NEAR(restoredState->state.parameterValues[0], 0.75f, 0.001f);

        spec->state.bypassed = true;
        spec->state.acknowledgedEditToken.reset();
        ASSERT_TRUE(reload()) << error;
        output.clear();
        engine.mix(output.getArrayOfWritePointers(), 2, 64);
        const auto bypassedState = engine.devicePersistedState(owner, id, error);
        ASSERT_TRUE(bypassedState.has_value()) << error;
        EXPECT_TRUE(bypassedState->state.bypassed);
    }
    const auto captureState = [&engine, &error, &directory](const EffectOwnerSpec& owner,
                                                            EffectDeviceSpec& spec) {
        const auto state = engine.devicePersistedState(owner, effectDeviceId(spec), error);
        if (state.has_value())
            std::get<Vst3EffectSpec>(spec).state =
                persistedStateSpec(state->state, directory.get());
    };
    for (auto& busSpec : candidate.graph.mixer.buses)
        for (auto& effect : busSpec.effects)
            captureState(EffectOwnerSpec{EffectOwnerKindSpec::bus, busSpec.id}, effect);
    for (auto& effect : candidate.graph.mixer.masterEffects)
        captureState(EffectOwnerSpec{EffectOwnerKindSpec::master, {}}, effect);
    candidate.graph.mixer.buses[0].gainDb = -9.0;
    ASSERT_TRUE(loadTestSnapshot(engine, candidate, formats, 48'000.0, 64, error)) << error;
    graph = TimelineEngineTestPeer::committedGraph(engine);
    EXPECT_NE(graph->mixer.buses[0]->effects, groupEffects);
    EXPECT_NE(graph->mixer.masterEffects, masterEffects);
    ASSERT_TRUE(engine.setChannelMixControl(EffectOwnerSpec{EffectOwnerKindSpec::bus, "bus:group"},
                                            -9.0f, 0.2f, error));
    ASSERT_TRUE(engine.setSendLevelControl("send:first", -12.0f, error));
}

TEST(MixerRoutingTest, AppliesMuteAndAdditiveSoloToDryAndParallelPaths) {
    // Arrange
    test::TemporaryDirectory directory;
    const auto source = directory.get().getChildFile("solo.wav");
    ASSERT_TRUE(writePcmWave(source, 48'000, 1, 128, 8'192));
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    auto snapshot = makeTestSnapshot();
    auto first = makeAudioTrack("track:first");
    first.panLaw = "unityCenterStereo";
    first.outputBusId = "bus:group";
    AudioClipSpec clip;
    clip.id = "clip:first";
    clip.path = source.getFullPathName();
    clip.startTick = 20;
    clip.sourceSampleRate = 48'000;
    clip.sourceEndFrame = 128;
    clip.durationFrames = 128;
    clip.durationSampleRate = 48'000;
    first.audioClips.push_back(clip);
    auto second = first;
    second.id = "track:second";
    second.outputBusId.reset();
    second.gainDb = -6.020599913;
    second.audioClips.front().id = "clip:second";
    snapshot.graph.tracks = {first, second};
    MixBusSpec group;
    group.id = "bus:group";
    auto returnBus = group;
    returnBus.id = "bus:return";
    returnBus.kind = MixBusKindSpec::returnBus;
    snapshot.graph.mixer.buses = {group, returnBus};
    snapshot.graph.mixer.sends = {
        {"send:first", first.id, returnBus.id, 0.0, SendPositionSpec::postFader, true},
        {"send:second", second.id, returnBus.id, 0.0, SendPositionSpec::postFader, true}};
    struct Case {
        bool trackSolo, groupSolo, returnSolo, trackMute, groupMute, returnMute;
        float expected;
    };
    const std::array<Case, 8> cases{{
        {false, false, false, false, false, false, 3.0f},
        {true, false, false, false, false, false, 2.0f},
        {false, true, false, false, false, false, 1.0f},
        {false, false, true, false, false, false, 1.5f},
        {true, false, true, false, false, false, 2.5f},
        {false, false, false, true, false, false, 1.0f},
        {true, false, false, false, true, false, 1.0f},
        {false, false, false, false, false, true, 1.5f},
    }};
    for (const auto& testCase : cases) {
        auto candidate = snapshot;
        candidate.graph.tracks[0].solo = testCase.trackSolo;
        candidate.graph.tracks[0].muted = testCase.trackMute;
        candidate.graph.mixer.buses[0].solo = testCase.groupSolo;
        candidate.graph.mixer.buses[0].muted = testCase.groupMute;
        candidate.graph.mixer.buses[1].solo = testCase.returnSolo;
        candidate.graph.mixer.buses[1].muted = testCase.returnMute;
        TimelineEngine engine(true);
        juce::String error;
        ASSERT_TRUE(loadTestSnapshot(engine, candidate, formats, 48'000.0, 64, error)) << error;
        ASSERT_TRUE(engine.play());
        juce::AudioBuffer<float> output(2, 704);
        output.clear();

        // Act
        engine.mix(output.getArrayOfWritePointers(), 2, 704);

        // Assert
        EXPECT_NEAR(output.getSample(0, 532), 0.25f * testCase.expected, 0.002f);
    }
    for (const auto position : {SendPositionSpec::preFader, SendPositionSpec::postFader}) {
        auto candidate = snapshot;
        candidate.graph.tracks[1].muted = true;
        candidate.graph.tracks[0].gainDb = -6.020599913;
        candidate.graph.mixer.sends[0].position = position;
        candidate.graph.mixer.buses[1].solo = true;
        TimelineEngine engine(true);
        juce::String error;
        ASSERT_TRUE(loadTestSnapshot(engine, candidate, formats, 48'000.0, 64, error)) << error;
        ASSERT_TRUE(engine.play());
        juce::AudioBuffer<float> output(2, 704);
        output.clear();
        engine.mix(output.getArrayOfWritePointers(), 2, 704);
        const auto expected = position == SendPositionSpec::preFader ? 1.0f : 0.5f;
        EXPECT_NEAR(output.getSample(0, 532), 0.25f * expected, 0.002f);
    }
}

TEST(MixerRoutingTest, SendsSidechainAudioToSupportedTargetsAndKeepsUnsupportedTargetsOnline) {
    // Arrange
    juce::ScopedJuceInitialiser_GUI initialiser;
    test::TemporaryDirectory directory;
    const auto source = directory.get().getChildFile("sidechain.wav");
    ASSERT_TRUE(writePcmWave(source, 48'000, 1, 128, 8'192));
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();

    enum class Target { track, group, master, unsupported };
    for (const auto target : {Target::track, Target::group, Target::master, Target::unsupported}) {
        SCOPED_TRACE(static_cast<int>(target));
        const auto build = [&](const bool withSend) {
            auto snapshot = makeTestSnapshot();
            auto audio = makeAudioTrack("track:source");
            audio.panLaw = "unityCenterStereo";
            AudioClipSpec clip;
            clip.id = "clip:source";
            clip.path = source.getFullPathName();
            clip.startTick = 20;
            clip.sourceSampleRate = 48'000;
            clip.sourceEndFrame = 128;
            clip.durationFrames = 128;
            clip.durationSampleRate = 48'000;
            audio.audioClips.push_back(clip);
            if (target == Target::group) audio.outputBusId = "bus:group";
            snapshot.graph.tracks.push_back(std::move(audio));
            juce::String deviceId;
            if (target == Target::track || target == Target::unsupported) {
                auto owner = makeAudioTrack("track:target");
                owner.panLaw = "unityCenterStereo";
                owner.effects.push_back(vst3Effect(
                    "fx:target", target == Target::track ? RIFFRA_TEST_SIDECHAIN_BUNDLE_PATH
                                                         : RIFFRA_TEST_EFFECT_BUNDLE_PATH));
                deviceId = "fx:target";
                snapshot.graph.tracks.push_back(std::move(owner));
            } else if (target == Target::group) {
                MixBusSpec group;
                group.id = "bus:group";
                group.panLaw = "unityCenterStereo";
                group.effects.push_back(vst3Effect("fx:group", RIFFRA_TEST_SIDECHAIN_BUNDLE_PATH));
                deviceId = "fx:group";
                snapshot.graph.mixer.buses.push_back(std::move(group));
            } else {
                deviceId = "fx:master";
                snapshot.graph.mixer.masterEffects.push_back(
                    vst3Effect(deviceId, RIFFRA_TEST_SIDECHAIN_BUNDLE_PATH));
            }
            if (withSend)
                snapshot.graph.mixer.sidechainSends.push_back({"send:sidechain", "track:source",
                                                               deviceId, 0.0,
                                                               SendPositionSpec::postFader, true});
            return snapshot;
        };

        std::array<juce::AudioBuffer<float>, 2> outputs{juce::AudioBuffer<float>(2, 704),
                                                        juce::AudioBuffer<float>(2, 704)};
        for (int variant = 0; variant < 2; ++variant) {
            SCOPED_TRACE(variant == 0 ? "without sidechain" : "with sidechain");
            TimelineEngine engine(true);
            juce::String error;
            {
                SCOPED_TRACE("load snapshot");
                ASSERT_TRUE(
                    loadTestSnapshot(engine, build(variant == 1), formats, 48'000.0, 64, error))
                    << error;
                if (target == Target::unsupported && variant == 1) {
                    const auto* graph = TimelineEngineTestPeer::committedGraph(engine);
                    ASSERT_NE(graph, nullptr);
                    EXPECT_TRUE(graph->mixer.sidechainRoutes.empty());
                    const auto* targetTrack = graph->findTrack("track:target");
                    ASSERT_NE(targetTrack, nullptr);
                    EXPECT_EQ(targetTrack->runtime->effects().sidechainBuffer("fx:target"),
                              nullptr);
                }
            }
            {
                SCOPED_TRACE("start playback");
                ASSERT_TRUE(engine.play());
            }
            {
                SCOPED_TRACE("mix output");
                auto& rendered = outputs[static_cast<std::size_t>(variant)];
                rendered.clear();
                engine.mix(rendered.getArrayOfWritePointers(), 2, 704);
            }
        }

        // Assert
        auto doubledPeak = 0.0f;
        for (int sample = 0; sample < 704; ++sample) {
            for (int channel = 0; channel < 2; ++channel) {
                const auto baseline = outputs[0].getSample(channel, sample);
                const auto rendered = outputs[1].getSample(channel, sample);
                if (target == Target::unsupported) {
                    EXPECT_NEAR(rendered, baseline, 0.0001f) << "sample " << sample;
                } else {
                    const auto expected = 2.0f * baseline;
                    EXPECT_NEAR(rendered, expected, 0.0001f) << "sample " << sample;
                    doubledPeak = std::max(doubledPeak, std::abs(expected));
                }
            }
        }
        if (target != Target::unsupported) EXPECT_GT(doubledPeak, 0.3f);
    }
}

TEST(MixerRoutingTest, AlignsMultipleSidechainSourcesWithTheTargetDeviceLatency) {
    // Arrange
    juce::ScopedJuceInitialiser_GUI initialiser;
    test::TemporaryDirectory directory;
    const auto loud = directory.get().getChildFile("loud.wav");
    const auto quiet = directory.get().getChildFile("quiet.wav");
    ASSERT_TRUE(writePcmWave(loud, 48'000, 1, 128, 8'192));
    ASSERT_TRUE(writePcmWave(quiet, 48'000, 1, 128, 4'096));
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    const auto makeClip = [](const juce::String& id, const juce::File& file) {
        AudioClipSpec clip;
        clip.id = id;
        clip.path = file.getFullPathName();
        clip.startTick = 20;
        clip.sourceSampleRate = 48'000;
        clip.sourceEndFrame = 128;
        clip.durationFrames = 128;
        clip.durationSampleRate = 48'000;
        return clip;
    };
    const auto build = [&](const bool withSend) {
        auto snapshot = makeTestSnapshot();
        auto latent = makeAudioTrack("track:latent");
        latent.panLaw = "unityCenterStereo";
        latent.audioClips.push_back(makeClip("clip:latent", loud));
        latent.effects.push_back(vst3Effect("fx:latent", RIFFRA_TEST_EFFECT_BUNDLE_PATH));
        auto dry = makeAudioTrack("track:dry");
        dry.panLaw = "unityCenterStereo";
        dry.audioClips.push_back(makeClip("clip:dry", quiet));
        auto target = makeAudioTrack("track:target");
        target.panLaw = "unityCenterStereo";
        target.effects.push_back(vst3Effect("fx:target", RIFFRA_TEST_SIDECHAIN_BUNDLE_PATH));
        snapshot.graph.tracks = {latent, dry, target};
        if (withSend) {
            snapshot.graph.mixer.sidechainSends.push_back({"send:latent", "track:latent",
                                                           "fx:target", 0.0,
                                                           SendPositionSpec::postFader, true});
            snapshot.graph.mixer.sidechainSends.push_back(
                {"send:dry", "track:dry", "fx:target", 0.0, SendPositionSpec::postFader, true});
        }
        return snapshot;
    };

    std::array<juce::AudioBuffer<float>, 2> outputs{juce::AudioBuffer<float>(2, 704),
                                                    juce::AudioBuffer<float>(2, 704)};
    for (int variant = 0; variant < 2; ++variant) {
        TimelineEngine engine(true);
        juce::String error;
        ASSERT_TRUE(loadTestSnapshot(engine, build(variant == 1), formats, 48'000.0, 64, error))
            << error;
        ASSERT_TRUE(engine.play());
        auto& rendered = outputs[static_cast<std::size_t>(variant)];
        rendered.clear();
        engine.mix(rendered.getArrayOfWritePointers(), 2, 704);
        if (variant == 1) {
            // A transport discontinuity must clear the auxiliary buffers and the
            // device main input delays so the replay is identical.
            ASSERT_TRUE(engine.stop());
            ASSERT_TRUE(engine.seekToTick(0));
            ASSERT_TRUE(engine.play());
            juce::AudioBuffer<float> replay(2, 704);
            replay.clear();
            engine.mix(replay.getArrayOfWritePointers(), 2, 704);
            for (int sample = 0; sample < 704; ++sample)
                for (int channel = 0; channel < 2; ++channel)
                    EXPECT_NEAR(replay.getSample(channel, sample),
                                rendered.getSample(channel, sample), 0.0001f)
                        << "sample " << sample;
        }
    }

    // Assert: both sources keep their own latency-compensated timing and the
    // auxiliary copies double the reference pulse exactly.
    auto doubledPeak = 0.0f;
    for (int sample = 0; sample < 704; ++sample) {
        for (int channel = 0; channel < 2; ++channel) {
            const auto expected = 2.0f * outputs[0].getSample(channel, sample);
            EXPECT_NEAR(outputs[1].getSample(channel, sample), expected, 0.0001f)
                << "sample " << sample;
            doubledPeak = std::max(doubledPeak, std::abs(expected));
        }
    }
    EXPECT_GT(doubledPeak, 0.3f);
}

TEST(MixerRoutingTest, AppliesSidechainSendLevelPositionMuteAndSolo) {
    // Arrange
    juce::ScopedJuceInitialiser_GUI initialiser;
    test::TemporaryDirectory directory;
    const auto source = directory.get().getChildFile("levels.wav");
    ASSERT_TRUE(writePcmWave(source, 48'000, 1, 128, 8'192));
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    const auto kContent = 0.25f;

    struct Case {
        const char* name;
        bool sendEnabled;
        bool muted;
        bool targetSolo;
        double levelDb;
        SendPositionSpec position;
        double gainDb;
        float expectedAtPulse;
    };
    const std::array<Case, 6> cases{{
        {"post fader unity", true, false, false, 0.0, SendPositionSpec::postFader, 0.0,
         2.0f * kContent},
        {"pre fader skips the fader", true, false, false, 0.0, SendPositionSpec::preFader,
         -6.020599913, 1.5f * kContent},
        {"send level scales the tap", true, false, false, -6.020599913, SendPositionSpec::postFader,
         -6.020599913, 0.75f * kContent},
        {"disabled send is silent", false, false, false, 0.0, SendPositionSpec::postFader, 0.0,
         kContent},
        {"muted source is silent", true, true, false, 0.0, SendPositionSpec::postFader, 0.0, 0.0f},
        {"solo keeps the auxiliary path", true, false, true, 0.0, SendPositionSpec::postFader, 0.0,
         kContent},
    }};
    for (const auto& testCase : cases) {
        SCOPED_TRACE(testCase.name);
        auto snapshot = makeTestSnapshot();
        auto audio = makeAudioTrack("track:source");
        audio.panLaw = "unityCenterStereo";
        audio.gainDb = testCase.gainDb;
        audio.muted = testCase.muted;
        AudioClipSpec clip;
        clip.id = "clip:source";
        clip.path = source.getFullPathName();
        clip.startTick = 20;
        clip.sourceSampleRate = 48'000;
        clip.sourceEndFrame = 128;
        clip.durationFrames = 128;
        clip.durationSampleRate = 48'000;
        audio.audioClips.push_back(clip);
        auto target = makeAudioTrack("track:target");
        target.panLaw = "unityCenterStereo";
        target.solo = testCase.targetSolo;
        target.effects.push_back(vst3Effect("fx:target", RIFFRA_TEST_SIDECHAIN_BUNDLE_PATH));
        snapshot.graph.tracks = {audio, target};
        if (testCase.sendEnabled)
            snapshot.graph.mixer.sidechainSends.push_back({"send:sidechain", "track:source",
                                                           "fx:target", testCase.levelDb,
                                                           testCase.position, true});
        TimelineEngine engine(true);
        juce::String error;
        ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, 48'000.0, 64, error)) << error;
        ASSERT_TRUE(engine.play());
        juce::AudioBuffer<float> output(2, 704);
        output.clear();

        // Act
        engine.mix(output.getArrayOfWritePointers(), 2, 704);

        // Assert
        EXPECT_NEAR(output.getSample(0, 560), testCase.expectedAtPulse, 0.002f);
        EXPECT_NEAR(output.getSample(1, 560), testCase.expectedAtPulse, 0.002f);
        EXPECT_NEAR(output.getSample(0, 499), 0.0f, 0.0001f);
        EXPECT_NEAR(output.getSample(0, 628), 0.0f, 0.0001f);
    }
}

TEST(MixerRoutingTest, SidechainSendLevelFollowsAutomationInRealtimeAndOffline) {
    // Arrange
    juce::ScopedJuceInitialiser_GUI initialiser;
    test::TemporaryDirectory directory;
    const auto source = directory.get().getChildFile("automated.wav");
    ASSERT_TRUE(writePcmWave(source, 48'000, 1, 128, 8'192));
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    const auto kContent = 0.25f;
    auto snapshot = makeTestSnapshot();
    auto audio = makeAudioTrack("track:source");
    audio.panLaw = "unityCenterStereo";
    AudioClipSpec clip;
    clip.id = "clip:source";
    clip.path = source.getFullPathName();
    clip.startTick = 20;
    clip.sourceSampleRate = 48'000;
    clip.sourceEndFrame = 128;
    clip.durationFrames = 128;
    clip.durationSampleRate = 48'000;
    audio.audioClips.push_back(clip);
    auto target = makeAudioTrack("track:target");
    target.panLaw = "unityCenterStereo";
    target.effects.push_back(vst3Effect("fx:target", RIFFRA_TEST_SIDECHAIN_BUNDLE_PATH));
    snapshot.graph.tracks = {audio, target};
    snapshot.graph.mixer.sidechainSends.push_back(
        {"send:sidechain", "track:source", "fx:target", 0.0, SendPositionSpec::postFader, true});
    snapshot.graph.automation = {{AutomationTargetKind::sidechainSendLevel,
                                  "send:sidechain",
                                  {},
                                  AutomationInterpolationSpec::step,
                                  {{0, 0.0}, {24, -6.020599913}}}};
    TimelineEngine engine(true);
    juce::String error;
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, 48'000.0, 64, error)) << error;
    ASSERT_TRUE(engine.play());
    juce::AudioBuffer<float> output(2, 704);
    output.clear();

    // Act: the clip pulse spans tick 20 (sample 500) past the step boundary at
    // tick 24 (sample 600), which halves the automated auxiliary gain.
    engine.mix(output.getArrayOfWritePointers(), 2, 704);

    // Assert
    const auto unity = 2.0f * kContent;
    const auto halved = 1.5f * kContent;
    EXPECT_NEAR(output.getSample(0, 599), unity, 0.002f);
    EXPECT_NEAR(output.getSample(0, 600), halved, 0.002f);
    EXPECT_NEAR(output.getSample(1, 599), unity, 0.002f);
    EXPECT_NEAR(output.getSample(1, 600), halved, 0.002f);

    // Assert: the offline renderer evaluates the same lane on the same samples.
    OfflineRenderer::Result result;
    const auto destination = directory.get().getChildFile("automated-render.wav");
    ASSERT_TRUE(renderTestSnapshot(snapshot.graph, formats, destination, 0, 48, 48'000, 64, false,
                                   result, error))
        << error;
    auto reader = std::unique_ptr<juce::AudioFormatReader>(formats.createReaderFor(destination));
    ASSERT_NE(reader, nullptr);
    ASSERT_GT(reader->lengthInSamples, 600);
    juce::AudioBuffer<float> rendered(2, 601);
    ASSERT_TRUE(reader->read(&rendered, 0, rendered.getNumSamples(), 0, true, true));
    EXPECT_NEAR(rendered.getSample(0, 599), unity, 0.002f);
    EXPECT_NEAR(rendered.getSample(0, 600), halved, 0.002f);
    EXPECT_NEAR(rendered.getSample(0, 599), output.getSample(0, 599), 0.00001f);
    EXPECT_NEAR(rendered.getSample(0, 600), output.getSample(0, 600), 0.00001f);

    OfflineRenderRequestSpec captureRequest;
    captureRequest.graph = snapshot.graph;
    captureRequest.endTick = 48;
    captureRequest.sampleRate = 48'000;
    captureRequest.blockSize = 64;
    captureRequest.captures = {
        {{OfflineCaptureKind::track, "track:source"},
         directory.get().getChildFile("sidechain-source.wav").getFullPathName()},
        {{OfflineCaptureKind::track, "track:target"},
         directory.get().getChildFile("sidechain-target.wav").getFullPathName()},
        {{OfflineCaptureKind::master, {}},
         directory.get().getChildFile("sidechain-master.wav").getFullPathName()}};
    auto capture = OfflineRenderer::prepare(captureRequest, formats, error);
    ASSERT_NE(capture, nullptr) << error;
    ASSERT_TRUE(capture->render(formats, result, error)) << error;
    auto capturedMaster = std::unique_ptr<juce::AudioFormatReader>(
        formats.createReaderFor(juce::File(captureRequest.captures.back().destination)));
    ASSERT_NE(capturedMaster, nullptr);
    juce::AudioBuffer<float> captured(2, 601);
    ASSERT_TRUE(capturedMaster->read(&captured, 0, captured.getNumSamples(), 0, true, true));
    EXPECT_NEAR(captured.getSample(0, 599), rendered.getSample(0, 599), 0.00001f);
    EXPECT_NEAR(captured.getSample(0, 600), rendered.getSample(0, 600), 0.00001f);

    // A stem isolates the target's main output by solo while preserving the
    // auxiliary source and its automation. The source's dry signal is absent.
    snapshot.graph.tracks[1].solo = true;
    const auto stemDestination = directory.get().getChildFile("automated-stem.wav");
    ASSERT_TRUE(renderTestSnapshot(snapshot.graph, formats, stemDestination, 0, 48, 48'000, 64,
                                   false, result, error))
        << error;
    auto stemReader =
        std::unique_ptr<juce::AudioFormatReader>(formats.createReaderFor(stemDestination));
    ASSERT_NE(stemReader, nullptr);
    juce::AudioBuffer<float> stem(2, 601);
    ASSERT_TRUE(stemReader->read(&stem, 0, stem.getNumSamples(), 0, true, true));
    for (int channel = 0; channel < 2; ++channel) {
        EXPECT_NEAR(stem.getSample(channel, 599), kContent, 0.002f);
        EXPECT_NEAR(stem.getSample(channel, 600), 0.5f * kContent, 0.002f);
    }
}

TEST(MixerRoutingTest, OverridesSidechainSendLevelControlOnThePreparedRoute) {
    // Arrange
    juce::ScopedJuceInitialiser_GUI initialiser;
    test::TemporaryDirectory directory;
    const auto source = directory.get().getChildFile("preview.wav");
    ASSERT_TRUE(writePcmWave(source, 48'000, 1, 128, 8'192));
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    const auto kContent = 0.25f;
    auto snapshot = makeTestSnapshot();
    auto audio = makeAudioTrack("track:source");
    audio.panLaw = "unityCenterStereo";
    AudioClipSpec clip;
    clip.id = "clip:source";
    clip.path = source.getFullPathName();
    clip.startTick = 20;
    clip.sourceSampleRate = 48'000;
    clip.sourceEndFrame = 128;
    clip.durationFrames = 128;
    clip.durationSampleRate = 48'000;
    audio.audioClips.push_back(clip);
    auto target = makeAudioTrack("track:target");
    target.panLaw = "unityCenterStereo";
    target.effects.push_back(vst3Effect("fx:target", RIFFRA_TEST_SIDECHAIN_BUNDLE_PATH));
    snapshot.graph.tracks = {audio, target};
    snapshot.graph.mixer.sidechainSends.push_back(
        {"send:sidechain", "track:source", "fx:target", 0.0, SendPositionSpec::postFader, true});
    TimelineEngine engine(true);
    juce::String error;
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, 48'000.0, 64, error)) << error;
    ASSERT_TRUE(engine.play());
    juce::AudioBuffer<float> output(2, 704);
    output.clear();

    // Act: the transient level halves the sidechain route gain.
    ASSERT_TRUE(engine.setSendLevelControl("send:sidechain", -6.020599913f, error)) << error;
    engine.mix(output.getArrayOfWritePointers(), 2, 704);

    // Assert
    EXPECT_NEAR(output.getSample(0, 599), 1.5f * kContent, 0.002f);
    EXPECT_FALSE(engine.setSendLevelControl("send:missing", 0.0f, error));
    EXPECT_TRUE(error.containsIgnoreCase("unavailable")) << error;
}

TEST(MixerRoutingTest, RejectsCyclicSidechainRoutes) {
    // Arrange
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    auto snapshot = makeTestSnapshot();
    auto first = makeAudioTrack("track:first");
    first.effects.push_back(vst3Effect("fx:first", RIFFRA_TEST_SIDECHAIN_BUNDLE_PATH));
    auto second = makeAudioTrack("track:second");
    second.effects.push_back(vst3Effect("fx:second", RIFFRA_TEST_SIDECHAIN_BUNDLE_PATH));
    snapshot.graph.tracks = {first, second};
    snapshot.graph.mixer.sidechainSends = {
        {"send:first", "track:first", "fx:second", 0.0, SendPositionSpec::postFader, true},
        {"send:second", "track:second", "fx:first", 0.0, SendPositionSpec::postFader, true}};
    TimelineEngine engine;
    juce::String error;

    // Act
    const auto loaded = loadTestSnapshot(engine, snapshot, formats, 48'000.0, 64, error);

    // Assert
    EXPECT_FALSE(loaded);
    EXPECT_TRUE(error.containsIgnoreCase("cycle")) << error;
}

TEST(MixerRoutingTest, LowLatencyMonitoringKeepsTimelinePdcAcrossMasterAndGroupRoutes) {
    // Arrange
    juce::ScopedJuceInitialiser_GUI initialiser;
    test::TemporaryDirectory directory;
    const auto source = directory.get().getChildFile("mixed-low-latency.wav");
    ASSERT_TRUE(writePcmWave(source, 48'000, 1, 128, 8'192));
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    auto snapshot = makeTestSnapshot();
    const auto makeClip = [&source](const juce::String& id) {
        AudioClipSpec clip;
        clip.id = id;
        clip.path = source.getFullPathName();
        clip.startTick = 20;
        clip.sourceSampleRate = 48'000;
        clip.sourceEndFrame = 128;
        clip.durationFrames = 128;
        clip.durationSampleRate = 48'000;
        return clip;
    };
    auto monitoredTrack = makeAudioTrack("track:monitored");
    monitoredTrack.monitorInput = true;
    monitoredTrack.audioInput = AudioInputSpec{0};
    monitoredTrack.outputBusId = "bus:group";
    monitoredTrack.panLaw = "unityCenterStereo";
    monitoredTrack.audioClips.push_back(makeClip("clip:monitored"));
    auto processedClip = makeClip("clip:processed");
    processedClip.takeVariant = TakeVariantSpec::processed;
    monitoredTrack.audioClips.push_back(processedClip);
    auto highLatencyTrack = makeAudioTrack("track:high-latency");
    highLatencyTrack.panLaw = "unityCenterStereo";
    highLatencyTrack.audioClips.push_back(makeClip("clip:high-latency"));
    highLatencyTrack.effects = {vst3Effect("fx:high:1", RIFFRA_TEST_EFFECT_BUNDLE_PATH),
                                vst3Effect("fx:high:2", RIFFRA_TEST_EFFECT_BUNDLE_PATH),
                                vst3Effect("fx:high:3", RIFFRA_TEST_EFFECT_BUNDLE_PATH)};
    snapshot.graph.tracks = {monitoredTrack, highLatencyTrack};
    MixBusSpec group;
    group.id = "bus:group";
    group.effects = {vst3Effect("fx:group", RIFFRA_TEST_EFFECT_BUNDLE_PATH)};
    snapshot.graph.mixer.buses.push_back(group);

    for (const auto throughGroup : {true, false}) {
        auto candidate = snapshot;
        if (!throughGroup) candidate.graph.tracks[0].outputBusId.reset();
        TimelineEngine engine;
        juce::String error;
        ASSERT_TRUE(loadTestSnapshot(engine, candidate, formats, 48'000.0, 64, error)) << error;
        const auto* graph = TimelineEngineTestPeer::committedGraph(engine);
        ASSERT_NE(graph, nullptr);
        EXPECT_EQ(graph->summary.maximumLatencySamples, 24u);
        ASSERT_TRUE(engine.seekToTick(0));
        ASSERT_TRUE(engine.play());
        std::array<float, 704> input{};
        std::fill_n(input.begin(), 64, 0.5f);
        const std::array<const float*, 1> inputs{input.data()};
        juce::AudioBuffer<float> output(2, static_cast<int>(input.size()));
        output.clear();

        // Act: one monitored Track carries live input and a Timeline clip.
        engine.mix(inputs.data(), 1, output.getArrayOfWritePointers(), 2,
                   static_cast<int>(input.size()));

        // Assert: live input bypasses inter-route PDC while the clip remains aligned.
        auto livePeak = 0.0f;
        auto livePeakSample = -1;
        auto firstLiveSample = -1;
        for (int sample = 0; sample < 128; ++sample) {
            const auto level = std::abs(output.getSample(0, sample));
            if (firstLiveSample < 0 && level > 0.001f) firstLiveSample = sample;
            if (level > livePeak) {
                livePeak = level;
                livePeakSample = sample;
            }
        }
        EXPECT_GT(livePeak, 0.01f)
            << "peak sample " << livePeakSample << ", throughGroup " << throughGroup;
        EXPECT_EQ(firstLiveSample, throughGroup ? 9 : 1)
            << "peak sample " << livePeakSample << ", throughGroup " << throughGroup;
        EXPECT_NEAR(output.getSample(0, 500 + 8), 0.0f, 0.0001f);
        EXPECT_GT(output.getSample(0, 500 + 24), 0.01f);
    }
}

TEST(MixerRoutingTest, DisablesLowLatencyPdcBypassForDependentOrAutomatedTracks) {
    // Arrange
    juce::ScopedJuceInitialiser_GUI initialiser;
    test::TemporaryDirectory directory;
    const auto source = directory.get().getChildFile("restricted-low-latency.wav");
    ASSERT_TRUE(writePcmWave(source, 48'000, 1, 128, 8'192));
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();

    enum class Restriction { externalAudioSource, volumeAutomation, panAutomation };
    for (const auto restriction : {Restriction::externalAudioSource, Restriction::volumeAutomation,
                                   Restriction::panAutomation}) {
        SCOPED_TRACE(static_cast<int>(restriction));
        auto snapshot = makeTestSnapshot();
        auto monitoredTrack = makeAudioTrack("track:monitored");
        monitoredTrack.monitorInput = true;
        monitoredTrack.audioInput = AudioInputSpec{0};
        AudioClipSpec clip;
        clip.id = "clip:monitored";
        clip.path = source.getFullPathName();
        clip.sourceSampleRate = 48'000;
        clip.sourceEndFrame = 128;
        clip.durationFrames = 128;
        clip.durationSampleRate = 48'000;
        monitoredTrack.audioClips.push_back(clip);
        if (restriction == Restriction::volumeAutomation)
            snapshot.graph.automation.push_back({AutomationTargetKind::trackVolume,
                                                 monitoredTrack.id,
                                                 {},
                                                 AutomationInterpolationSpec::linear,
                                                 {{0, -6.0}}});
        if (restriction == Restriction::panAutomation)
            snapshot.graph.automation.push_back({AutomationTargetKind::trackPan,
                                                 monitoredTrack.id,
                                                 {},
                                                 AutomationInterpolationSpec::linear,
                                                 {{0, 0.5}}});

        auto highLatencyTrack = makeAudioTrack("track:high-latency");
        highLatencyTrack.audioClips.push_back(clip);
        highLatencyTrack.audioClips.back().id = "clip:high-latency";
        highLatencyTrack.effects = {vst3Effect("fx:high:1", RIFFRA_TEST_EFFECT_BUNDLE_PATH),
                                    vst3Effect("fx:high:2", RIFFRA_TEST_EFFECT_BUNDLE_PATH),
                                    vst3Effect("fx:high:3", RIFFRA_TEST_EFFECT_BUNDLE_PATH)};
        snapshot.graph.tracks = {monitoredTrack};
        if (restriction == Restriction::externalAudioSource) {
            auto consumer = makeInstrumentTrack("track:consumer");
            consumer.externalAudioSourceTrackIds = {monitoredTrack.id};
            const auto instrumentDirectory = juce::File(RIFFRA_CONTRACT_FIXTURE_DIR)
                                                 .getSiblingFile("sonalloy-instruments")
                                                 .getChildFile("duck");
            consumer.instrument = InternalInstrumentSpec{
                "instrument:consumer",
                instrumentDirectory.getChildFile("definition.json").loadFileAsString(),
                instrumentDirectory.getFullPathName()};
            snapshot.graph.tracks.push_back(consumer);
        }
        snapshot.graph.tracks.push_back(highLatencyTrack);

        TimelineEngine engine;
        juce::String error;
        ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, 48'000.0, 64, error)) << error;

        // Assert: normal route PDC remains responsible for the full dependent or automated path.
        const auto* graph = TimelineEngineTestPeer::committedGraph(engine);
        ASSERT_NE(graph, nullptr);
        ASSERT_GE(graph->summary.maximumLatencySamples, 24u);
        const auto monitored =
            std::find_if(graph->tracks.begin(), graph->tracks.end(),
                         [](const auto& track) { return track->id == "track:monitored"; });
        ASSERT_NE(monitored, graph->tracks.end());
        EXPECT_TRUE((*monitored)->runtime->lowLatencyMonitoring());
        EXPECT_FALSE((*monitored)->runtime->lowLatencyPdcBypassActive());
        EXPECT_EQ((*monitored)->runtime->timelinePdcDelaySamples, 0);
    }
}

TEST(MixerRoutingTest, WarmsAndResetsBusReturnAndMasterEffects) {
    // Arrange
    juce::ScopedJuceInitialiser_GUI initialiser;
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    auto snapshot = makeTestSnapshot();
    MixBusSpec group;
    group.id = "bus:group";
    auto returnBus = group;
    returnBus.id = "bus:return";
    returnBus.kind = MixBusKindSpec::returnBus;
    snapshot.graph.mixer.buses = {group, returnBus};
    TimelineEngine engine;
    juce::String error;
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, 48'000.0, 32, error)) << error;
    auto* graph = TimelineEngineTestPeer::committedGraph(engine);
    ASSERT_NE(graph, nullptr);
    ASSERT_EQ(graph->mixer.buses.size(), 2u);

    std::array<ProcessorTrace, 3> traces;
    for (std::size_t index = 0; index < graph->mixer.buses.size(); ++index)
        ASSERT_TRUE(TimelineEngineTestPeer::addChainDevice(
            *graph->mixer.buses[index]->effects, "fx:bus:" + juce::String(index),
            std::make_unique<TestProcessor>(traces[index]), 48'000.0, 32, error))
            << error;
    ASSERT_TRUE(TimelineEngineTestPeer::addChainDevice(*graph->mixer.masterEffects, "fx:master",
                                                       std::make_unique<TestProcessor>(traces[2]),
                                                       48'000.0, 32, error))
        << error;
    const std::array<int, 3> resetCounts{traces[0].resetCount, traces[1].resetCount,
                                         traces[2].resetCount};

    // Act
    engine.warmUpPluginDevices(32);

    // Assert: every mixer chain received silence without being reset early.
    for (std::size_t index = 0; index < traces.size(); ++index) {
        EXPECT_EQ(traces[index].processBlockCount, 1);
        EXPECT_FLOAT_EQ(traces[index].inputPeak, 0.0f);
        EXPECT_EQ(traces[index].resetCount, resetCounts[index]);
    }

    // Act: the render boundary resets all warmed plugin state.
    engine.resetPluginDevices();

    // Assert
    for (std::size_t index = 0; index < traces.size(); ++index)
        EXPECT_EQ(traces[index].resetCount, resetCounts[index] + 1);
}

TEST(MixerRoutingTest, LowLatencyMidiMonitoringKeepsTimelineEventsAtPdcOffset) {
    // Arrange
    juce::ScopedJuceInitialiser_GUI initialiser;
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    auto snapshot = makeTestSnapshot();
    auto instrumentTrack = makeInstrumentTrack("track:instrument");
    instrumentTrack.armed = true;
    instrumentTrack.midiClips.push_back(
        MidiClipSpec{"midi:timeline", 0, 960, false, false, {{0, 120, 60, 100, 1}}, {}});
    auto latencyTrack = makeAudioTrack("track:latency");
    latencyTrack.effects = {vst3Effect("fx:latency:1", RIFFRA_TEST_EFFECT_BUNDLE_PATH),
                            vst3Effect("fx:latency:2", RIFFRA_TEST_EFFECT_BUNDLE_PATH),
                            vst3Effect("fx:latency:3", RIFFRA_TEST_EFFECT_BUNDLE_PATH)};
    snapshot.graph.tracks = {instrumentTrack, latencyTrack};
    TimelineEngine engine;
    juce::String error;
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, 48'000.0, 32, error)) << error;
    InstrumentTrace trace;
    auto rack = PluginRackTestPeer::installInstrument(
        std::make_unique<TestInstrumentProcessor>(trace), 48'000.0, 32, error);
    ASSERT_NE(rack, nullptr) << error;
    ASSERT_TRUE(rack->prepareTimelineMidiCapacity(2, error)) << error;
    ASSERT_TRUE(TimelineEngineTestPeer::installTrackInstrument(engine, "track:instrument",
                                                               "instrument:live", std::move(rack)));
    ASSERT_EQ(TimelineEngineTestPeer::committedGraph(engine)->summary.maximumLatencySamples, 24u);
    ASSERT_EQ(engine.enqueueTargetedMidi("track:instrument", juce::MidiMessage::noteOn(1, 72, 0.8f),
                                         error),
              RealtimeRequest::accepted)
        << error;

    // Act
    ASSERT_TRUE(engine.play());
    std::array<float, 32> left{};
    std::array<float, 32> right{};
    const std::array<float*, 2> outputs{left.data(), right.data()};
    engine.mix(outputs.data(), 2, static_cast<int>(left.size()));

    // Assert: live MIDI is immediate while the clip remains PDC-aligned.
    EXPECT_EQ(trace.midiSamplePositions, (std::vector<int>{0, 24}));
}

TEST(MixerRoutingTest, DisconnectedBusEffectsDoNotChangeMasterLatency) {
    // Arrange
    juce::ScopedJuceInitialiser_GUI initialiser;
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    auto snapshot = makeTestSnapshot();
    auto track = makeAudioTrack("track:source");
    snapshot.graph.tracks.push_back(track);
    MixBusSpec group;
    group.id = "bus:group";
    group.effects = {vst3Effect("fx:group", RIFFRA_TEST_EFFECT_BUNDLE_PATH)};
    auto returnBus = group;
    returnBus.id = "bus:return";
    returnBus.kind = MixBusKindSpec::returnBus;
    std::get<Vst3EffectSpec>(returnBus.effects.front()).id = "fx:return";
    snapshot.graph.mixer.buses = {group, returnBus};
    snapshot.graph.mixer.sends = {
        {"send:source", track.id, returnBus.id, 0.0, SendPositionSpec::postFader, false}};

    TimelineEngine engine(true);
    juce::String error;
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, 48'000.0, 64, error)) << error;
    auto* graph = TimelineEngineTestPeer::committedGraph(engine);
    ASSERT_NE(graph, nullptr);
    EXPECT_EQ(graph->summary.maximumLatencySamples, 0u);

    // Act: connect the Group and enable the Return Send.
    snapshot.graph.tracks[0].outputBusId = group.id;
    snapshot.graph.mixer.sends[0].enabled = true;
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, 48'000.0, 64, error)) << error;
    graph = TimelineEngineTestPeer::committedGraph(engine);

    // Assert: either connected Bus effect contributes eight samples.
    ASSERT_NE(graph, nullptr);
    EXPECT_EQ(graph->summary.maximumLatencySamples, 8u);

    // Act: Mute and Solo change audibility, not the structural PDC paths.
    snapshot.graph.tracks[0].muted = true;
    snapshot.graph.mixer.buses[0].muted = true;
    snapshot.graph.mixer.buses[1].solo = true;
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, 48'000.0, 64, error)) << error;
    graph = TimelineEngineTestPeer::committedGraph(engine);

    // Assert
    ASSERT_NE(graph, nullptr);
    EXPECT_EQ(graph->summary.maximumLatencySamples, 8u);
}

TEST(MixerRoutingTest, SuspendsSilentBusAndMasterEffectsAndWakesOnActivity) {
    // Arrange
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    constexpr int kBlockSamples = 256;
    constexpr double kHoldSamples = IdleSuspension::holdSeconds * 48'000.0;
    constexpr int kHoldBlocks = static_cast<int>(kHoldSamples / kBlockSamples) + 1;
    auto snapshot = makeTestSnapshot();
    auto track = makeAudioTrack("track:live");
    track.monitorInput = true;
    track.audioInput = AudioInputSpec{0};
    track.outputBusId = "bus:group";
    snapshot.graph.tracks.push_back(track);
    MixBusSpec group;
    group.id = "bus:group";
    snapshot.graph.mixer.buses.push_back(group);
    TimelineEngine engine;
    juce::String error;
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, 48'000.0, kBlockSamples, error))
        << error.toStdString();
    auto* graph = TimelineEngineTestPeer::committedGraph(engine);
    ASSERT_NE(graph, nullptr);
    ProcessorTrace busTrace;
    ProcessorTrace masterTrace;
    ASSERT_TRUE(TimelineEngineTestPeer::addChainDevice(
        *graph->mixer.buses[0]->effects, "fx:bus", std::make_unique<TestProcessor>(busTrace, true),
        48'000.0, kBlockSamples, error))
        << error.toStdString();
    ASSERT_TRUE(TimelineEngineTestPeer::addChainDevice(*graph->mixer.masterEffects, "fx:master",
                                                       std::make_unique<TestProcessor>(masterTrace),
                                                       48'000.0, kBlockSamples, error))
        << error.toStdString();
    std::array<float, kBlockSamples> input{};
    std::array<float, kBlockSamples> left{};
    std::array<float, kBlockSamples> right{};
    const std::array<const float*, 1> inputs{input.data()};
    const std::array<float*, 2> outputChannels{left.data(), right.data()};
    const auto mixBlocks = [&](const int count) {
        for (int block = 0; block < count; ++block) {
            left.fill(0.0f);
            right.fill(0.0f);
            engine.mix(inputs.data(), 1, outputChannels.data(), 2, kBlockSamples);
        }
    };

    // Act: render silence past the suspension window.
    ASSERT_TRUE(engine.play());
    mixBlocks(kHoldBlocks + 8);
    const auto suspendedBusBlocks = busTrace.processBlockCount;
    const auto suspendedMasterBlocks = masterTrace.processBlockCount;
    mixBlocks(8);

    // Assert: both chains stopped after the hold window and kept the output silent.
    EXPECT_EQ(busTrace.processBlockCount, suspendedBusBlocks);
    EXPECT_EQ(masterTrace.processBlockCount, suspendedMasterBlocks);
    EXPECT_LT(juce::FloatVectorOperations::findMaximum(left.data(), kBlockSamples), 1.0e-6f);

    // Act: live input reaches the suspended Group and Master chains.
    input.fill(0.25f);
    mixBlocks(1);

    // Assert: the signal block wakes both chains.
    EXPECT_EQ(busTrace.processBlockCount, suspendedBusBlocks + 1);
    EXPECT_EQ(masterTrace.processBlockCount, suspendedMasterBlocks + 1);
    EXPECT_GT(juce::FloatVectorOperations::findMaximum(left.data(), kBlockSamples), 0.001f);

    // Act: let both chains suspend again, then queue a device parameter change on the Group.
    input.fill(0.0f);
    mixBlocks(kHoldBlocks + 8);
    const auto resuspendedBusBlocks = busTrace.processBlockCount;
    const auto resuspendedMasterBlocks = masterTrace.processBlockCount;
    auto* busRack = graph->mixer.buses[0]->effects->findDevice("fx:bus");
    ASSERT_NE(busRack, nullptr);
    busRack->enqueueParameterUpdate(0, 0.25f);
    mixBlocks(1);

    // Assert: pending parameter work wakes the Group chain without waking the silent Master.
    EXPECT_EQ(busTrace.processBlockCount, resuspendedBusBlocks + 1);
    EXPECT_EQ(masterTrace.processBlockCount, resuspendedMasterBlocks);
}

TEST(MixerRoutingTest, SuspendsIdleBusAndMasterEffectsOffline) {
    // Arrange
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    constexpr int kBlockSamples = 256;
    constexpr double kHoldSamples = IdleSuspension::holdSeconds * 48'000.0;
    constexpr int kHoldBlocks = static_cast<int>(kHoldSamples / kBlockSamples) + 1;
    constexpr int kBlocks = kHoldBlocks + 8;
    auto snapshot = makeTestSnapshot();
    MixBusSpec group;
    group.id = "bus:group";
    snapshot.graph.mixer.buses.push_back(group);
    TimelineEngine engine(true);
    juce::String error;
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, 48'000.0, kBlockSamples, error))
        << error.toStdString();
    auto* graph = TimelineEngineTestPeer::committedGraph(engine);
    ASSERT_NE(graph, nullptr);
    ProcessorTrace busTrace;
    ProcessorTrace masterTrace;
    ASSERT_TRUE(TimelineEngineTestPeer::addChainDevice(*graph->mixer.buses[0]->effects, "fx:bus",
                                                       std::make_unique<TestProcessor>(busTrace),
                                                       48'000.0, kBlockSamples, error))
        << error.toStdString();
    ASSERT_TRUE(TimelineEngineTestPeer::addChainDevice(*graph->mixer.masterEffects, "fx:master",
                                                       std::make_unique<TestProcessor>(masterTrace),
                                                       48'000.0, kBlockSamples, error))
        << error.toStdString();
    std::array<float, kBlockSamples> left{};
    std::array<float, kBlockSamples> right{};
    const std::array<float*, 2> outputChannels{left.data(), right.data()};

    // Act
    ASSERT_TRUE(engine.play());
    for (int block = 0; block < kBlocks; ++block) {
        left.fill(0.0f);
        right.fill(0.0f);
        engine.mix(outputChannels.data(), 2, kBlockSamples);
    }

    // Assert: silent bus and master chains suspend deterministically after the hold window.
    EXPECT_GE(busTrace.processBlockCount, kHoldBlocks);
    EXPECT_LT(busTrace.processBlockCount, kBlocks);
    EXPECT_GE(masterTrace.processBlockCount, kHoldBlocks);
    EXPECT_LT(masterTrace.processBlockCount, kBlocks);
}

TEST(MixerRoutingTest, CapturesTheSignalAroundBusAndMasterEffects) {
    // Arrange: a silent key Track with a longer latency makes the keyed Bus effect delay its
    // main input. Bus and Master faders halve the signal after their effects.
    juce::ScopedJuceInitialiser_GUI initialiser;
    test::TemporaryDirectory directory;
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    constexpr auto kImpulseFrame = 1'000;
    constexpr auto kHalfGainDb = -6.020599913;
    std::vector<float> impulse(2'400, 0.0f);
    impulse[kImpulseFrame] = 0.25f;
    const auto source = directory.get().getChildFile("impulse.wav");
    ASSERT_TRUE(writeFloatWave(source, impulse));
    const auto limiterType = effects::test::effectType(effects::InternalEffectKind::limiter);
    const auto compressorType = effects::test::effectType(effects::InternalEffectKind::compressor);
    const auto limiter = [&](const char* id) {
        return effects::test::nativeEffect(id, limiterType,
                                           effects::test::defaultValues(limiterType));
    };
    auto graph = makeAudioClipSnapshot(source, impulse.size(), TakeVariantSpec::raw).graph;
    graph.pluginWarmUpSeconds = 0.0;
    graph.masterGainDb = kHalfGainDb;
    graph.tracks.front().panLaw = "unityCenterStereo";
    graph.tracks.front().outputBusId = "group";
    auto key = makeAudioTrack("track:key");
    key.effects = {limiter("fx:key:1"), limiter("fx:key:2"), limiter("fx:key:3")};
    graph.tracks.push_back(key);
    graph.mixer.buses = {{"group",
                          MixBusKindSpec::group,
                          kHalfGainDb,
                          0.0,
                          "unityCenterStereo",
                          false,
                          false,
                          {limiter("fx:bus"), effects::test::nativeEffect(
                                                  "fx:keyed", compressorType,
                                                  effects::test::defaultValues(compressorType))}}};
    graph.mixer.sidechainSends = {
        {"send:key", "track:key", "fx:keyed", 0.0, SendPositionSpec::postFader, true}};
    graph.mixer.masterEffects = {limiter("fx:master")};
    const std::vector<std::pair<OfflineCaptureTarget, float>> expected{
        {{OfflineCaptureKind::effectInput, "fx:bus"}, 0.25f},
        {{OfflineCaptureKind::effectOutput, "fx:bus"}, 0.25f},
        {{OfflineCaptureKind::effectInput, "fx:keyed"}, 0.25f},
        {{OfflineCaptureKind::effectOutput, "fx:keyed"}, 0.25f},
        {{OfflineCaptureKind::bus, "group"}, 0.125f},
        {{OfflineCaptureKind::effectInput, "fx:master"}, 0.125f},
        {{OfflineCaptureKind::effectOutput, "fx:master"}, 0.125f},
        {{OfflineCaptureKind::master, {}}, 0.0625f}};
    std::vector<OfflineCaptureTarget> targets;
    for (const auto& [target, amplitude] : expected) targets.push_back(target);

    // Act
    TestCapture capture;
    juce::String error;
    ASSERT_TRUE(
        renderTestCapture(graph, formats, directory.get(), 0, 240, 64, targets, {}, capture, error))
        << error;

    // Assert
    for (std::size_t index = 0; index < expected.size(); ++index) {
        SCOPED_TRACE(index);
        EXPECT_EQ(peakFrame(capture.waves[index]), kImpulseFrame);
        EXPECT_NEAR(capture.waves[index][kImpulseFrame], expected[index].second, 1.0e-4f);
    }
}

}  // namespace riffra
