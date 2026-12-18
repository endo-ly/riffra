#pragma once

#include <JuceHeader.h>

#include <atomic>
#include <chrono>
#include <istream>
#include <memory>
#include <optional>

#include "AudioStatusBuilder.h"
#include "RuntimeLifecycleExecutor.h"
#include "contract/SidecarCommands.h"
#include "device/AudioDeviceController.h"
#include "pipeline/AudioRenderPipeline.h"
#include "protocol/CommandResponder.h"
#include "timeline/RealtimeCommand.h"

namespace riffra {

class MidiInputService;
class PluginEditorHost;
class ProtocolOutput;
class TimelineEngine;

/// Owns stdin command decoding and dispatches each typed command.
class AudioCommandDispatcher final {
public:
    struct Context {
        juce::AudioFormatManager& formatManager;
        TimelineEngine& timelineEngine;
        AudioRenderPipeline& pipeline;
        AudioDeviceController& deviceController;
        MidiInputService& midiInputs;
        RuntimeLifecycleExecutor& runtimeLifecycle;
        ProtocolOutput& protocolOutput;
    };

    explicit AudioCommandDispatcher(Context context);
    ~AudioCommandDispatcher();

    AudioCommandDispatcher(const AudioCommandDispatcher&) = delete;
    AudioCommandDispatcher& operator=(const AudioCommandDispatcher&) = delete;

    /// Reads and dispatches command lines until standard input closes.
    void run(std::istream& input);
    void dispatch(const SidecarRequestSpec& request, CommandResponder responder);
    /// Closes the editors owned by commands and clears the timeline operation
    /// flag. Lifecycle thread only.
    void closeRuntimeEditors();

private:
    /// Status reported by commands whose response is the full audio status.
    [[nodiscard]] AudioStatusSpec currentStatus() const;
    /// Rejects a command that must not overlap an Arrangement Graph lifecycle task.
    [[nodiscard]] bool rejectWhileTimelineBusy(CommandResponder& responder,
                                               const juce::String& message);
    /// Rejects Track Device commands while a conflicting Graph or VST lifecycle task is active.
    [[nodiscard]] bool rejectDeviceCommandWhileTimelineBusy(CommandResponder& responder);
    /// Fails the request unless the timeline accepted it. A full realtime
    /// command queue is reported as the retryable `realtimeQueueFull`.
    [[nodiscard]] static bool rejectUnlessAccepted(CommandResponder& responder,
                                                   RealtimeRequest request,
                                                   const juce::String& kind,
                                                   const juce::String& error,
                                                   const juce::String& operation);
    /// Fails the request when a realtime command could not be queued.
    [[nodiscard]] static bool rejectUnlessQueued(CommandResponder& responder, bool queued,
                                                 const juce::String& operation);
    [[nodiscard]] bool ensureSafeUnmute(MuteReason reason, CommandResponder& responder,
                                        const juce::String& operation);
    /// Writes captured plugin state for IPC transmission and returns its wire projection.
    [[nodiscard]] std::optional<PluginStateSpec> publishPluginState(const PluginStateData& state,
                                                                    juce::String& error) const;
    /// Closes the auditioned plug-in's editor and destroys the plug-in.
    /// Lifecycle thread only.
    void closePluginAudition();
    /// Closes the rig editor and destroys the playing rig. Lifecycle thread only.
    void closeRig();
    /// Closes the rig editor without waiting for its final state.
    /// Lifecycle thread only.
    void closeRigEditor();
    /// Closes the rig editor and waits for its closing state. Command thread
    /// only, and only while no lifecycle task runs.
    [[nodiscard]] bool closeRigEditorAndWait(std::chrono::milliseconds timeout,
                                             juce::String& error);
    /// Forgets the rig editor once it is closed. Lifecycle thread, or the
    /// command thread while the lifecycle executor is idle.
    void releaseRigEditor();
    /// Forgets the Track Device editor once it is closed. Lifecycle thread, or
    /// the command thread while the lifecycle executor is idle.
    void releaseTrackPluginEditor();

