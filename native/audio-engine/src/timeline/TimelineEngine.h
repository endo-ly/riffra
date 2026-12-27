#pragma once
#include <JuceHeader.h>

#include <array>
#include <atomic>
#include <chrono>
#include <cstdint>
#include <functional>
#include <memory>
#include <mutex>
#include <optional>
#include <vector>

#include "ArrangementGraph.h"
#include "ControlGraphRegistry.h"
#include "MidiScheduler.h"
#include "MidiSourceRegistry.h"
#include "PreparedTimeline.h"
#include "RealtimeCommand.h"
#include "RealtimeFrame.h"
#include "TrackProcessingPool.h"
#include "TrackRuntime.h"
#include "automation/AutomationRuntime.h"
#include "concurrency/BoundedMpmcQueue.h"
#include "concurrency/CancellationToken.h"
#include "concurrency/RealtimeCommandQueue.h"
#include "concurrency/SeqLockFrame.h"
#include "contract/ExecutionGraph.h"
#include "contract/LoadProgress.h"
#include "contract/SidecarMessages.h"
#include "effects/GainReductionTrace.h"
#include "instruments/InstrumentRuntime.h"
#include "instruments/SonalloyInstrumentRuntime.h"
#include "plugins/PluginChain.h"
#include "plugins/PluginThreadDispatch.h"
#include "plugins/TimelineTimebase.h"
#include "recording/ArrangementCaptureSink.h"
#include "recording/RecordingCaptureRuntime.h"

namespace riffra {

struct RecordingConfiguration;

/// Outcome of preparing one Arrangement Graph snapshot.
enum class SnapshotLoadResult {
    /// The graph is prepared (and committed when the caller asked for it).
    prepared,
    /// Preparation stopped at a plugin step boundary; nothing was published.
    cancelled,
    /// Preparation failed; nothing was published.
    failed,
};

class AudioRenderPipeline;
class TimelineEngineTestPeer;
class TimelineSnapshotBuilder;

/// Values derived from the active graph.
struct TimelineGraphStatus final {
    std::uint64_t revision = 0;
    double sampleRate = 0.0;
    std::uint64_t timelineTick = 0;
    std::uint64_t trackCount = 0;
    std::uint64_t instrumentRuntimeCount = 0;
    std::uint64_t pluginCount = 0;
    std::uint64_t maximumLatencySamples = 0;
    /// Non-fatal diagnostics for lanes omitted from the prepared graph.
    std::vector<juce::String> automationWarnings;
    std::uint64_t liveMidiDrops = 0;
    std::vector<juce::String> armedTrackIds;
    std::vector<InstrumentFaultSpec> instrumentFaults;
    std::vector<TrackLoadSpec> trackLoads;
};

/// Transport and graph state reported by the timeline.
struct TimelineStatus final {
    RealtimeFrame frame;
    /// Present once a graph has been published.
    std::optional<TimelineGraphStatus> graph;
};

/// Work the audio thread performs outside the timeline for one block.
struct RealtimeBlock final {
    /// Master gain of a graph published since the previous block.
    std::optional<float> publishedMasterGainDb;
};

/// Thread that currently owns the realtime timeline state.
enum class RealtimeOwner { control, audio };

/// Envelope multiplier for a normalized fade progress in [0, 1].
///
/// Applies the prepared fade shape to a normalized fade progress value.
[[nodiscard]] float fadeEnvelope(float progress, int fadeShape) noexcept;

/// Plays prepared Arrangement Graphs.
///
/// Realtime state (the active graph, transport, recording phase, seek and
/// count-in) has exactly one owner at a time: the audio thread while the
/// device runs, otherwise the control side. Control threads change it only by
/// submitting `RealtimeCommand`s and read it only through `RealtimeFrame`.
/// Graphs live in the `ControlGraphRegistry` and are destroyed on the thread
/// that constructed the engine after the audio thread retires them.
class TimelineEngine final {
public:
    using ProcessingProgressCallback = std::function<void()>;

