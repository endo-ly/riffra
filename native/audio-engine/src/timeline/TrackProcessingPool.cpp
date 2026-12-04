#include "TrackProcessingPool.h"

#include <algorithm>
#include <chrono>
#include <stdexcept>
#include <thread>

#if JUCE_MSVC
#include <intrin.h>
#endif

#if JUCE_WINDOWS
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#endif

#include "TimelineEngine.h"

namespace riffra {

namespace {

/// Poll iterations a joined stage spins before yielding its time slice to a
/// stage processor that is still running.
constexpr std::size_t kPausesPerYield = 1024;

/// Releases the pipeline slot of the core while polling a flag another thread
/// writes, so the poll does not starve the thread that has to set it.
void cpuRelax() noexcept {
#if JUCE_MSVC && JUCE_ARM
    __yield();
#elif JUCE_MSVC
    _mm_pause();
#elif JUCE_INTEL
    __builtin_ia32_pause();
#elif JUCE_ARM && defined(__clang__)
    __builtin_arm_yield();
#else
    std::this_thread::yield();
#endif
}

/// Registers the calling thread with the Multimedia Class Scheduler as a
/// "Pro Audio" task, so a stage wake-up preempts other work on the machine.
/// avrt.dll is loaded on demand because only Windows provides the scheduler.
class ScopedProAudioPriority final {
public:
    ScopedProAudioPriority() noexcept {
#if JUCE_WINDOWS
        library = LoadLibraryW(L"avrt.dll");
        if (library == nullptr) return;
        const auto setCharacteristics = reinterpret_cast<SetCharacteristics>(
            GetProcAddress(library, "AvSetMmThreadCharacteristicsW"));
        revertCharacteristics = reinterpret_cast<RevertCharacteristics>(
            GetProcAddress(library, "AvRevertMmThreadCharacteristics"));
        if (setCharacteristics == nullptr || revertCharacteristics == nullptr) return;
        taskIndex = 0;
        characteristics = setCharacteristics(L"Pro Audio", &taskIndex);
#endif
    }

    ~ScopedProAudioPriority() {
#if JUCE_WINDOWS
        if (characteristics != nullptr) revertCharacteristics(characteristics);
        if (library != nullptr) FreeLibrary(library);
#endif
    }

    ScopedProAudioPriority(const ScopedProAudioPriority&) = delete;
    ScopedProAudioPriority& operator=(const ScopedProAudioPriority&) = delete;

private:
#if JUCE_WINDOWS
    using SetCharacteristics = HANDLE(WINAPI*)(LPCWSTR, LPDWORD);
    using RevertCharacteristics = BOOL(WINAPI*)(HANDLE);

    HMODULE library = nullptr;
    HANDLE characteristics = nullptr;
    DWORD taskIndex = 0;
    RevertCharacteristics revertCharacteristics = nullptr;
#endif
};

}  // namespace

class TrackProcessingPool::Worker final : public juce::Thread {
public:
    explicit Worker(TrackProcessingPool& pool) : Thread("Riffra track processing"), owner(pool) {}

    void run() override {
        const ScopedProAudioPriority priority;
        for (;;) {
            if (!awaitStage()) return;
            owner.processAvailableTracks();
            state.store(State::idle, std::memory_order_release);
        }
    }

    void offerWork() noexcept {
        state.store(State::ready, std::memory_order_release);
        state.notify_one();
    }

    void retractOffer() noexcept {
        auto expected = State::ready;
        state.compare_exchange_strong(expected, State::idle, std::memory_order_relaxed);
    }

    void finishStage() noexcept {
        // The caller cannot continue before this thread finished the stage, so it
        // polls instead of parking in the kernel.
        for (auto pauses = std::size_t{0}; state.load(std::memory_order_acquire) == State::running;
             ++pauses) {
            cpuRelax();
            if (pauses % kPausesPerYield == kPausesPerYield - 1) std::this_thread::yield();
        }
    }

    void requestStop() noexcept {
        state.store(State::stopping, std::memory_order_release);
        state.notify_one();
    }

private:
    enum class State { idle, ready, running, stopping };

