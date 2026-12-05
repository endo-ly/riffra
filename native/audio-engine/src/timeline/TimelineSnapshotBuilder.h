#pragma once

#include <map>
#include <mutex>
#include <optional>
#include <vector>

#include "TimelineEngine.h"
#include "concurrency/CancellationToken.h"
#include "contract/ExecutionGraph.h"
#include "plugins/PluginThreadDispatch.h"

namespace riffra {

inline bool sameInstrumentTopology(const std::optional<InstrumentSpec>& left,
                                   const std::optional<InstrumentSpec>& right) noexcept {
    if (left.has_value() != right.has_value()) return false;
    if (!left.has_value()) return true;
    if (left->index() != right->index()) return false;
    if (const auto* leftVst3 = std::get_if<Vst3InstrumentSpec>(&*left)) {
        const auto& rightVst3 = std::get<Vst3InstrumentSpec>(*right);
        return leftVst3->id == rightVst3.id && leftVst3->path == rightVst3.path;
    }
    const auto& leftInternal = std::get<InternalInstrumentSpec>(*left);
    const auto& rightInternal = std::get<InternalInstrumentSpec>(*right);
    return leftInternal.id == rightInternal.id &&
           leftInternal.definitionJson == rightInternal.definitionJson &&
           leftInternal.definitionBaseDir == rightInternal.definitionBaseDir;
}

inline bool sameInstrumentRuntime(const std::optional<InstrumentSpec>& left,
                                  const std::optional<InstrumentSpec>& right) {
    if (left.has_value() != right.has_value()) return false;
    if (!left.has_value()) return true;
    if (left->index() != right->index()) return false;
    if (const auto* leftVst3 = std::get_if<Vst3InstrumentSpec>(&*left)) {
        const auto& rightVst3 = std::get<Vst3InstrumentSpec>(*right);
        return leftVst3->id == rightVst3.id && leftVst3->path == rightVst3.path &&
               leftVst3->state == rightVst3.state;
    }
    const auto& leftInternal = std::get<InternalInstrumentSpec>(*left);
    const auto& rightInternal = std::get<InternalInstrumentSpec>(*right);
    return leftInternal.id == rightInternal.id &&
           leftInternal.definitionJson == rightInternal.definitionJson &&
           leftInternal.definitionBaseDir == rightInternal.definitionBaseDir;
}

/// Builds a prepared timeline graph from a decoded snapshot without publishing it.
class TimelineSnapshotBuilder final {
public:
    /// Creates a builder bound to the engine state used for runtime reuse.
    /// `pluginSteps` runs each VST3 lifecycle step on its owning thread;
    /// `cancellation` is checked between steps.
    explicit TimelineSnapshotBuilder(TimelineEngine& engine, LoadObserver observer = {},
                                     PluginStepDispatch pluginSteps = {},
                                     const CancellationToken* cancellation = nullptr);

    /// Validates and prepares a snapshot for later publication by the engine.
    /// Returns false on failure and on cancellation; [`wasCancelled`] tells
    /// them apart.
    [[nodiscard]] bool build(const TimelineSnapshotSpec& snapshot,
                             juce::AudioFormatManager& formats, double outputSampleRate,
                             int maximumBlockSize, std::unique_ptr<PreparedTimeline>& prepared,
                             juce::String& error);
    [[nodiscard]] bool wasCancelled() const noexcept;

private:
    bool prepareMixer(
        const ExecutionGraph& graph, PreparedTimeline& prepared, PluginProcessingMode mode,
        const std::map<juce::String, std::vector<const SidechainSendSpec*>>& sendsByTargetDevice,
        juce::String& error);
    PluginLoadObserver pluginObserver(const juce::String& owner, const juce::String& device,
                                      const juce::String& path);
    DeviceLoadObserver deviceObserver(const juce::String& owner);
    void report(const juce::String& owner, const juce::String& device, const juce::String& path,
                LoadPhase phase);
    TimelineEngine& engine;
    LoadObserver observer;
    PluginStepDispatch pluginSteps;
    const CancellationToken* cancellation = nullptr;
    LoadProgressSpec progress;
    /// Guards progress reports while parallel preparation reports device progress.
    std::mutex progressMutex;
};

}  // namespace riffra