    struct ActiveProjectMeterIdentity final {
        juce::String projectId;
        std::uint64_t meterEpoch = 0;
    };

    explicit TimelineEngine(bool offline = false);
    ~TimelineEngine();

    TimelineEngine(const TimelineEngine&) = delete;
    TimelineEngine& operator=(const TimelineEngine&) = delete;

    /// Keeps track workers warm across consecutive offline `mix()` calls until destroyed.
    class ScopedBatchDispatch final {
    public:
        explicit ScopedBatchDispatch(TimelineEngine& owner) noexcept;
        ~ScopedBatchDispatch() noexcept;

        ScopedBatchDispatch(const ScopedBatchDispatch&) = delete;
        ScopedBatchDispatch& operator=(const ScopedBatchDispatch&) = delete;

    private:
        TimelineEngine& engine;
    };

    /// Audio owner, after all track workers complete the callback.
    void closeTrackLoadWindow() noexcept;

    // Graph preparation. Lifecycle worker when the engine serves; message
    // thread in offline rendering and tests.
    /// Installs the dispatcher that runs each VST3 lifecycle step on the
    /// message thread. Graph preparation itself stays on the calling thread.
    /// Install it before the engine starts serving work.
    void setPluginStepDispatch(PluginStepDispatch dispatch);
    /// Cancels the in-flight graph preparation between plugin steps. The
    /// committed graph keeps playing; the partial graph is discarded.
    void cancelSnapshotLoad() noexcept;
    [[nodiscard]] SnapshotLoadResult loadSnapshot(const TimelineSnapshotSpec& snapshot,
                                                  juce::AudioFormatManager& formats,
                                                  double outputSampleRate, int maximumBlockSize,
                                                  juce::String& error,
                                                  bool commitImmediately = true,
                                                  const LoadObserver& observer = {});
    RealtimeRequest commitPreparedSnapshot(juce::String& error);
    void discardPreparedSnapshot() noexcept;
    [[nodiscard]] bool preparedDeviceIsReused(const EffectOwnerSpec& owner,
                                              const juce::String& deviceId) const;
    [[nodiscard]] bool hasPreparedSnapshot() const;
    /// Destroys the graphs the audio thread has retired. Only the thread that
    /// constructed the engine destroys graphs; other callers reclaim nothing.
    std::size_t reclaimRetiredGraphs();

    // Realtime requests. Control threads. A request that returns no sequence
    // was rejected because the realtime command queue is full.
    [[nodiscard]] std::optional<std::uint64_t> startPreparing() noexcept;
    [[nodiscard]] std::optional<std::uint64_t> play() noexcept;
    /// Enqueues a fade to silence that preserves the playhead for a later resume.
    [[nodiscard]] std::optional<std::uint64_t> pause() noexcept;
    [[nodiscard]] std::optional<std::uint64_t> stop() noexcept;
    [[nodiscard]] std::optional<std::uint64_t> seekToTick(std::uint64_t tick) noexcept;
    [[nodiscard]] std::optional<std::uint64_t> panicAllInstrumentTracks() noexcept;
    /// Enqueues capture closure and transport stop as one realtime command.
    [[nodiscard]] std::optional<std::uint64_t> enqueueArrangeRecordingStop() noexcept;
    /// Waits for a realtime command to apply, returning false when the timeout expires.
    [[nodiscard]] bool waitForCommandApplied(std::uint64_t commandSequence,
                                             std::chrono::milliseconds timeout) const;
    /// Waits until a realtime command has applied.
    void waitForCommandApplied(std::uint64_t commandSequence) const;
    RealtimeRequest startRecording(int countInBeats, juce::String& error);
    RealtimeRequest setLiveMidiTarget(const juce::String& trackId, juce::String& error);

