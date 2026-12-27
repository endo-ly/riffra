#pragma once

#include <JuceHeader.h>

#include <atomic>
#include <chrono>
#include <cstdint>
#include <memory>
#include <span>
#include <vector>

#include "PreparedTimeline.h"

namespace riffra {

using Track = PreparedTimeline::Track;

enum class TrackStageKind { playback, live };

struct TrackStageJob final {
    TrackStageKind kind;
    const PreparedTimeline* graph;
    std::int64_t rangeStart;
    int destinationStart;
    int sampleCount;
    float transportGainStart;
    float transportGainStep;
    bool playing;
    bool allowIdleSuspend = false;
    bool measureLoad = true;
};

void processTrackStage(Track& track, const TrackStageJob& job,
                       std::span<MixerRoute* const> incomingSidechainRoutes = {}) noexcept;

/// Runs dependency-ordered track DSP and independent mixer channels on worker threads.
class TrackProcessingPool final {
public:
    static constexpr std::chrono::microseconds realtimeStagePollBudget{200};
    static constexpr std::chrono::microseconds offlineStagePollBudget{1000};

    /// Worker thread count for the current machine (physical cores - 1 realtime,
    /// logical threads - 1 offline).
    [[nodiscard]] static int defaultWorkerCount(bool offline) noexcept;

    explicit TrackProcessingPool(int workerCount,
                                 std::chrono::microseconds pollBudget = realtimeStagePollBudget,
                                 bool realtimeThreads = true);
    ~TrackProcessingPool();
    /// Marks the span of back-to-back dispatches whose needed workers may briefly poll.
    void beginDispatch() noexcept;
    void endDispatch() noexcept;
    /// Requests one rebuild of cached root dispatch orders on the next run.
    void invalidateDispatchOrder() noexcept {
        dispatchOrderGeneration.fetch_add(1, std::memory_order_relaxed);
    }
    /// Runs every Track in `dag` respecting upstream dependencies and joins before returning.
    void runTracks(PreparedTimeline::TrackDag& dag, const TrackStageJob& job,
                   std::size_t nextStageWorkers = 0) noexcept;
    void runMixer(std::span<MixerChannel* const> channels, int sampleCount, std::int64_t rangeStart,
                  bool playing, const PreparedTimeline& graph, bool keepWarm = false) noexcept;

private:
    class Worker;
    void prepareDagOrder(PreparedTimeline::TrackDag& dag) noexcept;
    void processAvailableWork(const Worker* self) noexcept;
    void processDagWork(bool isCaller, const Worker* self) noexcept;
    void processMixerWork() noexcept;
    [[nodiscard]] std::uint32_t tryPopReadyTrack() noexcept;
    void wakeDagWorkers(std::size_t needed, const Worker* self) noexcept;

    std::vector<std::unique_ptr<Worker>> workers;
    std::chrono::microseconds stagePollBudget;
    std::atomic<bool> dispatchActive{false};
    std::atomic<std::size_t> pollWorkerLimit{0};
    alignas(64) std::atomic<std::size_t> dagReadIndex{0};
    alignas(64) std::atomic<std::size_t> dagWriteIndex{0};
    alignas(64) std::atomic<std::size_t> dagRemainingTracks{0};
    alignas(64) std::atomic<std::size_t> nextChannel{0};
    alignas(64) PreparedTimeline::TrackDag* activeDag = nullptr;
    std::span<MixerChannel* const> channels;
    TrackStageJob job{};
    std::atomic<std::uint32_t> dispatchOrderGeneration{0};
};

}  // namespace riffra
