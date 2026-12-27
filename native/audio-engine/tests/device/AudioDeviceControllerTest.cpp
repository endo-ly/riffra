#include <gtest/gtest.h>

#include <array>
#include <atomic>
#include <chrono>
#include <memory>
#include <thread>

#include "device/AudioDeviceCallback.h"
#include "device/AudioDeviceController.h"
#include "device/OutputTap.h"
#include "pipeline/AudioRenderPipeline.h"
#include "recording/ArrangeRecordingSession.h"
#include "support/TimelineTestSupport.h"
#include "timeline/TimelineEngine.h"

namespace riffra {
namespace {

TimelineSnapshotSpec makeArmedAudioSnapshot() {
    auto snapshot = makeTestSnapshot();
    auto track = makeAudioTrack("track:recording");
    track.armed = true;
    track.audioInput = AudioInputSpec{0};
    snapshot.graph.tracks.push_back(std::move(track));
    return snapshot;
}

TEST(AudioDeviceControllerTest, DeviceLossRequiresFaultOnlyOutsideTransition) {
    EXPECT_TRUE(AudioDeviceController::requiresFaultForState(false, false));
    EXPECT_FALSE(AudioDeviceController::requiresFaultForState(false, true));
    EXPECT_FALSE(AudioDeviceController::requiresFaultForState(true, false));
}

TEST(AudioDeviceControllerTest, RecordingStopWaitsForAReopenedDeviceWithoutBlockingItsCaller) {
    // Arrange
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    TimelineEngine timeline;
    juce::String error;
    ASSERT_TRUE(loadTestSnapshot(timeline, makeArmedAudioSnapshot(), formats, 48'000.0, 32, error));
    AudioRenderPipeline pipeline(timeline);
    std::shared_ptr<ArrangeRecordingSession> detached;
    pipeline.recording().setFinalizationDispatcher(
        [&detached](std::unique_ptr<ArrangeRecordingSession> session, const juce::String&) {
            detached = std::shared_ptr<ArrangeRecordingSession>(std::move(session));
        });
    const auto directory = juce::File::getSpecialLocation(juce::File::tempDirectory)
                               .getChildFile("riffra-device-stop-recording-test")
                               .getChildFile(juce::Uuid().toString());
    ASSERT_EQ(pipeline.recording().start(directory, 0, error), RealtimeRequest::accepted);
    std::array<float, 32> input{};
    std::array<float, 32> output{};
    input.fill(0.25f);
    const std::array<const float*, 1> inputs{input.data()};
    const std::array<float*, 1> outputs{output.data()};
    const juce::AudioIODeviceCallbackContext context{};
    pipeline.processBlock(inputs.data(), 1, outputs.data(), 1, static_cast<int>(input.size()),
                          context);

    bool handlerCalled = false;
    OutputTap outputTap;
    AudioDeviceCallback callback(pipeline, outputTap, [&] { handlerCalled = true; });

    // Act
    callback.audioDeviceStopped();
    ASSERT_TRUE(handlerCalled);
    // The device reopens but runs no block yet, so the stop has to wait for one.
    timeline.setRealtimeOwner(RealtimeOwner::audio);
    const auto closeDevice =
        juce::ScopeGuard([&] { timeline.setRealtimeOwner(RealtimeOwner::control); });
    bool cancelCountIn = false;
    ASSERT_EQ(pipeline.recording().requestStopAsync(cancelCountIn, error),
              RealtimeRequest::accepted);
    ASSERT_FALSE(pipeline.recording().waitForStopCompletion(std::chrono::milliseconds(20)));
    std::atomic<bool> running{true};
    std::thread deviceThread([&] {
        while (running.load())
            pipeline.processBlock(inputs.data(), 1, outputs.data(), 1,
                                  static_cast<int>(input.size()), context);
    });
    const auto stopped = pipeline.recording().waitForStopCompletion(std::chrono::seconds(5));
    running.store(false);
    deviceThread.join();
    ASSERT_TRUE(stopped);

    // Assert
    ASSERT_NE(detached, nullptr);
    const auto status = pipeline.recording().status();
    EXPECT_FALSE(status.active);
    EXPECT_TRUE(status.processing);

    juce::String finalizationError;
    ASSERT_TRUE(timeline.processFinalizedRecording(detached.get(), finalizationError))
        << finalizationError;
    ASSERT_TRUE(detached->finish(true, finalizationError)) << finalizationError;
    EXPECT_TRUE(directory.getChildFile("tracks/0000/raw.wav").existsAsFile());
    EXPECT_TRUE(directory.getChildFile("tracks/0000/processed.wav").existsAsFile());
    pipeline.recording().completeProcessing(detached->summary(), finalizationError);
    detached.reset();
    directory.deleteRecursively();
}

}  // namespace
}  // namespace riffra
