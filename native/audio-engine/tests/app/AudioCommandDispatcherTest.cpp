#include <gtest/gtest.h>

#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <memory>
#include <optional>
#include <string>
#include <thread>
#include <vector>

#if defined(_WIN32)
#include <fcntl.h>
#include <io.h>
#include <share.h>
#include <sys/stat.h>
#else
#include <fcntl.h>
#include <unistd.h>
#endif

#include "app/AudioCommandDispatcher.h"
#include "app/OutputTapPublisher.h"
#include "device/AudioDeviceController.h"
#include "device/MidiInputService.h"
#include "device/OutputTap.h"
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

struct CapturedPluginObservation final {
    std::uint64_t editToken = 0;
    std::uint64_t projectionRevision = 0;
    bool isFinal = false;
    PluginStateSpec state;
};

class StdoutCapture final {
public:
    explicit StdoutCapture(const juce::File& file) : path(file.getFullPathName().toStdString()) {
        std::fflush(stdout);
#if defined(_WIN32)
        int fd = -1;
        if (_sopen_s(&fd, path.c_str(), _O_WRONLY | _O_CREAT | _O_TRUNC | _O_TEXT, _SH_DENYNO,
                     _S_IREAD | _S_IWRITE) != 0 ||
            fd < 0)
            return;
        saved = _dup(_fileno(stdout));
        if (saved < 0 || _dup2(fd, _fileno(stdout)) != 0) {
            if (saved >= 0) _close(saved);
            saved = -1;
            _close(fd);
            return;
        }
        _close(fd);
#else
        const int fd = ::open(path.c_str(), O_WRONLY | O_CREAT | O_TRUNC, 0644);
        if (fd < 0) return;
        saved = ::dup(STDOUT_FILENO);
        if (saved < 0 || ::dup2(fd, STDOUT_FILENO) < 0) {
            if (saved >= 0) ::close(saved);
            saved = -1;
            ::close(fd);
            return;
        }
        ::close(fd);
#endif
        active = true;
    }

    ~StdoutCapture() { restore(); }

    StdoutCapture(const StdoutCapture&) = delete;
    StdoutCapture& operator=(const StdoutCapture&) = delete;

    [[nodiscard]] bool valid() const noexcept { return active; }

    void restore() noexcept {
        if (!active) return;
        std::fflush(stdout);
#if defined(_WIN32)
        _dup2(saved, _fileno(stdout));
        _close(saved);
#else
        ::dup2(saved, STDOUT_FILENO);
        ::close(saved);
#endif
        saved = -1;
        active = false;
    }

private:
    std::string path;
    int saved = -1;
    bool active = false;
};

bool readCapturedObservations(const juce::File& file,
                              std::vector<CapturedPluginObservation>& observations,
                              juce::String& error) {
    observations.clear();
    const auto text = file.loadFileAsString().toStdString();
    for (std::size_t start = 0;;) {
        const auto end = text.find('\n', start);
        if (end == std::string::npos) break;
        auto line = text.substr(start, end - start);
        start = end + 1;
        if (!line.empty() && line.back() == '\r') line.pop_back();
        if (line.empty()) continue;
        wire::SidecarMessage message;
        if (!wire::decodeSidecarMessage(juce::JSON::parse(juce::String::fromUTF8(line.c_str())), {},
                                        message, error))
            return false;
        const auto* event = std::get_if<wire::SidecarMessage::Event>(&message.value);
        if (event == nullptr) continue;
        const auto* observed =
            std::get_if<wire::SidecarEvent::PluginStateObserved>(&event->event.value);
        if (observed == nullptr) continue;
        PluginStateSpec state;
        state.parameterValues = observed->state.parameterValues;
        state.stateFilePath = observed->state.stateFilePath;
        state.programIndex = observed->state.programIndex;
        observations.push_back({observed->editToken, observed->projectionRevision,
                                observed->isFinal, std::move(state)});
    }
    return true;
}

}  // namespace