    /// Switches the owner of the realtime state. The device controller calls
    /// this when the audio callback starts or has stopped.
    void setRealtimeOwner(RealtimeOwner owner);
    /// Resets clocks and track state for a newly started audio device and hands
    /// the realtime state to the audio thread.
    void audioDeviceStarted();

    /// Finalizes raw capture metadata without performing offline DSP.
    bool finalizeRecording(juce::String& error);
    /// Generates processed recording variants after the realtime graph is stopped.
    bool processFinalizedRecording(ArrangementCaptureSink* sink, juce::String& error,
                                   const ProcessingProgressCallback& progress = {});
    [[nodiscard]] RecordingConfiguration recordingConfiguration() const;
    bool setRecordingSink(ArrangementCaptureSink* sink) noexcept;
    bool clearRecordingSink() noexcept;

    /// Control side. Returns the index live MIDI events of a device carry.
    [[nodiscard]] std::uint16_t midiSourceIndex(const juce::String& deviceId);
    /// MIDI input callback threads. Returns whether the message belongs to the
    /// timeline, which is the case whenever an armed Instrument Track listens;
    /// a message the full queue cannot take is counted in `liveMidiDrops`.
    [[nodiscard]] bool enqueueLiveMidi(std::uint16_t sourceIndex,
                                       const juce::MidiMessage& message) noexcept;
    /// Plays a Play Surface message on an Instrument Track at the next block.
    RealtimeRequest enqueueTargetedMidi(const juce::String& trackId,
                                        const juce::MidiMessage& message, juce::String& error);
    RealtimeRequest panicTargetedMidi(const juce::String& trackId, juce::String& error);

    // Committed-graph controls. Control threads.
    /// Applies a transient gain/pan change to the committed graph without changing
    /// the canonical session or rebuilding the graph.
    bool setSendLevelControl(const juce::String& sendId, float levelDb, juce::String& error);
    bool setChannelMixControl(const EffectOwnerSpec& deviceOwner, std::optional<float> gainDb,
                              std::optional<float> pan, juce::String& error);
    /// Applies a token-owned transient value without changing the canonical graph.
    bool previewAutomationValue(AutomationTargetKind kind, const juce::String& id,
                                const juce::String& parameterId, std::optional<float> value,
                                std::uint64_t previewToken, juce::String& error);
    /// Applies a mid-gesture parameter change to a prepared native effect without
    /// changing the canonical graph.
    bool previewInternalEffectParams(const EffectOwnerSpec& deviceOwner,
                                     const juce::String& deviceId,
                                     std::span<const double> parameterValues,
                                     juce::String& error) noexcept;
    /// Queues a live-only VST3 parameter preview without touching canonical state.
    bool previewDeviceParameter(const EffectOwnerSpec& deviceOwner, const juce::String& deviceId,
                                int parameterIndex, float value, juce::String& error) noexcept;
    [[nodiscard]] std::optional<DeviceStatusSpec> deviceStatus(const EffectOwnerSpec& deviceOwner,
                                                               const juce::String& deviceId,
                                                               juce::String& error) const;
    [[nodiscard]] std::optional<DeviceParametersSpec> deviceParameterValueForText(
        const EffectOwnerSpec& owner, const juce::String& deviceId, const juce::String& parameterId,
        const juce::String& display, bool nearest, juce::String& error);
    [[nodiscard]] std::optional<DeviceParametersSpec> deviceParameterDisplayValue(
        const EffectOwnerSpec& owner, const juce::String& deviceId, std::uint32_t parameterIndex,
        float value, juce::String& error);
    [[nodiscard]] std::optional<DeviceParametersSpec> deviceParameterStatus(
        const EffectOwnerSpec& deviceOwner, const juce::String& deviceId, juce::String& error);
    [[nodiscard]] std::optional<DeviceProgramsSpec> deviceProgramStatus(
        const EffectOwnerSpec& deviceOwner, const juce::String& deviceId,
        juce::String& error) const;
    /// Revision of the latest committed Arrangement Graph.
    [[nodiscard]] std::uint64_t committedRevision() const;
    [[nodiscard]] std::shared_ptr<LivePluginRack> deviceHandle(const EffectOwnerSpec& owner,
                                                               const juce::String& deviceId) const;
    [[nodiscard]] std::optional<CapturedPluginState> devicePersistedState(
        const EffectOwnerSpec& deviceOwner, const juce::String& deviceId, juce::String& error);

