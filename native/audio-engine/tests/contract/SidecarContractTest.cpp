#include <gtest/gtest.h>

#include <string>
#include <vector>

#include "JsonTestSupport.h"
#include "contract/SidecarCommands.h"

namespace riffra {
namespace {

using namespace json_test;

juce::File commandFixtureDirectory() {
    return juce::File(RIFFRA_SIDECAR_FIXTURE_DIR).getChildFile("commands");
}

juce::var commandFixture(const juce::String& type) {
    return readJsonFile(commandFixtureDirectory().getChildFile(type + ".json"));
}

bool decodes(const juce::var& value, juce::String& error) {
    SidecarRequestSpec request;
    return decodeSidecarRequest(value, request, error);
}

TEST(SidecarContractTest, EveryAcceptedCommandHasARustFixture) {
    for (const auto type : kSidecarCommandTypes) {
        const auto name = juce::String(std::string(type).c_str());
        EXPECT_TRUE(commandFixtureDirectory().getChildFile(name + ".json").existsAsFile())
            << "missing command fixture: " << name;
    }
}

TEST(SidecarContractTest, DecodesEveryCommandFixture) {
    const auto files =
        commandFixtureDirectory().findChildFiles(juce::File::findFiles, false, "*.json");
    ASSERT_FALSE(files.isEmpty());
    for (const auto& file : files) {
        juce::String error;
        EXPECT_TRUE(decodes(readJsonFile(file), error)) << file.getFileName() << ": " << error;
    }
}

TEST(SidecarContractTest, PreviewDeviceParameterIsDecodedAndRangeChecked) {
    auto fixture = commandFixture("previewDeviceParameter");
    setValue(fixture, {"command", "payload", "value"}, 1.5);
    juce::String error;
    EXPECT_FALSE(decodes(fixture, error));
    setValue(fixture, {"command", "payload", "value"}, 0.5);
    error.clear();
    SidecarRequestSpec request;
    ASSERT_TRUE(decodeSidecarRequest(fixture, request, error)) << error;
    const auto* lane = std::get_if<EphemeralCommandSpec>(&request.command);
    ASSERT_NE(lane, nullptr);
    const auto* command = std::get_if<PreviewDeviceParameterCommand>(lane);
    ASSERT_NE(command, nullptr);
    EXPECT_EQ(command->deviceId, "device-1");
    EXPECT_EQ(command->parameterIndex, 2u);
    EXPECT_FLOAT_EQ(command->value, 0.5f);
}

TEST(SidecarContractTest, GetDeviceParameterValueForTextCarriesNearest) {
    auto fixture = commandFixture("getDeviceParameterValueForText");
    setValue(fixture, {"command", "payload", "nearest"}, true);
    juce::String error;
    SidecarRequestSpec request;
    ASSERT_TRUE(decodeSidecarRequest(fixture, request, error)) << error;
    const auto* lane = std::get_if<QueryCommandSpec>(&request.command);
    ASSERT_NE(lane, nullptr);
    const auto* command = std::get_if<GetDeviceCommand>(lane);
    ASSERT_NE(command, nullptr);
    EXPECT_EQ(command->query, DeviceQuery::parameterText);
    EXPECT_TRUE(command->nearest);
    EXPECT_EQ(command->parameterId, "stable-gain");
    EXPECT_EQ(command->display, "-6 dB");
}

TEST(SidecarContractTest, RejectsRepresentativeMalformedCommands) {
    const auto expectRejected = [](const char* mutation, const juce::var& value) {
        juce::String error;
        EXPECT_FALSE(decodes(value, error)) << mutation;
        EXPECT_TRUE(error.isNotEmpty()) << mutation;
    };

    // A numeric command covers required root and command fields, unknown keys,
    // and an incorrect field type.
    const auto seek = commandFixture("seekTimeline");
    expectRejected("missing requestId", withoutKey(seek, {}, "requestId"));
    expectRejected("unknown root field", withUnknownKey(seek, {}));
    expectRejected("missing seek tick", withoutKey(seek, {"command", "payload"}, "tick"));
    expectRejected("unknown seek field", withUnknownKey(seek, {"command", "payload"}));
    auto invalidTick = cloneJson(seek);
    setValue(invalidTick, {"command", "payload", "tick"}, "later");
    expectRejected("invalid seek tick type", invalidTick);

    // MIDI bytes have their own required and typed payload.
    const auto midi = commandFixture("sendTrackMidi");
    expectRejected("missing MIDI bytes", withoutKey(midi, {"command", "payload"}, "bytes"));
    expectRejected("unknown MIDI command field", withUnknownKey(midi, {"command", "payload"}));
    auto invalidBytes = cloneJson(midi);
    setValue(invalidBytes, {"command", "payload", "bytes"}, "not-midi-bytes");
    expectRejected("invalid MIDI bytes type", invalidBytes);

    // Snapshot commands carry nested objects whose schema is also strict.
    const auto snapshot = commandFixture("prepareTimelineSnapshot");
    expectRejected("missing execution snapshot",
                   withoutKey(snapshot, {"command", "payload"}, "snapshot"));
    expectRejected("unknown execution graph field",
                   withUnknownKey(snapshot, {"command", "payload", "snapshot", "graph"}));
    auto invalidSnapshot = cloneJson(snapshot);
    setValue(invalidSnapshot, {"command", "payload", "snapshot"}, "not-an-object");
    expectRejected("invalid nested snapshot type", invalidSnapshot);
}

TEST(SidecarContractTest, RejectsInvalidRigProjections) {
    const auto fixture = commandFixture("openRig");
    const auto expectRejected = [](const juce::var& value) {
        juce::String error;
        EXPECT_FALSE(decodes(value, error));
        EXPECT_TRUE(error.isNotEmpty());
    };

    auto emptyId = cloneJson(fixture);
    setValue(emptyId, {"command", "payload", "projection", "rigId"}, "");
    expectRejected(emptyId);

    auto unknown = withUnknownKey(fixture, {"command", "payload", "projection"});
    expectRejected(unknown);

    auto duplicate = cloneJson(fixture);
    const auto effect = juce::JSON::parse(
        R"({"id":"effect:1","path":"effect.vst3","state":{"stateFilePath":null,"parameterValues":[],"programIndex":null,"bypassed":false,"acknowledgedEditToken":null}})");
    juce::Array<juce::var> effects;
    effects.add(effect);
    effects.add(effect);
    setValue(duplicate, {"command", "payload", "projection", "effects"}, effects);
    expectRejected(duplicate);
}

TEST(SidecarContractTest, RejectsMalformedMidiBytes) {
    const auto fixture = commandFixture("sendTrackMidi");
    const std::vector<juce::Array<juce::var>> invalidBytes{
        {},
        {0x90, 60, 100, 0},
        {0x40, 60, 100},
        {0x90, 128, 100},
    };
    for (const auto& bytes : invalidBytes) {
        auto mutated = cloneJson(fixture);
        setValue(mutated, {"command", "payload", "bytes"}, bytes);
        juce::String error;
        EXPECT_FALSE(decodes(mutated, error));
    }
}

TEST(SidecarContractTest, ReadsTheRequestIdOfAnInvalidCommand) {
    auto invalid = commandFixture("seekTimeline");
    setValue(invalid, {"command", "payload", "tick"}, "later");

    juce::String error;
    EXPECT_FALSE(decodes(invalid, error));
    EXPECT_EQ(readSidecarRequestId(invalid), std::optional<std::uint64_t>(1));
}

}  // namespace
}  // namespace riffra
