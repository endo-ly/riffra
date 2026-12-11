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

constexpr std::size_t kPausesPerYield = 1024;
constexpr std::size_t kPausesPerClockCheck = 32;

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

class ScopedProAudioPriority final {
public:
    explicit ScopedProAudioPriority(const bool enabled) noexcept {
#if JUCE_WINDOWS
        if (!enabled) return;
        library = LoadLibraryW(L"avrt.dll");
        if (library == nullptr) return;
        const auto setCharacteristics = reinterpret_cast<SetCharacteristics>(
            GetProcAddress(library, "AvSetMmThreadCharacteristicsW"));
        revertCharacteristics = reinterpret_cast<RevertCharacteristics>(
            GetProcAddress(library, "AvRevertMmThreadCharacteristics"));
        if (setCharacteristics == nullptr || revertCharacteristics == nullptr) return;
        taskIndex = 0;
        characteristics = setCharacteristics(L"Pro Audio", &taskIndex);
#else
        juce::ignoreUnused(enabled);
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
    Worker(TrackProcessingPool& pool, const bool realtime)
        : Thread("Riffra track processing"), owner(pool), isRealtimeThread(realtime) {}

    void run() override {
        const ScopedProAudioPriority priority(isRealtimeThread);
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

    [[nodiscard]] bool awaitStage() noexcept {
        const auto poll = owner.stagePollBudget > std::chrono::microseconds::zero();
        auto deadline = std::chrono::steady_clock::time_point{};
        std::size_t pauses = 0;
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
            // Poll only while a dispatch is open, and restart the budget after each park.
            if (!poll || !owner.dispatchActive.load(std::memory_order_acquire)) {
                pauses = 0;
                state.wait(State::idle, std::memory_order_relaxed);
                continue;
            }
            if (pauses == 0) {
                deadline = std::chrono::steady_clock::now() + owner.stagePollBudget;
            } else if (pauses % kPausesPerClockCheck == 0 &&
                       std::chrono::steady_clock::now() >= deadline) {
                pauses = 0;
                state.wait(State::idle, std::memory_order_relaxed);
                continue;
            }
            cpuRelax();
            ++pauses;
        }
    }

    TrackProcessingPool& owner;
    const bool isRealtimeThread;
    alignas(64) std::atomic<State> state{State::idle};
};

TrackProcessingPool::TrackProcessingPool(const int workerCount,
                                         const std::chrono::microseconds pollBudget,
                                         const bool realtimeThreads)
    : stagePollBudget(pollBudget) {
    const auto limit = std::max(1u, std::thread::hardware_concurrency());
    const auto count = std::min(static_cast<std::size_t>(std::max(0, workerCount)),
                                static_cast<std::size_t>(limit));
    workers.reserve(count);
    try {
        for (std::size_t index = 0; index < count; ++index) {
            auto worker = std::make_unique<Worker>(*this, realtimeThreads);
            const auto started = realtimeThreads
                                     ? worker->startRealtimeThread(juce::Thread::RealtimeOptions{})
                                     : worker->startThread();
            if (!started) throw std::runtime_error("could not start track worker");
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

namespace {

void processMixerChannel(MixerChannel& channel, const TrackStageJob& job) noexcept {
    const auto position =
        job.graph->transportAt(job.rangeStart - channel.inputLatency, job.playing);
    channel.process(job.sampleCount, job.rangeStart, job.playing, &position);
}

}  // namespace

void TrackProcessingPool::beginDispatch() noexcept {
    dispatchActive.store(true, std::memory_order_release);
}

void TrackProcessingPool::endDispatch() noexcept {
    dispatchActive.store(false, std::memory_order_release);
}

void TrackProcessingPool::prepareDispatchOrder(const std::span<Track* const> stage) noexcept {
    const auto generation = dispatchOrderGeneration.load(std::memory_order_relaxed);
    if (generation == orderedGeneration && stage.data() == orderedStage &&
        stage.size() == orderedStageSize) {
        // A mixer run between two stages clears the active order; the cache still holds it.
        dispatch = orderedDispatch;
        return;
    }
    dispatch = {};
    orderedStage = stage.data();
    orderedStageSize = stage.size();
    orderedGeneration = generation;
    orderedDispatch = {};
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
    orderedDispatch = entries;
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
        if (currentChannels.empty()) {
            auto& track = *currentTracks[index];
            if (currentJob.kind == TrackStageKind::live && !track.runtime->requiresLiveProcessing())
                continue;
            processTrackStage(track, currentJob);
        } else {
            auto& channel = *currentChannels[index];
            if (!channel.requiresProcessing(currentJob.sampleCount)) continue;
            processMixerChannel(channel, currentJob);
        }
    }
}

void TrackProcessingPool::run(const std::span<Track* const> currentTracks,
                              const TrackStageJob& currentJob) noexcept {
    if (currentTracks.empty()) return;
    tracks = currentTracks;
    channels = {};
    job = currentJob;
    auto activeCount = currentTracks.size();
    std::size_t firstActive = 0;
    if (currentJob.kind == TrackStageKind::live) {
        activeCount = 0;
        for (std::size_t index = 0; index < currentTracks.size(); ++index) {
            if (!currentTracks[index]->runtime->requiresLiveProcessing()) continue;
            if (activeCount++ == 0) firstActive = index;
        }
        if (activeCount == 0) return;
    }
    if (activeCount == 1) {
        processTrackStage(*currentTracks[firstActive], currentJob);
        return;
    }
    prepareDispatchOrder(currentTracks);
    execute(activeCount);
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
    std::size_t activeCount = 0;
    std::size_t firstActive = 0;
    for (std::size_t index = 0; index < currentChannels.size(); ++index) {
        if (!currentChannels[index]->requiresProcessing(sampleCount)) {
            currentChannels[index]->output.clear(0, sampleCount);
            continue;
        }
        if (activeCount++ == 0) firstActive = index;
    }
    if (activeCount == 0) return;
    if (activeCount == 1) {
        processMixerChannel(*currentChannels[firstActive], job);
        return;
    }
    execute(activeCount);
}

void TrackProcessingPool::execute(const std::size_t activeCount) noexcept {
    const auto workerCount = std::min(workers.size(), activeCount - 1);
    nextTrack.store(0, std::memory_order_relaxed);
    for (std::size_t index = 0; index < workerCount; ++index) workers[index]->offerWork();
    processAvailableTracks();
    // The queue is drained. Only workers that claimed an offer may still access the stage.
    for (std::size_t index = 0; index < workerCount; ++index) workers[index]->retractOffer();
    for (std::size_t index = 0; index < workerCount; ++index) workers[index]->finishStage();
}

void processTrackStage(Track& track, const TrackStageJob& job) noexcept {
    auto& runtime = *track.runtime;
    const auto started = job.measureLoad ? std::chrono::steady_clock::now()
                                         : std::chrono::steady_clock::time_point{};
    runtime.trackOutputBuffer.clear(0, job.sampleCount);
    if (runtime.needsPreFaderOutput) runtime.preFaderOutputBuffer.clear(0, job.sampleCount);
    if (runtime.needsRoutedOutput) runtime.routedOutputBuffer.clear(0, job.sampleCount);
    bool skipMixOutput = false;
    if (job.kind == TrackStageKind::playback) {
        TimelineEngine::mixRange(track, job.rangeStart, 0, job.sampleCount);
        TimelineEngine::scheduleMidi(*job.graph, track, job.rangeStart, job.sampleCount);
        if (!runtime.instrumentTrack) {
            runtime.processTimelineInputDelay(runtime.mixBuffer, job.sampleCount,
                                              runtime.lowLatencyPdcBypassActive());
            TimelineEngine::mergeTimelineAndLiveInput(track, job.sampleCount);
        }
        const auto inputActive =
            job.allowIdleSuspend && runtime.playbackInputActive(job.sampleCount);
        const auto skipProcessing =
            job.allowIdleSuspend && runtime.idleSuspension.suspended() && !inputActive;
        if (!skipProcessing) {
            if (runtime.idleSuspension.suspended()) runtime.resetIdleSuspension();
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
        } else {
            // A suspended Track still advances its native effects so playback
            // resumes exactly where an offline render would be.
            runtime.effects().advanceSilence(job.sampleCount);
            if (!runtime.hasPostEffectClips)
                skipMixOutput = true;
            else
                runtime.processedBuffer.clear(0, job.sampleCount);
        }
    } else if (runtime.instrumentTrack) {
        TimelineEngine::processLiveInstrumentTrack(*job.graph, track, job.sampleCount,
                                                   job.rangeStart, job.playing);
    } else {
        if (!runtime.monitorInput || runtime.audioInputChannel < 0) return;
        const auto position = job.graph->transportAt(job.rangeStart, false);
        runtime.effects().process(runtime.liveInputBuffer.getArrayOfReadPointers(), 2,
                                  runtime.processedBuffer.getArrayOfWritePointers(), 2,
                                  job.sampleCount, nullptr, runtime.deviceAutomation,
                                  job.rangeStart, false, &runtime.effectAlignment, &position);
    }
    if (!skipMixOutput)
        TimelineEngine::mixTrackOutput(track, job.rangeStart, job.sampleCount,
                                       job.transportGainStart, job.transportGainStep, job.playing);
    if (!job.measureLoad) return;
    const auto elapsed = std::chrono::duration_cast<std::chrono::microseconds>(
                             std::chrono::steady_clock::now() - started)
                             .count();
    runtime.windowProcessingTotalUs += static_cast<std::uint64_t>(elapsed);
    runtime.windowProcessingMaximumUs =
        std::max(runtime.windowProcessingMaximumUs, static_cast<std::uint64_t>(elapsed));
    ++runtime.windowProcessingCount;
}

}  // namespace riffra
