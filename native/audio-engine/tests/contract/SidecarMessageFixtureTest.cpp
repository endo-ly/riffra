#include <gtest/gtest.h>

#include <cstdlib>
#include <set>
#include <string>
#include <utility>
#include <vector>

#include "JsonTestSupport.h"
#include "contract/SidecarMessages.h"

namespace riffra {
namespace {

using namespace json_test;

juce::File messageFixtureDirectory() {
    return juce::File(RIFFRA_SIDECAR_FIXTURE_DIR).getChildFile("messages");
}

PluginStateSpec pluginState() {
    return {juce::String("runtime-state/blobs/opaque.vststate"), {0.25f, 0.75f}, false};
}

AudioStatusSpec audioStatus() {
    AudioStatusSpec status;
    status.state = AudioStateSpec::muted;
    status.message = "Native audio is connected and muted.";
    status.driver = juce::String("ASIO");
    status.inputDevice = juce::String("Interface");
    status.inputChannel = 0u;
    status.inputChannels = {{0, "Input 1"}, {1, "Input 2"}};
    status.activeInputChannels = {0, 1};
    status.outputDevice = std::nullopt;
    status.outputChannels = {{0, "Output 1"}};
    status.activeOutputChannels = {0};
    status.sampleRate = 48'000.0;
    status.bufferSize = 256u;
    status.roundTripMs = 10.5;
    status.timelineTick = 960u;
    status.recording.active = true;
    status.recording.directory = juce::String("recordings/take-1");
    status.recording.sampleRate = 48'000.0;
    status.recording.samplesWritten = 4'800;
    status.recording.droppedBlocks = 1;
    status.recording.rawMissingSamples = 32;
    status.recording.rawDropoutStartSample = 100u;
    status.recording.rawDropoutEndSample = 132u;
    status.recording.recoveryStatus = RecoveryStatusSpec::partial;
    status.recording.error = std::nullopt;
    status.midiInputs = {{"midi-in-1", "Keyboard"}};
    status.midiOutputs = {};
    status.midiInputActive = true;
    status.midiMessages = 12;
    status.lastMidiNote = static_cast<std::uint8_t>(60);
    status.inputPeak = 0.25;
    status.outputPeak = 0.5;
    status.invalidSamples = 3;
    status.feedbackSuspected = false;
    status.previewing = true;
    status.instrumentPreviewing = false;
    status.muteReasons = 1;
    status.internalEffectMeters = {{"device:compressor", -3.5, -2.0}};
    status.diagnostics.realtime.callbackCount = 1'000;
    status.diagnostics.realtime.window.callbackCount = 100;
    status.diagnostics.realtime.window.overruns = 2;
    status.diagnostics.trackLoads = {{"audio-track", 40, 250}, {"instrument-track", 60, 450}};
    status.diagnostics.realtime.window.averageCallbackDurationUs = 120;
    status.diagnostics.realtime.window.maximumCallbackDurationUs = 800;
    status.diagnostics.realtime.callbackOverruns = 2;
    status.diagnostics.preLimiterPeak = 0.75;
    status.diagnostics.limiterGainReductionDb = 1.5;
    status.diagnostics.hardClipSamples = 4;
    status.diagnostics.liveMidiDrops = 1;
    status.diagnostics.graphRevision = 7;
    status.diagnostics.graphPublishCount = 3;
    status.diagnostics.trackCount = 2;
    status.diagnostics.instrumentRuntimeCount = 1;
    status.diagnostics.pluginCount = 1;
    status.diagnostics.maximumLatencySamples = 64;
    status.diagnostics.instrumentFaults = {{"track-1", "vst3", 0, 1}};
    return status;
}

TransportStatusSpec transportStatus() {
    TransportStatusSpec status;
    status.state = TransportStateSpec::playing;
    status.revision = 7u;
    status.timelineTick = 1'920;
    status.timelineSample = 48'000;
    status.audioClockSample = 96'000;
    status.sampleRate = 48'000.0;
    status.appliedCommandSequence = 42;
    status.recordingPhase = RecordingPhaseSpec::recording;
    status.recordingStartTick = 960;
    status.recordingPassOrdinal = 1;
    status.armedTrackIds = {"track-1"};
    status.instrumentFaults = {{"track-1", "vst3", 0, 1}};
    status.clockGeneration = 2;
    status.discontinuity = 5;
    return status;
}

AudioMetersSpec audioMeters() {
    AudioMetersSpec meters;
    meters.projectId = juce::String("project-1");
    meters.inputPeak = 0.25;
    meters.outputPeak = 0.5;
    meters.outputPeakLeft = 0.5;
    meters.outputPeakRight = 0.25;
    meters.invalidSamples = 0;
    meters.preLimiterPeak = 0.5;
    meters.limiterGainReductionDb = 0.0;
    meters.hardClipSamples = 0;
    meters.muteReasons = 0;
    meters.trackMeters = {{"track-1", 0.5, 0.25, 0.125, 0.0625}};
    return meters;
}

SidecarErrorSpec error() {
    return {"deviceLost", "The audio device disappeared.", "audioDevice.recover", {}};
}

std::vector<SidecarResponseSpec> responses() {
    DeviceParametersSpec parameters;
    parameters.parameters = {
        {0, "stable-gain", "Gain", 0.5f, 0.25f, true, "-6", "dB", false, 0, {}},
        {1,
         "stable-mode",
         "Mode",
         0.0f,
         0.0f,
         true,
         "Clean",
         "",
         true,
         2,
         {{0.0f, "Clean"}, {1.0f, "Warm"}}}};
    DeviceProgramsSpec programs;
    programs.currentIndex = 1u;
    programs.programs = {{0, "Init"}, {1, "Bright"}};
    return {
        audioStatus(),
        TransportAcceptedSpec{42},
        TimelineAckSpec{},
        TimelineIdleAckSpec{},
        MidiAckSpec{},
        MixAckSpec{},
        DeviceAckSpec{},
        RigAckSpec{},
        DeviceStatusSpec{"Test Effect",
                         false,
                         1,
                         {true, true, true, false, {true, false, true, 2, std::nullopt}}},
        parameters,
        programs,
        PluginStateResponseSpec{pluginState()},
        DeviceProgramChangedSpec{pluginState()},
    };
}

std::vector<SidecarEventSpec> events() {
    return {
        ReadySpec{audioStatus()},
        audioStatus(),
        audioMeters(),
        transportStatus(),
        RecordingCompleteSpec{"recordings/take-1", false, juce::String("processing failed")},
        PluginStateChangedSpec{"project-1", EffectOwnerSpec{EffectOwnerKindSpec::track, "track-1"},
                               "device-1", pluginState()},
        PluginParameterChangedSpec{"project-1",
                                   EffectOwnerSpec{EffectOwnerKindSpec::track, "track-1"},
                                   "device-1", 2, 0.5f},
        RigPluginStateChangedSpec{"rig-1", "device-1", pluginState(), 3},
        RigPluginStateChangedSpec{"rig-1", "device-1", pluginState(), 3, true, "Plugin.vst3"},
        FaultSpec{error()},
        TimelineLoadProgressSpec{
            1, {LoadPhase::restoring, "track-1", "device-1", "Plugin.vst3", 1, 2}},
    };
}

std::vector<std::pair<juce::String, juce::var>> messageFixtures() {
    std::vector<std::pair<juce::String, juce::var>> fixtures;
    for (const auto& response : responses())
        fixtures.emplace_back("response." +
                                  juce::String(std::string(sidecarResponseType(response)).c_str()) +
                                  ".json",
                              encodeResponse(1, response));
    for (const auto& event : events())
        fixtures.emplace_back(
            "event." + juce::String(std::string(sidecarEventType(event)).c_str()) + ".json",
            encodeEvent(event));
    fixtures.emplace_back(
        "event.pluginStateFinal.json",
        encodeEvent(PluginStateChangedSpec{"project-1",
                                           {EffectOwnerKindSpec::track, "track-1"},
                                           "device-1",
                                           pluginState(),
                                           0,
                                           true,
                                           "Plugin.vst3"}));
    fixtures.emplace_back("error.json", encodeError(1, error()));
    fixtures.emplace_back("render.offlineRenderComplete.json",
                          encodeOfflineRenderComplete({96'000, 48'000, {}}));
    fixtures.emplace_back(
        "render.error.json",
        encodeOfflineRenderError(
            {"renderRejected", "Offline Render request is invalid.", "renderTimelineOffline", {}}));
    fixtures.emplace_back(
        "probe.audioDeviceProbe.json",
        encodeAudioDeviceProbe({{{"ASIO",
                                  "driverManaged",
                                  "sameDevice",
                                  {{"Interface", {{0, "Input 1"}}}},
                                  {{"Interface", {{0, "Output 1"}}}}},
                                 {"Windows Audio", "shared", "independent", {}, {}}},
                                1234,
                                "Audio device list refreshed.",
                                0,
                                0.98}));
    fixtures.emplace_back(
        "probe.deviceChannels.json",
        encodeDeviceChannels(
            {"ASIO", "Interface", {{0, "Input 1"}}, "Interface", {{0, "Output 1"}}}));
    juce::PluginDescription plugin;
    plugin.name = "Test Effect";
    plugin.descriptiveName = "Riffra Test Effect";
    plugin.manufacturerName = "Riffra";
    plugin.version = "1.0";
    plugin.category = "Fx";
    plugin.pluginFormatName = "VST3";
    plugin.fileOrIdentifier = "plugins/test.vst3";
    plugin.uniqueId = 123;
    plugin.deprecatedUid = 456;
    plugin.numInputChannels = 2;
    plugin.numOutputChannels = 2;
    plugin.lastFileModTime = juce::Time(1000);
    plugin.lastInfoUpdateTime = juce::Time(2000);
    fixtures.emplace_back(
        "pluginScan.result.json",
        encodePluginScanResult({"plugins/test.vst3",
                                {plugin},
                                true,
                                "VST3 instance created and initialized successfully.",
                                5.0,
                                8.0}));
    fixtures.emplace_back(
        "pluginScan.error.json",
        encodePluginScanError({"plugins/missing.vst3", "VST3 bundle or file does not exist."}));
    fixtures.emplace_back(
        "pluginScan.loadTestResult.json",
        encodePluginLoadTestResult({"plugins/test.vst3", true,
                                    "VST3 instance created and initialized successfully.", 5.0}));
    fixtures.emplace_back("pluginScan.sidechainCapability.json",
                          encodePluginSidechainCapability(
                              {"plugins/test.vst3", {true, false, true, 2, std::nullopt}}));
    PluginParametersResultSpec parameters;
    parameters.path = "plugins/test.vst3";
    parameters.parameters = {
        {0, "stable-gain", "Gain", 0.25f, true, false, {}},
        {1, std::nullopt, "Mode", 0.0f, true, true, {{0.0f, "Clean"}, {1.0f, "Warm"}}}};
    parameters.parameterValues = {0.5f, 0.0f};
    parameters.stateData = juce::String("opaque-state");
    parameters.conversions = {{{0, 0.5f, std::nullopt}}};
    fixtures.emplace_back("pluginScan.parameters.json", encodePluginParameters(parameters));
    return fixtures;
}

bool updateRequested() {
    const auto* update = std::getenv("RIFFRA_UPDATE_CONTRACT_FIXTURES");
    return update != nullptr && std::string(update) == "1";
}

TEST(SidecarMessageFixtureTest, EveryMessageTypeHasASample) {
    std::set<std::string_view> responseTypes;
    for (const auto& response : responses()) responseTypes.insert(sidecarResponseType(response));
    std::set<std::string_view> eventTypes;
    for (const auto& event : events()) eventTypes.insert(sidecarEventType(event));

    EXPECT_EQ(responseTypes, std::set<std::string_view>(kSidecarResponseTypes.begin(),
                                                        kSidecarResponseTypes.end()));
    EXPECT_EQ(eventTypes,
              std::set<std::string_view>(kSidecarEventTypes.begin(), kSidecarEventTypes.end()));
}

TEST(SidecarMessageFixtureTest, MessageFixturesAreCurrent) {
    const auto directory = messageFixtureDirectory();
    const auto fixtures = messageFixtures();
    if (updateRequested()) {
        ASSERT_TRUE(directory.deleteRecursively());
        ASSERT_TRUE(directory.createDirectory());
        for (const auto& [name, value] : fixtures)
            ASSERT_TRUE(directory.getChildFile(name).replaceWithText(
                juce::JSON::toString(value) + "\n", false, false, "\n"));
    }

    std::set<juce::String> expected;
    for (const auto& [name, value] : fixtures) {
        expected.insert(name);
        const auto file = directory.getChildFile(name);
        ASSERT_TRUE(file.existsAsFile()) << "missing message fixture: " << name;
        EXPECT_TRUE(jsonEquals(readJsonFile(file), value)) << "stale message fixture: " << name;
    }
    std::set<juce::String> actual;
    for (const auto& file : directory.findChildFiles(juce::File::findFiles, false, "*.json"))
        actual.insert(file.getFileName());
    EXPECT_EQ(actual, expected);
}

}  // namespace
}  // namespace riffra