    void handle(const StatusCommand&, CommandResponder responder);
    void handle(const SetEmergencyMuteCommand& command, CommandResponder responder);
    void handle(const SetFeedbackProtectionCommand& command, CommandResponder responder);
    void handle(const SetEngineTransitionMuteCommand& command, CommandResponder responder);
    void handle(const PreviewMasterGainDbCommand& command, CommandResponder responder);
    void handle(const PrepareTimelineSnapshotCommand& command, CommandResponder responder);
    void handle(const CommitTimelineSnapshotCommand&, CommandResponder responder);
    void handle(const DiscardTimelineSnapshotCommand&, CommandResponder responder);
    void handle(const WaitForTimelineIdleCommand& command, CommandResponder responder);
    void handle(const TransportCommand& command, CommandResponder responder);
    void handle(const SetMidiListeningCommand& command, CommandResponder responder);
    void handle(const SetLiveMidiTargetCommand& command, CommandResponder responder);
    void handle(const SendTrackMidiCommand& command, CommandResponder responder);
    void handle(const PanicTrackMidiCommand& command, CommandResponder responder);
    void handle(const SetSendLevelCommand& command, CommandResponder responder);
    void handle(const PreviewAutomationValueCommand& command, CommandResponder responder);
    void handle(const SetChannelMixCommand& command, CommandResponder responder);
    void handle(const SetDeviceBypassedCommand& command, CommandResponder responder);
    void handle(const SetInternalEffectPreviewParamsCommand& command, CommandResponder responder);
    void handle(const SetDeviceParameterCommand& command, CommandResponder responder);
    void handle(const GetDeviceCommand& command, CommandResponder responder);
    void handle(const SetPluginStateCommand& command, CommandResponder responder);
    void handle(const SetDeviceProgramCommand& command, CommandResponder responder);
    void handle(const OpenPluginEditorCommand& command, CommandResponder responder);
    void handle(const ClosePluginEditorCommand& command, CommandResponder responder);
    void handle(const PreviewSampleCommand& command, CommandResponder responder);
    void handle(const PreviewInstrumentCommand& command, CommandResponder responder);
    void handle(const StopPreviewCommand&, CommandResponder responder);
    void handle(const StopInstrumentPreviewCommand&, CommandResponder responder);
    void handle(const OpenPluginAuditionCommand& command, CommandResponder responder);
    /// Shows the editor of the plug-in at `path`, loading it unless it is
    /// already the auditioned one. Lifecycle thread only.
    [[nodiscard]] bool openPluginAudition(const juce::String& path,
                                          std::optional<EditorWindowAnchorSpec> windowAnchor,
                                          juce::String& error);
    void handle(const OpenRigCommand& command, CommandResponder responder);
    void handle(const CloseRigCommand&, CommandResponder responder);
    void handle(const OpenRigEditorCommand& command, CommandResponder responder);
    void handle(const CloseRigEditorCommand& command, CommandResponder responder);
    /// Publishes a new rig projection. Lifecycle thread only.
    [[nodiscard]] bool openRig(const RigProjectionSpec& projection, juce::String& error);
    void handle(const StartTakeComparisonCommand& command, CommandResponder responder);
    void handle(const SwitchTakeComparisonVariantCommand& command, CommandResponder responder);
    void handle(const StopTakeComparisonCommand&, CommandResponder responder);
    void handle(const RecoverAudioDeviceCommand&, CommandResponder responder);
    void handle(const SetAudioDriverCommand& command, CommandResponder responder);
    void handle(const StartArrangeRecordingCommand& command, CommandResponder responder);
    void handle(const StopArrangeRecordingCommand&, CommandResponder responder);

    Context context;
    std::shared_ptr<PluginEditorHost> trackPluginEditor;
    EffectOwnerSpec pluginEditorOwner;
    juce::String trackPluginEditorDeviceId;
    /// Whether `trackPluginEditor` exists, readable from the command thread
    /// while a lifecycle task owns the editor.
    std::atomic<bool> trackPluginEditorOpen{false};
    std::shared_ptr<PluginEditorHost> auditionEditor;
    std::shared_ptr<PluginEditorHost> rigEditor;
    std::shared_ptr<PluginRack> rigEditorRack;
    /// Whether `rigEditor` exists, readable from the command thread while a
    /// lifecycle task owns the editor.
    std::atomic<bool> rigEditorOpen{false};
    juce::AudioBuffer<float> comparisonRaw;
    juce::AudioBuffer<float> comparisonProcessed;
    std::atomic<bool> timelineOperationRunning{false};

    friend class AudioCommandDispatcherTestPeer;
};

}  // namespace riffra