    /// Resets the processing state of every VST3 instrument and effect chain of the active
    /// graph. Plugin activation belongs to the message thread, so call this there while no
    /// block is being processed.
    void resetPluginDevices() noexcept;

    // Active-graph observation. Any non-realtime thread.
    [[nodiscard]] RealtimeFrame frame() const noexcept;
    [[nodiscard]] TimelineStatus status() const;
    /// Consumes the latest gain reduction of every native effect of the active graph.
    [[nodiscard]] std::vector<InternalEffectMeterSpec> internalEffectMeters();
    /// Consumes the latest post-fader stereo meter snapshot for each active track.
    [[nodiscard]] std::vector<TrackMeterSpec> meterSnapshot();
    [[nodiscard]] std::vector<BusMeterSpec> busMeterSnapshot();
    /// Returns the Project identity and meter epoch of the active graph.
    [[nodiscard]] ActiveProjectMeterIdentity activeProjectMeterIdentity() const;

    // Audio thread only. These methods use preallocated realtime state.
    /// Applies queued commands and opens the recording window of one block.
    [[nodiscard]] RealtimeBlock beginBlock(int sampleCount) noexcept;
    /// Device callback sample position and generation at the end of the block.
    [[nodiscard]] AudioClock audioClock() const noexcept;
    /// Advances the device callback sample position when this block did not run the graph.
    void advanceAudioClock(int sampleCount) noexcept;
    /// Silences every instrument of the active graph and discards the audio its delays hold.
    void panicActiveGraph() noexcept;
    [[nodiscard]] std::uint64_t activeMeterEpoch() const noexcept;
    [[nodiscard]] bool monitoringEnabled() const noexcept;
    /// Returns whether the active graph routes the physical input channel to a monitored Audio
    /// Track.
    [[nodiscard]] bool monitoringInputChannel(int channel) const noexcept;
    void mixMetronome(float* const* outputChannels, int channelCount, int sampleCount) noexcept;
    /// Applies the master fader at the musical position of each rendered sample.
    void applyMasterGain(float* const* outputChannels, int channelCount, int sampleCount,
                         float staticGainDb) noexcept;
    void mix(float* const* outputChannels, int channelCount, int sampleCount) noexcept;
    void mix(const float* const* inputChannels, int inputChannelCount, float* const* outputChannels,
             int outputChannelCount, int sampleCount) noexcept;
    /// Processes every VST3 instrument and effect chain with silence and no MIDI, discarding the
    /// output, so plugins that finish preparing while processing can do so before playback.
    void warmUpPluginDevices(int sampleCount) noexcept;

    /// Returns a previously prepared offline output capture buffer.
    [[nodiscard]] const juce::AudioBuffer<float>& captureBuffer(std::size_t index) const noexcept;
    /// Prepares observation buffers aligned with the Master output for offline rendering.
    bool prepareOutputCapture(const std::vector<OfflineCaptureTarget>& targets,
                              juce::String& error);
    /// Records the gain reduction of one native effect, aligned with the output captures, while
    /// the offline graph plays. `trace` must outlive this engine.
    [[nodiscard]] bool attachGainReductionTrace(const juce::String& deviceId,
                                                effects::GainReductionTrace& trace,
                                                juce::String& error);

private:
    friend class TimelineEngineTestPeer;
    friend class AudioRenderPipeline;
    friend class TimelineSnapshotBuilder;

