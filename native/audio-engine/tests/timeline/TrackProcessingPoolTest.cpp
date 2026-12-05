#include <gtest/gtest.h>

#include <array>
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

}  // namespace

TEST(TrackProcessingPoolTest, ProcessesEveryTrackOnceForEachWorkerCount) {
    // Arrange
    PreparedTimeline graph;
    prepareStageGraph(graph);
    std::vector<Track*> processingTracks;
    for (int index = 0; index < 31; ++index) processingTracks.push_back(addMonitoredTrack(graph));
    const auto job = liveStageJob(graph);

    for (const int workerCount : {0, 1, 7}) {
        TrackProcessingPool pool(workerCount);
        for (auto& track : graph.tracks) track->runtime->windowProcessingCount = 0;

        // Act
        for (int block = 0; block < 100; ++block) {
            pool.run(processingTracks, job);
            pool.run(std::span{processingTracks}.first(2), job);
            pool.run(std::span{processingTracks}.last(1), job);
        }

        // Assert
        for (std::size_t index = 0; index < processingTracks.size(); ++index) {
            const auto expected = index < 2 || index == processingTracks.size() - 1 ? 200u : 100u;
            EXPECT_EQ(processingTracks[index]->runtime->windowProcessingCount, expected)
                << workerCount << " workers, track " << index;
        }
    }
}

TEST(TrackProcessingPoolTest, DispatchesTheHeaviestTracksOfAStageFirst) {
    // Arrange
    PreparedTimeline graph;
    prepareStageGraph(graph);
    const std::array<std::uint32_t, 4> averageUs{12, 90, 40, 65};
    const std::array<std::uint32_t, 4> maximumUs{140, 10, 20, 30};
    std::array<ProcessorTrace, averageUs.size()> traces;
    std::vector<Track*> stage;
    std::vector<std::size_t> processed;
    for (std::size_t index = 0; index < averageUs.size(); ++index) {
        auto* track = addMonitoredTrack(graph);
        track->runtime->windowAverageUs.store(averageUs[index]);
        track->runtime->windowMaximumUs.store(maximumUs[index]);
        juce::String error;
        ASSERT_TRUE(addTestProcessor(*track, traces[index], error)) << error;
        traces[index].onProcess = [&processed, index] { processed.push_back(index); };
        stage.push_back(track);
    }
    const auto job = liveStageJob(graph);

    // Act
    TrackProcessingPool pool(0);
    pool.run(stage, job);

    // Assert
    // Cost is max(average, maximum) per Track: {0: 140, 1: 90, 2: 40, 3: 65}.
    EXPECT_EQ(processed, (std::vector<std::size_t>{0, 1, 3, 2}));
}

TEST(TrackProcessingPoolTest, JoinsEveryStageEntryBeforeReturning) {
    // Arrange
    PreparedTimeline graph;
    prepareStageGraph(graph);
    std::array<ProcessorTrace, 4> traces;
    std::vector<Track*> stage;
    for (std::size_t index = 0; index < traces.size(); ++index) {
        auto* track = addMonitoredTrack(graph);
        juce::String error;
        ASSERT_TRUE(addTestProcessor(*track, traces[index], error)) << error;
        traces[index].onProcess = [] { std::this_thread::sleep_for(std::chrono::milliseconds(2)); };
        stage.push_back(track);
    }
    const auto job = liveStageJob(graph);

    // Act
    TrackProcessingPool pool(3);
    pool.run(stage, job);

    // Assert
    for (std::size_t index = 0; index < stage.size(); ++index) {
        EXPECT_EQ(stage[index]->runtime->windowProcessingCount, 1u);
        EXPECT_EQ(traces[index].processBlockCount, 1);
    }
}

TEST(TrackProcessingPoolTest, ProcessesAStageLargerThanTheDispatchOrder) {
    // Arrange
    PreparedTimeline graph;
    prepareStageGraph(graph);
    std::vector<Track*> stage;
    for (std::size_t index = 0; index <= TrackProcessingPool::maximumDispatchOrder; ++index)
        stage.push_back(addMonitoredTrack(graph));
    const auto job = liveStageJob(graph);

    // Act
    TrackProcessingPool pool(0);
    pool.run(stage, job);

    // Assert
    for (const auto* track : stage) EXPECT_EQ(track->runtime->windowProcessingCount, 1u);
}

