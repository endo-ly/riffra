#pragma once

#include <JuceHeader.h>

#include <atomic>
#include <chrono>
#include <cstdint>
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
class OutputTap;
class OutputTapPublisher;
class PluginEditorHost;
class ProtocolOutput;
class TimelineEngine;
class LivePluginRack;
struct PluginStateObservation;

/// Owns stdin command decoding and dispatches each typed command into its lane.
class AudioCommandDispatcher final {
public:
    struct Context {
        juce::AudioFormatManager& formatManager;
        TimelineEngine& timelineEngine;
        AudioRenderPipeline& pipeline;
        OutputTap& outputTap;
        OutputTapPublisher& outputTapPublisher;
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
    /// Closes the editors owned by commands. Lifecycle lane only.
    void closeRuntimeEditors();

private:
    /// Status reported by commands whose response is the full audio status.
    [[nodiscard]] AudioStatusSpec currentStatus() const;
    [[nodiscard]] static bool rejectUnlessAccepted(CommandResponder& responder,
                                                   RealtimeRequest request,
                                                   const juce::String& kind,
                                                   const juce::String& error,
                                                   const juce::String& operation);
    [[nodiscard]] static bool rejectUnlessQueued(CommandResponder& responder, bool queued,
                                                 const juce::String& operation);
    [[nodiscard]] bool ensureSafeUnmute(MuteReason reason, CommandResponder& responder,
                                        const juce::String& operation);
    [[nodiscard]] std::optional<PluginStateSpec> publishPluginState(const PluginStateData& state,
                                                                    juce::String& error) const;
    /// Writes one editor observation event or its capture fault.
    void writePluginStateObservation(bool timeline, const juce::String& projectId,
                                     const EffectOwnerSpec& owner, const juce::String& rigId,
                                     const juce::String& deviceId, std::uint64_t projectionRevision,
                                     const PluginStateObservation& observation,
                                     const juce::String& faultKind,
                                     const juce::String& faultOperation);
    /// Closes the auditioned editor and destroys its rack. Lifecycle lane only.
    void closePluginAudition();
    /// Closes the rig editor and destroys the playing rig. Lifecycle lane only.
    void closeRig();
    /// Closes the rig editor without capturing its state. Lifecycle lane only.
    void closeRigEditor();
    /// Closes the rig editor and waits for its closing state. Lifecycle lane only.
    [[nodiscard]] bool closeRigEditorAndWait(std::chrono::milliseconds timeout,
                                             juce::String& error);
    /// Drops the closed rig editor handle. Lifecycle lane only.
    void releaseRigEditor();
    /// Drops the closed track editor handle. Lifecycle lane only.
    void releaseTrackPluginEditor();

    void handleProjection(const ProjectionCommandSpec& command, CommandResponder responder);
    void handleEphemeral(const EphemeralCommandSpec& command, CommandResponder responder);
    void handleQuery(const QueryCommandSpec& command, CommandResponder responder);
    void handleLifecycle(const LifecycleCommandSpec& command, CommandResponder responder);

    void handle(const StatusCommand&, CommandResponder responder);
    void handle(const SetEmergencyMuteCommand& command, CommandResponder responder);
    void handle(const SetFeedbackProtectionCommand& command, CommandResponder responder);
    void handle(const ResetOutputOverloadCommand&, CommandResponder responder);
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
    void handle(const PreviewSendLevelCommand& command, CommandResponder responder);
    void handle(const PreviewAutomationValueCommand& command, CommandResponder responder);
    void handle(const PreviewChannelMixCommand& command, CommandResponder responder);
    void handle(const SetInternalEffectPreviewParamsCommand& command, CommandResponder responder);
    void handle(const PreviewDeviceParameterCommand& command, CommandResponder responder);
    void handle(const GetDeviceCommand& command, CommandResponder responder);
    void handle(const OpenPluginEditorCommand& command, CommandResponder responder);
    void handle(const ClosePluginEditorCommand& command, CommandResponder responder);
    void handle(const PreviewSampleCommand& command, CommandResponder responder);
    void handle(const PreviewInstrumentCommand& command, CommandResponder responder);
    void handle(const StopPreviewCommand&, CommandResponder responder);
    void handle(const StopInstrumentPreviewCommand&, CommandResponder responder);
    void handle(const OpenPluginAuditionCommand& command, CommandResponder responder);
    /// Builds and opens the auditioned rack and editor. Lifecycle lane only.
    [[nodiscard]] bool openPluginAudition(const juce::String& path,
                                          std::optional<EditorWindowAnchorSpec> windowAnchor,
                                          juce::String& error);
    void handle(const OpenRigCommand& command, CommandResponder responder);
    void handle(const CloseRigCommand&, CommandResponder responder);
    void handle(const OpenRigEditorCommand& command, CommandResponder responder);
    void handle(const CloseRigEditorCommand& command, CommandResponder responder);
    /// Publishes a rig projection. Lifecycle lane only.
    [[nodiscard]] bool openRig(const RigProjectionSpec& projection, juce::String& error);
    void handle(const StartTakeComparisonCommand& command, CommandResponder responder);
    void handle(const SwitchTakeComparisonVariantCommand& command, CommandResponder responder);
    void handle(const StopTakeComparisonCommand&, CommandResponder responder);
    void handle(const RecoverAudioDeviceCommand&, CommandResponder responder);
    void handle(const SetAudioDriverCommand& command, CommandResponder responder);
    void handle(const StartArrangeRecordingCommand& command, CommandResponder responder);
    void handle(const StopArrangeRecordingCommand&, CommandResponder responder);
    void handle(const OpenOutputTapCommand& command, CommandResponder responder);
    void handle(const CloseOutputTapCommand&, CommandResponder responder);

    Context context;
    std::shared_ptr<PluginEditorHost> trackPluginEditor;
    EffectOwnerSpec pluginEditorOwner;
    juce::String trackPluginEditorDeviceId;
    std::shared_ptr<PluginEditorHost> auditionEditor;
    std::shared_ptr<PluginEditorHost> rigEditor;
    std::shared_ptr<LivePluginRack> rigEditorRack;
    juce::String rigEditorDeviceId;
    juce::AudioBuffer<float> comparisonRaw;
    juce::AudioBuffer<float> comparisonProcessed;

    friend class AudioCommandDispatcherTestPeer;
};

}  // namespace riffra
