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

constexpr auto kTrackDeviceWatchdogTimeout = std::chrono::seconds(10);
// Sample-based instruments load their sounds before setState returns.
constexpr auto kPluginStateRestoreWatchdogTimeout = std::chrono::seconds(120);
// Queue budgets stay below the matching Rust-side response deadlines.
constexpr auto kTrackDeviceQueueTimeout = std::chrono::seconds(8);
constexpr auto kDeviceBypassQueueTimeout = std::chrono::seconds(2);
constexpr auto kPluginEditorWatchdogTimeout = std::chrono::seconds(30);
constexpr auto kPluginEditorQueueTimeout = std::chrono::seconds(8);

void failExpiredTrackDeviceCommand(const std::shared_ptr<CommandResponder>& pending,
                                   const juce::String& operation) {
    pending->fail("runtimeLifecycle", "Track Device command expired before execution.", operation);
}

}  // namespace

void AudioCommandDispatcher::handle(const SetDeviceBypassedCommand& command,
                                    CommandResponder responder) {
    if (rejectDeviceCommandWhileTimelineBusy(responder)) return;
    const auto pending = std::make_shared<CommandResponder>(std::move(responder));

    const auto submitted = context.runtimeLifecycle.submitWithQueueDeadline(
        [this, command, pending] {
            juce::String deviceError;
            const auto changed = context.timelineEngine.setDeviceBypassed(
                command.owner, command.deviceId, command.bypassed, deviceError);

            if (changed)
                pending->respond(DeviceAckSpec{});
            else
                pending->fail("trackDevice", deviceError, "track.device.bypass");
        },
        kTrackDeviceWatchdogTimeout, kDeviceBypassQueueTimeout,
        [pending] { failExpiredTrackDeviceCommand(pending, "track.device.bypass"); });
    if (!submitted) {
        pending->fail("runtimeLifecycle", "The VST lifecycle executor is stopping.",
                      "track.device.bypass");
    }
}

void AudioCommandDispatcher::handle(const SetInternalEffectPreviewParamsCommand& command,
                                    CommandResponder responder) {
    if (rejectDeviceCommandWhileTimelineBusy(responder)) return;
    const auto pending = std::make_shared<CommandResponder>(std::move(responder));

    const auto submitted = context.runtimeLifecycle.submitControl(
        [this, command, pending] {
            juce::String deviceError;
            const auto changed = context.timelineEngine.previewInternalEffectParams(
                command.owner, command.deviceId, command.parameterValues, deviceError);

            if (changed)
                pending->respond(DeviceAckSpec{});
            else
                pending->fail("trackDevice", deviceError, "track.device.nativePreview");
        },
        kTrackDeviceWatchdogTimeout, kDeviceBypassQueueTimeout,
        [pending] { failExpiredTrackDeviceCommand(pending, "track.device.nativePreview"); });
    if (!submitted) {
        pending->fail("runtimeLifecycle", "The VST lifecycle executor is stopping.",
                      "track.device.nativePreview");
    }
}

void AudioCommandDispatcher::handle(const SetDeviceParameterCommand& command,
                                    CommandResponder responder) {
    if (rejectDeviceCommandWhileTimelineBusy(responder)) return;
    const auto pending = std::make_shared<CommandResponder>(std::move(responder));

    const auto submitted = context.runtimeLifecycle.submitControl(
        [this, command, pending] {
            juce::String deviceError;
            const auto changed = context.timelineEngine.setDeviceParameter(
                command.owner, command.deviceId, static_cast<int>(command.parameterIndex),
                command.value, deviceError, command.display, command.nearest);

            if (changed)
                pending->respond(DeviceAckSpec{});
            else
                pending->fail("trackDevice", deviceError, "track.device.parameter");
        },
        kTrackDeviceWatchdogTimeout, kTrackDeviceQueueTimeout,
        [pending] { failExpiredTrackDeviceCommand(pending, "track.device.parameter"); });
    if (!submitted) {
        pending->fail("runtimeLifecycle", "The VST lifecycle executor is stopping.",
                      "track.device.parameter");
    }
}

