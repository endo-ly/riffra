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
    /// Whether a Track that stayed silent and input-free may skip its instrument
    /// and effect chain. Offline rendering keeps it false so every block renders.
    bool allowIdleSuspend = false;
};

void processTrackStage(Track& track, const TrackStageJob& job) noexcept;

/// Runs independent track DSP and joins it before the caller mixes the master.
///
/// The caller takes part in every stage and joins the workers before it
/// returns. A stage dispatches its heaviest tracks first, so a track with a long
/// plugin chain starts early instead of extending the join.
class TrackProcessingPool final {
public:
    /// Longest a stage processor polls for the next stage before parking.
    /// Realtime stages follow each other within a block, where polling avoids a
    /// kernel round trip; offline rendering has nothing to wait for and passes 0.
    static constexpr std::chrono::microseconds realtimeStagePollBudget{200};

    /// Stage size that receives a heaviest-first dispatch order. A larger stage
    /// keeps the graph order, because the audio callback never allocates.
    static constexpr std::size_t maximumDispatchOrder = 512;

    /// Starts at most one worker per logical processor: more realtime threads
    /// than the machine can run in parallel only add scheduling contention.
    explicit TrackProcessingPool(int workerCount,
                                 std::chrono::microseconds pollBudget = realtimeStagePollBudget);
    ~TrackProcessingPool();
    void run(std::span<Track* const> tracks, const TrackStageJob& job) noexcept;
    void runMixer(std::span<MixerChannel* const> channels, int sampleCount, std::int64_t rangeStart,
                  bool playing, const PreparedTimeline& graph) noexcept;

private:
    /// One stage entry, ordered by descending processing cost.
    struct DispatchEntry final {
        std::uint32_t costUs;
        std::size_t index;
    };

    class Worker;
    void prepareDispatchOrder(std::span<Track* const> stage) noexcept;
    void processAvailableTracks() noexcept;
    void execute(std::size_t count) noexcept;

    std::vector<std::unique_ptr<Worker>> workers;
    std::chrono::microseconds stagePollBudget;
    std::array<DispatchEntry, maximumDispatchOrder> dispatchOrder{};
    std::span<const DispatchEntry> dispatch;
    alignas(64) std::atomic<std::size_t> nextTrack{0};
    std::span<Track* const> tracks;
    std::span<MixerChannel* const> channels;
    TrackStageJob job{};
};

}  // namespace riffra
