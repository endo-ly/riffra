#include <algorithm>
#include <chrono>
#include <climits>
#include <cstdint>
#include <memory>

#include "app/AudioCommandDispatcher.h"
#include "plugins/PluginEditorHost.h"
#include "protocol/AudioProtocol.h"

namespace riffra {
namespace {

constexpr auto kRigLoadWatchdogTimeout = std::chrono::seconds(45);
constexpr auto kRigCommandQueueTimeout = std::chrono::seconds(8);
constexpr auto kRigEditorWatchdogTimeout = std::chrono::seconds(30);
constexpr auto kRigCloseWatchdogTimeout = std::chrono::seconds(10);
/// Budget for closing the rig editor and taking its closing state.
constexpr auto kRigEditorCloseTimeout = std::chrono::seconds(5);

void failExpiredRigCommand(const std::shared_ptr<CommandResponder>& pending,
                           const juce::String& operation) {
    pending->fail("runtimeLifecycle", "Rig command expired before execution.", operation);
}

}  // namespace

void AudioCommandDispatcher::handle(const OpenRigCommand& command, CommandResponder responder) {
    const auto pending = std::make_shared<CommandResponder>(std::move(responder));
    const auto submitted = context.runtimeLifecycle.submitWithQueueDeadline(
        [this, projection = command.projection, pending] {
            juce::String error;
            bool opened = false;
            try {
                opened = openRig(projection, error);
            } catch (const std::exception& exception) {
                error = "Starting the rig raised an exception: " + juce::String(exception.what());
            } catch (...) {
                error = "Starting the rig failed with an unknown exception.";
            }
            if (!opened) {
                pending->fail("rig", error, "rig.start");
                return;
            }
            pending->respond(RigAckSpec{});
        },
        kRigLoadWatchdogTimeout, kRigCommandQueueTimeout,
        [pending] { failExpiredRigCommand(pending, "rig.start"); });
    if (!submitted) {
        pending->fail("runtimeLifecycle", "The VST lifecycle executor is stopping.", "rig.start");
    }
}

void AudioCommandDispatcher::handle(const CloseRigCommand&, CommandResponder responder) {
    const auto pending = std::make_shared<CommandResponder>(std::move(responder));
    const auto submitted = context.runtimeLifecycle.submitWithQueueDeadline(
        [this, pending] {
            juce::String closeError;
            if (!closeRigEditorAndWait(kRigEditorCloseTimeout, closeError)) {
                pending->fail("rig", closeError, "rig.stop");
                return;
            }
            context.pipeline.rig().uninstall();
            pending->respond(RigAckSpec{});
        },
        kRigCloseWatchdogTimeout, kRigCommandQueueTimeout,
        [pending] { failExpiredRigCommand(pending, "rig.stop"); });
    if (!submitted) {
        pending->fail("runtimeLifecycle", "The VST lifecycle executor is stopping.", "rig.stop");
    }
}

void AudioCommandDispatcher::handle(const OpenRigEditorCommand& command,
                                    CommandResponder responder) {
    const auto pending = std::make_shared<CommandResponder>(std::move(responder));
    const auto submitted = context.runtimeLifecycle.submitWithQueueDeadline(
        [this, command, pending] {
            auto rack = context.pipeline.rig().findRack(command.deviceId);
            if (rack == nullptr) {
                pending->fail("rig", "The rig effect is not loaded.", "rig.editor.open");
                return;
            }
            const auto rigId = context.pipeline.rig().rigId();
            if (rigId.isEmpty()) {
                pending->fail("rig", "The rig is not playing.", "rig.editor.open");
                return;
            }
            if (rigEditor != nullptr) {
                rigEditor->close();
                if (!rigEditor->waitForClosingState(0)) {
                    pending->fail("rig", "The previous rig editor did not close in time.",
                                  "rig.editor.open");
                    return;
                }
                releaseRigEditor();
            }
            rigEditorRack = rack;
            rigEditorDeviceId = command.deviceId;
            rigEditorRevision = context.pipeline.rig().revision();
            const auto openRevision = rigEditorRevision;
            const std::weak_ptr<LivePluginRack> weakRack = rack;
            rigEditor = std::make_shared<PluginEditorHost>(
                rack, [this, rigId, deviceId = command.deviceId, weakRack,
                       openRevision](PluginStateObservation observation) {
                    const auto rackLocked = weakRack.lock();
                    if (rackLocked == nullptr) return;
                    auto& engine = context.pipeline.rig();
                    if (!observation.isFinal) {
                        const auto current = engine.findRack(deviceId);
                        if (engine.rigId() != rigId || current == nullptr ||
                            current.get() != rackLocked.get())
                            return;
                    }
                    juce::String failure = observation.error;
                    auto wireState = observation.state.has_value()
                                         ? publishPluginState(*observation.state, failure)
                                         : std::nullopt;
                    if (!wireState.has_value()) {
                        context.protocolOutput.writeEvent(
                            FaultSpec{{"rig", failure, "rig.editor.capture", {}}});
                        return;
                    }
                    const auto current = engine.findRack(deviceId);
                    const auto revision = engine.rigId() == rigId && current != nullptr &&
                                                  current.get() == rackLocked.get()
                                              ? engine.revision()
                                              : openRevision;
                    PluginStateObservedSpec observed;
                    observed.timeline = false;
                    observed.rigId = rigId;
                    observed.deviceId = deviceId;
                    observed.projectionRevision = revision;
                    observed.editToken = observation.editToken;
                    observed.state = std::move(*wireState);
                    observed.isFinal = observation.isFinal;
                    if (observation.isFinal && observation.sourcePluginPath.isNotEmpty())
                        observed.sourcePluginPath = observation.sourcePluginPath;
                    context.protocolOutput.writePluginStateObserved(observed);
                });
            juce::String editorError;
            bool opened = false;
            try {
                opened = rigEditor->open(editorError, command.windowAnchor);
            } catch (const std::exception& exception) {
                editorError = "Rig VST3 editor opening raised an exception: " +
                              juce::String(exception.what());
            } catch (...) {
                editorError = "Rig VST3 editor opening failed with an unknown exception.";
            }
            if (!opened) {
                releaseRigEditor();
                pending->fail("rig", editorError, "rig.editor.open");
                return;
            }
            pending->respond(RigAckSpec{});
        },
        kRigEditorWatchdogTimeout, kRigCommandQueueTimeout,
        [pending] { failExpiredRigCommand(pending, "rig.editor.open"); });
    if (!submitted) {
        pending->fail("runtimeLifecycle", "The VST lifecycle executor is stopping.",
                      "rig.editor.open");
    }
}

void AudioCommandDispatcher::handle(const CloseRigEditorCommand& command,
                                    CommandResponder responder) {
    const auto pending = std::make_shared<CommandResponder>(std::move(responder));
    const auto timeout = std::chrono::milliseconds(static_cast<std::int64_t>(command.timeoutMs));
    const auto submitted = context.runtimeLifecycle.submitWithQueueDeadline(
        [this, pending, timeout] {
            juce::String error;
            if (!closeRigEditorAndWait(timeout, error)) {
                pending->fail("rig", error, "rig.editor.close");
                return;
            }
            pending->respond(RigAckSpec{});
        },
        kRigEditorWatchdogTimeout, kRigCommandQueueTimeout,
        [pending] { failExpiredRigCommand(pending, "rig.editor.close"); });
    if (!submitted) {
        pending->fail("runtimeLifecycle", "The VST lifecycle executor is stopping.",
                      "rig.editor.close");
    }
}

bool AudioCommandDispatcher::openRig(const RigProjectionSpec& projection, juce::String& error) {
    auto& engine = context.pipeline.rig();
    const auto sampleRate = context.pipeline.getSampleRate();
    const auto blockSize = context.pipeline.getBlockSize();
    if (rigEditor != nullptr && rigEditorRack != nullptr &&
        !engine.projectionReusesDevice(rigEditorDeviceId, projection, sampleRate, blockSize)) {
        closeRigEditor();
    }
    return engine.install(projection, sampleRate, blockSize, error);
}

void AudioCommandDispatcher::closeRig() {
    closeRigEditor();
    context.pipeline.rig().uninstall();
}

void AudioCommandDispatcher::closeRigEditor() {
    if (rigEditor == nullptr) return;
    rigEditor->close();
    releaseRigEditor();
}

bool AudioCommandDispatcher::closeRigEditorAndWait(const std::chrono::milliseconds timeout,
                                                   juce::String& error) {
    if (rigEditor == nullptr) return true;
    const auto deadline = std::chrono::steady_clock::now() + timeout;
    rigEditor->close();
    const auto remaining = std::chrono::duration_cast<std::chrono::milliseconds>(
        deadline - std::chrono::steady_clock::now());
    if (!rigEditor->waitForClosingState(
            static_cast<int>(std::clamp<std::int64_t>(remaining.count(), 0, INT_MAX)))) {
        error = "The closing rig plugin state could not be captured.";
        return false;
    }
    releaseRigEditor();
    return true;
}

void AudioCommandDispatcher::releaseRigEditor() {
    rigEditor.reset();
    rigEditorRack.reset();
    rigEditorDeviceId.clear();
    rigEditorRevision = 0;
}

}  // namespace riffra