    /// Registers the callback run when a commit crosses into another Project.
    void setProjectBoundaryCallback(std::function<void(std::uint64_t)> callback);

    using Clip = PreparedTimeline::Clip;
    using Track = PreparedTimeline::Track;

    static constexpr std::size_t kRealtimeCommandCapacity = 256;
    static constexpr std::size_t kLiveMidiCapacity = 1024;

    enum class RenderTransportState { stopped, fadingIn, playing, fadingOut, paused };

    struct MetronomeTransportSegment final {
        std::int64_t rangeStart = 0;
        int destinationStart = 0;
        int sampleCount = 0;
        float gainStart = 0.0f;
        float gainStep = 0.0f;
        bool active = false;
    };

    /// State written only by the current realtime owner.
    struct RealtimeState final {
        PreparedTimeline* graph = nullptr;
        TransportState transport = TransportState::stopped;
        RecordingPhase recordingPhase = RecordingPhase::idle;
        std::int64_t timelineSample = 0;
        std::uint64_t audioClockSample = 0;
        std::uint64_t callbackAudioStartSample = 0;
        bool seekPending = false;
        bool seekRequestedWhileStopped = false;
        std::int64_t pendingSeekSample = 0;
        bool resetPlaybackPending = false;
        bool pluginStopPending = false;
        std::int64_t pluginStopSample = 0;
        std::int64_t countInRemainingSamples = 0;
        std::int64_t countInBeatSamples = 1;
        std::int64_t countInBlockStartRemainingSamples = 0;
        int captureBlockOffset = 0;
        int captureBlockSamples = 0;
        int playbackBlockOffset = 0;
        int lastMixPlaybackOffset = 0;
        std::uint64_t recordingStartAudioSample = 0;
        std::uint64_t recordingStartTick = 0;
        std::uint32_t recordingPassOrdinal = 0;
        std::uint64_t clockGeneration = 0;
        std::uint64_t discontinuity = 1;
        std::uint64_t graphPublishCount = 0;
        std::uint64_t appliedCommandSequence = 0;
        std::uint32_t liveMidiTargetTrackKey = 0;
        /// Gain of the last published graph until a block hands it to the pipeline.
        std::optional<float> publishedMasterGainDb;
        RenderTransportState renderTransportState = RenderTransportState::stopped;
        float transportGain = 0.0f;
        float transportFadeStep = 0.0f;
        int transportFadeRemaining = 0;
        std::array<MetronomeTransportSegment, 64> metronomeTransportSegments{};
        int metronomeTransportSegmentCount = 0;
    };

    /// One live MIDI input message on its way to the audio thread.
    struct LiveMidiEvent final {
        std::uint16_t sourceIndex = 0;
        std::uint8_t bytes[3] = {};
        std::uint8_t size = 0;
    };

    struct OfflineRecordingTrack final {
        juce::String id;
        std::vector<EffectDeviceSpec> effects;
        std::vector<SidechainSendSpec> sidechainInputs;
        std::vector<std::pair<juce::String, int>> mainInputDelays;
    };

