#include "TrackProcessingPool.h"

#include <algorithm>
#include <chrono>
#include <cstddef>
#include <cstring>
#include <limits>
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
#elif JUCE_MAC
#include <sys/sysctl.h>
#elif JUCE_LINUX
#include <cctype>
#include <filesystem>
#include <fstream>
#include <set>
#include <string>
#endif

#include "TimelineEngine.h"

namespace riffra {

namespace {

constexpr std::size_t kPausesPerYield = 1024;
constexpr std::size_t kPausesPerClockCheck = 32;
constexpr std::uint32_t kEmptySlot = std::numeric_limits<std::uint32_t>::max();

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

[[nodiscard]] std::uint32_t detectPhysicalCoreCount() noexcept {
    const auto logical = std::max(1u, std::thread::hardware_concurrency());
    std::uint32_t detected = 0;
#if JUCE_WINDOWS
    try {
        DWORD length = 0;
        GetLogicalProcessorInformationEx(RelationProcessorCore, nullptr, &length);
        if (GetLastError() == ERROR_INSUFFICIENT_BUFFER && length > 0) {
            constexpr std::size_t kHeaderSize =
                offsetof(SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX, Processor);
            std::vector<std::byte> buffer(length);
            if (GetLogicalProcessorInformationEx(
                    RelationProcessorCore,
                    reinterpret_cast<PSYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>(buffer.data()),
                    &length) != FALSE) {
                std::size_t offset = 0;
                while (offset + kHeaderSize <= length) {
                    LOGICAL_PROCESSOR_RELATIONSHIP relationship{};
                    DWORD size = 0;
                    std::memcpy(&relationship,
                                buffer.data() + offset +
                                    offsetof(SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX, Relationship),
                                sizeof(relationship));
                    std::memcpy(&size,
                                buffer.data() + offset +
                                    offsetof(SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX, Size),
                                sizeof(size));
                    if (size < kHeaderSize || offset + size > length) break;
                    if (relationship == RelationProcessorCore) ++detected;
                    offset += size;
                }
            }
        }
    } catch (...) {
        detected = 0;
    }
#elif JUCE_MAC
    int physical = 0;
    std::size_t size = sizeof(physical);
    if (sysctlbyname("hw.physicalcpu", &physical, &size, nullptr, 0) == 0 && physical > 0)
        detected = static_cast<std::uint32_t>(physical);
#elif JUCE_LINUX
    try {
        std::set<std::pair<int, int>> uniqueCores;
        for (const auto& entry : std::filesystem::directory_iterator("/sys/devices/system/cpu")) {
            if (!entry.is_directory()) continue;
            const auto name = entry.path().filename().string();
            if (name.size() <= 3 || name.compare(0, 3, "cpu") != 0) continue;
            const auto digits = std::all_of(name.begin() + 3, name.end(), [](const char ch) {
                return std::isdigit(static_cast<unsigned char>(ch)) != 0;
            });
            if (!digits) continue;
            const auto topology = entry.path() / "topology";
            std::ifstream packageFile(topology / "physical_package_id");
            std::ifstream coreFile(topology / "core_id");
            int packageId = 0;
            int coreId = 0;
            if (packageFile >> packageId && coreFile >> coreId)
                uniqueCores.emplace(packageId, coreId);
        }
        if (!uniqueCores.empty()) detected = static_cast<std::uint32_t>(uniqueCores.size());
    } catch (...) {
        detected = 0;
    }
#endif
    if (detected == 0) detected = std::max(1u, logical / 2);
    return std::clamp(detected, 1u, logical);
}

void mixIncomingSidechain(Track& track, const std::span<MixerRoute* const> routes,
                          const TrackStageJob& job) noexcept {
    if (routes.empty()) return;
    track.runtime->effects().clearSidechainBuffers();
    for (auto* route : routes) route->mix(job.sampleCount, job.rangeStart, job.playing);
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

void processMixerChannel(MixerChannel& channel, const TrackStageJob& job) noexcept {
    const auto position =
        job.graph->transportAt(job.rangeStart - channel.inputLatency, job.playing);
    channel.process(job.sampleCount, job.rangeStart, job.playing, &position);
}

}  // namespace

class TrackProcessingPool::Worker final : public juce::Thread {
public:
    Worker(TrackProcessingPool& pool, const std::size_t index, const bool realtime)
        : Thread("Riffra track processing"),
          owner(pool),
          workerIndex(index),
          isRealtimeThread(realtime) {}

