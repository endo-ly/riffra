#include <gtest/gtest.h>

#include <array>
#include <atomic>
#include <chrono>
#include <memory>
#include <thread>
#include <vector>

#include "app/AudioCommandDispatcher.h"
#include "device/AudioDeviceController.h"
#include "device/MidiInputService.h"
#include "plugins/PluginEditorHost.h"
#include "protocol/AudioProtocol.h"
#include "support/AudioRenderPipelineTestPeer.h"
#include "support/TimelineTestSupport.h"

namespace riffra {

class AudioCommandDispatcherTestPeer final {
public:
    static void setTrackPluginEditor(AudioCommandDispatcher& dispatcher,
                                     std::shared_ptr<PluginEditorHost> editor,
                                     EffectOwnerSpec owner, juce::String deviceId) {
        dispatcher.trackPluginEditor = std::move(editor);
        dispatcher.pluginEditorOwner = std::move(owner);
        dispatcher.trackPluginEditorDeviceId = std::move(deviceId);
    }

    [[nodiscard]] static std::shared_ptr<PluginEditorHost> trackPluginEditor(
        const AudioCommandDispatcher& dispatcher) {
        return dispatcher.trackPluginEditor;
    }

    static void setRigEditor(AudioCommandDispatcher& dispatcher,
                             std::shared_ptr<PluginEditorHost> editor,
                             std::shared_ptr<LivePluginRack> rack, juce::String deviceId) {
        dispatcher.rigEditor = std::move(editor);
        dispatcher.rigEditorRack = std::move(rack);
        dispatcher.rigEditorDeviceId = std::move(deviceId);
    }

