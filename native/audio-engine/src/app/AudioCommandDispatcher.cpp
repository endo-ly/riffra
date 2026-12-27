#include "AudioCommandDispatcher.h"

#include <chrono>
#include <optional>
#include <string>
#include <utility>
#include <variant>

#include "OutputTapPublisher.h"
#include "device/MidiInputService.h"
#include "device/OutputTap.h"
#include "plugins/PluginEditorHost.h"
#include "protocol/AudioProtocol.h"
#include "timeline/TimelineEngine.h"

namespace riffra {
namespace {

constexpr auto kSafetyMutePanicApplyTimeout = std::chrono::milliseconds(500);

}  // namespace

AudioCommandDispatcher::AudioCommandDispatcher(Context context) : context(context) {
    context.pipeline.recording().setStopCompletion(
        [this](const bool completed, const juce::String& error) {
            if (!completed)
                this->context.protocolOutput.writeEvent(
                    FaultSpec{{"recording", error, "recording.stop", {}}});
            this->context.protocolOutput.writeEvent(currentStatus());
        });
}

AudioCommandDispatcher::~AudioCommandDispatcher() {
    context.pipeline.recording().setStopCompletion({});
}

void AudioCommandDispatcher::closeRuntimeEditors() {
    if (trackPluginEditor != nullptr) {
        trackPluginEditor->close();
        releaseTrackPluginEditor();
    }
    closePluginAudition();
    closeRig();
}

void AudioCommandDispatcher::releaseTrackPluginEditor() {
    trackPluginEditor.reset();
    pluginEditorOwner = {};
    trackPluginEditorDeviceId.clear();
}

void AudioCommandDispatcher::run(std::istream& input) {
    std::string line;
    while (std::getline(input, line)) {
        const auto envelope = juce::JSON::parse(juce::String::fromUTF8(line.c_str()));
        SidecarRequestSpec request;
        juce::String error;
        const auto respond = [this](const juce::var& reply) {
            context.protocolOutput.writeEnvelope(reply);
        };
        if (!decodeSidecarRequest(envelope, request, error)) {
            if (const auto requestId = readSidecarRequestId(envelope))
                CommandResponder(*requestId, respond)
                    .fail("invalidCommand", error, "sidecar.decode");
            else
                context.protocolOutput.writeEvent(
                    FaultSpec{{"protocol", error, "sidecar.decode", {}}});
            continue;
        }
        dispatch(request, CommandResponder(request.requestId, respond));
    }
}

void AudioCommandDispatcher::dispatch(const SidecarRequestSpec& request,
                                      CommandResponder responder) {
    std::visit(
        [this, &responder](const auto& lane) {
            using Lane = std::decay_t<decltype(lane)>;
            if constexpr (std::is_same_v<Lane, ProjectionCommandSpec>)
                handleProjection(lane, std::move(responder));
            else if constexpr (std::is_same_v<Lane, EphemeralCommandSpec>)
                handleEphemeral(lane, std::move(responder));
            else if constexpr (std::is_same_v<Lane, QueryCommandSpec>)
                handleQuery(lane, std::move(responder));
            else
                handleLifecycle(lane, std::move(responder));
        },
        request.command);
}

void AudioCommandDispatcher::handleProjection(const ProjectionCommandSpec& command,
                                              CommandResponder responder) {
    std::visit([this, &responder](const auto& item) { handle(item, std::move(responder)); },
               command);
}

void AudioCommandDispatcher::handleEphemeral(const EphemeralCommandSpec& command,
                                             CommandResponder responder) {
    std::visit([this, &responder](const auto& item) { handle(item, std::move(responder)); },
               command);
}

void AudioCommandDispatcher::handleQuery(const QueryCommandSpec& command,
                                         CommandResponder responder) {
    std::visit([this, &responder](const auto& item) { handle(item, std::move(responder)); },
               command);
}

void AudioCommandDispatcher::handleLifecycle(const LifecycleCommandSpec& command,
                                             CommandResponder responder) {
    std::visit([this, &responder](const auto& item) { handle(item, std::move(responder)); },
               command);
}

std::optional<PluginStateSpec> AudioCommandDispatcher::publishPluginState(
    const PluginStateData& state, juce::String& error) const {
    PluginStateSpec output;
    if (!context.protocolOutput.publishPluginState(state, output, error)) return std::nullopt;
    return output;
}

void AudioCommandDispatcher::writePluginStateObservation(
    const bool timeline, const juce::String& projectId, const EffectOwnerSpec& owner,
    const juce::String& rigId, const juce::String& deviceId, const std::uint64_t projectionRevision,
    const PluginStateObservation& observation, const juce::String& faultKind,
    const juce::String& faultOperation) {
    juce::String failure = observation.error;
    auto wireState = observation.state.has_value() ? publishPluginState(*observation.state, failure)
                                                   : std::nullopt;
    if (!wireState.has_value()) {
        context.protocolOutput.writeEvent(FaultSpec{{faultKind, failure, faultOperation, {}}});
        return;
    }
    PluginStateObservedSpec observed;
    observed.timeline = timeline;
    if (timeline) {
        observed.projectId = projectId;
        observed.owner = owner;
    } else {
        observed.rigId = rigId;
    }
    observed.deviceId = deviceId;
    observed.projectionRevision = projectionRevision;
    observed.editToken = observation.editToken;
    observed.state = std::move(*wireState);
    observed.isFinal = observation.isFinal;
    if (observation.isFinal && observation.sourcePluginPath.isNotEmpty())
        observed.sourcePluginPath = observation.sourcePluginPath;
    context.protocolOutput.writePluginStateObserved(observed);
}

AudioStatusSpec AudioCommandDispatcher::currentStatus() const {
    return AudioStatusBuilder::currentStatus(context.deviceController.manager(), context.pipeline,
                                             context.outputTap, context.midiInputs.monitor(),
                                             context.timelineEngine);
}

bool AudioCommandDispatcher::rejectUnlessAccepted(CommandResponder& responder,
                                                  const RealtimeRequest request,
                                                  const juce::String& kind,
                                                  const juce::String& error,
                                                  const juce::String& operation) {
    switch (request) {
        case RealtimeRequest::accepted:
            return false;
        case RealtimeRequest::rejected:
            responder.fail(kind, error, operation);
            return true;
        case RealtimeRequest::queueFull:
            responder.fail("realtimeQueueFull", error, operation);
            return true;
    }
    return true;
}

bool AudioCommandDispatcher::rejectUnlessQueued(CommandResponder& responder, const bool queued,
                                                const juce::String& operation) {
    if (queued) return false;
    responder.fail("realtimeQueueFull", "The realtime command queue is full.", operation);
    return true;
}

void AudioCommandDispatcher::handle(const StatusCommand&, CommandResponder responder) {
    responder.respond(currentStatus());
}

bool AudioCommandDispatcher::ensureSafeUnmute(MuteReason reason, CommandResponder& responder,
                                              const juce::String& operation) {
    if (!context.pipeline.hasMuteReason(reason)) return true;
    const auto panic = context.timelineEngine.panicAllInstrumentTracks();
    if (rejectUnlessQueued(responder, panic.has_value(), operation)) return false;
    if (!context.timelineEngine.waitForCommandApplied(*panic, kSafetyMutePanicApplyTimeout)) {
        responder.fail("timeout", "The panic command was not applied; the mute remains on.",
                       operation);
        return false;
    }
    return true;
}

void AudioCommandDispatcher::handle(const SetEmergencyMuteCommand& command,
                                    CommandResponder responder) {
    if (command.muted) {
        context.pipeline.setUserEmergencyMute(true);
        (void)context.timelineEngine.panicAllInstrumentTracks();
    } else if (!ensureSafeUnmute(MuteReason::UserEmergency, responder, "audio.emergencyMute")) {
        return;
    }
    if (!command.muted) context.pipeline.setUserEmergencyMute(false);
    responder.respond(currentStatus());
}

void AudioCommandDispatcher::handle(const SetFeedbackProtectionCommand& command,
                                    CommandResponder responder) {
    if (command.active) {
        context.pipeline.setFeedbackProtection(true);
        (void)context.timelineEngine.panicAllInstrumentTracks();
    } else if (!ensureSafeUnmute(MuteReason::FeedbackProtection, responder,
                                 "audio.feedbackProtection")) {
        return;
    }
    if (!command.active) context.pipeline.setFeedbackProtection(false);
    responder.respond(currentStatus());
}

void AudioCommandDispatcher::handle(const ResetOutputOverloadCommand&, CommandResponder responder) {
    // Without this mute the audio thread still processes the devices, so there is nothing to reset.
    if (context.pipeline.hasMuteReason(MuteReason::OutputOverload)) {
        if (!ensureSafeUnmute(MuteReason::OutputOverload, responder, "audio.outputOverload"))
            return;
        if (!juce::MessageManager::callSync([this] {
                context.timelineEngine.resetPluginDevices();
                context.pipeline.rig().resetDevices();
                context.pipeline.audition().resetDevice();
            })) {
            responder.fail("audio.resetUnavailable",
                           "The audio devices could not be reset; the mute remains on.",
                           "audio.outputOverload");
            return;
        }
        context.pipeline.clearOutputOverload();
    }
    responder.respond(currentStatus());
}

void AudioCommandDispatcher::handle(const SetEngineTransitionMuteCommand& command,
                                    CommandResponder responder) {
    if (command.active) {
        context.pipeline.setEngineTransitionMute(true);
        (void)context.timelineEngine.panicAllInstrumentTracks();
    } else if (!ensureSafeUnmute(MuteReason::EngineTransition, responder,
                                 "audio.engineTransitionMute")) {
        return;
    }
    if (!command.active) context.pipeline.setEngineTransitionMute(false);
    responder.respond(currentStatus());
}

void AudioCommandDispatcher::handle(const PreviewMasterGainDbCommand& command,
                                    CommandResponder responder) {
    context.pipeline.setMasterGainDb(static_cast<float>(command.gainDb));
    responder.respond(currentStatus());
}

void AudioCommandDispatcher::handle(const TransportCommand& command, CommandResponder responder) {
    auto& timeline = context.timelineEngine;
    if (command.kind == TransportCommandKind::pause) {
        constexpr auto kTransportApplyTimeout = std::chrono::milliseconds(500);
        const auto rejectDuringRecording = [&responder]() {
            responder.fail("timeline.recordingActive",
                           "Transport cannot be paused during Arrange recording.",
                           "timeline.transport");
        };
        if (timeline.status().frame.recordingPhase != RecordingPhase::idle) {
            rejectDuringRecording();
            return;
        }
        const auto sequence = timeline.pause();
        if (!sequence.has_value()) {
            if (timeline.status().frame.recordingPhase != RecordingPhase::idle)
                rejectDuringRecording();
            else
                responder.fail("realtimeQueueFull", "The realtime command queue is full.",
                               "timeline.transport");
            return;
        }
        if (!timeline.waitForCommandApplied(*sequence, kTransportApplyTimeout)) {
            responder.fail("timeout", "The audio thread did not apply the pause command in time.",
                           "timeline.transport");
            return;
        }
        if (timeline.status().frame.recordingPhase != RecordingPhase::idle) {
            rejectDuringRecording();
            return;
        }
        responder.respond(TransportAcceptedSpec{*sequence});
        return;
    }
    const auto accepted = [&]() -> std::optional<std::uint64_t> {
        switch (command.kind) {
            case TransportCommandKind::play:
                return timeline.play();
            case TransportCommandKind::pause:
                return std::nullopt;
            case TransportCommandKind::setStarting:
                return timeline.startPreparing();
            case TransportCommandKind::stop:
                return timeline.stop();
            case TransportCommandKind::seek:
                return timeline.seekToTick(command.tick);
        }
        return std::nullopt;
    }();
    if (rejectUnlessQueued(responder, accepted.has_value(), "timeline.transport")) return;
    responder.respond(TransportAcceptedSpec{*accepted});
}

void AudioCommandDispatcher::handle(const OpenOutputTapCommand& command,
                                    CommandResponder responder) {
    context.outputTapPublisher.open(command.silenceDevice, command.listenerGeneration);
    responder.respond(currentStatus());
}

void AudioCommandDispatcher::handle(const CloseOutputTapCommand&, CommandResponder responder) {
    context.outputTapPublisher.close();
    responder.respond(currentStatus());
}

}  // namespace riffra