    void run() override {
        const ScopedProAudioPriority priority(isRealtimeThread);
        for (;;) {
            if (!awaitStage()) return;
            for (;;) {
                owner.processAvailableWork(this);
                auto expected = State::running;
                if (state.compare_exchange_strong(expected, State::idle, std::memory_order_seq_cst,
                                                  std::memory_order_seq_cst))
                    break;
                if (expected == State::runningNotified) {
                    state.store(State::running, std::memory_order_seq_cst);
                    continue;
                }
                if (expected == State::stopping) return;
            }
        }
    }

    void offerWork() noexcept {
        state.store(State::ready, std::memory_order_release);
        state.notify_one();
    }

    [[nodiscard]] bool tryOfferFromIdle() noexcept {
        auto expected = State::idle;
        if (!state.compare_exchange_strong(expected, State::ready, std::memory_order_seq_cst,
                                           std::memory_order_seq_cst))
            return false;
        state.notify_one();
        return true;
    }

    [[nodiscard]] bool tryNotifyRunning() noexcept {
        auto expected = State::running;
        return state.compare_exchange_strong(expected, State::runningNotified,
                                             std::memory_order_seq_cst, std::memory_order_seq_cst);
    }

    void retractOffer() noexcept {
        auto expected = State::ready;
        state.compare_exchange_strong(expected, State::idle, std::memory_order_acq_rel,
                                      std::memory_order_acquire);
    }

    void finishStage() noexcept {
        for (auto pauses = std::size_t{0};; ++pauses) {
            const auto current = state.load(std::memory_order_acquire);
            if (current == State::idle || current == State::stopping) return;
            cpuRelax();
            if (pauses % kPausesPerYield == kPausesPerYield - 1) std::this_thread::yield();
        }
    }

    void requestStop() noexcept {
        state.store(State::stopping, std::memory_order_release);
        state.notify_one();
    }

private:
    enum class State { idle, ready, running, runningNotified, stopping };

