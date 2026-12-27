#include "TimelineEngine.h"

#include <algorithm>
#include <cmath>
#include <limits>
#include <thread>
#include <utility>

#include "TimelineSnapshotBuilder.h"
#include "effects/InternalEffectRuntime.h"

namespace riffra {

float fadeEnvelope(const float progress, const int fadeShape) noexcept {
    switch (fadeShape) {
        case 0:
            return progress;
        case 2:
            return progress * progress * (3.0f - 2.0f * progress);
        default:
            return std::sin(juce::MathConstants<float>::halfPi * progress);
    }
}

TimelineEngine::TimelineEngine(const bool offline)
    : offlineMode(offline),
      pool(std::make_unique<TrackProcessingPool>(TrackProcessingPool::defaultWorkerCount(offline),
                                                 offline
                                                     ? TrackProcessingPool::offlineStagePollBudget
                                                     : TrackProcessingPool::realtimeStagePollBudget,
                                                 !offline)),
      recordingCapture(std::make_unique<RecordingCaptureRuntime>()) {
    if (!offlineMode) readAheadThread.startThread();
    publishFrame(realtime);
}

TimelineEngine::ScopedBatchDispatch::ScopedBatchDispatch(TimelineEngine& owner) noexcept
    : engine(owner) {
    if (engine.batchDispatchDepth++ == 0) engine.pool->beginDispatch();
}

TimelineEngine::ScopedBatchDispatch::~ScopedBatchDispatch() noexcept {
    if (--engine.batchDispatchDepth == 0) engine.pool->endDispatch();
}

TimelineEngine::~TimelineEngine() {
    // The audio callback has stopped, so no thread references a graph.
    realtime.graph = nullptr;
    graphRegistry.access([](ControlGraphRegistry::State& graphs) {
        graphs.pending.reset();
        graphs.latestCommitted = nullptr;
        graphs.committed.clear();
    });
    if (readAheadThread.isThreadRunning()) readAheadThread.stopThread(3000);
}

void TimelineEngine::closeTrackLoadWindow() noexcept {
    if (realtime.graph == nullptr) return;
    pool->invalidateDispatchOrder();
    for (const auto& track : realtime.graph->tracks) {
        auto& runtime = *track->runtime;
        const auto average = runtime.windowProcessingCount == 0
                                 ? 0
                                 : runtime.windowProcessingTotalUs / runtime.windowProcessingCount;
        runtime.windowAverageUs.store(static_cast<std::uint32_t>(average),
                                      std::memory_order_release);
        runtime.windowMaximumUs.store(static_cast<std::uint32_t>(runtime.windowProcessingMaximumUs),
                                      std::memory_order_release);
        runtime.windowProcessingTotalUs = 0;
        runtime.windowProcessingMaximumUs = 0;
        runtime.windowProcessingCount = 0;
    }
}

void TimelineEngine::setProjectBoundaryCallback(std::function<void(std::uint64_t)> callback) {
    graphRegistry.access([this, &callback](ControlGraphRegistry::State&) {
        projectBoundaryCallback = std::move(callback);
    });
}

InstrumentProcessContext TimelineEngine::instrumentProcessContext(const PreparedTimeline& prepared,
                                                                  const std::int64_t rangeStart,
                                                                  const bool playing) noexcept {
    const auto sample = std::max<std::int64_t>(0, rangeStart);
    const auto tick = prepared.timebase.sampleToTick(sample, prepared.outputSampleRate);
    const auto exactTick = prepared.timebase.sampleToExactTick(sample, prepared.outputSampleRate);
    const auto meter = prepared.timebase.meterAt(exactTick);
    InstrumentProcessContext context{
        static_cast<std::uint64_t>(sample),
        prepared.timebase.tempoAt(tick),
        exactTick / static_cast<double>(prepared.timebase.ppq),
        meter.bar,
        meter.numerator,
        meter.denominator,
        playing,
    };
    context.transport = prepared.transportAt(sample, playing);
    return context;
}

void TimelineEngine::setPluginStepDispatch(PluginStepDispatch dispatch) {
    pluginStepDispatch = std::move(dispatch);
}

void TimelineEngine::cancelSnapshotLoad() noexcept {
    std::shared_ptr<CancellationToken> active;
    {
        const std::lock_guard lock(snapshotLoadMutex);
        active = activeSnapshotLoad;
    }
    if (active != nullptr) active->cancel();
}

SnapshotLoadResult TimelineEngine::loadSnapshot(const TimelineSnapshotSpec& snapshot,
                                                juce::AudioFormatManager& formats,
                                                const double outputSampleRate,
                                                const int maximumBlockSize, juce::String& error,
                                                const bool commitImmediately,
                                                const LoadObserver& observer) {
    std::unique_ptr<PreparedTimeline> prepared;
    auto cancellation = std::make_shared<CancellationToken>();
    {
        const std::lock_guard lock(snapshotLoadMutex);
        activeSnapshotLoad = cancellation;
    }
    const auto releaseActive = juce::ScopeGuard([this, &cancellation] {
        const std::lock_guard lock(snapshotLoadMutex);
        if (activeSnapshotLoad == cancellation) activeSnapshotLoad.reset();
    });
    const auto discardPrepared = [this, &prepared] {
        if (prepared == nullptr) return;
        runPluginStep(pluginStepDispatch, [&prepared] { prepared.reset(); });
    };
    auto result = SnapshotLoadResult::failed;
    try {
        TimelineSnapshotBuilder builder(*this, observer, pluginStepDispatch, cancellation.get());
        if (!builder.build(snapshot, formats, outputSampleRate, maximumBlockSize, prepared,
                           error)) {
            result =
                builder.wasCancelled() ? SnapshotLoadResult::cancelled : SnapshotLoadResult::failed;
        } else {
            graphRegistry.access([&prepared](ControlGraphRegistry::State& graphs) {
                graphs.pending = std::move(prepared);
            });
            result =
                !commitImmediately || commitPreparedSnapshot(error) == RealtimeRequest::accepted
                    ? SnapshotLoadResult::prepared
                    : SnapshotLoadResult::failed;
        }
    } catch (...) {
        discardPrepared();
        instrumentCache.trim();
        throw;
    }
    if (result != SnapshotLoadResult::prepared) {
        discardPrepared();
        instrumentCache.trim();
    }
    return result;
}

namespace {

/// Effect chain that owns one device, with the latency its input already carries.
struct ChainLocation final {
    PluginChain& chain;
    const PluginChainAlignment& alignment;
    std::int64_t inputLatency = 0;
};

std::int64_t effectChainInputLatency(const TrackRuntime& runtime) noexcept {
    return runtime.routeLatencySamples - runtime.effectLatencySamples();
}

std::optional<ChainLocation> locateEffect(PreparedTimeline& graph, const juce::String& deviceId) {
    for (const auto& track : graph.tracks) {
        auto& runtime = *track->runtime;
        if (runtime.effects().findRuntime(deviceId) != nullptr)
            return ChainLocation{runtime.effects(), runtime.effectAlignment,
                                 effectChainInputLatency(runtime)};
    }
    auto& mixer = graph.mixer;
    for (const auto& bus : mixer.buses)
        if (bus->effects->findRuntime(deviceId) != nullptr)
            return ChainLocation{*bus->effects, bus->effectAlignment, bus->inputLatency};
    if (mixer.masterEffects->findRuntime(deviceId) != nullptr)
        return ChainLocation{*mixer.masterEffects, mixer.masterEffectAlignment,
                             mixer.masterInputLatency};
    return std::nullopt;
}

}  // namespace

bool TimelineEngine::prepareOutputCapture(const std::vector<OfflineCaptureTarget>& targets,
                                          juce::String& error) {
    auto* graph = realtime.graph;
    if (!offlineMode || graph == nullptr || !outputCaptures.empty()) {
        error = "Output capture requires a prepared offline graph.";
        return false;
    }
    std::vector<std::unique_ptr<OutputCapture>> captures;
    for (const auto& target : targets) {
        auto capture = std::make_unique<OutputCapture>();
        std::int64_t latency = static_cast<std::int64_t>(graph->summary.maximumLatencySamples);
        switch (target.kind) {
            case OfflineCaptureKind::track:
            case OfflineCaptureKind::trackSource: {
                const auto* track = graph->findTrack(target.id);
                if (track == nullptr) {
                    error = "Capture track is missing: " + target.id;
                    return false;
                }
                const auto& runtime = *track->runtime;
                if (target.kind == OfflineCaptureKind::track) {
                    capture->source = &runtime.trackOutputBuffer;
                    capture->mutedBy = &runtime;
                    latency = runtime.routeLatencySamples;
                } else {
                    capture->source = &runtime.mixBuffer;
                    latency = effectChainInputLatency(runtime);
                }
                break;
            }
            case OfflineCaptureKind::bus: {
                const auto* bus = graph->mixer.findBus(target.id);
                if (bus == nullptr) {
                    error = "Capture bus is missing: " + target.id;
                    return false;
                }
                capture->source = &bus->output;
                latency = bus->outputLatency;
                break;
            }
            case OfflineCaptureKind::effectInput:
            case OfflineCaptureKind::effectOutput: {
                const auto location = locateEffect(*graph, target.id);
                if (!location.has_value()) {
                    error = "Capture effect is missing: " + target.id;
                    return false;
                }
                const auto observesInput = target.kind == OfflineCaptureKind::effectInput;
                capture->source = location->chain.prepareTap(
                    target.id,
                    observesInput ? PluginChainTapPoint::input : PluginChainTapPoint::output,
                    graph->preparedBlockSize);
                latency = location->inputLatency +
                          location->chain.inputLatencySamples(target.id, location->alignment);
                if (!observesInput)
                    latency += location->chain.findRuntime(target.id)->latencySamples();
                break;
            }
            case OfflineCaptureKind::master:
                break;
        }
        const auto delay =
            static_cast<std::int64_t>(graph->summary.maximumLatencySamples) - latency;
        if (delay < 0 || delay >= std::numeric_limits<int>::max()) {
            error = "Capture latency is invalid: " + target.id;
            return false;
        }
        capture->delay.prepare(static_cast<int>(delay));
        capture->scratch.setSize(2, graph->preparedBlockSize);
        capture->output.setSize(2, graph->preparedBlockSize);
        captures.push_back(std::move(capture));
    }
    outputCaptures = std::move(captures);
    return true;
}

bool TimelineEngine::attachGainReductionTrace(const juce::String& deviceId,
                                              effects::GainReductionTrace& trace,
                                              juce::String& error) {
    auto* graph = realtime.graph;
    if (!offlineMode || graph == nullptr) {
        error = "Gain reduction recording requires a prepared offline graph.";
        return false;
    }
    const auto location = locateEffect(*graph, deviceId);
    auto* effect = location.has_value() ? location->chain.findInternalEffect(deviceId) : nullptr;
    if (effect == nullptr || !effect->reportsGainReduction()) {
        error = "Effect does not report gain reduction: " + deviceId;
        return false;
    }
    effect->attachGainReductionTrace(
        &trace, location->chain.inputLatencySamples(deviceId, location->alignment) +
                    effect->latencySamples());
    return true;
}

const juce::AudioBuffer<float>& TimelineEngine::captureBuffer(
    const std::size_t index) const noexcept {
    return outputCaptures[index]->output;
}

RealtimeRequest TimelineEngine::commitPreparedSnapshot(juce::String& error) {
    reclaimRetiredGraphs();
    return graphRegistry.access([this, &error](ControlGraphRegistry::State& graphs) {
        if (graphs.pending == nullptr) {
            error = "No prepared Timeline snapshot is available.";
            return RealtimeRequest::rejected;
        }
        if (graphs.committed.size() >= ControlGraphRegistry::kRetireCapacity) {
            error = "Retired Arrangement Graphs are still waiting to be destroyed.";
            return RealtimeRequest::queueFull;
        }
        auto& candidate = *graphs.pending;
        const auto crossesProjectBoundary =
            graphs.latestCommitted == nullptr ||
            graphs.latestCommitted->projectId != candidate.projectId;
        candidate.meterEpoch = crossesProjectBoundary ? graphs.projectMeterEpoch + 1
                                                      : graphs.latestCommitted->meterEpoch;
        candidate.serial = graphs.nextSerial;
        // Replace every prepared chain's routing table before the graph can
        // become audible. The chains are private to this snapshot; the device
        // instances they carry are shared with the playing graph.
        for (const auto& track : candidate.tracks)
            if (!track->runtime->effects().adopt(track->effects)) {
                error = "The prepared effect chain does not match its Track: " + track->id;
                return RealtimeRequest::rejected;
            }
        for (const auto& bus : candidate.mixer.buses)
            if (!bus->effects->adopt(bus->effectSpecs)) {
                error = "The prepared effect chain does not match its bus: " + bus->id;
                return RealtimeRequest::rejected;
            }
        if (!candidate.mixer.masterEffects->adopt(candidate.mixer.masterEffectSpecs)) {
            error = "The prepared effect chain does not match the master.";
            return RealtimeRequest::rejected;
        }
        for (const auto& track : candidate.tracks) {
            if (!track->pendingInstrumentReuse.has_value()) continue;
            auto* instrument = track->runtime->instrument();
            if (instrument != nullptr && instrument->vst3Rack() != nullptr)
                applyPluginReuse(*instrument->vst3Rack(), *track->pendingInstrumentReuse);
            track->pendingInstrumentReuse.reset();
        }
        RealtimeCommand publish;
        publish.kind = RealtimeCommand::Kind::publishGraph;
        publish.graph = &candidate;
        if (!submit(publish).has_value()) {
            error = "The realtime command queue is full.";
            return RealtimeRequest::queueFull;
        }
        ++graphs.nextSerial;
        if (crossesProjectBoundary) graphs.projectMeterEpoch = candidate.meterEpoch;
        graphs.devicesNeedReprepare = false;
        graphs.latestCommitted = &candidate;
        graphs.committed.push_back(std::move(graphs.pending));
        if (crossesProjectBoundary && projectBoundaryCallback != nullptr)
            projectBoundaryCallback(candidate.meterEpoch);
        return RealtimeRequest::accepted;
    });
}

void TimelineEngine::discardPreparedSnapshot() noexcept {
    std::unique_ptr<PreparedTimeline> discarded;
    graphRegistry.access([&discarded](ControlGraphRegistry::State& graphs) {
        discarded = std::move(graphs.pending);
    });
    discarded.reset();
    instrumentCache.trim();
}

bool TimelineEngine::hasPreparedSnapshot() const {
    return graphRegistry.access(
        [](const ControlGraphRegistry::State& graphs) { return graphs.pending != nullptr; });
}

std::size_t TimelineEngine::reclaimRetiredGraphs() {
    const auto count = graphRegistry.reclaim(retiredGraphs);
    if (count != 0) instrumentCache.trim();
    return count;
}

std::optional<std::uint64_t> TimelineEngine::submit(RealtimeCommand command) noexcept {
    const std::lock_guard lock(ownerMutex);
    command.commandSequence = nextCommandSequence;
    if (owner.load(std::memory_order_relaxed) == RealtimeOwner::control) {
        applyRealtimeCommand(realtime, command);
        publishFrame(realtime);
    } else if (!realtimeCommands.tryPush(command)) {
        return std::nullopt;
    }
    return nextCommandSequence++;
}

bool TimelineEngine::waitUntilApplied(const std::uint64_t commandSequence,
                                      const std::chrono::milliseconds timeout) const {
    const auto deadline = std::chrono::steady_clock::now() + timeout;
    while (realtimeFrame.read().appliedCommandSequence < commandSequence) {
        if (std::chrono::steady_clock::now() >= deadline) return false;
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
    }
    return true;
}

bool TimelineEngine::waitForCommandApplied(const std::uint64_t commandSequence,
                                           const std::chrono::milliseconds timeout) const {
    return waitUntilApplied(commandSequence, timeout);
}

void TimelineEngine::waitForCommandApplied(const std::uint64_t commandSequence) const {
    waitUntilApplied(commandSequence);
}

void TimelineEngine::waitUntilApplied(const std::uint64_t commandSequence) const {
    while (realtimeFrame.read().appliedCommandSequence < commandSequence)
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
}

void TimelineEngine::setRealtimeOwner(const RealtimeOwner next) {
    const std::lock_guard lock(ownerMutex);
    if (next == RealtimeOwner::control) {
        drainRealtimeCommands(realtime);
        publishFrame(realtime);
    }
    owner.store(next, std::memory_order_release);
}

void TimelineEngine::audioDeviceStarted() {
    graphRegistry.access(
        [](ControlGraphRegistry::State& graphs) { graphs.devicesNeedReprepare = true; });
    // Input played while no device ran would sound late; it is counted as dropped.
    LiveMidiEvent stale;
    while (liveMidi.tryPopNonRealtime(stale))
        liveMidiQueueDrops.fetch_add(1, std::memory_order_relaxed);
    RealtimeCommand started;
    started.kind = RealtimeCommand::Kind::deviceStarted;
    // The callback has not started yet, so the control side still owns the
    // state and applies the command immediately.
    (void)submit(started);
    setRealtimeOwner(RealtimeOwner::audio);
}

std::optional<std::uint64_t> TimelineEngine::startPreparing() noexcept {
    RealtimeCommand command;
    command.kind = RealtimeCommand::Kind::setStarting;
    return submit(command);
}

std::optional<std::uint64_t> TimelineEngine::play() noexcept {
    RealtimeCommand command;
    command.kind = RealtimeCommand::Kind::play;
    return submit(command);
}

std::optional<std::uint64_t> TimelineEngine::pause() noexcept {
    if (realtimeFrame.read().recordingPhase != RecordingPhase::idle) return std::nullopt;
    RealtimeCommand command;
    command.kind = RealtimeCommand::Kind::pause;
    return submit(command);
}

std::optional<std::uint64_t> TimelineEngine::stop() noexcept {
    RealtimeCommand command;
    command.kind = RealtimeCommand::Kind::stop;
    return submit(command);
}

std::optional<std::uint64_t> TimelineEngine::seekToTick(const std::uint64_t tick) noexcept {
    RealtimeCommand command;
    command.kind = RealtimeCommand::Kind::seek;
    command.tick = tick;
    return submit(command);
}

std::optional<std::uint64_t> TimelineEngine::panicAllInstrumentTracks() noexcept {
    RealtimeCommand command;
    command.kind = RealtimeCommand::Kind::panicAll;
    return submit(command);
}

void TimelineEngine::drainRealtimeCommands(RealtimeState& state) noexcept {
    realtimeCommands.drain(
        [this, &state](const RealtimeCommand& command) { applyRealtimeCommand(state, command); });
}

void TimelineEngine::applyRealtimeCommand(RealtimeState& state,
                                          const RealtimeCommand& command) noexcept {
    switch (command.kind) {
        case RealtimeCommand::Kind::play:
            state.transport = TransportState::playing;
            if (state.graph != nullptr) state.graph->beginAutomationRead();
            break;
        case RealtimeCommand::Kind::pause:
            if (state.recordingPhase == RecordingPhase::idle &&
                (state.transport == TransportState::playing ||
                 state.transport == TransportState::starting))
                state.transport = TransportState::paused;
            break;
        case RealtimeCommand::Kind::setStarting:
            state.transport = TransportState::starting;
            break;
        case RealtimeCommand::Kind::stop:
            if (state.transport == TransportState::paused ||
                state.renderTransportState == RenderTransportState::paused) {
                state.renderTransportState = RenderTransportState::stopped;
                state.transportGain = 0.0f;
                state.transportFadeStep = 0.0f;
                state.transportFadeRemaining = 0;
                if (state.graph != nullptr) resetPlaybackTrackState(*state.graph);
            }
            state.transport = TransportState::stopped;
            state.recordingPhase = RecordingPhase::idle;
            break;
        case RealtimeCommand::Kind::seek:
            if (state.graph == nullptr) break;
            state.pendingSeekSample =
                state.graph->timebase.tickToSample(command.tick, state.graph->outputSampleRate);
            state.seekPending = true;
            state.seekRequestedWhileStopped = state.transport != TransportState::playing;
            ++state.discontinuity;
            break;
        case RealtimeCommand::Kind::startRecording:
            startRecordingNow(state, command.countInBeats);
            break;
        case RealtimeCommand::Kind::stopArrangeRecording:
            if (state.recordingPhase == RecordingPhase::countingIn) {
                state.countInRemainingSamples = 0;
                state.countInBlockStartRemainingSamples = 0;
                state.captureBlockOffset = 0;
                state.captureBlockSamples = 0;
                state.playbackBlockOffset = 0;
            } else {
                closeRecordingCaptures(state);
            }
            state.transport = TransportState::stopped;
            state.recordingPhase = RecordingPhase::idle;
            break;
        case RealtimeCommand::Kind::panicAll:
            if (state.graph != nullptr)
                for (auto& track : state.graph->tracks) track->runtime->panic();
            break;
        case RealtimeCommand::Kind::panicTrack:
            if (auto* track = findTrackByKey(state, command.trackKey); track != nullptr)
                track->runtime->panic();
            break;
        case RealtimeCommand::Kind::targetedMidi:
            playTargetedMidi(state, command);
            break;
        case RealtimeCommand::Kind::setLiveMidiTarget:
            state.liveMidiTargetTrackKey = command.trackKey;
            applyLowLatencyMonitoring(state);
            break;
        case RealtimeCommand::Kind::publishGraph:
            publishGraph(state, command.graph);
            break;
        case RealtimeCommand::Kind::setRecordingSink:
            recordingCapture->setSink(command.recordingSink);
            break;
        case RealtimeCommand::Kind::clearRecordingSink:
            recordingCapture->clearSink();
            break;
        case RealtimeCommand::Kind::deviceStarted:
            state.audioClockSample = 0;
            state.resetPlaybackPending = true;
            if (state.graph != nullptr)
                for (auto& track : state.graph->tracks) {
                    auto& runtime = *track->runtime;
                    runtime.requestTransportDiscontinuity();
                    runtime.windowProcessingTotalUs = 0;
                    runtime.windowProcessingMaximumUs = 0;
                    runtime.windowProcessingCount = 0;
                    runtime.windowAverageUs.store(0, std::memory_order_release);
                    runtime.windowMaximumUs.store(0, std::memory_order_release);
                }
            ++state.clockGeneration;
            ++state.discontinuity;
            break;
    }
    state.appliedCommandSequence = command.commandSequence;
}

void TimelineEngine::publishGraph(RealtimeState& state, PreparedTimeline* const graph) noexcept {
    auto* const previous = std::exchange(state.graph, graph);
    if (previous != nullptr) {
        for (auto& track : graph->tracks) {
            const auto* const previousTrack = previous->findTrack(track->id);
            if (previousTrack == nullptr) continue;
            auto* const instrument = track->runtime->instrument();
            if (instrument != nullptr && instrument == previousTrack->runtime->instrument() &&
                previousTrack->runtime->midiNoteTransform != track->runtime->midiNoteTransform)
                instrument->allNotesOff();
        }
        previous->restoreAutomation();
    }
    if (state.transport == TransportState::playing) graph->beginAutomationRead();
    if (previous == nullptr)
        state.timelineSample = 0;
    else if (!retiredGraphs.retire(previous))
        jassertfalse;  // The registry never commits more graphs than the queue holds.
    state.publishedMasterGainDb = graph->masterGainDb;
    ++state.discontinuity;
    ++state.graphPublishCount;
    pool->invalidateDispatchOrder();
    applyLowLatencyMonitoring(state);
}

void TimelineEngine::applyLowLatencyMonitoring(const RealtimeState& state) noexcept {
    if (state.graph == nullptr) return;
    for (auto& track : state.graph->tracks) {
        auto& runtime = *track->runtime;
        runtime.setLowLatencyMonitoring(
            runtime.instrumentTrack ? (runtime.armed || runtime.key == state.liveMidiTargetTrackKey)
                                    : runtime.monitorInput);
        runtime.setLowLatencyPdcBypassActive(false);
    }
    for (const auto& route : state.graph->mixer.trackRoutes) {
        if (!route->allowLowLatencyBypass || route->track == nullptr) continue;
        const auto downstreamIsLowLatency =
            route->destinationBus == nullptr || route->destinationBus->lowLatency();
        route->track->setLowLatencyPdcBypassActive(route->track->lowLatencyMonitoring() &&
                                                   downstreamIsLowLatency);
    }
}

void TimelineEngine::publishFrame(const RealtimeState& state) noexcept {
    RealtimeFrame frame;
    frame.appliedCommandSequence = state.appliedCommandSequence;
    frame.transportState = state.transport;
    frame.recordingPhase = state.recordingPhase;
    frame.timelineSample = state.seekPending ? state.pendingSeekSample : state.timelineSample;
    frame.audioClockSample = state.audioClockSample;
    frame.recordingStartTick = state.recordingStartTick;
    frame.recordingPassOrdinal = state.recordingPassOrdinal;
    frame.clockGeneration = state.clockGeneration;
    frame.discontinuity = state.discontinuity;
    frame.graphPublishCount = state.graphPublishCount;
    frame.liveMidiTargetTrackKey = state.liveMidiTargetTrackKey;
    if (state.graph != nullptr) {
        frame.activeGraphSerial = state.graph->serial;
        frame.graphRevision = state.graph->revision;
        frame.sampleRate = state.graph->outputSampleRate;
        frame.armedInstrumentTrack = state.graph->summary.armedInstrumentTrack;
    }
    realtimeFrame.write(frame);
}

RealtimeBlock TimelineEngine::beginBlock(const int sampleCount) noexcept {
    // Commands submitted while the control side owned the state were already
    // applied; the acquire load orders this block after that hand-over.
    if (owner.load(std::memory_order_acquire) == RealtimeOwner::audio)
        drainRealtimeCommands(realtime);
    routeLiveMidi(realtime);
    advanceCountIn(realtime, sampleCount);
    publishFrame(realtime);
    // A graph published while the device was stopped hands its gain to the
    // first block that runs.
    return {std::exchange(realtime.publishedMasterGainDb, std::nullopt)};
}

AudioClock TimelineEngine::audioClock() const noexcept {
    return {realtime.clockGeneration, realtime.audioClockSample};
}

void TimelineEngine::advanceAudioClock(const int sampleCount) noexcept {
    if (sampleCount <= 0) return;
    realtime.audioClockSample += static_cast<std::uint64_t>(sampleCount);
    publishFrame(realtime);
}

void TimelineEngine::panicActiveGraph() noexcept {
    if (realtime.graph == nullptr) return;
    clearPlaybackTrackState(*realtime.graph);
    for (auto& track : realtime.graph->tracks) track->runtime->panic();
}

std::uint64_t TimelineEngine::activeMeterEpoch() const noexcept {
    return realtime.graph != nullptr ? realtime.graph->meterEpoch : 0;
}

bool TimelineEngine::monitoringEnabled() const noexcept {
    return realtime.graph != nullptr && realtime.graph->summary.monitorLiveInput;
}

bool TimelineEngine::monitoringInputChannel(const int channel) const noexcept {
    if (realtime.graph == nullptr || channel < 0 || channel >= 32) return false;
    const auto channels = realtime.graph->summary.monitoringInputChannels;
    return (channels & (std::uint32_t{1} << static_cast<unsigned>(channel))) != 0;
}

RealtimeFrame TimelineEngine::frame() const noexcept { return realtimeFrame.read(); }

TimelineStatus TimelineEngine::status() const {
    TimelineStatus status;
    status.frame = realtimeFrame.read();
    status.graph = visitActiveGraph(
        std::optional<TimelineGraphStatus>{},
        [this, &status](const PreparedTimeline& graph, const RealtimeFrame& frame) {
            status.frame = frame;
            TimelineGraphStatus result;
            result.revision = graph.revision;
            result.sampleRate = graph.outputSampleRate;
            result.timelineTick =
                graph.timebase.sampleToTick(frame.timelineSample, graph.outputSampleRate);
            result.trackCount = graph.summary.trackCount;
            result.instrumentRuntimeCount = graph.summary.instrumentRuntimeCount;
            result.pluginCount = graph.summary.pluginCount;
            result.maximumLatencySamples = graph.summary.maximumLatencySamples;
            result.automationWarnings = graph.summary.automationWarnings;
            result.armedTrackIds = graph.summary.armedTrackIds;
            result.liveMidiDrops = liveMidiQueueDrops.load(std::memory_order_relaxed);
            for (const auto& track : graph.tracks) {
                result.trackLoads.push_back(
                    {track->id, track->runtime->windowAverageUs.load(std::memory_order_acquire),
                     track->runtime->windowMaximumUs.load(std::memory_order_acquire)});
                const auto* instrument = track->runtime->instrument();
                if (instrument == nullptr) continue;
                result.liveMidiDrops += instrument->droppedMidiEvents();
                result.instrumentFaults.push_back({track->id, instrument->typeName(),
                                                   instrument->faultCode(),
                                                   instrument->droppedMidiEvents()});
            }
            return std::optional<TimelineGraphStatus>{std::move(result)};
        });
    return status;
}

std::vector<TrackMeterSpec> TimelineEngine::meterSnapshot() {
    return visitActiveGraph(
        std::vector<TrackMeterSpec>{}, [](const PreparedTimeline& graph, const RealtimeFrame&) {
            std::vector<TrackMeterSpec> meters;
            meters.reserve(graph.tracks.size());
            for (const auto& track : graph.tracks) {
                const auto snapshot = track->runtime->meter.consume();
                meters.push_back({track->id, snapshot.peakLeft, snapshot.peakRight,
                                  snapshot.rmsLeft, snapshot.rmsRight});
            }
            return meters;
        });
}

std::vector<BusMeterSpec> TimelineEngine::busMeterSnapshot() {
    return visitActiveGraph(
        std::vector<BusMeterSpec>{}, [](const PreparedTimeline& graph, const RealtimeFrame&) {
            std::vector<BusMeterSpec> meters;
            meters.reserve(graph.mixer.buses.size());
            for (const auto& bus : graph.mixer.buses) {
                const auto snapshot = bus->meter.consume();
                meters.push_back({bus->id, snapshot.peakLeft, snapshot.peakRight, snapshot.rmsLeft,
                                  snapshot.rmsRight});
            }
            return meters;
        });
}

std::vector<InternalEffectMeterSpec> TimelineEngine::internalEffectMeters() {
    return visitActiveGraph(
        std::vector<InternalEffectMeterSpec>{},
        [](const PreparedTimeline& graph, const RealtimeFrame&) {
            std::vector<InternalEffectMeterSpec> meters;
            const auto append = [&meters](PluginChain& chain) {
                for (auto& meter : chain.consumeInternalEffectMeters())
                    meters.push_back({meter.deviceId, meter.peakDb, meter.averageDb});
            };
            for (const auto& track : graph.tracks) append(track->runtime->effects());
            for (const auto& bus : graph.mixer.buses) append(*bus->effects);
            append(*graph.mixer.masterEffects);
            return meters;
        });
}

TimelineEngine::ActiveProjectMeterIdentity TimelineEngine::activeProjectMeterIdentity() const {
    return visitActiveGraph(
        ActiveProjectMeterIdentity{}, [](const PreparedTimeline& graph, const RealtimeFrame&) {
            return ActiveProjectMeterIdentity{graph.projectId, graph.meterEpoch};
        });
}

bool TimelineEngine::setChannelMixControl(const EffectOwnerSpec& deviceOwner,
                                          const std::optional<float> gainDb,
                                          const std::optional<float> pan, juce::String& error) {
    if (!gainDb.has_value() && !pan.has_value()) {
        error = "At least one of gainDb or pan is required.";
        return false;
    }
    if ((gainDb.has_value() && !std::isfinite(*gainDb)) ||
        (pan.has_value() && !std::isfinite(*pan))) {
        error = "Track mix values must be finite.";
        return false;
    }
    return graphRegistry.access([&](ControlGraphRegistry::State& graphs) {
        if (graphs.latestCommitted == nullptr) {
            error = "The active Timeline graph is unavailable.";
            return false;
        }
        if (deviceOwner.kind == EffectOwnerKindSpec::master) {
            error = "master uses the master gain preview";
            return false;
        }
        if (deviceOwner.kind == EffectOwnerKindSpec::bus) {
            auto* bus = graphs.latestCommitted->mixer.findBus(deviceOwner.id);
            if (bus == nullptr) {
                error = "mix bus is unavailable";
                return false;
            }
            if (gainDb)
                bus->gainDb.store(juce::jlimit(-90.0f, 24.0f, *gainDb), std::memory_order_release);
            if (pan) bus->pan.store(juce::jlimit(-1.0f, 1.0f, *pan), std::memory_order_release);
            return true;
        }
        auto* track = graphs.latestCommitted->findTrack(deviceOwner.id);
        if (track == nullptr) {
            error = "The requested Track is not present in the active Timeline graph.";
            return false;
        }
        auto& runtime = *track->runtime;
        if (gainDb.has_value())
            runtime.gainDb.store(juce::jlimit(-90.0f, 24.0f, *gainDb), std::memory_order_release);
        if (pan.has_value())
            runtime.pan.store(juce::jlimit(-1.0f, 1.0f, *pan), std::memory_order_release);
        return true;
    });
}

bool TimelineEngine::setSendLevelControl(const juce::String& sendId, const float levelDb,
                                         juce::String& error) {
    if (!std::isfinite(levelDb)) {
        error = "send level must be finite";
        return false;
    }
    return graphRegistry.access([&](ControlGraphRegistry::State& graphs) {
        if (graphs.latestCommitted != nullptr && sendId.isNotEmpty()) {
            const auto level = juce::Decibels::decibelsToGain(juce::jlimit(-90.0f, 24.0f, levelDb));
            const auto storeGain = [&](MixerRoute& route) {
                route.gain.store(level, std::memory_order_release);
            };
            for (auto& route : graphs.latestCommitted->mixer.trackRoutes)
                if (route->sendId == sendId) {
                    storeGain(*route);
                    return true;
                }
            for (auto& route : graphs.latestCommitted->mixer.sidechainRoutes)
                if (route->sendId == sendId) {
                    storeGain(*route);
                    return true;
                }
        }
        error = "send is unavailable";
        return false;
    });
}

bool TimelineEngine::previewAutomationValue(const AutomationTargetKind kind, const juce::String& id,
                                            const juce::String& parameterId,
                                            const std::optional<float> value,
                                            const std::uint64_t previewToken, juce::String& error) {
    if (previewToken == 0) {
        error = "automation preview token is invalid";
        return false;
    }
    const auto validRange = [&](const float minimum, const float maximum) {
        if (!value.has_value()) return true;
        if (std::isfinite(*value) && *value >= minimum && *value <= maximum) return true;
        error = "automation preview value is outside its target range";
        return false;
    };
    const auto rangeValid =
        kind == AutomationTargetKind::trackPan || kind == AutomationTargetKind::busPan
            ? validRange(-1.0f, 1.0f)
        : kind == AutomationTargetKind::masterGain      ? validRange(-90.0f, 0.0f)
        : kind == AutomationTargetKind::deviceParameter ? validRange(0.0f, 1.0f)
                                                        : validRange(-90.0f, 24.0f);
    if (!rangeValid) return false;
    return graphRegistry.access([&](ControlGraphRegistry::State& graphs) {
        auto* graph = graphs.latestCommitted;
        if (graph == nullptr) {
            error = "the active Timeline graph is unavailable";
            return false;
        }
        const auto apply = [&](AutomationPreviewValue& preview) {
            if (value)
                preview.set(previewToken, *value);
            else
                preview.clear(previewToken);
            return true;
        };
        switch (kind) {
            case AutomationTargetKind::trackVolume:
            case AutomationTargetKind::trackPan: {
                auto* track = graph->findTrack(id);
                if (track == nullptr) break;
                return apply(kind == AutomationTargetKind::trackVolume
                                 ? track->runtime->gainPreview
                                 : track->runtime->panPreview);
            }
            case AutomationTargetKind::busGain:
            case AutomationTargetKind::busPan: {
                auto* bus = graph->mixer.findBus(id);
                if (bus == nullptr) break;
                return apply(kind == AutomationTargetKind::busGain ? bus->gainPreview
                                                                   : bus->panPreview);
            }
            case AutomationTargetKind::masterGain:
                return apply(graph->mixer.masterGainPreview);
            case AutomationTargetKind::sendLevel:
                for (auto* routes : {&graph->mixer.trackRoutes, &graph->mixer.busRoutes})
                    for (auto& route : *routes)
                        if (route->sendId == id && id.isNotEmpty())
                            return apply(route->levelPreview);
                break;
            case AutomationTargetKind::sidechainSendLevel:
                for (auto& route : graph->mixer.sidechainRoutes)
                    if (route->sendId == id && id.isNotEmpty()) return apply(route->levelPreview);
                break;
            case AutomationTargetKind::deviceParameter: {
                LivePluginRack* rack = nullptr;
                InternalEffectRuntime* internal = nullptr;
                DeviceAutomationPreviewTracker* previewTracker = nullptr;
                for (auto& track : graph->tracks) {
                    auto& runtime = *track->runtime;
                    if (runtime.instrument() != nullptr && track->instrumentDeviceId == id)
                        rack = runtime.instrument()->vst3Rack();
                    if (rack == nullptr) rack = runtime.effects().findDevice(id);
                    if (rack == nullptr && internal == nullptr)
                        internal = runtime.effects().findInternalEffect(id);
                    if (rack != nullptr || internal != nullptr) {
                        previewTracker = &runtime.deviceAutomationPreviews;
                        break;
                    }
                }
                if (rack == nullptr && internal == nullptr) {
                    for (auto& bus : graph->mixer.buses) {
                        if ((rack = bus->effects->findDevice(id)) != nullptr) {
                            previewTracker = &bus->deviceAutomationPreviews;
                            break;
                        }
                        if ((internal = bus->effects->findInternalEffect(id)) != nullptr) {
                            previewTracker = &bus->deviceAutomationPreviews;
                            break;
                        }
                    }
                }
                if (rack == nullptr && internal == nullptr) {
                    rack = graph->mixer.masterEffects->findDevice(id);
                    if (rack == nullptr)
                        internal = graph->mixer.masterEffects->findInternalEffect(id);
                    if (rack != nullptr || internal != nullptr)
                        previewTracker = &graph->mixer.masterDeviceAutomationPreviews;
                }
                if (rack != nullptr) {
                    if (!rack->setAutomationPreview(parameterId, previewToken, value, error))
                        return false;
                    previewTracker->set(id, parameterId, previewToken, value.has_value());
                    return true;
                }
                if (internal != nullptr) {
                    if (!internal->setAutomationPreview(parameterId, previewToken, value, error))
                        return false;
                    previewTracker->set(id, parameterId, previewToken, value.has_value());
                    return true;
                }
                break;
            }
        }
        error = "automation preview target is unavailable";
        return false;
    });
}

}  // namespace riffra