    [[nodiscard]] static std::shared_ptr<PluginEditorHost> rigEditor(
        const AudioCommandDispatcher& dispatcher) {
        return dispatcher.rigEditor;
    }
};

namespace {

template <typename Command>
SidecarCommandSpec projectionCommand(Command command) {
    return SidecarCommandSpec{ProjectionCommandSpec{std::move(command)}};
}

template <typename Command>
SidecarCommandSpec ephemeralCommand(Command command) {
    return SidecarCommandSpec{EphemeralCommandSpec{std::move(command)}};
}

template <typename Command>
SidecarCommandSpec lifecycleCommand(Command command) {
    return SidecarCommandSpec{LifecycleCommandSpec{std::move(command)}};
}

std::vector<EffectDeviceSpec> rigEffects(const bool bypassed,
                                         std::optional<std::uint32_t> programIndex = std::nullopt,
                                         std::optional<std::uint64_t> acknowledged = std::nullopt) {
    PluginStateSpec state;
    state.bypassed = bypassed;
    state.programIndex = programIndex;
    state.acknowledgedEditToken = acknowledged;
    return {vst3Effect("effect:1", RIFFRA_TEST_EFFECT_BUNDLE_PATH, std::move(state))};
}

RigProjectionSpec rigProjection(std::vector<EffectDeviceSpec> effects,
                                const std::uint64_t revision) {
    return RigProjectionSpec{"rig-1", revision, 0, 0.0, std::move(effects)};
}

}  // namespace

TEST(AudioCommandDispatcherTest, CommitAcknowledgesAndRetainsDeferredEditorUntilIdle) {
    juce::ScopedJuceInitialiser_GUI initialiser;
    juce::AudioFormatManager formats;
    TimelineEngine timeline;
    AudioRenderPipeline pipeline(timeline);
    AudioDeviceController deviceController(pipeline);
    MidiInputService midiInputs(pipeline.preview(), pipeline.audition(), timeline);
    RuntimeLifecycleExecutor lifecycle;
    ProtocolOutput protocolOutput;
    ProcessorTrace trace;
    juce::String error;
    auto rack = PluginRackTestPeer::install(std::make_unique<TestProcessor>(trace, true, true),
                                            48'000.0, 32, error);
    ASSERT_NE(rack, nullptr) << error;
    std::atomic<bool> captured{false};
    auto editor = std::make_shared<PluginEditorHost>(rack, [&](PluginStateObservation observation) {
        if (observation.isFinal && observation.state.has_value())
            captured.store(true, std::memory_order_release);
    });
    ASSERT_TRUE(editor->open(error)) << error;
    rack->beginAutomationRead();
    AudioCommandDispatcher dispatcher(
        {formats, timeline, pipeline, deviceController, midiInputs, lifecycle, protocolOutput});
    AudioCommandDispatcherTestPeer::setTrackPluginEditor(dispatcher, editor, {},
                                                         juce::String("old-device"));
    ASSERT_EQ(timeline.loadSnapshot(makeTestSnapshot(), formats, 48'000.0, 32, error, false),
              SnapshotLoadResult::prepared)
        << error;

    juce::WaitableEvent acknowledged;
    juce::WaitableEvent firstCloseAnswered;
    juce::String commitKind, firstWaitKind, secondWaitKind;
    std::thread commands([&] {
        dispatcher.dispatch({1, projectionCommand(CommitTimelineSnapshotCommand{})},
                            CommandResponder(1, [&](const juce::var& reply) {
                                commitKind = reply.getProperty("kind", {}).toString();
                                acknowledged.signal();
                            }));
        if (!acknowledged.wait(2000) || !lifecycle.waitForIdle(std::chrono::seconds(2))) return;
        dispatcher.dispatch({2, ephemeralCommand(ClosePluginEditorCommand{100})},
                            CommandResponder(2, [&](const juce::var& reply) {
                                firstWaitKind = reply.getProperty("kind", {}).toString();
                                firstCloseAnswered.signal();
                            }));
        if (!firstCloseAnswered.wait(2000)) return;
        rack->restoreAutomation();
        dispatcher.dispatch({3, ephemeralCommand(ClosePluginEditorCommand{2000})},
                            CommandResponder(3, [&](const juce::var& reply) {
                                secondWaitKind = reply.getProperty("kind", {}).toString();
                            }));
        if (lifecycle.waitForIdle(std::chrono::seconds(2)))
            juce::MessageManager::callAsync(
                [] { juce::MessageManager::getInstance()->stopDispatchLoop(); });
    });
    juce::MessageManager::getInstance()->runDispatchLoop();
    commands.join();

    EXPECT_EQ(commitKind, "response");
    EXPECT_EQ(firstWaitKind, "error");
    EXPECT_EQ(secondWaitKind, "response");
    EXPECT_TRUE(captured.load(std::memory_order_acquire));
    EXPECT_EQ(AudioCommandDispatcherTestPeer::trackPluginEditor(dispatcher), nullptr);
}

TEST(AudioCommandDispatcherTest, RigProjectionReusesBranchDevicesAndClosesEditorOnRebuild) {
    // Arrange
    juce::ScopedJuceInitialiser_GUI initialiser;
    juce::AudioFormatManager formats;
    TimelineEngine timeline;
    AudioRenderPipeline pipeline(timeline);
    AudioDeviceController deviceController(pipeline);
    MidiInputService midiInputs(pipeline.preview(), pipeline.audition(), timeline);
    RuntimeLifecycleExecutor lifecycle;
    ProtocolOutput protocolOutput;
    AudioRenderPipelineTestPeer::prepare(pipeline, 48'000.0, 32);
    AudioCommandDispatcher dispatcher(
        {formats, timeline, pipeline, deviceController, midiInputs, lifecycle, protocolOutput});
    std::uint64_t requestId = 0;
    std::atomic<bool> answered{false};
    std::shared_ptr<LivePluginRack> prepared;
    bool branchTwoKeptInstanceAndEditor = false;
    bool branchOneKeptValues = false;
    bool rebuildReleasedEditor = false;
    std::thread commands([&] {
        const auto send = [&](SidecarCommandSpec command) {
            const auto id = ++requestId;
            juce::String kind;
            juce::WaitableEvent done;
            dispatcher.dispatch({id, std::move(command)},
                                CommandResponder(id, [&](const juce::var& reply) {
                                    kind = reply.getProperty("kind", {}).toString();
                                    done.signal();
                                }));
            return done.wait(10'000) && kind == "response";
        };
        const auto stopLoop = [] {
            juce::MessageManager::callAsync(
                [] { juce::MessageManager::getInstance()->stopDispatchLoop(); });
        };
        if (!send(projectionCommand(OpenRigCommand{rigProjection(rigEffects(false), 1)}))) {
            stopLoop();
            return;
        }
        prepared = pipeline.rig().findRack("effect:1");
        if (prepared == nullptr) {
            stopLoop();
            return;
        }
        AudioCommandDispatcherTestPeer::setRigEditor(
            dispatcher, std::make_shared<PluginEditorHost>(prepared), prepared, "effect:1");

        // Branch 2: bypass change keeps the prepared chain and editor.
        if (!send(projectionCommand(OpenRigCommand{rigProjection(rigEffects(true), 2)}))) {
            stopLoop();
            return;
        }
        answered.store(true, std::memory_order_release);
        branchTwoKeptInstanceAndEditor =
            AudioCommandDispatcherTestPeer::rigEditor(dispatcher) != nullptr &&
            pipeline.rig().findRack("effect:1") == prepared &&
            pipeline.rig().findRack("effect:1")->status().bypassed;

        // Branch 1: acknowledged edit token is a no-op that keeps parameter values.
        const auto token = prepared->nextEditToken();
        auto valuesBefore = prepared->readParameterValues();
        auto acknowledgedState = rigEffects(false, std::nullopt, token);
        std::get<Vst3EffectSpec>(acknowledgedState.front()).state.parameterValues = {0.9f};
        if (!send(projectionCommand(
                OpenRigCommand{rigProjection(std::move(acknowledgedState), 3)}))) {
            stopLoop();
            return;
        }
        const auto valuesAfter = prepared->readParameterValues();
        branchOneKeptValues = AudioCommandDispatcherTestPeer::rigEditor(dispatcher) != nullptr &&
                              pipeline.rig().findRack("effect:1") == prepared &&
                              !valuesAfter.empty() && valuesAfter == valuesBefore;

        // Branch 3: a changed binary state rebuilds the instance and closes its editor.
        test::TemporaryDirectory directory;
        const auto stateFile = directory.get().getChildFile("rig-state.vststate");
        const std::array<float, 4> restoredValues{0.25f, 0.5f, 0.0f, 0.0f};
        if (!stateFile.replaceWithData(restoredValues.data(), sizeof(restoredValues))) {
            stopLoop();
            return;
        }
        auto rebuiltEffects = rigEffects(false);
        auto& rebuiltState = std::get<Vst3EffectSpec>(rebuiltEffects.front()).state;
        rebuiltState.stateFilePath = stateFile.getFullPathName();
        rebuiltState.parameterValues = {restoredValues.begin(), restoredValues.end()};
        if (!send(projectionCommand(OpenRigCommand{rigProjection(std::move(rebuiltEffects), 4)}))) {
            stopLoop();
            return;
        }
        auto after = pipeline.rig().findRack("effect:1");
        rebuildReleasedEditor = AudioCommandDispatcherTestPeer::rigEditor(dispatcher) == nullptr &&
                                after != nullptr && after != prepared;
        stopLoop();
    });
    juce::MessageManager::getInstance()->runDispatchLoop();
    commands.join();

    // Assert
    EXPECT_TRUE(answered.load(std::memory_order_acquire));
    EXPECT_TRUE(branchTwoKeptInstanceAndEditor);
    EXPECT_TRUE(branchOneKeptValues);
    EXPECT_TRUE(rebuildReleasedEditor);
}

TEST(AudioCommandDispatcherTest, LanesSeparateSerializedWorkFromImmediateCommands) {
    // Arrange
    juce::AudioFormatManager formats;
    TimelineEngine timeline;
    AudioRenderPipeline pipeline(timeline);
    AudioDeviceController deviceController(pipeline);
    MidiInputService midiInputs(pipeline.preview(), pipeline.audition(), timeline);
    juce::WaitableEvent loadStarted;
    juce::WaitableEvent releaseLoad;
    RuntimeLifecycleExecutor lifecycle;
    ProtocolOutput protocolOutput;
    AudioCommandDispatcher dispatcher(
        {formats, timeline, pipeline, deviceController, midiInputs, lifecycle, protocolOutput});
    ASSERT_TRUE(lifecycle.submitLoad([&] {
        loadStarted.signal();
        releaseLoad.wait(5000);
    }));
    ASSERT_TRUE(loadStarted.wait(2000));

    // Act: immediate ephemeral and query lanes answer without waiting for the serial lane.
    juce::String previewKind;
    juce::String statusKind;
    dispatcher.dispatch({1, ephemeralCommand(PreviewDeviceParameterCommand{
                                {EffectOwnerKindSpec::track, "track:1"}, "device:1", 0, 0.5f})},
                        CommandResponder(1, [&](const juce::var& reply) {
                            previewKind = reply.getProperty("kind", {}).toString();
                        }));
    dispatcher.dispatch({2, SidecarCommandSpec{QueryCommandSpec{StatusCommand{}}}},
                        CommandResponder(2, [&](const juce::var& reply) {
                            statusKind = reply.getProperty("kind", {}).toString();
                        }));
    const auto stillLoading = lifecycle.isBusy();

    // Act: a serialized editor close waits behind the load.
    juce::String closeKind;
    juce::WaitableEvent closeAnswered;
    dispatcher.dispatch({3, ephemeralCommand(ClosePluginEditorCommand{2000})},
                        CommandResponder(3, [&](const juce::var& reply) {
                            closeKind = reply.getProperty("kind", {}).toString();
                            closeAnswered.signal();
                        }));
    const auto closeWaited = !closeAnswered.wait(50);
    releaseLoad.signal();
    ASSERT_TRUE(closeAnswered.wait(2000));

    // Assert
    EXPECT_EQ(previewKind, "error");
    EXPECT_EQ(statusKind, "response");
    EXPECT_TRUE(stillLoading);
    EXPECT_TRUE(closeWaited);
    EXPECT_EQ(closeKind, "response");
}

TEST(AudioCommandDispatcherTest, QueueFullDoesNotPreventSafetyMutes) {
    // Arrange
    juce::AudioFormatManager formats;
    TimelineEngine timeline;
    AudioRenderPipeline pipeline(timeline);
    AudioDeviceController deviceController(pipeline);
    MidiInputService midiInputs(pipeline.preview(), pipeline.audition(), timeline);
    RuntimeLifecycleExecutor runtimeLifecycle;
    ProtocolOutput protocolOutput;
    AudioCommandDispatcher dispatcher({formats, timeline, pipeline, deviceController, midiInputs,
                                       runtimeLifecycle, protocolOutput});
    timeline.setRealtimeOwner(RealtimeOwner::audio);
    for (std::size_t command = 0; command < TimelineEngineTestPeer::realtimeCommandCapacity();
         ++command)
        ASSERT_TRUE(timeline.play());

    const std::array<SidecarCommandSpec, 3> muteCommands{
        lifecycleCommand(SetEmergencyMuteCommand{true}),
        lifecycleCommand(SetFeedbackProtectionCommand{true}),
        lifecycleCommand(SetEngineTransitionMuteCommand{true}),
    };
    auto requestId = std::uint64_t{1};

    // Act
    for (const auto& command : muteCommands) {
        juce::var reply;
        dispatcher.dispatch(
            {requestId, command},
            CommandResponder(requestId, [&reply](const juce::var& value) { reply = value; }));

        // Assert
        EXPECT_NE(reply.getProperty("kind", {}).toString(), "error");
        ++requestId;
    }

    EXPECT_TRUE(pipeline.hasMuteReason(MuteReason::UserEmergency));
    EXPECT_TRUE(pipeline.hasMuteReason(MuteReason::FeedbackProtection));
    EXPECT_TRUE(pipeline.hasMuteReason(MuteReason::EngineTransition));
    EXPECT_TRUE(pipeline.isFeedbackSuspected());

    const std::array<SidecarCommandSpec, 3> releaseCommands{
        lifecycleCommand(SetEmergencyMuteCommand{false}),
        lifecycleCommand(SetFeedbackProtectionCommand{false}),
        lifecycleCommand(SetEngineTransitionMuteCommand{false}),
    };
    const std::array<juce::String, 3> operations{"audio.emergencyMute", "audio.feedbackProtection",
                                                 "audio.engineTransitionMute"};
    for (std::size_t index = 0; index < releaseCommands.size(); ++index) {
        juce::var reply;
        dispatcher.dispatch(
            {requestId, releaseCommands[index]},
            CommandResponder(requestId, [&reply](const juce::var& value) { reply = value; }));
        EXPECT_EQ(reply.getProperty("kind", {}).toString(), "error");
        const auto error = reply.getProperty("error", {});
        EXPECT_EQ(error.getProperty("kind", {}).toString(), "realtimeQueueFull");
        EXPECT_EQ(error.getProperty("operation", {}).toString(), operations[index]);
        ++requestId;
    }
    EXPECT_TRUE(pipeline.hasMuteReason(MuteReason::UserEmergency));
    EXPECT_TRUE(pipeline.hasMuteReason(MuteReason::FeedbackProtection));
    EXPECT_TRUE(pipeline.hasMuteReason(MuteReason::EngineTransition));
}

TEST(AudioCommandDispatcherTest, PanicMustApplyBeforeASafetyMuteCanBeReleased) {
    // Arrange
    juce::AudioFormatManager formats;
    TimelineEngine timeline;
    AudioRenderPipeline pipeline(timeline);
    AudioDeviceController deviceController(pipeline);
    MidiInputService midiInputs(pipeline.preview(), pipeline.audition(), timeline);
    RuntimeLifecycleExecutor runtimeLifecycle;
    ProtocolOutput protocolOutput;
    AudioCommandDispatcher dispatcher({formats, timeline, pipeline, deviceController, midiInputs,
                                       runtimeLifecycle, protocolOutput});
    timeline.setRealtimeOwner(RealtimeOwner::audio);
    auto requestId = std::uint64_t{1};
    const auto send = [&](const SidecarCommandSpec& command) {
        juce::var reply;
        dispatcher.dispatch(
            {requestId, command},
            CommandResponder(requestId, [&reply](const juce::var& value) { reply = value; }));
        ++requestId;
        return reply;
    };

    const std::array<SidecarCommandSpec, 3> muteCommands{
        lifecycleCommand(SetEmergencyMuteCommand{true}),
        lifecycleCommand(SetFeedbackProtectionCommand{true}),
        lifecycleCommand(SetEngineTransitionMuteCommand{true}),
    };
    const std::array<SidecarCommandSpec, 3> releaseCommands{
        lifecycleCommand(SetEmergencyMuteCommand{false}),
        lifecycleCommand(SetFeedbackProtectionCommand{false}),
        lifecycleCommand(SetEngineTransitionMuteCommand{false}),
    };
    const std::array<MuteReason, 3> reasons{
        MuteReason::UserEmergency, MuteReason::FeedbackProtection, MuteReason::EngineTransition};
    const std::array<juce::String, 3> operations{"audio.emergencyMute", "audio.feedbackProtection",
                                                 "audio.engineTransitionMute"};

    // Act / Assert
    for (const auto& command : muteCommands)
        EXPECT_NE(send(command).getProperty("kind", {}).toString(), "error");
    for (std::size_t index = 0; index < releaseCommands.size(); ++index) {
        const auto delayedRelease = send(releaseCommands[index]);
        EXPECT_EQ(delayedRelease.getProperty("kind", {}).toString(), "error");
        const auto error = delayedRelease.getProperty("error", {});
        EXPECT_EQ(error.getProperty("kind", {}).toString(), "timeout");
        EXPECT_EQ(error.getProperty("operation", {}).toString(), operations[index]);
        EXPECT_TRUE(pipeline.hasMuteReason(reasons[index]));
    }

    timeline.setRealtimeOwner(RealtimeOwner::control);
    for (std::size_t index = 0; index < releaseCommands.size(); ++index) {
        EXPECT_NE(send(releaseCommands[index]).getProperty("kind", {}).toString(), "error");
        EXPECT_FALSE(pipeline.hasMuteReason(reasons[index]));
        for (std::size_t remaining = index + 1; remaining < reasons.size(); ++remaining)
            EXPECT_TRUE(pipeline.hasMuteReason(reasons[remaining]));
    }
}

TEST(AudioCommandDispatcherTest, StopWaitDoesNotBlockFurtherCommandDispatch) {
    // Arrange
    juce::AudioFormatManager formats;
    TimelineEngine timeline;
    AudioRenderPipeline pipeline(timeline);
    AudioDeviceController deviceController(pipeline);
    MidiInputService midiInputs(pipeline.preview(), pipeline.audition(), timeline);
    RuntimeLifecycleExecutor runtimeLifecycle;
    ProtocolOutput protocolOutput;
    AudioCommandDispatcher dispatcher({formats, timeline, pipeline, deviceController, midiInputs,
                                       runtimeLifecycle, protocolOutput});
    timeline.setRealtimeOwner(RealtimeOwner::audio);
    juce::var stopReply;
    dispatcher.dispatch(
        {1, ephemeralCommand(StopArrangeRecordingCommand{})},
        CommandResponder(1, [&stopReply](const juce::var& value) { stopReply = value; }));

    // Act
    juce::var statusReply;
    dispatcher.dispatch(
        {2, SidecarCommandSpec{QueryCommandSpec{StatusCommand{}}}},
        CommandResponder(2, [&statusReply](const juce::var& value) { statusReply = value; }));

    // Assert
    EXPECT_FALSE(stopReply.isVoid());
    EXPECT_FALSE(statusReply.isVoid());
    timeline.setRealtimeOwner(RealtimeOwner::control);
    EXPECT_TRUE(pipeline.recording().waitForStopCompletion(std::chrono::seconds(2)));
}

}  // namespace riffra
