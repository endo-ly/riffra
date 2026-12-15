#include <gtest/gtest.h>

#include <array>
#include <cctype>
#include <fstream>
#include <iterator>
#include <new>
#include <set>
#include <string>
#include <thread>
#include <vector>

#include "plugins/CrashBreadcrumb.h"

namespace riffra {
namespace {

std::string readRecord(const juce::File& file) {
    std::ifstream stream(file.getFullPathName().toRawUTF8(), std::ios::binary);
    return std::string(std::istreambuf_iterator<char>(stream), std::istreambuf_iterator<char>());
}

/// Matches the Host's NUL and whitespace trimming before it parses the record.
std::string trimRecord(std::string bytes) {
    while (!bytes.empty() &&
           (bytes.back() == '\0' || std::isspace(static_cast<unsigned char>(bytes.back()))))
        bytes.pop_back();
    return bytes;
}

class CrashBreadcrumbTest : public ::testing::Test {
protected:
    void SetUp() override {
        directory = juce::File::getSpecialLocation(juce::File::tempDirectory)
                        .getChildFile("riffra-crash-breadcrumb-" + juce::Uuid().toString());
        ASSERT_TRUE(directory.createDirectory().wasOk());
        recordPath = directory.getChildFile("audio-crash-breadcrumb.json");
    }

    void TearDown() override {
        shutdownCrashBreadcrumb();
        directory.deleteRecursively();
    }

    void expectRecord(const std::string& deviceId, const std::string& pluginPath,
                      const std::string& pluginName, const std::string& stage) const {
        const auto record = trimRecord(readRecord(recordPath));
        juce::var parsed;
        ASSERT_TRUE(juce::JSON::parse(record, parsed));
        const auto* object = parsed.getDynamicObject();
        ASSERT_NE(object, nullptr);
        EXPECT_EQ(object->getProperty("deviceId").toString().toStdString(), deviceId);
        EXPECT_EQ(object->getProperty("pluginPath").toString().toStdString(), pluginPath);
        EXPECT_EQ(object->getProperty("pluginName").toString().toStdString(), pluginName);
        EXPECT_EQ(object->getProperty("stage").toString().toStdString(), stage);
        std::set<std::string> names;
        for (const auto& property : object->getProperties())
            names.insert(property.name.toString().toStdString());
        EXPECT_EQ(names, (std::set<std::string>{"deviceId", "pluginName", "pluginPath", "stage"}));
    }

    juce::File directory;
    juce::File recordPath;
};

TEST_F(CrashBreadcrumbTest, RecordsBoundaryClearsOnExitAndPreservesOnAbandonment) {
    ASSERT_TRUE(installCrashBreadcrumb(recordPath.getFullPathName()));
    EXPECT_EQ(readRecord(recordPath), std::string(CrashBreadcrumb::kBufferBytes, '\0'));

    const auto processPayload =
        encodeCrashBreadcrumb({"device:1", "C:/plugins/Crash.vst3", "Crash", "process"});
    {
        const ScopedCrashBreadcrumb breadcrumb(processPayload, false);
        expectRecord("device:1", "C:/plugins/Crash.vst3", "Crash", "process");
    }
    EXPECT_EQ(trimRecord(readRecord(recordPath)), std::string{});

    const auto loadPayload =
        encodeCrashBreadcrumb({"device:2", "C:/plugins/Loading.vst3", "Loading", "load"});
    alignas(ScopedCrashBreadcrumb) std::array<std::byte, sizeof(ScopedCrashBreadcrumb)> storage{};
    new (storage.data()) ScopedCrashBreadcrumb(loadPayload, false);
    expectRecord("device:2", "C:/plugins/Loading.vst3", "Loading", "load");
}

TEST_F(CrashBreadcrumbTest, MoreThanSlotCountConcurrentWritersNeverShareSlots) {
    ASSERT_TRUE(installCrashBreadcrumb(recordPath.getFullPathName()));
    std::vector<std::thread> writers;
    for (int index = 0; index < 48; ++index) {
        writers.emplace_back([index] {
            const auto payload = encodeCrashBreadcrumb(
                {"device:" + std::to_string(index), "C:/plugins/Stress.vst3", "Stress", "process"});
            for (int iteration = 0; iteration < 32; ++iteration) {
                ScopedCrashBreadcrumb breadcrumb(payload, false);
                breadcrumb.update(
                    encodeCrashBreadcrumb({"device:" + std::to_string(index),
                                           "C:/plugins/Stress.vst3", "Stress", "process"}));
            }
        });
    }
    for (auto& writer : writers) writer.join();
    EXPECT_EQ(trimRecord(readRecord(recordPath)), std::string{});
}

}  // namespace
}  // namespace riffra
