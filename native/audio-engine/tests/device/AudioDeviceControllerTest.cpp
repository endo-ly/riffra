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

    std::function<void()> deferredStop;
    OutputTap outputTap;
    AudioDeviceCallback callback(pipeline, outputTap, [&] {
        deferredStop = [&] { requestRecordingStop(pipeline.recording()); };
    });

    // Act: the device stops and its stop handler runs after the device reopens without a block.
    callback.audioDeviceStopped();
    ASSERT_TRUE(deferredStop);
    timeline.setRealtimeOwner(RealtimeOwner::audio);
    const auto closeDevice =
        juce::ScopeGuard([&] { timeline.setRealtimeOwner(RealtimeOwner::control); });
    std::atomic<bool> stopReturned{false};
    std::thread stopCaller([&] {
        deferredStop();
        stopReturned.store(true, std::memory_order_release);
    });
    const auto stopDeadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(500);
    while (!stopReturned.load(std::memory_order_acquire) &&
           std::chrono::steady_clock::now() < stopDeadline)
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
    const auto returnedPromptly = stopReturned.load(std::memory_order_acquire);
    if (returnedPromptly)
        EXPECT_FALSE(pipeline.recording().waitForStopCompletion(std::chrono::milliseconds(20)));
    std::atomic<bool> running{true};
    std::thread deviceThread([&] {
        while (running.load())
            pipeline.processBlock(inputs.data(), 1, outputs.data(), 1,
                                  static_cast<int>(input.size()), context);
    });
    const auto stopped = pipeline.recording().waitForStopCompletion(std::chrono::seconds(5));
    running.store(false);
    deviceThread.join();
    stopCaller.join();
    EXPECT_TRUE(returnedPromptly);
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