    // Realtime command path.
    [[nodiscard]] std::optional<std::uint64_t> submit(RealtimeCommand command) noexcept;
    bool waitUntilApplied(std::uint64_t commandSequence, std::chrono::milliseconds timeout) const;
    void waitUntilApplied(std::uint64_t commandSequence) const;
    void applyRealtimeCommand(RealtimeState& state, const RealtimeCommand& command) noexcept;
    void drainRealtimeCommands(RealtimeState& state) noexcept;
    void publishFrame(const RealtimeState& state) noexcept;
    void publishGraph(RealtimeState& state, PreparedTimeline* graph) noexcept;
    void advanceCountIn(RealtimeState& state, int sampleCount) noexcept;
    void applyLowLatencyMonitoring(const RealtimeState& state) noexcept;
    void startRecordingNow(RealtimeState& state, int countInBeats) noexcept;
    void routeLiveMidi(RealtimeState& state) noexcept;
    void playTargetedMidi(RealtimeState& state, const RealtimeCommand& command) noexcept;
    [[nodiscard]] static Track* findTrackByKey(const RealtimeState& state,
                                               std::uint32_t trackKey) noexcept;
    /// Validates a Play Surface request against the committed graph and returns
    /// the key of its Instrument Track.
    [[nodiscard]] std::optional<std::uint32_t> playSurfaceTrackKey(const juce::String& trackId,
                                                                   juce::String& error);
    void closeRecordingCaptures(RealtimeState& state) noexcept;
    /// Runs `visit` with the active graph under the registry lock, or returns
    /// `fallback` when no graph has been published.
    template <typename Result, typename Visit>
    Result visitActiveGraph(Result fallback, Visit&& visit) const;

    friend void processTrackStage(riffra::Track& track, const TrackStageJob& job,
                                  std::span<MixerRoute* const> incomingSidechainRoutes) noexcept;

    // Rendering. Audio thread (or the offline render owner).
    void mixActiveGraph(const float* const* inputChannels, int inputChannelCount,
                        float* const* outputChannels, int outputChannelCount,
                        int sampleCount) noexcept;
    static void mixRange(Track& track, std::int64_t rangeStart, int destinationStart,
                         int sampleCount) noexcept;
    void processTracks(PreparedTimeline& timeline, const float* const* inputChannels,
                       int inputChannelCount, float* const* outputChannels, int channelCount,
                       std::int64_t rangeStart, int destinationStart, int sampleCount,
                       float transportGainStart, float transportGainStep) noexcept;
    void processLiveInstrumentTracks(PreparedTimeline& timeline, float* const* outputChannels,
                                     int channelCount, std::int64_t rangeStart,
                                     int destinationStart, int sampleCount) noexcept;
    void clearSidechainInputs(PreparedTimeline& timeline) noexcept;
    void processLiveAudioTracks(PreparedTimeline& timeline, const float* const* inputChannels,
                                int inputChannelCount, std::int64_t rangeStart,
                                int destinationStart, int sampleCount) noexcept;
    static void mergeTimelineAndLiveInput(Track& track, int sampleCount) noexcept;
    static void processInstrumentTrack(const PreparedTimeline& timeline, Track& track,
                                       int sampleCount, const juce::MidiBuffer* timelineMidi,
                                       std::int64_t rangeStart) noexcept;
    static void processLiveInstrumentTrack(const PreparedTimeline& timeline, Track& track,
                                           int sampleCount, std::int64_t rangeStart,
                                           bool playing) noexcept;
    static void mixTrackOutput(Track& track, std::int64_t rangeStart, int sampleCount,
                               float transportGainStart = 1.0f, float transportGainStep = 0.0f,
                               bool playing = true) noexcept;
    void mixProductionOutput(PreparedTimeline& timeline, float* const* outputChannels,
                             int channelCount, std::int64_t rangeStart, int destinationStart,
                             int sampleCount, bool playing) noexcept;
    static void scheduleMidi(const PreparedTimeline& prepared, Track& track,
                             std::int64_t rangeStart, int sampleCount) noexcept;
    void resetPlaybackTrackState(PreparedTimeline& timeline) noexcept;
    void clearPlaybackTrackState(PreparedTimeline& timeline) noexcept;
    void resetRecordingTrackState(PreparedTimeline& timeline) noexcept;
    void beginTransportFade(bool fadeIn, double sampleRate) noexcept;
    void applyPendingSeek(PreparedTimeline& timeline) noexcept;
    void finishTransportFade(PreparedTimeline& timeline) noexcept;
    bool generateProcessedVariants(double sampleRate, int blockSize,
                                   const std::vector<OfflineRecordingTrack>& tracks,
                                   const TimelineTimebase& timebase, ArrangementCaptureSink* sink,
                                   juce::String& error, const ProcessingProgressCallback& progress);
    [[nodiscard]] static InstrumentProcessContext instrumentProcessContext(
        const PreparedTimeline& timeline, std::int64_t rangeStart, bool playing) noexcept;
    /// Finds a plugin rack in the committed graph. The caller holds the registry lock.
    [[nodiscard]] static LivePluginRack* findCommittedRack(
        const ControlGraphRegistry::State& graphs, const EffectOwnerSpec& deviceOwner,
        const juce::String& deviceId, const char* noun, juce::String& error);

