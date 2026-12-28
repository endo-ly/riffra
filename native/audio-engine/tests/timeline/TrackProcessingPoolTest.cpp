#include <gtest/gtest.h>

#include <array>
#include <atomic>
#include <chrono>
#include <cstdint>
#include <memory>
#include <span>
#include <thread>
#include <vector>

#include "support/TimelineTestSupport.h"
#include "timeline/TrackProcessingPool.h"

namespace riffra {
namespace {

constexpr int kStageBlockSize = 32;

/// Gives the graph a transport a stage entry can query.
void prepareStageGraph(PreparedTimeline& graph) {
    graph.timebase = {960, {{0, 120.0}}, {{0, 4, 4}}};
    graph.outputSampleRate = 48'000.0;
}

/// A Track with the buffers one live stage entry processes.
Track* addStageTrack(PreparedTimeline& graph, const bool instrumentTrack, const bool monitorInput) {
    auto track = std::make_unique<Track>();
    track->id = "track:" + juce::String(static_cast<int>(graph.tracks.size()));
    track->runtime = std::make_unique<TrackRuntime>();
    auto& runtime = *track->runtime;
    runtime.instrumentTrack = instrumentTrack;
    runtime.monitorInput = monitorInput;
    runtime.audioInputChannel = monitorInput ? 0 : -1;
    runtime.liveInputBuffer.setSize(2, kStageBlockSize);
    runtime.liveInputBuffer.clear();
    runtime.processedBuffer.setSize(2, kStageBlockSize);
    runtime.postEffectClipBuffer.setSize(2, kStageBlockSize);
    runtime.postEffectClipBuffer.clear();
    runtime.trackOutputBuffer.setSize(2, kStageBlockSize);
    runtime.preFaderOutputBuffer.setSize(2, kStageBlockSize);
    runtime.routedOutputBuffer.setSize(2, kStageBlockSize);
    auto* raw = track.get();
    graph.tracks.push_back(std::move(track));
    return raw;
}

/// A monitored Audio Track with the buffers one live stage entry processes.
Track* addMonitoredTrack(PreparedTimeline& graph) { return addStageTrack(graph, false, true); }

bool addTestProcessor(Track& track, ProcessorTrace& trace, juce::String& error) {
    return TimelineEngineTestPeer::addChainDevice(track.runtime->effects(), "effect:test",
                                                  std::make_unique<TestProcessor>(trace), 48'000.0,
                                                  kStageBlockSize, error);
}

/// An Instrument Track without an assigned instrument has no live work.
Track* addIdleInstrumentTrack(PreparedTimeline& graph) { return addStageTrack(graph, true, false); }

TrackStageJob liveStageJob(const PreparedTimeline& graph) {
    return {TrackStageKind::live, &graph, 0, 0, kStageBlockSize, 1.0f, 0.0f, false};
}

PreparedTimeline::TrackDag buildIndependentDag(const std::span<Track* const> tracks) {
    PreparedTimeline::TrackDag dag;
    dag.nodes.resize(tracks.size());
    for (std::size_t index = 0; index < tracks.size(); ++index)
        dag.nodes[index].track = tracks[index];
    dag.prepare();
    return dag;
}

}  // namespace

TEST(TrackProcessingPoolTest, ProcessesEveryTrackOnceForEachWorkerCount) {
    // Arrange
    const auto logical = static_cast<int>(std::max(1u, std::thread::hardware_concurrency()));
    const auto offlineWorkers = TrackProcessingPool::defaultWorkerCount(true);
    const auto realtimeWorkers = TrackProcessingPool::defaultWorkerCount(false);
    EXPECT_EQ(offlineWorkers, logical - 1);
    EXPECT_GE(realtimeWorkers, 0);
    EXPECT_LE(realtimeWorkers, offlineWorkers);

    PreparedTimeline graph;
    prepareStageGraph(graph);
    std::vector<Track*> processingTracks;
    for (int index = 0; index < 31; ++index) processingTracks.push_back(addMonitoredTrack(graph));
    auto fullDag = buildIndependentDag(processingTracks);
    auto pairDag = buildIndependentDag(std::span{processingTracks}.first(2));
    auto singleDag = buildIndependentDag(std::span{processingTracks}.last(1));
    const auto job = liveStageJob(graph);

    for (const int workerCount : {0, 1, 7}) {
        TrackProcessingPool pool(workerCount);
        for (auto& track : graph.tracks) track->runtime->windowProcessingCount = 0;

        // Act
        for (int block = 0; block < 100; ++block) {
            pool.runTracks(fullDag, job);
            pool.runTracks(pairDag, job);
            pool.runTracks(singleDag, job);
        }

        // Assert
        for (std::size_t index = 0; index < processingTracks.size(); ++index) {
            const auto expected = index < 2 || index == processingTracks.size() - 1 ? 200u : 100u;
            EXPECT_EQ(processingTracks[index]->runtime->windowProcessingCount, expected)
                << workerCount << " workers, track " << index;
        }
    }
}

TEST(TrackProcessingPoolTest, DispatchesTheHeaviestTracksFirstAndCachesOrder) {
    // Arrange
    PreparedTimeline graph;
    prepareStageGraph(graph);
    const std::array<std::uint32_t, 4> averageUs{12, 90, 40, 65};
    const std::array<std::uint32_t, 4> maximumUs{140, 10, 20, 30};
    std::array<ProcessorTrace, averageUs.size()> traces;
    std::vector<Track*> tracks;
    std::vector<std::size_t> processed;
    for (std::size_t index = 0; index < averageUs.size(); ++index) {
        auto* track = addMonitoredTrack(graph);
        track->runtime->windowAverageUs.store(averageUs[index]);
        track->runtime->windowMaximumUs.store(maximumUs[index]);
        juce::String error;
        ASSERT_TRUE(addTestProcessor(*track, traces[index], error)) << error;
        traces[index].onProcess = [&processed, index] { processed.push_back(index); };
        tracks.push_back(track);
    }
    auto dag = buildIndependentDag(tracks);
    const auto job = liveStageJob(graph);

    // Act: first run builds the heaviest-first order; a second run without invalidation reuses it.
    TrackProcessingPool pool(0);
    pool.runTracks(dag, job);
    tracks[2]->runtime->windowMaximumUs.store(500);
    pool.runTracks(dag, job);
    pool.invalidateDispatchOrder();
    pool.runTracks(dag, job);

    // Assert: first two runs use {0:140, 1:90, 3:65, 2:40}; third run picks up track 2's new load.
    EXPECT_EQ(processed, (std::vector<std::size_t>{0, 1, 3, 2, 0, 1, 3, 2, 2, 0, 1, 3}));
}

TEST(TrackProcessingPoolTest, JoinsEveryTrackBeforeReturning) {
    // Arrange
    PreparedTimeline graph;
    prepareStageGraph(graph);
    std::array<ProcessorTrace, 4> traces;
    std::vector<Track*> tracks;
    for (std::size_t index = 0; index < traces.size(); ++index) {
        auto* track = addMonitoredTrack(graph);
        juce::String error;
        ASSERT_TRUE(addTestProcessor(*track, traces[index], error)) << error;
        traces[index].onProcess = [] { std::this_thread::sleep_for(std::chrono::milliseconds(2)); };
        tracks.push_back(track);
    }
    auto dag = buildIndependentDag(tracks);
    const auto job = liveStageJob(graph);

    // Act
    TrackProcessingPool pool(3);
    pool.runTracks(dag, job);

    // Assert
    for (std::size_t index = 0; index < tracks.size(); ++index) {
        EXPECT_EQ(tracks[index]->runtime->windowProcessingCount, 1u);
        EXPECT_EQ(traces[index].processBlockCount, 1);
    }
}

TEST(TrackProcessingPoolTest, ProcessesLargeGraphsWithoutFixedTrackLimit) {
    // Arrange
    PreparedTimeline graph;
    prepareStageGraph(graph);
    std::vector<Track*> tracks;
    constexpr std::size_t kTrackCount = 600;
    tracks.reserve(kTrackCount);
    for (std::size_t index = 0; index < kTrackCount; ++index)
        tracks.push_back(addMonitoredTrack(graph));
    auto dag = buildIndependentDag(tracks);
    const auto job = liveStageJob(graph);

    // Act
    TrackProcessingPool pool(0);
    pool.runTracks(dag, job);

    // Assert
    for (const auto* track : tracks) EXPECT_EQ(track->runtime->windowProcessingCount, 1u);
}

TEST(TrackProcessingPoolTest, RunsDependentTrackWithoutWaitingForUnrelatedSlowRoot) {
    // Arrange: slowRoot (0) blocks until dependent (2) finishes; fastRoot (1) unblocks dependent.
    PreparedTimeline graph;
    prepareStageGraph(graph);
    std::array<ProcessorTrace, 3> traces;
    std::vector<Track*> tracks;
    for (std::size_t index = 0; index < traces.size(); ++index) {
        auto* track = addMonitoredTrack(graph);
        juce::String error;
        ASSERT_TRUE(addTestProcessor(*track, traces[index], error)) << error;
        tracks.push_back(track);
    }
    std::atomic<bool> fastRootDone{false};
    std::atomic<bool> slowRootDone{false};
    std::atomic<bool> dependentDone{false};
    std::atomic<bool> dependentRanBeforeSlowFinished{false};
    traces[0].onProcess = [&] {
        const auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(2);
        while (!dependentDone.load(std::memory_order_acquire) &&
               std::chrono::steady_clock::now() < deadline)
            std::this_thread::yield();
        slowRootDone.store(true, std::memory_order_release);
    };
    traces[1].onProcess = [&] { fastRootDone.store(true, std::memory_order_release); };
    traces[2].onProcess = [&] {
        EXPECT_TRUE(fastRootDone.load(std::memory_order_acquire));
        dependentRanBeforeSlowFinished.store(!slowRootDone.load(std::memory_order_acquire),
                                             std::memory_order_release);
        dependentDone.store(true, std::memory_order_release);
    };

    PreparedTimeline::TrackDag dag;
    dag.nodes.resize(3);
    for (std::size_t index = 0; index < 3; ++index) dag.nodes[index].track = tracks[index];
    dag.nodes[1].dependents = {2};
    dag.nodes[2].dependencyCount = 1;
    dag.prepare();

    // Act
    TrackProcessingPool pool(2);
    pool.runTracks(dag, liveStageJob(graph));

    // Assert
    EXPECT_TRUE(dependentDone.load());
    EXPECT_TRUE(dependentRanBeforeSlowFinished.load());
    for (const auto& trace : traces) EXPECT_EQ(trace.processBlockCount, 1);
}

TEST(TrackProcessingPoolTest, FiltersLiveStageEntriesForIdleSingleAndMultiActiveWork) {
    PreparedTimeline graph;
    prepareStageGraph(graph);
    std::vector<Track*> tracks;
    std::array<ProcessorTrace, 4> idleTraces;
    for (auto& trace : idleTraces) {
        auto* track = addIdleInstrumentTrack(graph);
        juce::String error;
        ASSERT_TRUE(addTestProcessor(*track, trace, error)) << error;
        tracks.push_back(track);
    }

    TrackProcessingPool pool(3);
    const auto dispatchStage = [&] {
        auto dag = buildIndependentDag(tracks);
        pool.beginDispatch();
        pool.runTracks(dag, liveStageJob(graph));
        pool.endDispatch();
    };

    dispatchStage();
    for (const auto& trace : idleTraces) EXPECT_EQ(trace.processBlockCount, 0);

    auto* firstLive = addMonitoredTrack(graph);
    ProcessorTrace firstTrace;
    juce::String error;
    ASSERT_TRUE(addTestProcessor(*firstLive, firstTrace, error)) << error;
    std::thread::id processedThread;
    firstTrace.onProcess = [&processedThread] { processedThread = std::this_thread::get_id(); };
    tracks.push_back(firstLive);
    dispatchStage();
    EXPECT_EQ(firstTrace.processBlockCount, 1);
    EXPECT_EQ(processedThread, std::this_thread::get_id());

    auto* secondLive = addMonitoredTrack(graph);
    ProcessorTrace secondTrace;
    ASSERT_TRUE(addTestProcessor(*secondLive, secondTrace, error)) << error;
    tracks.push_back(secondLive);
    dispatchStage();
    EXPECT_EQ(firstTrace.processBlockCount, 2);
    EXPECT_EQ(secondTrace.processBlockCount, 1);
    for (const auto& trace : idleTraces) EXPECT_EQ(trace.processBlockCount, 0);
}

TEST(TrackProcessingPoolTest, ReportsClosedWindowLoadsInGraphOrder) {
    // Arrange
    auto snapshot = makeTestSnapshot();
    snapshot.graph.tracks.push_back(makeInstrumentTrack("track:z"));
    snapshot.graph.tracks.push_back(makeInstrumentTrack("track:a"));
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    TimelineEngine engine;
    juce::String error;
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, 48'000.0, 32, error)) << error;
    auto* graph = TimelineEngineTestPeer::committedGraph(engine);
    ASSERT_NE(graph, nullptr);
    for (std::size_t index = 0; index < graph->tracks.size(); ++index) {
        auto& runtime = *graph->tracks[index]->runtime;
        runtime.windowProcessingTotalUs = (index + 1) * 40;
        runtime.windowProcessingCount = 2;
        runtime.windowProcessingMaximumUs = (index + 1) * 30;
    }

    // Act
    engine.closeTrackLoadWindow();
    const auto status = engine.status();

    // Assert
    ASSERT_TRUE(status.graph.has_value());
    ASSERT_EQ(status.graph->trackLoads.size(), 2u);
    EXPECT_EQ(status.graph->trackLoads[0].trackId, "track:z");
    EXPECT_EQ(status.graph->trackLoads[1].trackId, "track:a");
    EXPECT_EQ(status.graph->trackLoads[0].averageProcessingUs, 20u);
    EXPECT_EQ(status.graph->trackLoads[1].maximumProcessingUs, 60u);
    EXPECT_EQ(graph->tracks[0]->runtime->windowProcessingCount, 0u);
}

TEST(TrackProcessingPoolTest, OfflineOutputIsBitIdenticalAcrossWorkerCounts) {
    // Arrange
    test::TemporaryDirectory directory;
    const auto audioFile = directory.get().getChildFile("source.wav");
    ASSERT_TRUE(writePcmWave(audioFile, 48'000, 1, 48'000, 4'000));
    auto snapshot = makeBuiltInInstrumentSnapshot("track:instrument");
    auto audio = makeRawAndProcessedClipSnapshot(audioFile, audioFile, 48'000).graph.tracks.front();
    for (int index = 0; index < 16; ++index) {
        auto copy = audio;
        copy.id = "track:audio-" + juce::String(index);
        for (auto& clip : copy.audioClips) clip.id += "-" + juce::String(index);
        snapshot.graph.automation.push_back({AutomationTargetKind::trackVolume,
                                             copy.id,
                                             {},
                                             AutomationInterpolationSpec::linear,
                                             {{0, -12.0}, {480, -3.0}, {960, -9.0}}});
        snapshot.graph.automation.push_back({AutomationTargetKind::trackPan,
                                             copy.id,
                                             {},
                                             AutomationInterpolationSpec::linear,
                                             {{0, -0.5}, {960, 0.5}}});
        snapshot.graph.tracks.push_back(std::move(copy));
    }
    const auto makeCompressor = [](const juce::String& id) {
        return NativeEffectSpec{
            id,
            {InternalEffectKindSpec::compressor, InternalEffectModeSpec::clean},
            false,
            {0.0, -18.0, 4.0, 5.0, 40.0, 3.0, 0.0, 20.0, 0.7071067811865476, 0.0, 100.0, 0.0}};
    };
    for (const auto* id : {"track:sc-mid", "track:sc-leaf"}) {
        auto copy = audio;
        copy.id = id;
        for (auto& clip : copy.audioClips) clip.id += "-" + juce::String(id);
        copy.effects.push_back(makeCompressor("fx:" + juce::String(id)));
        snapshot.graph.tracks.push_back(std::move(copy));
    }
    // Track-to-track sidechain DAG (multi-source fan-in + chained depth).
    snapshot.graph.mixer.sidechainSends = {
        {"sc:0-to-mid", "track:audio-0", "fx:track:sc-mid", 0.0, SendPositionSpec::postFader, true},
        {"sc:1-to-mid", "track:audio-1", "fx:track:sc-mid", -3.0, SendPositionSpec::preFader, true},
        {"sc:mid-to-leaf", "track:sc-mid", "fx:track:sc-leaf", 0.0, SendPositionSpec::postFader,
         true},
    };
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    std::array<juce::MemoryBlock, 2> rendered;

    // Act
    for (std::size_t index = 0; index < rendered.size(); ++index) {
        juce::String error;
        const auto destination =
            directory.get().getChildFile("render-" + juce::String(index) + ".wav");
        const OfflineRenderRequestSpec request{
            snapshot.graph, destination.getFullPathName(), 0, 0, 1920, 48'000, 128, false};
        const auto caller = std::this_thread::get_id();
        std::atomic<bool> workerProcessed{false};
        std::atomic<bool> callerProcessed{false};
        std::array<ProcessorTrace, 16> traces;
        auto renderer = OfflineRenderer::prepare(request, formats, error);
        ASSERT_NE(renderer, nullptr) << error;
        TimelineEngineTestPeer::setOfflineWorkerCount(*renderer, index == 0 ? 0 : 7);
        ASSERT_TRUE(TimelineEngineTestPeer::setOfflineCompensation(*renderer, "track:audio-0", 17));
        const auto denormalsWereDisabled = juce::FloatVectorOperations::areDenormalsDisabled();
        juce::ScopedNoDenormals restoreFloatingPointState;
        juce::FloatVectorOperations::disableDenormalisedNumberSupport(false);
        for (int track = 0; track < 16; ++track) {
            traces[track].onProcess = [&] {
                if (std::this_thread::get_id() == caller) {
                    callerProcessed.store(true);
                    if (index == 1) {
                        const auto deadline =
                            std::chrono::steady_clock::now() + std::chrono::seconds(5);
                        while (!workerProcessed.load() &&
                               std::chrono::steady_clock::now() < deadline)
                            std::this_thread::yield();
                    }
                } else {
                    workerProcessed.store(true);
                }
                EXPECT_TRUE(juce::FloatVectorOperations::areDenormalsDisabled());
                volatile float subnormal = std::numeric_limits<float>::denorm_min();
                EXPECT_EQ(subnormal * 1.0e30f, 0.0f);
            };
            ASSERT_TRUE(TimelineEngineTestPeer::installOfflineEffect(
                *renderer, "track:audio-" + juce::String(track),
                std::make_unique<TestProcessor>(traces[track]), error))
                << error;
        }
        OfflineRenderer::Result result;
        const auto succeeded = renderer->render(formats, result, error);
        juce::FloatVectorOperations::disableDenormalisedNumberSupport(denormalsWereDisabled);
        ASSERT_TRUE(succeeded) << error;
        if (index == 1) EXPECT_TRUE(workerProcessed.load());
        if (index == 0) EXPECT_TRUE(callerProcessed.load());
        ASSERT_TRUE(destination.loadFileAsData(rendered[index]));
    }

    // Assert
    EXPECT_EQ(rendered[0], rendered[1]);
}

}  // namespace riffra
