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

TEST(SidecarContractTest, NearestRequiresDisplayAndIsDecoded) {
    auto fixture = commandFixture("setDeviceParameter");
    setValue(fixture, {"command", "nearest"}, true);
    juce::String error;
    EXPECT_FALSE(decodes(fixture, error));
    setValue(fixture, {"command", "value"}, juce::var());
    setValue(fixture, {"command", "display"}, "-4.00 dB");
    error.clear();
    SidecarRequestSpec request;
    ASSERT_TRUE(decodeSidecarRequest(fixture, request, error)) << error;
    const auto* command = std::get_if<SetDeviceParameterCommand>(&request.command);
    ASSERT_NE(command, nullptr);
    EXPECT_TRUE(command->nearest);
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
    expectRejected("missing seek tick", withoutKey(seek, {"command"}, "tick"));
    expectRejected("unknown seek field", withUnknownKey(seek, {"command"}));
    auto invalidTick = cloneJson(seek);
    setValue(invalidTick, {"command", "tick"}, "later");
    expectRejected("invalid seek tick type", invalidTick);

    // MIDI bytes have their own required and typed payload.
    const auto midi = commandFixture("sendTrackMidi");
    expectRejected("missing MIDI bytes", withoutKey(midi, {"command"}, "bytes"));
    expectRejected("unknown MIDI command field", withUnknownKey(midi, {"command"}));
    auto invalidBytes = cloneJson(midi);
    setValue(invalidBytes, {"command", "bytes"}, "not-midi-bytes");
    expectRejected("invalid MIDI bytes type", invalidBytes);

    // Snapshot commands carry nested objects whose schema is also strict.
    const auto snapshot = commandFixture("prepareTimelineSnapshot");
    expectRejected("missing execution snapshot", withoutKey(snapshot, {"command"}, "snapshot"));
    expectRejected("unknown execution graph field",
                   withUnknownKey(snapshot, {"command", "snapshot", "graph"}));
    auto invalidSnapshot = cloneJson(snapshot);
    setValue(invalidSnapshot, {"command", "snapshot"}, "not-an-object");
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
    setValue(emptyId, {"command", "projection", "rigId"}, "");
    expectRejected(emptyId);

    auto unknown = withUnknownKey(fixture, {"command", "projection"});
    expectRejected(unknown);

    auto duplicate = cloneJson(fixture);
    const auto effect = juce::JSON::parse(
        R"({"id":"effect:1","path":"effect.vst3","state":{"stateFilePath":null,"parameterValues":[],"bypassed":false}})");
    juce::Array<juce::var> effects;
    effects.add(effect);
    effects.add(effect);
    setValue(duplicate, {"command", "projection", "effects"}, effects);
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
        setValue(mutated, {"command", "bytes"}, bytes);
        juce::String error;
        EXPECT_FALSE(decodes(mutated, error));
    }
}

TEST(SidecarContractTest, ReadsTheRequestIdOfAnInvalidCommand) {
    auto invalid = commandFixture("seekTimeline");
    setValue(invalid, {"command", "tick"}, "later");

    juce::String error;
    EXPECT_FALSE(decodes(invalid, error));
    EXPECT_EQ(readSidecarRequestId(invalid), std::optional<std::uint64_t>(1));
}

}  // namespace
}  // namespace riffra