TEST(AudioCommandDispatcherTest, CommitAcknowledgesAndRetainsDeferredEditorUntilIdle) {
    juce::ScopedJuceInitialiser_GUI initialiser;
    juce::AudioFormatManager formats;
    TimelineEngine timeline;
    AudioRenderPipeline pipeline(timeline);
    OutputTap outputTap;
    AudioDeviceController deviceController(pipeline, outputTap);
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
    OutputTapPublisher outputTapPublisher(outputTap, timeline, protocolOutput);
    AudioCommandDispatcher dispatcher({formats, timeline, pipeline, outputTap, outputTapPublisher,
                                       deviceController, midiInputs, lifecycle, protocolOutput});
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

TEST(AudioCommandDispatcherTest, RigProjectionKeepsReusedEditorAndClosesRebuiltEditor) {
    // Arrange
    juce::ScopedJuceInitialiser_GUI initialiser;
    juce::AudioFormatManager formats;
    TimelineEngine timeline;
    AudioRenderPipeline pipeline(timeline);
    OutputTap outputTap;
    AudioDeviceController deviceController(pipeline, outputTap);
    MidiInputService midiInputs(pipeline.preview(), pipeline.audition(), timeline);
    RuntimeLifecycleExecutor lifecycle;
    ProtocolOutput protocolOutput;
    AudioRenderPipelineTestPeer::prepare(pipeline, 48'000.0, 32);
    OutputTapPublisher outputTapPublisher(outputTap, timeline, protocolOutput);
    AudioCommandDispatcher dispatcher({formats, timeline, pipeline, outputTap, outputTapPublisher,
                                       deviceController, midiInputs, lifecycle, protocolOutput});
    std::uint64_t requestId = 0;
    std::atomic<bool> answered{false};
    std::shared_ptr<LivePluginRack> prepared;
    bool parameterUpdateKeptInstanceAndEditor = false;
    bool acknowledgedKeptValues = false;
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

        // A bypass change keeps the prepared chain and editor.
        if (!send(projectionCommand(OpenRigCommand{rigProjection(rigEffects(true), 2)}))) {
            stopLoop();
            return;
        }
        answered.store(true, std::memory_order_release);
        parameterUpdateKeptInstanceAndEditor =
            AudioCommandDispatcherTestPeer::rigEditor(dispatcher) != nullptr &&
            pipeline.rig().findRack("effect:1") == prepared &&
            pipeline.rig().findRack("effect:1")->status().bypassed;

        // An acknowledged edit token is a no-op that keeps parameter values.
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
        acknowledgedKeptValues = AudioCommandDispatcherTestPeer::rigEditor(dispatcher) != nullptr &&
                                 pipeline.rig().findRack("effect:1") == prepared &&
                                 !valuesAfter.empty() && valuesAfter == valuesBefore;

        // A changed binary state rebuilds the instance and closes its editor.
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
    EXPECT_TRUE(parameterUpdateKeptInstanceAndEditor);
    EXPECT_TRUE(acknowledgedKeptValues);
    EXPECT_TRUE(rebuildReleasedEditor);
}

TEST(AudioCommandDispatcherTest, LanesSeparateSerializedWorkFromImmediateCommands) {
    // Arrange
    juce::AudioFormatManager formats;
    TimelineEngine timeline;
    AudioRenderPipeline pipeline(timeline);
    OutputTap outputTap;
    AudioDeviceController deviceController(pipeline, outputTap);
    MidiInputService midiInputs(pipeline.preview(), pipeline.audition(), timeline);
    juce::WaitableEvent loadStarted;
    juce::WaitableEvent releaseLoad;
    RuntimeLifecycleExecutor lifecycle;
    ProtocolOutput protocolOutput;
    OutputTapPublisher outputTapPublisher(outputTap, timeline, protocolOutput);
    AudioCommandDispatcher dispatcher({formats, timeline, pipeline, outputTap, outputTapPublisher,
                                       deviceController, midiInputs, lifecycle, protocolOutput});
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
    OutputTap outputTap;
    AudioDeviceController deviceController(pipeline, outputTap);
    MidiInputService midiInputs(pipeline.preview(), pipeline.audition(), timeline);
    RuntimeLifecycleExecutor runtimeLifecycle;
    ProtocolOutput protocolOutput;
    OutputTapPublisher outputTapPublisher(outputTap, timeline, protocolOutput);
    AudioCommandDispatcher dispatcher({formats, timeline, pipeline, outputTap, outputTapPublisher,
                                       deviceController, midiInputs, runtimeLifecycle,
                                       protocolOutput});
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
    juce::ScopedJuceInitialiser_GUI initialiser;
    juce::AudioFormatManager formats;
    TimelineEngine timeline;
    AudioRenderPipeline pipeline(timeline);
    OutputTap outputTap;
    AudioDeviceController deviceController(pipeline, outputTap);
    MidiInputService midiInputs(pipeline.preview(), pipeline.audition(), timeline);
    RuntimeLifecycleExecutor runtimeLifecycle;
    ProtocolOutput protocolOutput;
    OutputTapPublisher outputTapPublisher(outputTap, timeline, protocolOutput);
    AudioCommandDispatcher dispatcher({formats, timeline, pipeline, outputTap, outputTapPublisher,
                                       deviceController, midiInputs, runtimeLifecycle,
                                       protocolOutput});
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
    const std::array<SidecarCommandSpec, 4> releaseCommands{
        lifecycleCommand(SetEmergencyMuteCommand{false}),
        lifecycleCommand(SetFeedbackProtectionCommand{false}),
        lifecycleCommand(ResetOutputOverloadCommand{}),
        lifecycleCommand(SetEngineTransitionMuteCommand{false}),
    };
    const std::array<MuteReason, 4> reasons{
        MuteReason::UserEmergency, MuteReason::FeedbackProtection, MuteReason::OutputOverload,
        MuteReason::EngineTransition};
    const std::array<juce::String, 4> operations{"audio.emergencyMute", "audio.feedbackProtection",
                                                 "audio.outputOverload",
                                                 "audio.engineTransitionMute"};

    // Act / Assert
    for (const auto& command : muteCommands)
        EXPECT_NE(send(command).getProperty("kind", {}).toString(), "error");
    AudioRenderPipelineTestPeer::tripOutputOverload(pipeline);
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

TEST(AudioCommandDispatcherTest, ResetsThePlayingDevicesOnlyWhileTheOverloadMutesThem) {
    // Arrange
    juce::ScopedJuceInitialiser_GUI initialiser;
    juce::AudioFormatManager formats;
    TimelineEngine timeline;
    AudioRenderPipeline pipeline(timeline);
    OutputTap outputTap;
    AudioDeviceController deviceController(pipeline, outputTap);
    MidiInputService midiInputs(pipeline.preview(), pipeline.audition(), timeline);
    RuntimeLifecycleExecutor runtimeLifecycle;
    ProtocolOutput protocolOutput;
    OutputTapPublisher outputTapPublisher(outputTap, timeline, protocolOutput);
    AudioCommandDispatcher dispatcher({formats, timeline, pipeline, outputTap, outputTapPublisher,
                                       deviceController, midiInputs, runtimeLifecycle,
                                       protocolOutput});
    juce::String error;
    ASSERT_TRUE(loadTestSnapshot(timeline, makeInstrumentSnapshot("track:reset"), formats, 48'000.0,
                                 32, error))
        << error;
    ProcessorTrace trackTrace;
    ASSERT_TRUE(TimelineEngineTestPeer::installTrackChainDevice(
        timeline, "track:reset", "effect:track", std::make_unique<TestProcessor>(trackTrace),
        48'000.0, 32, error))
        << error;
    ProcessorTrace auditionTrace;
    auto rack = PluginRackTestPeer::install(std::make_unique<TestProcessor>(auditionTrace),
                                            48'000.0, 32, error);
    ASSERT_NE(rack, nullptr) << error;
    pipeline.audition().install(std::move(rack), 48'000.0, 32);
    const auto resetOverload = [&] {
        dispatcher.dispatch({1, lifecycleCommand(ResetOutputOverloadCommand{})},
                            CommandResponder(1, [](const juce::var&) {}));
    };
    const auto trackResets = trackTrace.resetCount;
    const auto auditionResets = auditionTrace.resetCount;

    // Act / Assert: devices the audio thread is still processing stay untouched.
    resetOverload();
    EXPECT_EQ(trackTrace.resetCount, trackResets);
    EXPECT_EQ(auditionTrace.resetCount, auditionResets);

    // Act / Assert
    AudioRenderPipelineTestPeer::tripOutputOverload(pipeline);
    resetOverload();
    EXPECT_EQ(trackTrace.resetCount, trackResets + 1);
    EXPECT_EQ(auditionTrace.resetCount, auditionResets + 1);
    EXPECT_FALSE(pipeline.isMuted());
}

TEST(AudioCommandDispatcherTest, StopWaitDoesNotBlockFurtherCommandDispatch) {
    // Arrange
    juce::AudioFormatManager formats;
    TimelineEngine timeline;
    AudioRenderPipeline pipeline(timeline);
    OutputTap outputTap;
    AudioDeviceController deviceController(pipeline, outputTap);
    MidiInputService midiInputs(pipeline.preview(), pipeline.audition(), timeline);
    RuntimeLifecycleExecutor runtimeLifecycle;
    ProtocolOutput protocolOutput;
    OutputTapPublisher outputTapPublisher(outputTap, timeline, protocolOutput);
    AudioCommandDispatcher dispatcher({formats, timeline, pipeline, outputTap, outputTapPublisher,
                                       deviceController, midiInputs, runtimeLifecycle,
                                       protocolOutput});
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

TEST(AudioCommandDispatcherTest, EditorObservationRoundTripReusesRackAndAppliesApiChanges) {
    // Arrange
    juce::ScopedJuceInitialiser_GUI initialiser;
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    TimelineEngine timeline;
    AudioRenderPipeline pipeline(timeline);
    OutputTap outputTap;
    AudioDeviceController deviceController(pipeline, outputTap);
    MidiInputService midiInputs(pipeline.preview(), pipeline.audition(), timeline);
    RuntimeLifecycleExecutor lifecycle;
    test::TemporaryDirectory directory;
    const auto outputFile = directory.get().getChildFile("protocol-output.log");
    StdoutCapture capture(outputFile);
    ASSERT_TRUE(capture.valid());
    ProtocolOutput protocolOutput;
    protocolOutput.setStateDirectory(directory.get().getFullPathName());
    OutputTapPublisher outputTapPublisher(outputTap, timeline, protocolOutput);
    AudioCommandDispatcher dispatcher({formats, timeline, pipeline, outputTap, outputTapPublisher,
                                       deviceController, midiInputs, lifecycle, protocolOutput});
    juce::String error;
    auto initial = makeTestSnapshot();
    initial.graph.tracks.push_back(makeInstrumentTrack("track:editor"));
    ASSERT_EQ(timeline.loadSnapshot(initial, formats, 48'000.0, 32, error),
              SnapshotLoadResult::prepared)
        << error;
    ProcessorTrace trace;
    trace.opaqueState = 42;
    auto rack = PluginRackTestPeer::install(std::make_unique<TestProcessor>(trace, true, true),
                                            48'000.0, 32, error);
    ASSERT_NE(rack, nullptr) << error;
    ASSERT_TRUE(TimelineEngineTestPeer::installTrackInstrument(timeline, "track:editor",
                                                               "instrument:editor", rack));
    const EffectOwnerSpec owner{EffectOwnerKindSpec::track, "track:editor"};

    struct RoundTripResult final {
        bool ok = false;
        juce::String failure;
        std::uint64_t firstToken = 0;
        std::uint64_t secondToken = 0;
        std::size_t nonFinalObservationCount = 0;
        bool acknowledgedReused = false;
        bool acknowledgedKeptValues = false;
        bool staleAckKeptValues = false;
        bool apiParameterUpdateReused = false;
        bool apiAppliedValue = false;
    } result;

    const auto makeCandidate = [](const std::uint64_t revision, const PluginStateSpec& state) {
        auto snapshot = makeTestSnapshot();
        snapshot.revision = revision;
        auto track = makeInstrumentTrack("track:editor");
        track.instrument =
            Vst3InstrumentSpec{"instrument:editor", "test-instrument.vst3", state, {}, false, {}};
        snapshot.graph.tracks.push_back(std::move(track));
        return snapshot;
    };

    const auto run = [&] {
        std::uint64_t requestId = 0;
        juce::String sendFailure;
        const auto send = [&](SidecarCommandSpec command) {
            const auto id = ++requestId;
            juce::String kind;
            juce::WaitableEvent done;
            dispatcher.dispatch({id, std::move(command)},
                                CommandResponder(id, [&](const juce::var& reply) {
                                    kind = reply.getProperty("kind", {}).toString();
                                    if (kind != "response")
                                        sendFailure = reply.getProperty("message", {}).toString();
                                    done.signal();
                                }));
            return done.wait(10'000) && kind == "response";
        };
        const auto require = [&](const bool condition, const juce::String& message) {
            if (condition) return true;
            if (result.failure.isEmpty()) result.failure = message;
            return false;
        };
        std::vector<CapturedPluginObservation> observations;
        const auto refreshObservations = [&] {
            juce::String parseError;
            if (!readCapturedObservations(outputFile, observations, parseError)) {
                require(false, "protocol output decode failed: " + parseError);
                return false;
            }
            return true;
        };
        const auto waitForNonFinal = [&](const std::size_t count) {
            for (int attempt = 0; attempt < 500; ++attempt) {
                if (!refreshObservations()) return false;
                const auto nonFinal = static_cast<std::size_t>(
                    std::count_if(observations.begin(), observations.end(),
                                  [](const auto& observation) { return !observation.isFinal; }));
                if (nonFinal >= count) return true;
                std::this_thread::sleep_for(std::chrono::milliseconds(10));
            }
            return require(false, "timed out waiting for plugin state observation");
        };
        const auto currentObservation = [&](const std::size_t ordinal) {
            std::size_t seen = 0;
            for (const auto& observation : observations) {
                if (observation.isFinal) continue;
                if (seen++ == ordinal) return observation;
            }
            return CapturedPluginObservation{};
        };
        const auto commitSnapshot = [&](const TimelineSnapshotSpec& snapshot) {
            juce::String prepareError;
            if (timeline.loadSnapshot(snapshot, formats, 48'000.0, 32, prepareError, false) !=
                SnapshotLoadResult::prepared)
                return require(false, "snapshot prepare failed: " + prepareError);
            return require(send(projectionCommand(CommitTimelineSnapshotCommand{})),
                           "snapshot commit failed: " + sendFailure);
        };
        const auto activeRack = [&] { return timeline.deviceHandle(owner, "instrument:editor"); };

        if (!require(send(ephemeralCommand(OpenPluginEditorCommand{
                         "test-project", owner, "instrument:editor", std::nullopt})),
                     "opening the plugin editor failed: " + sendFailure))
            return;

        // Act: edit through the test plugin and project the observed state back.
        PluginRackTestPeer::setParameterNotifyingHost(*rack, 0, 0.8f);
        if (!waitForNonFinal(1)) return;
        const auto first = currentObservation(0);
        result.firstToken = first.editToken;
        if (!require(first.editToken > 0 && first.projectionRevision == 1 &&
                         first.state.stateFilePath.has_value() &&
                         !first.state.stateFilePath->isEmpty() &&
                         first.state.parameterValues.size() == 1 &&
                         std::abs(first.state.parameterValues[0] - 0.8f) < 0.0001f,
                     "first observation did not carry the edited state"))
            return;
        auto acknowledgedState = first.state;
        acknowledgedState.acknowledgedEditToken = first.editToken;
        if (!commitSnapshot(makeCandidate(2, acknowledgedState))) return;
        const auto afterAcknowledged = activeRack();
        result.acknowledgedReused =
            afterAcknowledged != nullptr && afterAcknowledged.get() == rack.get();
        const auto valuesAfterAcknowledged = rack->readParameterValues();
        result.acknowledgedKeptValues = rack->status().loadCount == 1 &&
                                        valuesAfterAcknowledged.size() == 1 &&
                                        std::abs(valuesAfterAcknowledged[0] - 0.8f) < 0.0001f;

        // Act: a second edit advances latestEditToken past the acknowledged token.
        PluginRackTestPeer::setParameterNotifyingHost(*rack, 0, 0.6f);
        if (!waitForNonFinal(2)) return;
        result.secondToken = currentObservation(1).editToken;
        if (!require(result.secondToken > result.firstToken,
                     "second observation did not advance the edit token"))
            return;
        if (!commitSnapshot(makeCandidate(3, acknowledgedState))) return;
        const auto afterStaleAck = activeRack();
        const auto valuesAfterStaleAck = rack->readParameterValues();
        result.staleAckKeptValues = afterStaleAck != nullptr && afterStaleAck.get() == rack.get() &&
                                    rack->status().loadCount == 1 &&
                                    valuesAfterStaleAck.size() == 1 &&
                                    std::abs(valuesAfterStaleAck[0] - 0.6f) < 0.0001f;

        // Act: an API parameter projection with the same state file applies only the parameter.
        auto apiState = first.state;
        apiState.acknowledgedEditToken.reset();
        apiState.parameterValues = {0.3f};
        if (!commitSnapshot(makeCandidate(4, apiState))) return;
        const auto afterApi = activeRack();
        const auto valuesAfterApi = rack->readParameterValues();
        result.apiParameterUpdateReused =
            afterApi != nullptr && afterApi.get() == rack.get() && rack->status().loadCount == 1;
        result.apiAppliedValue =
            valuesAfterApi.size() == 1 && std::abs(valuesAfterApi[0] - 0.3f) < 0.0001f;
        if (!refreshObservations()) return;
        result.nonFinalObservationCount = static_cast<std::size_t>(
            std::count_if(observations.begin(), observations.end(),
                          [](const auto& observation) { return !observation.isFinal; }));
        result.ok = result.failure.isEmpty();
    };

    std::thread commands([&] {
        run();
        juce::MessageManager::callAsync(
            [] { juce::MessageManager::getInstance()->stopDispatchLoop(); });
    });
    juce::MessageManager::getInstance()->runDispatchLoop();
    commands.join();

    const auto editor = AudioCommandDispatcherTestPeer::trackPluginEditor(dispatcher);
    const auto editorOpen = editor != nullptr && editor->isOpen();
    if (editor != nullptr) (void)editor->close();
    protocolOutput.stop();
    capture.restore();

    // Assert
    ASSERT_TRUE(result.ok) << result.failure;
    EXPECT_TRUE(result.acknowledgedReused);
    EXPECT_TRUE(result.acknowledgedKeptValues);
    EXPECT_TRUE(result.staleAckKeptValues);
    EXPECT_TRUE(result.apiParameterUpdateReused);
    EXPECT_TRUE(result.apiAppliedValue);
    EXPECT_EQ(result.nonFinalObservationCount, 2u);
    EXPECT_TRUE(editorOpen);
}

}  // namespace riffra
