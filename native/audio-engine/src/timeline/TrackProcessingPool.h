#pragma once

#include <JuceHeader.h>

#include <array>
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
};

void processTrackStage(Track& track, const TrackStageJob& job) noexcept;

/// Runs independent track DSP and joins it before the caller mixes the master.
class TrackProcessingPool final {
public:
    static constexpr std::chrono::microseconds realtimeStagePollBudget{200};
    static constexpr std::size_t maximumDispatchOrder = 512;

    explicit TrackProcessingPool(int workerCount,
                                 std::chrono::microseconds pollBudget = realtimeStagePollBudget);
    ~TrackProcessingPool();
    /// Marks the span of stage calls whose workers may poll between stages.
    void beginDispatch() noexcept;
    void endDispatch() noexcept;
    void run(std::span<Track* const> tracks, const TrackStageJob& job) noexcept;
    void runMixer(std::span<MixerChannel* const> channels, int sampleCount, std::int64_t rangeStart,
                  bool playing, const PreparedTimeline& graph) noexcept;

private:
    struct DispatchEntry final {
        std::uint32_t costUs;
        std::size_t index;
    };

    class Worker;
    void prepareDispatchOrder(std::span<Track* const> stage) noexcept;
    void processAvailableTracks() noexcept;
    void execute(std::size_t activeCount) noexcept;

    std::vector<std::unique_ptr<Worker>> workers;
    std::chrono::microseconds stagePollBudget;
    std::atomic<bool> dispatchActive{false};
    std::array<DispatchEntry, maximumDispatchOrder> dispatchOrder{};
    std::span<const DispatchEntry> dispatch;
    alignas(64) std::atomic<std::size_t> nextTrack{0};
    std::span<Track* const> tracks;
    std::span<MixerChannel* const> channels;
    TrackStageJob job{};
};

}  // namespace riffra