    juce::TimeSliceThread readAheadThread{"Riffra timeline read-ahead"};
    SonalloyInstrumentRuntime::CompiledCache instrumentCache;
    bool offlineMode = false;
    /// Guards the active preparation token; see cancelSnapshotLoad().
    mutable std::mutex snapshotLoadMutex;
    std::shared_ptr<CancellationToken> activeSnapshotLoad;
    PluginStepDispatch pluginStepDispatch;
    struct OutputCapture final {
        /// Observed graph buffer; null for Master, which the renderer writes itself.
        const juce::AudioBuffer<float>* source = nullptr;
        /// Track whose Mute silences the capture.
        const TrackRuntime* mutedBy = nullptr;
        MixRouteDelay delay;
        juce::AudioBuffer<float> scratch;
        juce::AudioBuffer<float> output;
    };
    std::vector<std::unique_ptr<OutputCapture>> outputCaptures;
    std::unique_ptr<TrackProcessingPool> pool;
    std::size_t batchDispatchDepth = 0;
    ControlGraphRegistry graphRegistry;
    ControlGraphRegistry::Retired retiredGraphs;
    RealtimeCommandQueue<RealtimeCommand, kRealtimeCommandCapacity> realtimeCommands;
    SeqLockFrame<RealtimeFrame> realtimeFrame;
    // Serializes command submission with ownership changes. The audio thread
    // never takes it.
    mutable std::mutex ownerMutex;
    std::atomic<RealtimeOwner> owner{RealtimeOwner::control};
    std::uint64_t nextCommandSequence = 1;
    RealtimeState realtime;
    MidiSourceRegistry midiSources;
    BoundedMpmcQueue<LiveMidiEvent, kLiveMidiCapacity> liveMidi;
    std::atomic<std::uint64_t> liveMidiQueueDrops{0};
    // Recorded as the source of Play Surface MIDI; built once so the audio
    // thread never constructs a string.
    const juce::String playSurfaceSourceId{"riffra:play-surface"};
    std::unique_ptr<RecordingCaptureRuntime> recordingCapture;
    ArrangementCaptureSink* controlRecordingSink = nullptr;
    std::mutex finalizedRecordingMutex;
    std::vector<OfflineRecordingTrack> finalizedRecordingTracks;
    double finalizedRecordingSampleRate = 0.0;
    int finalizedRecordingBlockSize = 0;
    /// Tempo map the finalized takes were recorded against.
    TimelineTimebase finalizedRecordingTimebase;
    std::function<void(std::uint64_t)> projectBoundaryCallback;
};

template <typename Result, typename Visit>
Result TimelineEngine::visitActiveGraph(Result fallback, Visit&& visit) const {
    for (;;) {
        const auto frame = realtimeFrame.read();
        if (frame.activeGraphSerial == 0) return fallback;
        std::optional<Result> result;
        graphRegistry.access([&](const ControlGraphRegistry::State& graphs) {
            if (auto* graph = graphs.find(frame.activeGraphSerial); graph != nullptr)
                result.emplace(visit(*graph, frame));
        });
        // A missing serial means the graph was retired and reclaimed after the
        // frame was read; the next frame names its successor.
        if (result.has_value()) return std::move(*result);
    }
}

}  // namespace riffra