    [[nodiscard]] bool awaitStage() noexcept {
        const auto poll = owner.stagePollBudget > std::chrono::microseconds::zero();
        auto deadline = std::chrono::steady_clock::time_point{};
        std::size_t pauses = 0;
        for (;;) {
            const auto current = state.load(std::memory_order_acquire);
            if (current == State::ready) {
                auto expected = State::ready;
                if (state.compare_exchange_strong(expected, State::running,
                                                  std::memory_order_acq_rel,
                                                  std::memory_order_relaxed))
                    return true;
                continue;
            }
            if (current == State::stopping) return false;
            if (!poll || workerIndex >= owner.pollWorkerLimit.load(std::memory_order_acquire)) {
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
    const std::size_t workerIndex;
    const bool isRealtimeThread;
    alignas(64) std::atomic<State> state{State::idle};
};

int TrackProcessingPool::defaultWorkerCount(const bool offline) noexcept {
    const auto cores =
        offline ? std::max(1u, std::thread::hardware_concurrency()) : detectPhysicalCoreCount();
    return std::max(0, static_cast<int>(cores) - 1);
}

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
            auto worker = std::make_unique<Worker>(*this, index, realtimeThreads);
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
    pollWorkerLimit.store(0, std::memory_order_release);
    dispatchActive.store(false, std::memory_order_release);
    for (auto& worker : workers) worker->requestStop();
    for (auto& worker : workers) worker->waitForThreadToExit(-1);
}

void TrackProcessingPool::beginDispatch() noexcept {
    dispatchActive.store(true, std::memory_order_release);
}

void TrackProcessingPool::endDispatch() noexcept {
    dispatchActive.store(false, std::memory_order_release);
    pollWorkerLimit.store(0, std::memory_order_release);
}

void TrackProcessingPool::prepareDagOrder(PreparedTimeline::TrackDag& dag) noexcept {
    const auto generation = dispatchOrderGeneration.load(std::memory_order_relaxed);
    if (dag.orderValid && dag.sortedGeneration == generation) return;
    dag.sortedGeneration = generation;
    dag.orderValid = true;
    const auto rootCount = dag.roots.size();
    if (rootCount < 2) return;
    for (std::size_t slot = 0; slot < rootCount; ++slot) {
        const auto index = dag.roots[slot];
        const auto& runtime = *dag.nodes[index].track->runtime;
        dag.sortedEntries[slot] = {
            std::max(runtime.windowAverageUs.load(std::memory_order_relaxed),
                     runtime.windowMaximumUs.load(std::memory_order_relaxed)),
            index};
    }
    std::sort(dag.sortedEntries.begin(), dag.sortedEntries.end(),
              [](const PreparedTimeline::TrackDag::DispatchEntry& left,
                 const PreparedTimeline::TrackDag::DispatchEntry& right) {
                  return left.costUs != right.costUs ? left.costUs > right.costUs
                                                     : left.index < right.index;
              });
    for (std::size_t slot = 0; slot < rootCount; ++slot)
        dag.sortedRoots[slot] = dag.sortedEntries[slot].index;
}

std::uint32_t TrackProcessingPool::tryPopReadyTrack() noexcept {
    auto pos = dagReadIndex.load(std::memory_order_relaxed);
    for (;;) {
        const auto written = dagWriteIndex.load(std::memory_order_seq_cst);
        if (pos >= written) return kEmptySlot;
        if (dagReadIndex.compare_exchange_weak(pos, pos + 1, std::memory_order_acq_rel,
                                               std::memory_order_relaxed)) {
            std::uint32_t trackIndex = kEmptySlot;
            while ((trackIndex = activeDag->readySlots[pos].load(std::memory_order_acquire)) ==
                   kEmptySlot)
                cpuRelax();
            return trackIndex;
        }
    }
}

void TrackProcessingPool::wakeDagWorkers(std::size_t needed, const Worker* const self) noexcept {
    if (needed == 0 || workers.empty()) return;
    for (auto& worker : workers) {
        if (worker.get() == self) continue;
        if (worker->tryOfferFromIdle() && --needed == 0) return;
    }
    for (auto& worker : workers) {
        if (worker.get() == self) continue;
        (void)worker->tryNotifyRunning();
    }
    for (auto& worker : workers) {
        if (worker.get() == self) continue;
        if (worker->tryOfferFromIdle() && --needed == 0) return;
    }
}

void TrackProcessingPool::processDagWork(const bool isCaller, const Worker* const self) noexcept {
    juce::ScopedNoDenormals noDenormals;
    auto& dag = *activeDag;
    const auto currentJob = job;
    std::size_t spinPauses = 0;
    for (;;) {
        const auto trackIndex = tryPopReadyTrack();
        if (trackIndex == kEmptySlot) {
            if (!isCaller || dagRemainingTracks.load(std::memory_order_acquire) == 0) return;
            cpuRelax();
            if (++spinPauses % kPausesPerYield == 0) std::this_thread::yield();
            continue;
        }
        spinPauses = 0;
        const auto& node = dag.nodes[trackIndex];
        auto& track = *node.track;
        if (currentJob.kind == TrackStageKind::live && !track.runtime->requiresLiveProcessing()) {
            mixIncomingSidechain(track, node.incomingSidechainRoutes, currentJob);
        } else {
            processTrackStage(track, currentJob, node.incomingSidechainRoutes);
        }
        std::size_t unblocked = 0;
        for (const auto dependent : node.dependents) {
            if (dag.remainingDependencies[dependent].fetch_sub(1, std::memory_order_acq_rel) == 1) {
                const auto slot = dagWriteIndex.fetch_add(1, std::memory_order_seq_cst);
                dag.readySlots[slot].store(dependent, std::memory_order_release);
                ++unblocked;
            }
        }
        if (unblocked > 0 && !workers.empty()) {
            const auto written = dagWriteIndex.load(std::memory_order_relaxed);
            const auto read = dagReadIndex.load(std::memory_order_relaxed);
            const auto ready = written > read ? written - read : std::size_t{0};
            const auto needed = std::max(unblocked, ready);
            if (needed > 1) wakeDagWorkers(needed - 1, self);
        }
        dagRemainingTracks.fetch_sub(1, std::memory_order_acq_rel);
    }
}

void TrackProcessingPool::processMixerWork() noexcept {
    juce::ScopedNoDenormals noDenormals;
    const auto currentChannels = channels;
    const auto currentJob = job;
    const auto count = currentChannels.size();
    for (;;) {
        const auto index = nextChannel.fetch_add(1, std::memory_order_relaxed);
        if (index >= count) return;
        processMixerChannel(*currentChannels[index], currentJob);
    }
}

void TrackProcessingPool::processAvailableWork(const Worker* const self) noexcept {
    if (activeDag != nullptr)
        processDagWork(false, self);
    else
        processMixerWork();
}

void TrackProcessingPool::runTracks(PreparedTimeline::TrackDag& dag,
                                    const TrackStageJob& currentJob,
                                    const std::size_t nextStageWorkers) noexcept {
    const auto total = dag.nodes.size();
    if (total == 0) return;
    auto activeCount = total;
    std::size_t singleActive = 0;
    if (currentJob.kind == TrackStageKind::live) {
        activeCount = 0;
        for (std::size_t index = 0; index < total; ++index) {
            const auto& node = dag.nodes[index];
            if (!node.track->runtime->requiresLiveProcessing() &&
                node.incomingSidechainRoutes.empty())
                continue;
            if (activeCount++ == 0) singleActive = index;
        }
        if (activeCount == 0) return;
        if (activeCount == 1) {
            const auto& node = dag.nodes[singleActive];
            if (node.track->runtime->requiresLiveProcessing())
                processTrackStage(*node.track, currentJob, node.incomingSidechainRoutes);
            else
                mixIncomingSidechain(*node.track, node.incomingSidechainRoutes, currentJob);
            return;
        }
    } else if (total == 1) {
        const auto& node = dag.nodes[0];
        processTrackStage(*node.track, currentJob, node.incomingSidechainRoutes);
        return;
    }

    prepareDagOrder(dag);
    const auto rootCount = dag.sortedRoots.size();
    if (rootCount == 0) return;
    for (std::size_t index = 0; index < total; ++index)
        dag.remainingDependencies[index].store(dag.nodes[index].dependencyCount,
                                               std::memory_order_relaxed);
    for (std::size_t slot = 0; slot < rootCount; ++slot)
        dag.readySlots[slot].store(dag.sortedRoots[slot], std::memory_order_relaxed);
    for (std::size_t slot = rootCount; slot < total; ++slot)
        dag.readySlots[slot].store(kEmptySlot, std::memory_order_relaxed);

    activeDag = &dag;
    channels = {};
    job = currentJob;
    dagWriteIndex.store(rootCount, std::memory_order_relaxed);
    dagReadIndex.store(0, std::memory_order_relaxed);
    dagRemainingTracks.store(total, std::memory_order_relaxed);

    if (workers.empty()) {
        processDagWork(true, nullptr);
        return;
    }

    pollWorkerLimit.store(0, std::memory_order_release);
    const auto initialWorkers =
        std::min({workers.size(), activeCount - 1, rootCount > 0 ? rootCount - 1 : std::size_t{0}});
    for (std::size_t index = 0; index < initialWorkers; ++index) workers[index]->offerWork();
    processDagWork(true, nullptr);
    if (dispatchActive.load(std::memory_order_relaxed) && nextStageWorkers > 0)
        pollWorkerLimit.store(std::min(workers.size(), nextStageWorkers),
                              std::memory_order_release);
    for (auto& worker : workers) worker->retractOffer();
    for (auto& worker : workers) worker->finishStage();
}

void TrackProcessingPool::runMixer(const std::span<MixerChannel* const> currentChannels,
                                   const int sampleCount, const std::int64_t rangeStart,
                                   const bool playing, const PreparedTimeline& graph,
                                   const bool keepWarm) noexcept {
    if (currentChannels.empty()) return;
    activeDag = nullptr;
    channels = currentChannels;
    job.sampleCount = sampleCount;
    job.rangeStart = rangeStart;
    job.playing = playing;
    job.graph = &graph;
    std::size_t activeCount = 0;
    std::size_t firstActive = 0;
    for (std::size_t index = 0; index < currentChannels.size(); ++index) {
        if (!currentChannels[index]->requiresProcessing(sampleCount, rangeStart, playing)) continue;
        if (activeCount++ == 0) firstActive = index;
    }
    if (activeCount == 0) {
        for (auto* channel : currentChannels) {
            channel->effects->advanceSilence(sampleCount);
            channel->output.clear(0, sampleCount);
        }
        return;
    }
    if (activeCount == 1) {
        juce::ScopedNoDenormals noDenormals;
        for (std::size_t index = 0; index < currentChannels.size(); ++index) {
            if (index == firstActive) {
                processMixerChannel(*currentChannels[index], job);
            } else {
                currentChannels[index]->effects->advanceSilence(sampleCount);
                currentChannels[index]->output.clear(0, sampleCount);
            }
        }
        return;
    }
    if (workers.empty()) {
        nextChannel.store(0, std::memory_order_relaxed);
        processMixerWork();
        return;
    }
    pollWorkerLimit.store(0, std::memory_order_release);
    const auto workerCount = std::min(workers.size(), activeCount - 1);
    nextChannel.store(0, std::memory_order_relaxed);
    for (std::size_t index = 0; index < workerCount; ++index) workers[index]->offerWork();
    processMixerWork();
    if (keepWarm && dispatchActive.load(std::memory_order_relaxed))
        pollWorkerLimit.store(workers.size(), std::memory_order_release);
    for (std::size_t index = 0; index < workerCount; ++index) workers[index]->retractOffer();
    for (std::size_t index = 0; index < workerCount; ++index) workers[index]->finishStage();
}

void processTrackStage(Track& track, const TrackStageJob& job,
                       const std::span<MixerRoute* const> incomingSidechainRoutes) noexcept {
    juce::ScopedNoDenormals noDenormals;
    auto& runtime = *track.runtime;
    const auto started = job.measureLoad ? std::chrono::steady_clock::now()
                                         : std::chrono::steady_clock::time_point{};
    runtime.trackOutputBuffer.clear(0, job.sampleCount);
    if (runtime.needsPreFaderOutput) runtime.preFaderOutputBuffer.clear(0, job.sampleCount);
    if (runtime.needsRoutedOutput) runtime.routedOutputBuffer.clear(0, job.sampleCount);
    mixIncomingSidechain(track, incomingSidechainRoutes, job);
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
            job.allowIdleSuspend && runtime.playbackInputActive(job.sampleCount, job.rangeStart);
        const auto skipProcessing =
            job.allowIdleSuspend && runtime.idleSuspension.suspended() && !inputActive;
        if (!skipProcessing) {
            if (runtime.idleSuspension.suspended()) runtime.resetIdleSuspension();
            const auto previewRevision = runtime.deviceAutomationPreviews.currentRevision();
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
            runtime.deviceAutomationPreviews.markProcessed(previewRevision);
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
        const auto previewRevision = runtime.deviceAutomationPreviews.currentRevision();
        const auto position = job.graph->transportAt(job.rangeStart, false);
        runtime.effects().process(runtime.liveInputBuffer.getArrayOfReadPointers(), 2,
                                  runtime.processedBuffer.getArrayOfWritePointers(), 2,
                                  job.sampleCount, nullptr, runtime.deviceAutomation,
                                  job.rangeStart, false, &runtime.effectAlignment, &position);
        runtime.deviceAutomationPreviews.markProcessed(previewRevision);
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
