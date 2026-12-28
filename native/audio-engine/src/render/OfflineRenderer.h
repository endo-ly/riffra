#pragma once

#include <JuceHeader.h>

#include <atomic>
#include <chrono>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <vector>

#include "contract/ExecutionGraph.h"
#include "effects/GainReductionTrace.h"

namespace riffra {

class TimelineEngine;

/// Renders one timeline range of an execution graph to a mixdown WAV, or to a set of captured
/// WAVs with the gain reduction of its native effects.
///
/// Some VST3 plugins complete their preparation through the message thread, so rendering is
/// split into `prepare()` on the message thread and `render()` on a separate thread while the
/// message thread keeps dispatching.
class OfflineRenderer final {
public:
    struct Result final {
        std::uint64_t frames = 0;
        double sampleRate = 0.0;
        /// Non-fatal diagnostics for automation lanes omitted from the render graph.
        std::vector<juce::String> automationWarnings;
    };

    ~OfflineRenderer();

    OfflineRenderer(const OfflineRenderer&) = delete;
    OfflineRenderer& operator=(const OfflineRenderer&) = delete;

    /// Validates the request and instantiates its devices for offline processing. Message
    /// thread only. Returns null with `error` set when the request cannot be rendered.
    [[nodiscard]] static std::unique_ptr<OfflineRenderer> prepare(
        const OfflineRenderRequestSpec& request, juce::AudioFormatManager& formats,
        juce::String& error);

    /// Writes the prepared range. A graph hosting VST3 plugins is first processed in silence
    /// at realtime pace, which requires the message thread to keep dispatching meanwhile.
    [[nodiscard]] bool render(juce::AudioFormatManager& formats, Result& result,
                              juce::String& error);

    /// Asks the render to stop at the next block or pacing slice. `render()` then fails with a
    /// cancellation error and releases its partial outputs.
    void cancel() noexcept;

    /// Reports whether cancellation was requested.
    [[nodiscard]] bool isCancelled() const noexcept;

private:
    friend class TimelineEngineTestPeer;

    struct Plan final {
        juce::File destination;
        std::vector<OfflineCaptureOutputSpec> captures;
        std::vector<OfflineGainReductionOutputSpec> gainReductions;
        double sampleRate = 0.0;
        int blockSize = 0;
        std::uint64_t processStartTick = 0;
        std::int64_t processStartSample = 0;
        std::int64_t startSample = 0;
        /// Exclusive write end, derived from tick conversion and tail only. The latency
        /// compensation in `render()` shifts it later in the engine stream.
        std::int64_t outputEndSample = 0;
        /// Exclusive internal processing end; covers the latency-shifted write window and
        /// extends further only for final events exactly on the end tick.
        std::int64_t processingEnd = 0;
        float masterGainDb = 0.0f;
        bool normalize = false;
        bool hostsPlugins = false;
        double pluginWarmUpSeconds = 2.0;
        RenderMode renderMode = RenderMode::offline;
        std::int64_t latencySamples = 0;
        std::vector<juce::String> automationWarnings;
    };

    /// One trace per requested gain reduction output, in request order.
    using GainReductionTraces = std::vector<std::unique_ptr<effects::GainReductionTrace>>;

    OfflineRenderer(Plan renderPlan, GainReductionTraces gainReductionTraces,
                    std::unique_ptr<TimelineEngine> timelineEngine) noexcept;

    /// Encodes one recorded trace as its JSON document.
    [[nodiscard]] juce::String gainReductionDocument(std::size_t index) const;

    /// Processes the graph in silence at realtime pace so lazily prepared plugins finish
    /// loading. Returns false when a cancellation request stopped the warm-up.
    bool warmUpPlugins();

    /// Waits in short slices for the paced production loop. One instance belongs to one render.
    class PacingWaiter;

    /// Waits until the processed sample count reaches the wall-clock target. Returns false
    /// when a cancellation request stopped the wait.
    bool waitForPacing(const PacingWaiter& waiter, std::chrono::steady_clock::time_point start,
                       std::int64_t processedSamples);

    const Plan plan;
    // The engine's effects record into these traces, so they outlive the engine.
    const GainReductionTraces traces;
    const std::unique_ptr<TimelineEngine> engine;
    std::atomic<bool> cancelRequested{false};
};

}  // namespace riffra