TEST(TrackProcessingPoolTest, SkipsLiveStageEntriesWithoutLiveWork) {
    // Arrange
    PreparedTimeline graph;
    prepareStageGraph(graph);
    std::vector<Track*> stage;
    std::array<ProcessorTrace, 6> traces;
    for (std::size_t index = 0; index < traces.size(); ++index) {
        auto* track = addIdleInstrumentTrack(graph);
        juce::String error;
        ASSERT_TRUE(addTestProcessor(*track, traces[index], error)) << error;
        stage.push_back(track);
    }
    const auto job = liveStageJob(graph);

    // Act
    TrackProcessingPool pool(4);
    pool.beginDispatch();
    pool.run(stage, job);
    pool.endDispatch();
    pool.beginDispatch();
    pool.run(stage, job);
    pool.endDispatch();

    // Assert
    for (std::size_t index = 0; index < stage.size(); ++index) {
        EXPECT_EQ(stage[index]->runtime->windowProcessingCount, 0u);
        EXPECT_EQ(traces[index].processBlockCount, 0);
    }
}

TEST(TrackProcessingPoolTest, RunsTheOnlyActiveLiveEntryOnTheCallingThread) {
    // Arrange
    PreparedTimeline graph;
    prepareStageGraph(graph);
    std::array<ProcessorTrace, 4> idleTraces;
    std::vector<Track*> stage;
    for (auto& trace : idleTraces) {
        auto* track = addIdleInstrumentTrack(graph);
        juce::String error;
        ASSERT_TRUE(addTestProcessor(*track, trace, error)) << error;
        stage.push_back(track);
    }
    auto* live = addMonitoredTrack(graph);
    ProcessorTrace liveTrace;
    juce::String error;
    ASSERT_TRUE(addTestProcessor(*live, liveTrace, error)) << error;
    std::thread::id processedThread;
    liveTrace.onProcess = [&processedThread] { processedThread = std::this_thread::get_id(); };
    stage.push_back(live);
    const auto caller = std::this_thread::get_id();

    // Act
    TrackProcessingPool pool(4);
    pool.beginDispatch();
    pool.run(stage, liveStageJob(graph));
    pool.endDispatch();

    // Assert: the only active entry runs inline, so no worker was offered work.
    EXPECT_EQ(live->runtime->windowProcessingCount, 1u);
    EXPECT_EQ(liveTrace.processBlockCount, 1);
    EXPECT_EQ(processedThread, caller);
    for (std::size_t index = 0; index < idleTraces.size(); ++index) {
        EXPECT_EQ(stage[index]->runtime->windowProcessingCount, 0u);
        EXPECT_EQ(idleTraces[index].processBlockCount, 0);
    }
}

TEST(TrackProcessingPoolTest, DispatchesOnlyActiveLiveStageEntries) {
    // Arrange
    PreparedTimeline graph;
    prepareStageGraph(graph);
    std::array<ProcessorTrace, 4> idleTraces;
    std::vector<Track*> stage;
    for (auto& trace : idleTraces) {
        auto* track = addIdleInstrumentTrack(graph);
        juce::String error;
        ASSERT_TRUE(addTestProcessor(*track, trace, error)) << error;
        stage.push_back(track);
    }
    std::array<ProcessorTrace, 3> liveTraces;
    std::array<Track*, 3> liveTracks{};
    for (std::size_t index = 0; index < liveTracks.size(); ++index) {
        liveTracks[index] = addMonitoredTrack(graph);
        juce::String error;
        ASSERT_TRUE(addTestProcessor(*liveTracks[index], liveTraces[index], error)) << error;
        stage.push_back(liveTracks[index]);
    }

    // Act
    TrackProcessingPool pool(3);
    pool.beginDispatch();
    pool.run(stage, liveStageJob(graph));
    pool.endDispatch();

    // Assert
    for (std::size_t index = 0; index < idleTraces.size(); ++index) {
        EXPECT_EQ(stage[index]->runtime->windowProcessingCount, 0u);
        EXPECT_EQ(idleTraces[index].processBlockCount, 0);
    }
    for (std::size_t index = 0; index < liveTracks.size(); ++index) {
        EXPECT_EQ(liveTracks[index]->runtime->windowProcessingCount, 1u);
        EXPECT_EQ(liveTraces[index].processBlockCount, 1);
    }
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
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    std::array<juce::MemoryBlock, 2> rendered;

    // Act
    for (std::size_t index = 0; index < rendered.size(); ++index) {
        juce::String error;
        const auto destination =
            directory.get().getChildFile("render-" + juce::String(index) + ".wav");
        const OfflineRenderRequestSpec request{
            snapshot.graph, destination.getFullPathName(), 0, 1920, 48'000, 128, false};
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