    /// Waits for the next stage. A finished stage processor polls for the poll
    /// budget, so a stage that follows within it is claimed without a kernel
    /// round trip, and parks after it. Only a ready-to-running claim starts a
    /// stage, so a spurious wake-up never reads a half-written stage request.
    [[nodiscard]] bool awaitStage() noexcept {
        const auto deadline = std::chrono::steady_clock::now() + owner.stagePollBudget;
        for (;;) {
            const auto current = state.load(std::memory_order_acquire);
            if (current == State::ready) {
                auto expected = State::ready;
                if (state.compare_exchange_strong(expected, State::running,
                                                  std::memory_order_acquire))
                    return true;
                continue;
            }
            if (current == State::stopping) return false;
            if (std::chrono::steady_clock::now() >= deadline) {
                state.wait(State::idle, std::memory_order_relaxed);
                continue;
            }
            cpuRelax();
        }
    }

    TrackProcessingPool& owner;
    alignas(64) std::atomic<State> state{State::idle};
};

TrackProcessingPool::TrackProcessingPool(const int workerCount,
                                         const std::chrono::microseconds pollBudget)
    : stagePollBudget(pollBudget) {
    const auto limit = std::max(1u, std::thread::hardware_concurrency());
    const auto count = std::min(static_cast<std::size_t>(std::max(0, workerCount)),
                                static_cast<std::size_t>(limit));
    workers.reserve(count);
    try {
        for (std::size_t index = 0; index < count; ++index) {
            auto worker = std::make_unique<Worker>(*this);
            if (!worker->startRealtimeThread(juce::Thread::RealtimeOptions{}))
                throw std::runtime_error("could not start realtime track worker");
            workers.push_back(std::move(worker));
        }
    } catch (...) {
        for (auto& worker : workers) worker->requestStop();
        for (auto& worker : workers) worker->waitForThreadToExit(-1);
        throw;
    }
}

TrackProcessingPool::~TrackProcessingPool() {
    for (auto& worker : workers) worker->requestStop();
    for (auto& worker : workers) worker->waitForThreadToExit(-1);
}

/// Orders one stage by the processing cost its Tracks reported in the previous
/// load window. A Track costs as much as its heaviest recent block, so a plugin
/// chain that spikes still starts early. Runs in the audio callback and only
/// writes the preallocated dispatch array.
void TrackProcessingPool::prepareDispatchOrder(const std::span<Track* const> stage) noexcept {
    dispatch = {};
    if (stage.size() < 2 || stage.size() > dispatchOrder.size()) return;
    for (std::size_t index = 0; index < stage.size(); ++index) {
        const auto& runtime = *stage[index]->runtime;
        dispatchOrder[index] = {std::max(runtime.windowAverageUs.load(std::memory_order_relaxed),
                                         runtime.windowMaximumUs.load(std::memory_order_relaxed)),
                                index};
    }
    const auto entries = std::span(dispatchOrder).first(stage.size());
    std::sort(entries.begin(), entries.end(),
              [](const DispatchEntry& left, const DispatchEntry& right) {
                  return left.costUs != right.costUs ? left.costUs > right.costUs
                                                     : left.index < right.index;
              });
    dispatch = entries;
}

void TrackProcessingPool::processAvailableTracks() noexcept {
    juce::ScopedNoDenormals noDenormals;
    const auto currentTracks = tracks;
    const auto currentChannels = channels;
    const auto currentJob = job;
    const auto currentDispatch = dispatch;
    const auto count = currentChannels.empty() ? currentTracks.size() : currentChannels.size();
    for (;;) {
        const auto rank = nextTrack.fetch_add(1, std::memory_order_relaxed);
        if (rank >= count) return;
        const auto index = currentDispatch.empty() ? rank : currentDispatch[rank].index;
        if (currentChannels.empty())
            processTrackStage(*currentTracks[index], currentJob);
        else {
            auto& channel = *currentChannels[index];
            const auto position = currentJob.graph->transportAt(
                currentJob.rangeStart - channel.inputLatency, currentJob.playing);
            channel.process(currentJob.sampleCount, currentJob.rangeStart, currentJob.playing,
                            &position);
        }
    }
}

void TrackProcessingPool::run(const std::span<Track* const> currentTracks,
                              const TrackStageJob& currentJob) noexcept {
    if (currentTracks.empty()) return;
    tracks = currentTracks;
    channels = {};
    job = currentJob;
    prepareDispatchOrder(currentTracks);
    execute(currentTracks.size());
}

void TrackProcessingPool::runMixer(const std::span<MixerChannel* const> currentChannels,
                                   const int sampleCount, const std::int64_t rangeStart,
                                   const bool playing, const PreparedTimeline& graph) noexcept {
    if (currentChannels.empty()) return;
    tracks = {};
    channels = currentChannels;
    dispatch = {};
    job.sampleCount = sampleCount;
    job.rangeStart = rangeStart;
    job.playing = playing;
    job.graph = &graph;
    execute(currentChannels.size());
}

void TrackProcessingPool::execute(const std::size_t count) noexcept {
    const auto workerCount = std::min(workers.size(), count - 1);
    nextTrack.store(0, std::memory_order_relaxed);
    for (std::size_t index = 0; index < workerCount; ++index) workers[index]->offerWork();
    processAvailableTracks();
    // The queue is drained. Only workers that claimed an offer may still access the stage.
    for (std::size_t index = 0; index < workerCount; ++index) workers[index]->retractOffer();
    for (std::size_t index = 0; index < workerCount; ++index) workers[index]->finishStage();
}

void processTrackStage(Track& track, const TrackStageJob& job) noexcept {
    auto& runtime = *track.runtime;
    const auto started = std::chrono::steady_clock::now();
    runtime.trackOutputBuffer.clear(0, job.sampleCount);
    if (runtime.needsPreFaderOutput) runtime.preFaderOutputBuffer.clear(0, job.sampleCount);
    if (runtime.needsRoutedOutput) runtime.routedOutputBuffer.clear(0, job.sampleCount);
    if (job.kind == TrackStageKind::playback) {
        TimelineEngine::mixRange(track, job.rangeStart, 0, job.sampleCount);
        TimelineEngine::scheduleMidi(*job.graph, track, job.rangeStart, job.sampleCount);
        runtime.processedBuffer.clear(0, job.sampleCount);
        if (!runtime.instrumentTrack) {
            runtime.processTimelineInputDelay(runtime.mixBuffer, job.sampleCount,
                                              runtime.lowLatencyPdcBypassActive());
            TimelineEngine::mergeTimelineAndLiveInput(track, job.sampleCount);
        }
        const auto inputActive =
            job.allowIdleSuspend && runtime.playbackInputActive(job.sampleCount);
        // A suspended Track wakes on the block its input returns; until then it
        // keeps deriving its outputs from the silent take without running DSP.
        const auto skipProcessing = job.allowIdleSuspend && runtime.idleSuspended && !inputActive;
        if (!skipProcessing) {
            if (runtime.idleSuspended) runtime.resetIdleSuspension();
            if (runtime.instrumentTrack)
                TimelineEngine::processInstrumentTrack(*job.graph, track, job.sampleCount,
                                                       &runtime.midiBuffer, job.rangeStart);
            else {
                const auto position = job.graph->transportAt(
                    job.rangeStart - runtime.routeLatencySamples + runtime.effectLatencySamples(),
                    true);
                runtime.effects().process(
                    runtime.mixBuffer.getArrayOfReadPointers(), 2,
                    runtime.processedBuffer.getArrayOfWritePointers(), 2, job.sampleCount, nullptr,
                    runtime.deviceAutomation,
                    job.rangeStart - runtime.routeLatencySamples + runtime.effectLatencySamples(),
                    true, &runtime.effectAlignment, &position);
            }
            if (job.allowIdleSuspend)
                runtime.observeProcessedPlayback(job.sampleCount, inputActive);
        }
    } else if (runtime.instrumentTrack) {
        TimelineEngine::processLiveInstrumentTrack(*job.graph, track, job.sampleCount,
                                                   job.rangeStart, job.playing);
    } else {
        if (!runtime.monitorInput || runtime.audioInputChannel < 0) return;
        runtime.processedBuffer.clear(0, job.sampleCount);
        const auto position = job.graph->transportAt(job.rangeStart, false);
        runtime.effects().process(runtime.liveInputBuffer.getArrayOfReadPointers(), 2,
                                  runtime.processedBuffer.getArrayOfWritePointers(), 2,
                                  job.sampleCount, nullptr, runtime.deviceAutomation,
                                  job.rangeStart, false, &runtime.effectAlignment, &position);
    }
    TimelineEngine::mixTrackOutput(track, job.rangeStart, job.sampleCount, job.transportGainStart,
                                   job.transportGainStep, job.playing);
    const auto elapsed = std::chrono::duration_cast<std::chrono::microseconds>(
                             std::chrono::steady_clock::now() - started)
                             .count();
    runtime.windowProcessingTotalUs += static_cast<std::uint64_t>(elapsed);
    runtime.windowProcessingMaximumUs =
        std::max(runtime.windowProcessingMaximumUs, static_cast<std::uint64_t>(elapsed));
    ++runtime.windowProcessingCount;
}

}  // namespace riffra