void AudioCommandDispatcher::handle(const GetDeviceCommand& command, CommandResponder responder) {
    if (rejectDeviceCommandWhileTimelineBusy(responder)) return;
    const auto pending = std::make_shared<CommandResponder>(std::move(responder));

    const auto submitted = context.runtimeLifecycle.submitControl(
        [this, command, pending] {
            juce::String deviceError;
            std::optional<SidecarResponseSpec> result;
            switch (command.query) {
                case DeviceQuery::status:
                    if (auto status = context.timelineEngine.deviceStatus(
                            command.owner, command.deviceId, deviceError))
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
                            deviceError))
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
                    if (auto state = context.timelineEngine.devicePersistedState(
                            command.owner, command.deviceId, deviceError)) {
                        PluginStateSpec wireState;
                        if (context.protocolOutput.publishPluginState(*state, wireState,
                                                                      deviceError))
                            result = PluginStateResponseSpec{std::move(wireState)};
                    }
                    break;
            }

            if (result.has_value())
                pending->respond(*result);
            else
                pending->fail("trackDevice", deviceError, "track.device.inspect");
        },
        kTrackDeviceWatchdogTimeout, kTrackDeviceQueueTimeout,
        [pending] { failExpiredTrackDeviceCommand(pending, "track.device.inspect"); });
    if (!submitted) {
        pending->fail("runtimeLifecycle", "The VST lifecycle executor is stopping.",
                      "track.device.inspect");
    }
}

void AudioCommandDispatcher::handle(const SetPluginStateCommand& command,
                                    CommandResponder responder) {
    if (rejectDeviceCommandWhileTimelineBusy(responder)) return;
    const auto pending = std::make_shared<CommandResponder>(std::move(responder));

    const auto submitted = context.runtimeLifecycle.submitControl(
        [this, command, pending] {
            juce::String deviceError;
            const auto changed = context.timelineEngine.setDevicePersistedState(
                command.owner, command.deviceId, command.state, deviceError);

            if (changed)
                pending->respond(DeviceAckSpec{});
            else
                pending->fail("trackDevice", deviceError, "track.device.setPluginState");
        },
        kPluginStateRestoreWatchdogTimeout, kTrackDeviceQueueTimeout,
        [pending] { failExpiredTrackDeviceCommand(pending, "track.device.setPluginState"); });
    if (!submitted) {
        pending->fail("runtimeLifecycle", "The VST lifecycle executor is stopping.",
                      "track.device.setPluginState");
    }
}

void AudioCommandDispatcher::handle(const SetDeviceProgramCommand& command,
                                    CommandResponder responder) {
    if (rejectDeviceCommandWhileTimelineBusy(responder)) return;
    const auto pending = std::make_shared<CommandResponder>(std::move(responder));

    const auto submitted = context.runtimeLifecycle.submitControl(
        [this, command, pending] {
            juce::String deviceError;
            const auto changed = context.timelineEngine.setDeviceProgram(
                command.owner, command.deviceId, static_cast<int>(command.programIndex),
                deviceError);
            const auto state = changed ? context.timelineEngine.devicePersistedState(
                                             command.owner, command.deviceId, deviceError)
                                       : std::nullopt;

            if (state.has_value()) {
                PluginStateSpec wireState;
                if (context.protocolOutput.publishPluginState(*state, wireState, deviceError))
                    pending->respond(DeviceProgramChangedSpec{std::move(wireState)});
                else
                    pending->fail("trackDevice", deviceError, "track.device.setProgram");
            } else
                pending->fail("trackDevice", deviceError, "track.device.setProgram");
        },
        kTrackDeviceWatchdogTimeout, kTrackDeviceQueueTimeout,
        [pending] { failExpiredTrackDeviceCommand(pending, "track.device.setProgram"); });
    if (!submitted) {
        pending->fail("runtimeLifecycle", "The VST lifecycle executor is stopping.",
                      "track.device.setProgram");
    }
}

