#include <gtest/gtest.h>

#include <array>
#include <cctype>
#include <fstream>
#include <iterator>
#include <new>
#include <set>
#include <string>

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

    juce::File directory;
    juce::File recordPath;
};

TEST_F(CrashBreadcrumbTest, RecordsTheBoundaryAndClearsOnNormalScopeExit) {
    // Arrange
    ASSERT_TRUE(installCrashBreadcrumb(recordPath.getFullPathName()));
    ASSERT_NE(activeCrashBreadcrumb(), nullptr);
    EXPECT_EQ(readRecord(recordPath), std::string(CrashBreadcrumb::kBufferBytes, '\0'));
    const CrashBreadcrumbInfo info{"device:1", "C:/plugins/Crash.vst3", "Crash", "process"};
    const auto payload = encodeCrashBreadcrumb(info);

    // Act
    {
        const ScopedCrashBreadcrumb breadcrumb(payload, false);
        const auto record = trimRecord(readRecord(recordPath));

        // Assert
        EXPECT_EQ(record, payload);
        juce::var parsed;
        ASSERT_TRUE(juce::JSON::parse(record, parsed));
        const auto* object = parsed.getDynamicObject();
        ASSERT_NE(object, nullptr);
        EXPECT_EQ(object->getProperty("deviceId").toString().toStdString(), "device:1");
        EXPECT_EQ(object->getProperty("pluginPath").toString().toStdString(),
                  "C:/plugins/Crash.vst3");
        EXPECT_EQ(object->getProperty("pluginName").toString().toStdString(), "Crash");
        EXPECT_EQ(object->getProperty("stage").toString().toStdString(), "process");
        std::set<std::string> names;
        for (const auto& property : object->getProperties())
            names.insert(property.name.toString().toStdString());
        EXPECT_EQ(names, (std::set<std::string>{"deviceId", "pluginName", "pluginPath", "stage"}));
    }
    EXPECT_EQ(trimRecord(readRecord(recordPath)), std::string{});
}

TEST_F(CrashBreadcrumbTest, LeavesReadableJsonWhenTheScopeNeverExits) {
    // Arrange
    ASSERT_TRUE(installCrashBreadcrumb(recordPath.getFullPathName()));
    const CrashBreadcrumbInfo info{"device:2", "C:/plugins/Loading.vst3", "Loading", "load"};
    const auto payload = encodeCrashBreadcrumb(info);
    alignas(ScopedCrashBreadcrumb) std::array<std::byte, sizeof(ScopedCrashBreadcrumb)> storage{};

    // Act: the destructor never runs, which is how a fault inside plugin code
    // leaves the record behind for the Host.
    new (storage.data()) ScopedCrashBreadcrumb(payload, false);
    const auto record = trimRecord(readRecord(recordPath));

    // Assert
    juce::var parsed;
    ASSERT_TRUE(juce::JSON::parse(record, parsed));
    const auto* object = parsed.getDynamicObject();
    ASSERT_NE(object, nullptr);
    EXPECT_EQ(object->getProperty("deviceId").toString().toStdString(), "device:2");
    EXPECT_EQ(object->getProperty("pluginPath").toString().toStdString(),
              "C:/plugins/Loading.vst3");
    EXPECT_EQ(object->getProperty("pluginName").toString().toStdString(), "Loading");
    EXPECT_EQ(object->getProperty("stage").toString().toStdString(), "load");
}

}  // namespace
}  // namespace riffra
