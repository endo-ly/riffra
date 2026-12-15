#include <chrono>
#include <memory>

#include "app/AudioCommandDispatcher.h"
#include "plugins/PluginEditorHost.h"
#include "timeline/TimelineEngine.h"

namespace riffra {
namespace {

constexpr auto kTimelineVstLifecycleTimeout = std::chrono::seconds(45);

}  // namespace

void AudioCommandDispatcher::handle(const WaitForTimelineIdleCommand& command,
                                    CommandResponder responder) {
    if (!context.runtimeLifecycle.waitForIdle(
            std::chrono::milliseconds(static_cast<std::int64_t>(command.timeoutMs)))) {
        responder.fail("runtimeLifecycle",
                       "The VST lifecycle executor did not become idle in time.",
                       "runtime.timeline.waitForIdle");
        return;
    }
    responder.respond(TimelineIdleAckSpec{});
}

void AudioCommandDispatcher::handle(const PrepareTimelineSnapshotCommand& command,
                                    CommandResponder responder) {
    if (timelineOperationRunning.load(std::memory_order_acquire)) {
        context.timelineEngine.cancelSnapshotLoad();
        responder.fail("timelineBusy",
                       "A newer Arrangement Graph supersedes the load in progress. The current "
                       "runtime remains available.",
                       "runtime.timeline.prepare");
        return;
    }
    auto* device = context.deviceController.manager().getCurrentAudioDevice();
    const auto blockSize = device != nullptr ? device->getCurrentBufferSizeSamples() : 0;
    const auto sampleRate = context.pipeline.getSampleRate();
    const auto pending = std::make_shared<CommandResponder>(std::move(responder));
    timelineOperationRunning.store(true, std::memory_order_release);
    pending->progress({});
    const auto submitted = context.runtimeLifecycle.submitLoad([this, snapshot = command.snapshot,
                                                                pending, sampleRate, blockSize] {
        juce::String timelineError;
        auto result = SnapshotLoadResult::failed;
        try {
            result = context.timelineEngine.loadSnapshot(
                snapshot, context.formatManager, sampleRate, blockSize, timelineError, false,
                [pending](const LoadProgressSpec& progress) { pending->progress(progress); });
        } catch (const std::exception& exception) {
            timelineError =
                "Arrangement VST3 loading raised an exception: " + juce::String(exception.what());
        } catch (...) {
            timelineError = "Arrangement VST3 loading failed with an unknown exception.";
        }
        timelineOperationRunning.store(false, std::memory_order_release);
        if (result == SnapshotLoadResult::prepared)
            pending->respond(TimelineAckSpec{});
        else if (result == SnapshotLoadResult::cancelled)
            pending->fail("timelineBusy", timelineError, "runtime.timeline.prepare");
        else
            pending->fail("timeline", timelineError, "runtime.timeline.prepare");
    });
    if (!submitted) {
        timelineOperationRunning.store(false, std::memory_order_release);
        pending->fail("runtimeLifecycle", "The VST lifecycle executor is stopping.",
                      "runtime.timeline.prepare");
    }
}

void AudioCommandDispatcher::handle(const CommitTimelineSnapshotCommand&,
                                    CommandResponder responder) {
    if (rejectWhileTimelineBusy(responder,
                                "The Arrangement Graph is still loading a VST3 and cannot be "
                                "committed yet."))
        return;
    const auto pending = std::make_shared<CommandResponder>(std::move(responder));
    timelineOperationRunning.store(true, std::memory_order_release);
    const auto submitted = context.runtimeLifecycle.submit(
        [this, pending] {
            const auto shouldCloseEditor = context.timelineEngine.hasPreparedSnapshot() &&
                                           trackPluginEditor != nullptr &&
                                           !context.timelineEngine.preparedDeviceIsReused(
                                               pluginEditorOwner, trackPluginEditorDeviceId);
            if (shouldCloseEditor) {
                // The closing state describes the graph that is still playing;
                // capture it before the commit retires that graph.
                trackPluginEditor->close();
            }
            juce::String timelineError;
            const auto committed = context.timelineEngine.commitPreparedSnapshot(timelineError);
            timelineOperationRunning.store(false, std::memory_order_release);
            if (rejectUnlessAccepted(*pending, committed, "timeline", timelineError,
                                     "runtime.timeline.commit"))
                return;
            pending->respond(TimelineAckSpec{});
        },
        kTimelineVstLifecycleTimeout);
    if (!submitted) {
        timelineOperationRunning.store(false, std::memory_order_release);
        pending->fail("runtimeLifecycle", "The VST lifecycle executor is stopping.",
                      "runtime.timeline.commit");
    }
}

void AudioCommandDispatcher::handle(const DiscardTimelineSnapshotCommand&,
                                    CommandResponder responder) {
    if (rejectWhileTimelineBusy(responder,
                                "The Arrangement Graph is still loading a VST3 and cannot be "
                                "discarded yet."))
        return;
    const auto pending = std::make_shared<CommandResponder>(std::move(responder));
    timelineOperationRunning.store(true, std::memory_order_release);
    const auto submitted = context.runtimeLifecycle.submit(
        [this, pending] {
            context.timelineEngine.discardPreparedSnapshot();
            timelineOperationRunning.store(false, std::memory_order_release);
            context.timelineEngine.reclaimRetiredGraphs();
            pending->respond(TimelineAckSpec{});
        },
        std::chrono::seconds(5));
    if (!submitted) {
        timelineOperationRunning.store(false, std::memory_order_release);
        pending->fail("runtimeLifecycle", "The VST lifecycle executor is stopping.",
                      "runtime.timeline.discard");
    }
}

}  // namespace riffra
