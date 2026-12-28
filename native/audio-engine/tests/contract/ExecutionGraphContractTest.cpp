#include <gtest/gtest.h>

#include <string>
#include <utility>
#include <vector>

#include "JsonTestSupport.h"
#include "contract/ExecutionGraphDecoder.h"

namespace riffra {
namespace {

using namespace json_test;

juce::var fixture(const char* name) {
    return readJsonFile(juce::File(RIFFRA_CONTRACT_FIXTURE_DIR).getChildFile(name));
}

void expectTimelineSnapshotRejected(const juce::var& value, const juce::String& expectedPath = {}) {
    TimelineSnapshotSpec decoded;
    juce::String error;
    EXPECT_FALSE(decodeTimelineSnapshot(value, decoded, error));
    EXPECT_TRUE(error.isNotEmpty());
    if (expectedPath.isNotEmpty()) EXPECT_TRUE(error.contains(expectedPath)) << error.toStdString();
}

void expectTimelineSnapshotAccepted(const juce::var& value) {
    TimelineSnapshotSpec decoded;
    juce::String error;
    ASSERT_TRUE(decodeTimelineSnapshot(value, decoded, error)) << error.toStdString();
}

TEST(ExecutionGraphContractTest, DecodesRustGeneratedFixtures) {
    TimelineSnapshotSpec minimal;
    juce::String error;
    ASSERT_TRUE(decodeTimelineSnapshot(fixture("timeline-snapshot-minimal.json"), minimal, error))
        << error.toStdString();
    EXPECT_EQ(minimal.projectId, "project-minimal");

    TimelineSnapshotSpec full;
    error.clear();
    ASSERT_TRUE(decodeTimelineSnapshot(fixture("timeline-snapshot-full.json"), full, error))
        << error.toStdString();
    EXPECT_EQ(full.graph.tracks.size(), 3u);
    EXPECT_EQ(full.graph.mixer.buses.size(), 2u);
    EXPECT_EQ(full.graph.tracks[0].outputBusId, "bus:group");
    EXPECT_EQ(full.graph.mixer.sends[0].position, SendPositionSpec::preFader);
    ASSERT_EQ(full.graph.mixer.sidechainSends.size(), 1u);
    EXPECT_EQ(full.graph.mixer.sidechainSends[0].id, "sidechain:return");
    EXPECT_EQ(full.graph.mixer.sidechainSends[0].sourceTrackId, "track-audio");
    EXPECT_EQ(full.graph.mixer.sidechainSends[0].targetDeviceId, "device:return");
    EXPECT_EQ(full.graph.mixer.sidechainSends[0].levelDb, -12.0);
    EXPECT_EQ(full.graph.mixer.sidechainSends[0].position, SendPositionSpec::postFader);
    EXPECT_TRUE(full.graph.mixer.sidechainSends[0].enabled);
    ASSERT_EQ(full.graph.automation.size(), 3u);
    EXPECT_EQ(full.graph.automation[2].kind, AutomationTargetKind::sidechainSendLevel);
    EXPECT_EQ(full.graph.automation[2].id, "sidechain:return");
    EXPECT_EQ(std::get<Vst3EffectSpec>(full.graph.mixer.masterEffects[0]).state.stateFilePath,
              "runtime-state/blobs/master.vststate");
    EXPECT_EQ(full.graph.tracks[1].instrument->index(), 1u);
    const auto& internalEffects = full.graph.tracks[2].effects;
    ASSERT_EQ(internalEffects.size(), 20u);
    const auto internalKind = [&internalEffects](const std::size_t index) {
        return std::get<NativeEffectSpec>(internalEffects[index]).effectType.kind;
    };
    const auto internalMode = [&internalEffects](const std::size_t index) {
        return std::get<NativeEffectSpec>(internalEffects[index]).effectType.mode;
    };
    EXPECT_EQ(internalKind(1), InternalEffectKindSpec::compressor);
    EXPECT_EQ(internalMode(1), InternalEffectModeSpec::clean);
    EXPECT_TRUE(std::get<NativeEffectSpec>(internalEffects[1]).bypassed);
    EXPECT_EQ(std::get<NativeEffectSpec>(internalEffects[1]).parameterValues.size(), 12u);
    EXPECT_EQ(internalKind(2), InternalEffectKindSpec::transient_shaper);
    EXPECT_EQ(internalKind(3), InternalEffectKindSpec::filter);
    EXPECT_EQ(internalKind(4), InternalEffectKindSpec::delay);
    EXPECT_TRUE(std::get<NativeEffectSpec>(internalEffects[4]).bypassed);
    EXPECT_EQ(internalKind(5), InternalEffectKindSpec::phaser);
    EXPECT_EQ(internalKind(6), InternalEffectKindSpec::flanger);
    EXPECT_EQ(internalKind(7), InternalEffectKindSpec::compressor);
    EXPECT_EQ(internalMode(7), InternalEffectModeSpec::character);
    EXPECT_EQ(internalKind(8), InternalEffectKindSpec::clipper);
    EXPECT_EQ(internalKind(9), InternalEffectKindSpec::saturator);
    EXPECT_EQ(internalMode(9), InternalEffectModeSpec::tape);
    EXPECT_EQ(internalKind(10), InternalEffectKindSpec::saturator);
    EXPECT_EQ(internalMode(10), InternalEffectModeSpec::drive);
    EXPECT_EQ(internalKind(11), InternalEffectKindSpec::saturator);
    EXPECT_EQ(internalMode(11), InternalEffectModeSpec::wavefold);
    EXPECT_EQ(internalKind(12), InternalEffectKindSpec::bitcrusher);
    EXPECT_EQ(internalKind(13), InternalEffectKindSpec::reverb);
    EXPECT_EQ(internalMode(13), InternalEffectModeSpec::plate);
    EXPECT_EQ(internalKind(14), InternalEffectKindSpec::reverb);
    EXPECT_EQ(internalMode(14), InternalEffectModeSpec::ambient);
    EXPECT_EQ(internalKind(15), InternalEffectKindSpec::chorus);
    EXPECT_EQ(internalKind(16), InternalEffectKindSpec::gate);
    EXPECT_EQ(internalKind(17), InternalEffectKindSpec::limiter);
    EXPECT_EQ(internalKind(18), InternalEffectKindSpec::tremolo);
    EXPECT_EQ(internalKind(19), InternalEffectKindSpec::reverb);
    EXPECT_EQ(internalMode(19), InternalEffectModeSpec::room);
    EXPECT_EQ(effectDeviceDiagnosticPath(internalEffects[4]), "internal:delay");
    EXPECT_EQ(effectDeviceDiagnosticPath(internalEffects[1]), "internal:compressor:clean");
    EXPECT_EQ(effectDeviceDiagnosticPath(internalEffects[7]), "internal:compressor:character");
    EXPECT_EQ(effectDeviceDiagnosticPath(internalEffects[9]), "internal:saturator:tape");
    EXPECT_EQ(effectDeviceDiagnosticPath(internalEffects[14]), "internal:reverb:ambient");
    EXPECT_EQ(full.graph.tracks[0].kind, TrackKindSpec::audio);
    EXPECT_EQ(full.graph.tracks[1].kind, TrackKindSpec::instrument);
    EXPECT_TRUE(full.graph.tracks[0].monitorInput);
    EXPECT_FALSE(full.graph.tracks[1].monitorInput);
    EXPECT_EQ(full.graph.tracks[0].audioClips[0].fadeShape, FadeShapeSpec::linear);
    EXPECT_EQ(full.graph.tracks[0].audioClips[1].fadeShape, FadeShapeSpec::equalPower);
    EXPECT_EQ(full.graph.tracks[0].audioClips[2].fadeShape, FadeShapeSpec::smooth);
    EXPECT_EQ(full.graph.tracks[0].audioClips[0].takeVariant, TakeVariantSpec::raw);
    EXPECT_EQ(full.graph.tracks[0].audioClips[1].takeVariant, TakeVariantSpec::processed);
    EXPECT_EQ(full.graph.tracks[1].midiClips[0].events[0].kind, MidiEventKindSpec::pitchBend);
    EXPECT_EQ(full.graph.tracks[2].midiClips[0].events[0].kind, MidiEventKindSpec::channelPressure);
    EXPECT_EQ(full.graph.tracks[2].midiClips[0].events[1].kind, MidiEventKindSpec::controlChange);
    ASSERT_EQ(full.graph.tracks[2].midiClips[0].instrumentControlEvents.size(), 2u);
    const auto& keySwitch = full.graph.tracks[2].midiClips[0].instrumentControlEvents[0];
    EXPECT_EQ(keySwitch.type, "keySwitch");
    EXPECT_EQ(keySwitch.note, 26);
    EXPECT_TRUE(keySwitch.latch);
    EXPECT_TRUE(keySwitch.down);
    const auto& controller = full.graph.tracks[2].midiClips[0].instrumentControlEvents[1];
    EXPECT_EQ(controller.type, "controlChange");
    EXPECT_EQ(controller.controllerNumber, 11);
    EXPECT_EQ(controller.controllerValue, 96);
    EXPECT_FALSE(full.graph.tracks[0].instrument.has_value());
    EXPECT_FALSE(full.graph.tracks[1].audioInput.has_value());
    EXPECT_FALSE(full.graph.tracks[0].midiInput.deviceId.has_value());
    EXPECT_FALSE(full.graph.tracks[0].midiInput.channel.has_value());
    EXPECT_TRUE(full.graph.tracks[0].audioInput.has_value());
    EXPECT_TRUE(full.graph.punchRange.has_value());
    EXPECT_EQ(full.graph.metronomeSound, MetronomeSoundSpec::wood);
    EXPECT_TRUE(full.graph.tracks[2].instrument.has_value());
    EXPECT_FALSE(std::get<Vst3InstrumentSpec>(*full.graph.tracks[2].instrument)
                     .state.stateFilePath.has_value());
    EXPECT_FALSE(std::get<Vst3InstrumentSpec>(*full.graph.tracks[2].instrument).playsOwnScore);

    OfflineRenderRequestSpec render;
    error.clear();
    ASSERT_TRUE(decodeOfflineRenderRequest(fixture("offline-render-request.json"), render, error))
        << error.toStdString();
    EXPECT_EQ(render.graph.masterGainDb, -6.0);
    EXPECT_EQ(render.destination, "renders/song.wav");
    EXPECT_EQ(render.processStartTick, 480u);
    EXPECT_EQ(render.startTick, 960u);

    PluginStateSpec state;
    error.clear();
    ASSERT_TRUE(decodePluginState(fixture("plugin-state.json"), state, error))
        << error.toStdString();
    EXPECT_EQ(state.parameterValues.size(), 2u);
    EXPECT_EQ(state.stateFilePath, "runtime-state/blobs/opaque.vststate");
    EXPECT_TRUE(state.bypassed);
}

TEST(ExecutionGraphContractTest, RequiresAnExplicitRenderMode) {
    // Arrange
    auto request = fixture("offline-render-request.json");
    juce::String error;

    // Act / Assert: the fixture encodes realtime explicitly.
    OfflineRenderRequestSpec realtime;
    ASSERT_TRUE(decodeOfflineRenderRequest(request, realtime, error)) << error;
    EXPECT_EQ(realtime.renderMode, RenderMode::realtime);

    request.getDynamicObject()->setProperty("renderMode", "offline");
    OfflineRenderRequestSpec offline;
    ASSERT_TRUE(decodeOfflineRenderRequest(request, offline, error)) << error;
    EXPECT_EQ(offline.renderMode, RenderMode::offline);

    request.getDynamicObject()->removeProperty("renderMode");
    OfflineRenderRequestSpec omitted;
    EXPECT_FALSE(decodeOfflineRenderRequest(request, omitted, error));
    EXPECT_TRUE(error.contains("renderMode")) << error;

    request.getDynamicObject()->setProperty("renderMode", "fast");
    OfflineRenderRequestSpec invalid;
    error.clear();
    EXPECT_FALSE(decodeOfflineRenderRequest(request, invalid, error));
    EXPECT_TRUE(error.contains("request.renderMode")) << error;
}

TEST(ExecutionGraphContractTest, ValidatesCaptureTargetsAndDestinations) {
    OfflineRenderRequestSpec shared;
    juce::String sharedError;
    ASSERT_TRUE(
        decodeOfflineRenderRequest(fixture("offline-capture-request.json"), shared, sharedError))
        << sharedError;
    const std::vector<OfflineCaptureTarget> expected{
        {OfflineCaptureKind::track, "track-audio"},
        {OfflineCaptureKind::bus, "bus:group"},
        {OfflineCaptureKind::master, {}},
        {OfflineCaptureKind::trackSource, "track-audio"},
        {OfflineCaptureKind::effectInput, "device-compressor"},
        {OfflineCaptureKind::effectOutput, "device-compressor"}};
    ASSERT_EQ(shared.captures.size(), expected.size());
    for (std::size_t index = 0; index < expected.size(); ++index)
        EXPECT_EQ(shared.captures[index].target, expected[index]);
    ASSERT_EQ(shared.gainReductions.size(), 1u);
    EXPECT_EQ(shared.gainReductions[0].deviceId, "device-compressor");
    auto request = fixture("offline-render-request.json");
    request.getDynamicObject()->setProperty("normalize", false);
    OfflineRenderRequestSpec decoded;
    juce::String error;
    request.getDynamicObject()->setProperty(
        "output",
        juce::JSON::parse(
            R"({"kind":"capture","outputs":[{"target":{"kind":"master","id":"invalid"},"destination":"master.wav"}],"gainReductions":[]})"));
    error.clear();
    EXPECT_FALSE(decodeOfflineRenderRequest(request, decoded, error));
    request.getDynamicObject()->setProperty(
        "output",
        juce::JSON::parse(
            R"({"kind":"capture","outputs":[{"target":{"kind":"bus","id":"b"},"destination":"a.wav"},{"target":{"kind":"bus","id":"b"},"destination":"b.wav"}],"gainReductions":[]})"));
    error.clear();
    EXPECT_FALSE(decodeOfflineRenderRequest(request, decoded, error));
    EXPECT_TRUE(error.contains("unique")) << error;
    request.getDynamicObject()->setProperty(
        "output",
        juce::JSON::parse(
            R"({"kind":"capture","outputs":[{"target":{"kind":"master"},"destination":"a"}],"gainReductions":[{"deviceId":"fx","destination":"a"}]})"));
    error.clear();
    EXPECT_FALSE(decodeOfflineRenderRequest(request, decoded, error));
    EXPECT_TRUE(error.contains("gainReductions[0]")) << error;
}

TEST(ExecutionGraphContractTest, RejectsMissingAndUnknownKeysAtEveryObjectDepth) {
    const auto full = fixture("timeline-snapshot-full.json");
    const std::vector<JsonPath> objects{
        {},
        {"graph"},
        {"graph", "timebase"},
        {"graph", "mixer"},
        {"graph", "mixer", "buses", "#0"},
        {"graph", "mixer", "sends", "#0"},
        {"graph", "mixer", "sidechainSends", "#0"},
        {"graph", "tracks", "#0"},
        {"graph", "tracks", "#0", "audioClips", "#0"},
        {"graph", "tracks", "#1"},
        {"graph", "tracks", "#1", "midiClips", "#0"},
        {"graph", "tracks", "#1", "midiClips", "#0", "notes", "#0"},
        {"graph", "tracks", "#1", "midiClips", "#0", "events", "#0"},
        {"graph", "tracks", "#2", "instrument"},
    };
    for (const auto& objectPath : objects) {
        const auto value = navigateJson(full, objectPath);
        ASSERT_FALSE(value.isUndefined()) << formatPath(objectPath);
        const auto fields = objectFieldNames(value);
        ASSERT_FALSE(fields.empty()) << formatPath(objectPath);

        auto missingPath = objectPath;
        missingPath.push_back(fields.front());
        expectTimelineSnapshotRejected(withoutKey(full, objectPath, fields.front()),
                                       formatPath(missingPath));

        auto unknownPath = objectPath;
        unknownPath.push_back("__unexpected");
        const auto expectedUnknown = formatPath(unknownPath).isEmpty()
                                         ? juce::String("__unexpected")
                                         : formatPath(unknownPath);
        expectTimelineSnapshotRejected(withUnknownKey(full, objectPath), expectedUnknown);
    }
}

TEST(ExecutionGraphContractTest, RejectsValuesOutsideContractRanges) {
    const auto full = fixture("timeline-snapshot-full.json");
    const std::vector<std::pair<JsonPath, juce::var>> invalidValues{
        {JsonPath{"graph", "timebase", "tempoChanges", "#0", "bpm"}, 0.0},
        {JsonPath{"graph", "masterGainDb"}, -91.0},
        {JsonPath{"graph", "metronomeSound"}, "bell"},
        {JsonPath{"graph", "tracks", "#0", "gainDb"}, 1000.0},
        {JsonPath{"graph", "tracks", "#0", "pan"}, 1.1},
        {JsonPath{"graph", "automation", "#0", "points", "#0", "value"}, 1000.0},
        {JsonPath{"graph", "tracks", "#0", "audioInput", "channelIndex"}, 32},
        {JsonPath{"graph", "tracks", "#0", "audioClips", "#0", "sourceSampleRate"}, 0},
        {JsonPath{"graph", "tracks", "#1", "midiInput", "channel"}, 17},
        {JsonPath{"graph", "tracks", "#1", "midiClips", "#0", "notes", "#0", "note"}, 128},
        {JsonPath{"graph", "tracks", "#1", "midiClips", "#0", "notes", "#0", "velocity"}, 0},
        {JsonPath{"graph", "tracks", "#1", "midiClips", "#0", "events", "#0", "data1"}, 128},
        {JsonPath{"graph", "mixer", "sidechainSends", "#0", "levelDb"}, 25.0},
    };
    for (const auto& [pathToValue, invalid] : invalidValues) {
        auto mutated = cloneJson(full);
        setValue(mutated, pathToValue, invalid);
        expectTimelineSnapshotRejected(mutated);
    }

    auto processesPastStart = fixture("offline-render-request.json");
    processesPastStart.getDynamicObject()->setProperty("processStartTick", 961);
    OfflineRenderRequestSpec render;
    juce::String error;
    EXPECT_FALSE(decodeOfflineRenderRequest(processesPastStart, render, error));
    EXPECT_TRUE(error.contains("request.processStartTick")) << error;

    auto invalidLoop = cloneJson(full);
    setValue(invalidLoop, {"graph", "loopRange", "endTick"}, 120);
    expectTimelineSnapshotRejected(invalidLoop);
    auto invalidPunch = cloneJson(full);
    setValue(invalidPunch, {"graph", "punchRange", "endTick"}, 240);
    expectTimelineSnapshotRejected(invalidPunch);
    auto invalidMidiDuration = cloneJson(full);
    setValue(invalidMidiDuration, {"graph", "tracks", "#1", "midiClips", "#0", "durationTicks"}, 0);
    expectTimelineSnapshotRejected(invalidMidiDuration);
    auto invalidMidiPosition = cloneJson(full);
    setValue(invalidMidiPosition,
             {"graph", "tracks", "#1", "midiClips", "#0", "events", "#0", "tick"}, 960);
    expectTimelineSnapshotRejected(invalidMidiPosition);
    auto terminalKeySwitch = cloneJson(full);
    setValue(terminalKeySwitch,
             {"graph", "tracks", "#2", "midiClips", "#0", "instrumentControlEvents", "#0", "tick"},
             960);
    expectTimelineSnapshotRejected(terminalKeySwitch);

    auto missingSidechainTarget = cloneJson(full);
    setValue(missingSidechainTarget, {"graph", "mixer", "sidechainSends", "#0", "targetDeviceId"},
             juce::var("device:missing"));
    expectTimelineSnapshotRejected(missingSidechainTarget);

    auto instrumentSidechainTarget = cloneJson(full);
    setValue(instrumentSidechainTarget,
             {"graph", "mixer", "sidechainSends", "#0", "targetDeviceId"},
             juce::var("instrument-vst"));
    expectTimelineSnapshotRejected(instrumentSidechainTarget);

    const std::vector<std::pair<JsonPath, juce::var>> validBoundaries{
        {{"graph", "timebase", "tempoChanges", "#0", "bpm"}, 20.0},
        {{"graph", "timebase", "tempoChanges", "#0", "bpm"}, 400.0},
        {{"graph", "masterGainDb"}, -90.0},
        {{"graph", "masterGainDb"}, 0.0},
        {{"graph", "tracks", "#0", "gainDb"}, -90.0},
        {{"graph", "tracks", "#0", "gainDb"}, 30.0},
        {{"graph", "tracks", "#0", "pan"}, -1.0},
        {{"graph", "tracks", "#0", "pan"}, 1.0},
        {{"graph", "automation", "#0", "points", "#0", "value"}, 24.0},
        {{"graph", "automation", "#1", "points", "#0", "value"}, 1.0},
        {{"graph", "tracks", "#0", "audioInput", "channelIndex"}, 31},
        {{"graph", "tracks", "#0", "audioClips", "#0", "sourceSampleRate"}, 1},
        {{"graph", "tracks", "#1", "midiInput", "channel"}, 16},
        {{"graph", "tracks", "#1", "midiClips", "#0", "notes", "#0", "note"}, 127},
        {{"graph", "tracks", "#1", "midiClips", "#0", "notes", "#0", "velocity"}, 127},
        {{"graph", "tracks", "#1", "midiClips", "#0", "notes", "#0", "channel"}, 16},
        {{"graph", "tracks", "#1", "midiClips", "#0", "events", "#0", "data1"}, 127},
        {{"graph", "tracks", "#1", "midiClips", "#0", "events", "#0", "data2"}, 127},
        {{"graph", "mixer", "sidechainSends", "#0", "levelDb"}, -90.0},
        {{"graph", "mixer", "sidechainSends", "#0", "levelDb"}, 24.0},
    };
    for (const auto& [pathToValue, boundary] : validBoundaries) {
        auto mutated = cloneJson(full);
        setValue(mutated, pathToValue, boundary);
        expectTimelineSnapshotAccepted(mutated);
    }

    auto oneTickMidiClip = cloneJson(full);
    setValue(oneTickMidiClip, {"graph", "tracks", "#2", "midiClips", "#0", "durationTicks"}, 1);
    setValue(oneTickMidiClip, {"graph", "tracks", "#2", "midiClips", "#0", "events", "#0", "tick"},
             0);
    setValue(oneTickMidiClip, {"graph", "tracks", "#2", "midiClips", "#0", "events", "#1", "tick"},
             0);
    expectTimelineSnapshotAccepted(oneTickMidiClip);

    auto minimumValidRanges = cloneJson(full);
    setValue(minimumValidRanges, {"graph", "loopRange", "startTick"}, 0);
    setValue(minimumValidRanges, {"graph", "loopRange", "endTick"}, 1);
    setValue(minimumValidRanges, {"graph", "punchRange", "startTick"}, 0);
    setValue(minimumValidRanges, {"graph", "punchRange", "endTick"}, 1);
    expectTimelineSnapshotAccepted(minimumValidRanges);
}

}  // namespace
}  // namespace riffra
