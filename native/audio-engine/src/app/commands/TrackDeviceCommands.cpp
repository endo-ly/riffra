#include <algorithm>
#include <chrono>
#include <climits>
#include <memory>
#include <string>

#include "app/AudioCommandDispatcher.h"
#include "plugins/PluginEditorHost.h"
#include "protocol/AudioProtocol.h"
#include "timeline/TimelineEngine.h"

namespace riffra {
namespace {

constexpr auto kPluginEditorWatchdogTimeout = std::chrono::seconds(30);
constexpr auto kPluginEditorQueueTimeout = std::chrono::seconds(8);

void failExpiredTrackDeviceCommand(const std::shared_ptr<CommandResponder>& pending,
                                   const juce::String& operation) {
    pending->fail("runtimeLifecycle", "Track Device command expired before execution.", operation);
}

}  // namespace

void AudioCommandDispatcher::handle(const SetInternalEffectPreviewParamsCommand& command,
                                    CommandResponder responder) {
    juce::String deviceError;
    if (context.timelineEngine.previewInternalEffectParams(command.owner, command.deviceId,
                                                           command.parameterValues, deviceError)) {
        responder.respond(DeviceAckSpec{});
        return;
    }
    responder.fail("trackDevice", deviceError, "track.device.nativePreview");
}

void AudioCommandDispatcher::handle(const PreviewDeviceParameterCommand& command,
                                    CommandResponder responder) {
    juce::String deviceError;
    if (context.timelineEngine.previewDeviceParameter(command.owner, command.deviceId,
                                                      static_cast<int>(command.parameterIndex),
                                                      command.value, deviceError)) {
        responder.respond(DeviceAckSpec{});
        return;
    }
    responder.fail("trackDevice", deviceError, "track.device.previewParameter");
}

void AudioCommandDispatcher::handle(const GetDeviceCommand& command, CommandResponder responder) {
    juce::String deviceError;
    std::optional<SidecarResponseSpec> result;
    switch (command.query) {
        case DeviceQuery::status:
            if (auto status = context.timelineEngine.deviceStatus(command.owner, command.deviceId,
                                                                  deviceError))
                result = std::move(*status);
            break;
        case DeviceQuery::parameters:
            if (auto parameters = context.timelineEngine.deviceParameterStatus(
                    command.owner, command.deviceId, deviceError))
                result = std::move(*parameters);
            break;
        case DeviceQuery::parameterText:
            if (auto value = context.timelineEngine.deviceParameterValueForText(
                    command.owner, command.deviceId, command.parameterId, command.display,
                    command.nearest, deviceError))
                result = std::move(*value);
            break;
        case DeviceQuery::parameterDisplay:
            if (auto value = context.timelineEngine.deviceParameterDisplayValue(
                    command.owner, command.deviceId, command.parameterIndex,
                    static_cast<float>(command.parameterValue), deviceError))
                result = std::move(*value);
            break;
        case DeviceQuery::programs:
            if (auto programs = context.timelineEngine.deviceProgramStatus(
                    command.owner, command.deviceId, deviceError))
                result = std::move(*programs);
            break;
        case DeviceQuery::pluginState:
            if (auto captured = context.timelineEngine.devicePersistedState(
                    command.owner, command.deviceId, deviceError))
                if (auto wireState = publishPluginState(captured->state, deviceError))
                    result = PluginStateResponseSpec{std::move(*wireState), captured->editToken};
            break;
    }
    if (result.has_value())
        responder.respond(*result);
    else
        responder.fail("trackDevice", deviceError, "track.device.inspect");
}

void AudioCommandDispatcher::handle(const OpenPluginEditorCommand& command,
                                    CommandResponder responder) {
    const auto pending = std::make_shared<CommandResponder>(std::move(responder));
    const auto submitted = context.runtimeLifecycle.submitWithQueueDeadline(
        [this, command, pending] {
            auto rack = context.timelineEngine.deviceHandle(command.owner, command.deviceId);
            if (rack == nullptr) {
                pending->fail("trackDevice", "Track Device was not found.",
                              "track.pluginEditor.open");
                return;
            }
            if (trackPluginEditor != nullptr) {
                trackPluginEditor->close();
                if (!trackPluginEditor->waitForClosingState(0)) {
                    pending->fail("trackDevice",
                                  "Stop automation read before opening another plugin editor.",
                                  "track.pluginEditor.open");
                    return;
                }
                releaseTrackPluginEditor();
            }
            pluginEditorOwner = command.owner;
            trackPluginEditorDeviceId = command.deviceId;
            const auto openRevision = context.timelineEngine.committedRevision();
            const std::weak_ptr<LivePluginRack> weakDevice = rack;
            trackPluginEditor = std::make_shared<PluginEditorHost>(
                rack,
                [this, command, weakDevice, openRevision](PluginStateObservation observation) {
                    const auto device = weakDevice.lock();
                    if (device == nullptr) return;
                    if (!observation.isFinal) {
                        const auto current =
                            context.timelineEngine.deviceHandle(command.owner, command.deviceId);
                        if (current == nullptr || current.get() != device.get()) return;
                    }
                    const auto current =
                        context.timelineEngine.deviceHandle(command.owner, command.deviceId);
                    const auto revision = current != nullptr && current.get() == device.get()
                                              ? context.timelineEngine.committedRevision()
                                              : openRevision;
                    writePluginStateObservation(true, command.projectId, command.owner, {},
                                                command.deviceId, revision, observation,
                                                "trackDevice", "track.pluginEditor.capture");
                });
            juce::String editorError;
            bool opened = false;
            try {
                opened = trackPluginEditor->open(editorError, command.windowAnchor);
            } catch (const std::exception& exception) {
                editorError = "Track VST3 editor opening raised an exception: " +
                              juce::String(exception.what());
            } catch (...) {
                editorError = "Track VST3 editor opening failed with an unknown exception.";
            }
            if (!opened) {
                releaseTrackPluginEditor();
                pending->fail("pluginEditor", editorError, "track.pluginEditor.open");
                return;
            }
            pending->respond(DeviceAckSpec{});
        },
        kPluginEditorWatchdogTimeout, kPluginEditorQueueTimeout,
        [pending] { failExpiredTrackDeviceCommand(pending, "track.pluginEditor.open"); });
    if (!submitted) {
        pending->fail("runtimeLifecycle", "The VST lifecycle executor is stopping.",
                      "track.pluginEditor.open");
    }
}

void AudioCommandDispatcher::handle(const ClosePluginEditorCommand& command,
                                    CommandResponder responder) {
    const auto pending = std::make_shared<CommandResponder>(std::move(responder));
    const auto timeout = std::chrono::milliseconds(static_cast<std::int64_t>(command.timeoutMs));
    const auto submitted = context.runtimeLifecycle.submitWithQueueDeadline(
        [this, pending, timeout] {
            if (trackPluginEditor != nullptr) {
                const auto deadline = std::chrono::steady_clock::now() + timeout;
                trackPluginEditor->close();
                const auto remaining = std::chrono::duration_cast<std::chrono::milliseconds>(
                    deadline - std::chrono::steady_clock::now());
                if (!trackPluginEditor->waitForClosingState(static_cast<int>(
                        std::clamp<std::int64_t>(remaining.count(), 0, INT_MAX)))) {
                    pending->fail("trackDevice", "The closing plugin state could not be captured.",
                                  "track.pluginEditor.close");
                    return;
                }
                releaseTrackPluginEditor();
            }
            pending->respond(DeviceAckSpec{});
        },
        kPluginEditorWatchdogTimeout, kPluginEditorQueueTimeout,
        [pending] { failExpiredTrackDeviceCommand(pending, "track.pluginEditor.close"); });
    if (!submitted) {
        pending->fail("runtimeLifecycle", "The VST lifecycle executor is stopping.",
                      "track.pluginEditor.close");
    }
}

}  // namespace riffra