void AudioCommandDispatcher::handle(const OpenPluginEditorCommand& command,
                                    CommandResponder responder) {
    if (rejectDeviceCommandWhileTimelineBusy(responder)) return;
    const auto pending = std::make_shared<CommandResponder>(std::move(responder));

    const auto submitted = context.runtimeLifecycle.submitWithQueueDeadline(
        [this, command, pending] {
            auto deviceOwner = context.timelineEngine.deviceHandle(command.owner, command.deviceId);
            auto* device = deviceOwner.get();
            if (device == nullptr) {
                pending->fail("trackDevice", "Track Device was not found.",
                              "track.pluginEditor.open");
                return;
            }
            const auto sourcePluginPath = device->status().path;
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
            const std::weak_ptr<PluginRack> weakDevice = deviceOwner;
            trackPluginEditor = std::make_shared<PluginEditorHost>(
                std::move(deviceOwner),
                [this, command, weakDevice] {
                    const auto stateKey =
                        "track-state:" + (command.projectId + ":" + command.deviceId).toStdString();
                    // State events are best-effort latest-value updates. Capacity
                    // drops and shutdown must never become unbounded control errors.
                    (void)context.runtimeLifecycle.submitState(
                        stateKey,
                        [this, command, weakDevice] {
                            const auto device = weakDevice.lock();
                            if (device == nullptr || context.timelineEngine.deviceHandle(
                                                         command.owner, command.deviceId) != device)
                                return;
                            juce::String error;
                            const auto state = context.timelineEngine.devicePersistedState(
                                command.owner, command.deviceId, error);
                            if (!state.has_value()) {
                                context.protocolOutput.writeEvent(FaultSpec{
                                    {"trackDevice", error, "track.pluginEditor.capture", {}}});
                                return;
                            }
                            PluginStateSpec wireState;
                            if (!context.protocolOutput.publishPluginState(*state, wireState,
                                                                           error)) {
                                context.protocolOutput.writeEvent(FaultSpec{
                                    {"trackDevice", error, "track.pluginEditor.capture", {}}});
                                return;
                            }
                            context.protocolOutput.writeEvent(PluginStateChangedSpec{
                                command.projectId, command.owner, command.deviceId,
                                std::move(wireState), context.timelineEngine.committedRevision()});
                        },
                        kTrackDeviceWatchdogTimeout, RuntimeLifecycleExecutor::TaskThread::control);
                },
                [this, command, sourcePluginPath](const std::optional<PluginStateData>& state,
                                                  const juce::String& error) {
                    // The closing state bypasses the best-effort state lane: once the editor is
                    // gone, a dropped or skipped update would never be captured again.
                    if (!state.has_value()) {
                        context.protocolOutput.writeEvent(
                            FaultSpec{{"trackDevice", error, "track.pluginEditor.capture", {}}});
                        return;
                    }
                    PluginStateSpec wireState;
                    juce::String publishError;
                    if (!context.protocolOutput.publishPluginState(*state, wireState,
                                                                   publishError)) {
                        context.protocolOutput.writeEvent(FaultSpec{
                            {"trackDevice", publishError, "track.pluginEditor.capture", {}}});
                        return;
                    }
                    context.protocolOutput.writeClosingPluginState(PluginStateChangedSpec{
                        command.projectId, command.owner, command.deviceId, std::move(wireState),
                        context.timelineEngine.committedRevision(), true, sourcePluginPath});
                },
                [this, command, weakDevice](const int parameterIndex, const float value) {
                    const auto stateKey =
                        "track-parameter:" +
                        (command.projectId + ":" + command.deviceId).toStdString() + ":" +
                        std::to_string(parameterIndex);
                    // State events are best-effort latest-value updates. Capacity
                    // drops and shutdown must never become unbounded control errors.
                    (void)context.runtimeLifecycle.submitState(
                        stateKey,
                        [this, command, parameterIndex, value, weakDevice] {
                            const auto device = weakDevice.lock();
                            if (device == nullptr || context.timelineEngine.deviceHandle(
                                                         command.owner, command.deviceId) != device)
                                return;
                            context.protocolOutput.writeEvent(PluginParameterChangedSpec{
                                command.projectId, command.owner, command.deviceId,
                                static_cast<std::uint32_t>(parameterIndex), value});
                        },
                        kTrackDeviceWatchdogTimeout);
                },
                PluginEditorHost::ClosedCallback{});
            trackPluginEditorOpen.store(true, std::memory_order_release);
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
    // Only a lifecycle task opens an editor, so without one there is no
    // closing state to capture and no reason to wait for a running Graph load.
    if (!trackPluginEditorOpen.load(std::memory_order_acquire)) {
        responder.respond(DeviceAckSpec{});
        return;
    }
    const auto timeout = std::chrono::milliseconds(static_cast<std::int64_t>(command.timeoutMs));
    const auto deadline = std::chrono::steady_clock::now() + timeout;
    // The editor shares the Message Thread with VST lifecycle tasks; closing
    // it waits until none of them runs.
    if (!context.runtimeLifecycle.waitForIdle(timeout)) {
        responder.fail("runtimeLifecycle",
                       "The VST lifecycle executor did not become idle in time.",
                       "track.pluginEditor.close");
        return;
    }
    if (trackPluginEditor != nullptr) {
        trackPluginEditor->close();
        const auto remaining = std::chrono::duration_cast<std::chrono::milliseconds>(
            deadline - std::chrono::steady_clock::now());
        if (!trackPluginEditor->waitForClosingState(
                static_cast<int>(std::clamp<std::int64_t>(remaining.count(), 0, INT_MAX)))) {
            responder.fail("trackDevice", "The closing plugin state could not be captured.",
                           "track.pluginEditor.close");
            return;
        }
        releaseTrackPluginEditor();
    }
    responder.respond(DeviceAckSpec{});
}

}  // namespace riffra
