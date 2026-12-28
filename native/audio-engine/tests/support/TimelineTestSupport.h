#pragma once

#include <JuceHeader.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <fstream>
#include <memory>
#include <utility>
#include <vector>

#include "SonalloyTestSupport.h"
#include "TestAudioProcessor.h"
#include "TestSupport.h"
#include "contract/ExecutionGraph.h"
#include "contract/ExecutionGraphDecoder.h"
#include "instruments/Vst3InstrumentRuntime.h"
#include "pipeline/AudioRenderPipeline.h"
#include "recording/ArrangeRecordingSession.h"
#include "recording/ArrangementCaptureSink.h"
#include "render/OfflineRenderer.h"
#include "timeline/TimelineEngine.h"

namespace riffra {
namespace {

/// One VST3 device of a prepared test effect chain.
Vst3EffectSpec vst3Effect(const juce::String& id, const juce::String& path,
                          PluginStateSpec state = {}) {
    return Vst3EffectSpec{id, path, std::move(state)};
}

/// Materializes one captured plugin state as a file reference for the graph contract.
PluginStateSpec persistedStateSpec(const PluginStateData& state, const juce::File& directory) {
    PluginStateSpec result;
    result.parameterValues = state.parameterValues;
    result.bypassed = state.bypassed;
    if (!state.stateData.isEmpty()) {
        const auto file = directory.getChildFile(juce::Uuid().toString() + ".vststate");
        if (file.replaceWithData(state.stateData.getData(), state.stateData.getSize()))
            result.stateFilePath = file.getFullPathName();
    }
    return result;
}

TimelineSnapshotSpec makeTestSnapshot() {
    TimelineSnapshotSpec snapshot;
    snapshot.projectId = "test-project";
    snapshot.revision = 1;
    snapshot.graph.timebase = {960, {{0, 120.0}}, {{0, 4, 4}}};
    return snapshot;
}

TrackSpec makeAudioTrack(const juce::String& id) {
    TrackSpec track;
    track.id = id;
    track.kind = TrackKindSpec::audio;
    return track;
}

TrackSpec makeInstrumentTrack(const juce::String& id) {
    TrackSpec track;
    track.id = id;
    track.kind = TrackKindSpec::instrument;
    return track;
}

bool loadTestSnapshot(TimelineEngine& engine, const TimelineSnapshotSpec& snapshot,
                      juce::AudioFormatManager& formats, const double sampleRate,
                      const int blockSize, juce::String& error,
                      const bool commitImmediately = true) {
    return engine.loadSnapshot(snapshot, formats, sampleRate, blockSize, error,
                               commitImmediately) == SnapshotLoadResult::prepared;
}

bool renderTestSnapshot(const ExecutionGraph& graph, juce::AudioFormatManager& formats,
                        const juce::File& destination, const std::uint64_t startTick,
                        const std::uint64_t endTick, const std::uint32_t sampleRate,
                        const std::uint32_t blockSize, const bool normalize,
                        OfflineRenderer::Result& result, juce::String& error) {
    const OfflineRenderRequestSpec request{
        graph,    destination.getFullPathName(), 0, startTick, endTick, sampleRate, blockSize,
        normalize};
    const auto renderer = OfflineRenderer::prepare(request, formats, error);
    return renderer != nullptr && renderer->render(formats, result, error);
}

/// Files of one offline capture, read back in request order.
struct TestCapture final {
    /// Left channel of every captured WAV.
    std::vector<std::vector<float>> waves;
    std::vector<wire::GainReductionTrace> gainReductions;
};

bool renderTestCapture(const ExecutionGraph& graph, juce::AudioFormatManager& formats,
                       const juce::File& directory, const std::uint64_t startTick,
                       const std::uint64_t endTick, const std::uint32_t blockSize,
                       const std::vector<OfflineCaptureTarget>& targets,
                       const std::vector<juce::String>& gainReductionDevices, TestCapture& capture,
                       juce::String& error, const std::uint64_t processStartTick = 0) {
    OfflineRenderRequestSpec request;
    request.graph = graph;
    request.processStartTick = processStartTick;
    request.startTick = startTick;
    request.endTick = endTick;
    request.sampleRate = 48'000;
    request.blockSize = blockSize;
    const auto filePath = [&directory](const std::size_t index, const char* extension) {
        return directory.getChildFile(juce::String(index) + extension).getFullPathName();
    };
    for (const auto& target : targets)
        request.captures.push_back({target, filePath(request.captures.size(), ".wav")});
    for (const auto& deviceId : gainReductionDevices)
        request.gainReductions.push_back(
            {deviceId, filePath(request.gainReductions.size(), ".json")});
    const auto renderer = OfflineRenderer::prepare(request, formats, error);
    OfflineRenderer::Result result;
    if (renderer == nullptr || !renderer->render(formats, result, error)) return false;
    for (const auto& output : request.captures) {
        const auto reader = std::unique_ptr<juce::AudioFormatReader>(
            formats.createReaderFor(juce::File(output.destination)));
        if (reader == nullptr) return false;
        const auto frames = static_cast<int>(reader->lengthInSamples);
        juce::AudioBuffer<float> samples(2, frames);
        if (!reader->read(&samples, 0, frames, 0, true, true)) return false;
        capture.waves.emplace_back(samples.getReadPointer(0), samples.getReadPointer(0) + frames);
    }
    for (const auto& output : request.gainReductions)
        if (!wire::decodeGainReductionTrace(juce::JSON::parse(juce::File(output.destination)),
                                            "trace", capture.gainReductions.emplace_back(), error))
            return false;
    return true;
}

/// Frame of the largest absolute sample.
std::ptrdiff_t peakFrame(const std::vector<float>& samples) {
    return std::max_element(samples.begin(), samples.end(),
                            [](const float left, const float right) {
                                return std::abs(left) < std::abs(right);
                            }) -
           samples.begin();
}

bool writePcmWave(const juce::File& file, const std::uint32_t sampleRate,
                  const std::uint16_t channels, const std::uint32_t frames,
                  const std::int16_t sample) {
    std::ofstream stream(file.getFullPathName().toStdString(), std::ios::binary | std::ios::trunc);
    if (!stream) return false;
    const auto dataBytes = frames * channels * static_cast<std::uint32_t>(sizeof(std::int16_t));
    const auto byteRate = sampleRate * channels * static_cast<std::uint32_t>(sizeof(std::int16_t));
    const auto blockAlign = static_cast<std::uint16_t>(channels * sizeof(std::int16_t));
    const auto writeU16 = [&stream](const std::uint16_t value) {
        stream.write(reinterpret_cast<const char*>(&value), sizeof(value));
    };
    const auto writeU32 = [&stream](const std::uint32_t value) {
        stream.write(reinterpret_cast<const char*>(&value), sizeof(value));
    };
    stream.write("RIFF", 4);
    writeU32(36 + dataBytes);
    stream.write("WAVEfmt ", 8);
    writeU32(16);
    writeU16(1);
    writeU16(channels);
    writeU32(sampleRate);
    writeU32(byteRate);
    writeU16(blockAlign);
    writeU16(16);
    stream.write("data", 4);
    writeU32(dataBytes);
    for (std::uint64_t index = 0; index < static_cast<std::uint64_t>(frames) * channels; ++index)
        stream.write(reinterpret_cast<const char*>(&sample), sizeof(sample));
    return stream.good();
}

class CaptureIsolationSink final : public ArrangementCaptureSink {
public:
    explicit CaptureIsolationSink(juce::File dir = {}) : testDirectory(std::move(dir)) {}

    bool beginAudioTrackCapture(const juce::String& trackId,
                                const std::uint64_t audioClockStartSample,
                                const std::uint64_t timelineStartSample) noexcept override {
        receivedTrack = trackId;
        if (beginCount < static_cast<int>(beginAudioSamples.size())) {
            beginAudioSamples[static_cast<std::size_t>(beginCount)] = audioClockStartSample;
            beginTimelineSamples[static_cast<std::size_t>(beginCount)] = timelineStartSample;
            segmentRawSamples[static_cast<std::size_t>(beginCount)] = 0;
        }
        ++beginCount;
        currentRawSamples = 0;
        segmentStartSample = rawBuffer.size();
        segmentTimelineStart = static_cast<std::int64_t>(timelineStartSample);
        return true;
    }
    void writeAudioTrack(const juce::String& trackId, const float* raw,
                         const int rawSampleCount) noexcept override {
        receivedTrack = trackId;
        receivedSamples += rawSampleCount;
        currentRawSamples += std::max(0, rawSampleCount);
        totalRawSamples += std::max(0, rawSampleCount);
        if (raw != nullptr && rawSampleCount > 0)
            rawBuffer.insert(rawBuffer.end(), raw, raw + rawSampleCount);
    }
    bool writeProcessedAudioTrackOffline(const juce::String&, const float* const* processed,
                                         const int sampleCount, int) noexcept override {
        if (processed != nullptr && sampleCount > 0 && processed[0] != nullptr &&
            processed[1] != nullptr) {
            totalProcessedSamples += sampleCount;
            maxOfflineProcessedWriteSize = std::max(maxOfflineProcessedWriteSize, sampleCount);
            ++offlineProcessedWriteCalls;
        }
        return true;
    }

    bool endAudioTrackCapture(const juce::String&, const std::uint64_t audioClockEndSample,
                              const std::uint64_t timelineEndSample) noexcept override {
        if (endCount < static_cast<int>(endAudioSamples.size())) {
            endAudioSamples[static_cast<std::size_t>(endCount)] = audioClockEndSample;
            endTimelineSamples[static_cast<std::size_t>(endCount)] = timelineEndSample;
            segmentRawSamples[static_cast<std::size_t>(endCount)] = currentRawSamples;
        }
        segmentRanges.push_back({segmentStartSample, rawBuffer.size(), segmentTimelineStart});
        ++endCount;
        return true;
    }
    void markLoopBoundary(const std::uint64_t audioClockSample) noexcept override {
        if (loopBoundaryCount < static_cast<int>(loopBoundarySamples.size()))
            loopBoundarySamples[static_cast<std::size_t>(loopBoundaryCount)] = audioClockSample;
        ++loopBoundaryCount;
    }
    void writeMidiTrack(const juce::String&, const juce::String& sourceDeviceId,
                        const juce::MidiMessage& message, std::uint64_t) noexcept override {
        receivedMidiSourceId = sourceDeviceId;
        if (midiMessageCount >= midiNotes.size()) return;
        midiNotes[midiMessageCount] = message.getNoteNumber();
        midiNoteOns[midiMessageCount] = message.isNoteOn();
        ++midiMessageCount;
    }
    void writeMidiTrack(const juce::String&, const std::uint16_t sourceIndex,
                        const juce::MidiMessage&, std::uint64_t) noexcept override {
        receivedMidiSourceIndex = sourceIndex;
    }
    void setMidiSourceIds(const std::vector<juce::String>& sourceIds) override {
        if (receivedMidiSourceIndex < sourceIds.size())
            receivedMidiSourceId = sourceIds[receivedMidiSourceIndex];
    }
    void setCaptureRange(std::uint64_t, std::uint64_t, std::uint64_t,
                         std::uint64_t) noexcept override {}

    juce::File prepareRawForReading(const juce::String&) noexcept override {
        if (testDirectory == juce::File{} || rawBuffer.empty()) return {};
        const auto file = testDirectory.getChildFile("capture-isolation-raw.wav");
        file.deleteFile();
        std::unique_ptr<juce::OutputStream> os(file.createOutputStream());
        if (os == nullptr) return {};
        juce::WavAudioFormat wav;
        auto writer = wav.createWriterFor(
            os, juce::AudioFormatWriterOptions()
                    .withSampleRate(48000.0)
                    .withNumChannels(1)
                    .withBitsPerSample(32)
                    .withSampleFormat(juce::AudioFormatWriterOptions::SampleFormat::floatingPoint));
        if (writer == nullptr) return {};
        const auto numSamples = static_cast<int>(rawBuffer.size());
        juce::AudioBuffer<float> writeBuffer(1, numSamples);
        writeBuffer.copyFrom(0, 0, rawBuffer.data(), numSamples);
        writer->writeFromAudioSampleBuffer(writeBuffer, 0, numSamples);
        writer->flush();
        return file;
    }

    std::vector<CapturedSegment> getRawSegments(const juce::String&) noexcept override {
        return segmentRanges;
    }

    juce::String receivedTrack;
    juce::String receivedMidiSourceId;
    std::uint16_t receivedMidiSourceIndex = MidiSourceRegistry::kUnregistered;
    std::array<int, 8> midiNotes{};
    std::array<bool, 8> midiNoteOns{};
    std::size_t midiMessageCount = 0;
    int receivedSamples = 0;
    int beginCount = 0;
    int endCount = 0;
    int loopBoundaryCount = 0;
    int currentRawSamples = 0;
    int totalRawSamples = 0;
    int totalProcessedSamples = 0;
    int maxOfflineProcessedWriteSize = 0;
    int offlineProcessedWriteCalls = 0;
    std::array<std::uint64_t, 8> beginAudioSamples{};
    std::array<std::uint64_t, 8> beginTimelineSamples{};
    std::array<std::uint64_t, 8> endAudioSamples{};
    std::array<std::uint64_t, 8> endTimelineSamples{};
    std::array<int, 8> segmentRawSamples{};
    std::array<std::uint64_t, 8> loopBoundarySamples{};

private:
    juce::File testDirectory;
    std::vector<float> rawBuffer;
    std::vector<CapturedSegment> segmentRanges;
    std::uint64_t segmentStartSample = 0;
    std::int64_t segmentTimelineStart = 0;
};

class LoopDataCaptureSink final : public ArrangementCaptureSink {
public:
    explicit LoopDataCaptureSink(juce::File dir, juce::String name = "loop-data")
        : testDirectory(std::move(dir)), fileName(std::move(name)) {}

    bool beginAudioTrackCapture(const juce::String&, std::uint64_t,
                                const std::uint64_t timelineStartSample) noexcept override {
        ++segmentCount;
        segmentStartSample = rawBuffer.size();
        segmentTimelineStart = static_cast<std::int64_t>(timelineStartSample);
        return true;
    }
    void writeAudioTrack(const juce::String&, const float* raw,
                         int rawSampleCount) noexcept override {
        if (raw != nullptr && rawSampleCount > 0)
            rawBuffer.insert(rawBuffer.end(), raw, raw + rawSampleCount);
        totalRaw += std::max(0, rawSampleCount);
    }
    bool writeProcessedAudioTrackOffline(const juce::String&, const float* const* processed,
                                         const int sampleCount, int) noexcept override {
        if (processed != nullptr && sampleCount > 0 && processed[0] != nullptr &&
            processed[1] != nullptr) {
            processedLeft.insert(processedLeft.end(), processed[0], processed[0] + sampleCount);
            processedRight.insert(processedRight.end(), processed[1], processed[1] + sampleCount);
            maxOfflineProcessedWriteSize = std::max(maxOfflineProcessedWriteSize, sampleCount);
            ++offlineProcessedWriteCalls;
        }
        totalProcessed += std::max(0, sampleCount);
        return true;
    }
    bool endAudioTrackCapture(const juce::String&, std::uint64_t, std::uint64_t) noexcept override {
        segmentRanges.push_back({segmentStartSample, rawBuffer.size(), segmentTimelineStart});
        return true;
    }
    void markLoopBoundary(std::uint64_t) noexcept override { ++boundaryCount; }
    void writeMidiTrack(const juce::String&, const juce::String&, const juce::MidiMessage&,
                        std::uint64_t) noexcept override {}
    void writeMidiTrack(const juce::String&, std::uint16_t, const juce::MidiMessage&,
                        std::uint64_t) noexcept override {}
    void setMidiSourceIds(const std::vector<juce::String>&) override {}
    void setCaptureRange(std::uint64_t, std::uint64_t, std::uint64_t,
                         std::uint64_t) noexcept override {}

    juce::File prepareRawForReading(const juce::String&) noexcept override {
        if (rawBuffer.empty()) return {};
        const auto file = testDirectory.getChildFile(fileName + "-raw.wav");
        file.deleteFile();
        std::unique_ptr<juce::OutputStream> os(file.createOutputStream());
        if (os == nullptr) return {};
        juce::WavAudioFormat wav;
        auto writer = wav.createWriterFor(
            os, juce::AudioFormatWriterOptions()
                    .withSampleRate(48000.0)
                    .withNumChannels(2)
                    .withBitsPerSample(32)
                    .withSampleFormat(juce::AudioFormatWriterOptions::SampleFormat::floatingPoint));
        if (writer == nullptr) return {};
        const auto numSamples = static_cast<int>(rawBuffer.size());
        juce::AudioBuffer<float> writeBuffer(2, numSamples);
        writeBuffer.copyFrom(0, 0, rawBuffer.data(), numSamples);
        writeBuffer.copyFrom(1, 0, rawBuffer.data(), numSamples);
        writer->writeFromAudioSampleBuffer(writeBuffer, 0, numSamples);
        writer->flush();
        return file;
    }

    std::vector<CapturedSegment> getRawSegments(const juce::String&) noexcept override {
        return segmentRanges;
    }

    std::vector<float> rawBuffer;
    std::vector<float> processedLeft;
    std::vector<float> processedRight;
    int totalRaw = 0;
    int totalProcessed = 0;
    int segmentCount = 0;
    int boundaryCount = 0;
    int maxOfflineProcessedWriteSize = 0;
    int offlineProcessedWriteCalls = 0;

private:
    juce::File testDirectory;
    juce::String fileName;
    std::vector<CapturedSegment> segmentRanges;
    std::uint64_t segmentStartSample = 0;
    std::int64_t segmentTimelineStart = 0;
};

}  // namespace

namespace {

bool finalizeCapturedRecording(TimelineEngine& engine, juce::String& error);

TimelineSnapshotSpec makeInstrumentSnapshot(const juce::String& trackId) {
    auto snapshot = makeTestSnapshot();
    snapshot.graph.tracks.push_back(makeInstrumentTrack(trackId));
    return snapshot;
}

TimelineSnapshotSpec makeBuiltInInstrumentSnapshot(const juce::String& trackId,
                                                   const bool loopEnabled = false,
                                                   const bool armed = false) {
    auto snapshot = makeInstrumentSnapshot(trackId);
    const auto preset = test::builtInPresetDirectory("BASS-001");
    snapshot.graph.loopRange = {loopEnabled, 0, loopEnabled ? 240u : 0u};
    auto& track = snapshot.graph.tracks.front();
    track.armed = armed;
    track.instrument = InternalInstrumentSpec{
        "instrument:clean-sub-bass", preset.getChildFile("definition.json").loadFileAsString(),
        preset.getFullPathName()};
    track.midiClips.push_back(MidiClipSpec{"midi:builtin",
                                           0,
                                           loopEnabled ? 240u : 960u,
                                           loopEnabled,
                                           false,
                                           {{0, 120, 60, 100, 1}},
                                           {}});
    return snapshot;
}

TimelineSnapshotSpec makeAudioTrackSnapshot(const int trackCount, const bool monitorFirstTrack,
                                            const bool armFirstTrack) {
    auto snapshot = makeTestSnapshot();
    for (int index = 0; index < trackCount; ++index) {
        const auto primary = index == 0;
        auto track =
            makeAudioTrack(primary ? juce::String("track:live")
                                   : juce::String("track:unrelated-") + juce::String(index));
        track.armed = primary && armFirstTrack;
        track.monitorInput = primary && monitorFirstTrack;
        track.audioInput = AudioInputSpec{0};
        snapshot.graph.tracks.push_back(std::move(track));
    }
    return snapshot;
}

bool writeFloatWave(const juce::File& file, const std::vector<float>& samples) {
    std::unique_ptr<juce::OutputStream> stream = file.createOutputStream();
    if (stream == nullptr) return false;
    juce::WavAudioFormat wav;
    const auto writer = wav.createWriterFor(
        stream, juce::AudioFormatWriterOptions{}
                    .withSampleRate(48'000.0)
                    .withNumChannels(2)
                    .withBitsPerSample(32)
                    .withSampleFormat(juce::AudioFormatWriterOptions::SampleFormat::floatingPoint));
    if (writer == nullptr) return false;
    const std::array<const float*, 2> channels{samples.data(), samples.data()};
    return writer->writeFromFloatArrays(channels.data(), 2, static_cast<int>(samples.size()));
}

TimelineSnapshotSpec makeAudioClipSnapshot(
    const juce::File& file, const std::uint64_t frames,
    const TakeVariantSpec takeVariant = TakeVariantSpec::processed) {
    auto snapshot = makeTestSnapshot();
    auto track = makeAudioTrack("track:audio");
    track.audioClips.push_back(
        AudioClipSpec{"clip:audio", file.getFullPathName(), 48'000, 0, frames, frames, 48'000, 0, 0,
                      0, FadeShapeSpec::equalPower, 0.0, 0.0, takeVariant, false, false});
    snapshot.graph.tracks.push_back(std::move(track));
    return snapshot;
}

TimelineSnapshotSpec makeRawAndProcessedClipSnapshot(const juce::File& rawFile,
                                                     const juce::File& processedFile,
                                                     const std::uint64_t sourceFrames = 32) {
    auto snapshot = makeTestSnapshot();
    auto track = makeAudioTrack("track:audio");
    const auto makeClip = [sourceFrames](const juce::String& id, const juce::File& file,
                                         const TakeVariantSpec takeVariant) {
        return AudioClipSpec{
            id, file.getFullPathName(),    48'000, 0,   sourceFrames, sourceFrames, 48'000, 0, 0,
            0,  FadeShapeSpec::equalPower, 0.0,    0.0, takeVariant,  false,        false};
    };
    track.audioClips.push_back(makeClip("clip:raw", rawFile, TakeVariantSpec::raw));
    track.audioClips.push_back(
        makeClip("clip:processed", processedFile, TakeVariantSpec::processed));
    snapshot.graph.tracks.push_back(std::move(track));
    return snapshot;
}

}  // namespace

class TimelineEngineTestPeer final {
public:
    static ArrangementCaptureSink* recordingSink(TimelineEngine& engine) {
        return engine.controlRecordingSink;
    }
    static bool setOfflineCompensation(OfflineRenderer& renderer, const juce::String& trackId,
                                       const std::int64_t samples) {
        return setPlaybackCompensationForTest(*renderer.engine, trackId, samples);
    }

    static bool installOfflineEffect(OfflineRenderer& renderer, const juce::String& trackId,
                                     std::unique_ptr<juce::AudioProcessor> processor,
                                     juce::String& error) {
        return installTrackChainDevice(*renderer.engine, trackId, "effect:test",
                                       std::move(processor), 48'000.0, 128, error);
    }

    static void setOfflineWorkerCount(OfflineRenderer& renderer, const int workerCount) {
        renderer.engine->pool = std::make_unique<TrackProcessingPool>(workerCount);
    }

    static bool addChainDevice(PluginChain& chain, const juce::String& id,
                               std::unique_ptr<juce::AudioProcessor> processor,
                               const double sampleRate, const int blockSize, juce::String& error) {
        auto rack = PluginRackTestPeer::install(std::move(processor), sampleRate, blockSize, error);
        if (rack == nullptr) return false;
        PluginChain::Device device;
        device.spec = Vst3EffectSpec{id, {}, {}};
        device.effect = std::make_shared<Vst3EffectRuntime>(std::move(rack), id);
        device.sidechain = device.effect->sidechainCapability();
        chain.devices.push_back(std::move(device));
        chain.prepareBuffers(blockSize);
        return true;
    }

    static bool installTrackChainDevice(TimelineEngine& engine, const juce::String& trackId,
                                        const juce::String& deviceId,
                                        std::unique_ptr<juce::AudioProcessor> processor,
                                        const double sampleRate, const int blockSize,
                                        juce::String& error) {
        auto* const graph = committedGraph(engine);
        if (graph == nullptr) return false;
        const auto found =
            std::find_if(graph->tracks.begin(), graph->tracks.end(),
                         [&trackId](const auto& item) { return item->id == trackId; });
        if (found == graph->tracks.end()) return false;
        auto& track = *(*found);
        return track.runtime != nullptr &&
               addChainDevice(track.runtime->effects(), deviceId, std::move(processor), sampleRate,
                              blockSize, error);
    }

    static bool installTrackInstrument(TimelineEngine& engine, const juce::String& trackId,
                                       const juce::String& deviceId,
                                       std::shared_ptr<LivePluginRack> rack) {
        auto* const graph = committedGraph(engine);
        if (graph == nullptr) return false;
        const auto found =
            std::find_if(graph->tracks.begin(), graph->tracks.end(),
                         [&trackId](const auto& item) { return item->id == trackId; });
        if (found == graph->tracks.end() || (*found)->runtime == nullptr) return false;
        auto& track = *(*found);
        track.instrumentDeviceId = deviceId;
        track.instrument = Vst3InstrumentSpec{deviceId, "test-instrument.vst3", {}};
        track.runtime->setInstrument(Vst3InstrumentRuntime::fromRack(std::move(rack)));
        return true;
    }

    static bool setPlaybackCompensationForTest(TimelineEngine& engine, const juce::String& trackId,
                                               const std::int64_t samples) {
        auto* const graph = committedGraph(engine);
        if (graph == nullptr) return false;
        const auto found =
            std::find_if(graph->tracks.begin(), graph->tracks.end(),
                         [&trackId](const auto& item) { return item->id == trackId; });
        if (found == graph->tracks.end()) return false;
        auto& track = *(*found);
        if (track.runtime == nullptr) return false;
        for (auto& route : graph->mixer.trackRoutes)
            if (route->track == track.runtime.get())
                route->delay.prepare(static_cast<int>(samples));
        return true;
    }

    static bool cachePluginTailForTest(TimelineEngine& engine, const juce::String& trackId) {
        auto* const graph = committedGraph(engine);
        if (graph == nullptr) return false;
        const auto found =
            std::find_if(graph->tracks.begin(), graph->tracks.end(),
                         [&trackId](const auto& item) { return item->id == trackId; });
        if (found == graph->tracks.end() || (*found)->runtime == nullptr) return false;
        auto& runtime = *(*found)->runtime;
        runtime.pluginTailSamples = runtime.totalPluginTailSamples();
        return true;
    }

    static PreparedTimeline* committedGraph(TimelineEngine& engine) {
        return engine.graphRegistry.access(
            [](ControlGraphRegistry::State& graphs) { return graphs.latestCommitted; });
    }

    static PreparedTimeline* pendingGraph(TimelineEngine& engine) {
        return engine.graphRegistry.access(
            [](ControlGraphRegistry::State& graphs) { return graphs.pending.get(); });
    }

    static bool hasRecordingSink(TimelineEngine& engine) {
        return engine.controlRecordingSink != nullptr;
    }

    static std::uint64_t nextCommandSequence(TimelineEngine& engine) {
        const std::lock_guard lock(engine.ownerMutex);
        return engine.nextCommandSequence;
    }

    static std::size_t realtimeCommandCapacity() noexcept {
        return TimelineEngine::kRealtimeCommandCapacity;
    }

    /// Opens one block as the audio callback does and reports its capture window.
    static bool recordingWindow(TimelineEngine& engine, const int sampleCount, int& captureOffset,
                                int& capturedSamples) {
        (void)engine.beginBlock(sampleCount);
        captureOffset = engine.realtime.captureBlockOffset;
        capturedSamples = engine.realtime.captureBlockSamples;
        return capturedSamples > 0;
    }

    static bool trackEffectChainProcessesOnce() {
        // Arrange
        juce::AudioFormatManager formats;
        formats.registerBasicFormats();
        TimelineEngine engine;
        juce::String error;
        if (!loadTestSnapshot(engine, makeInstrumentSnapshot("track:effect-chain"), formats,
                              48'000.0, 32, error))
            return false;
        std::vector<int> processOrder;
        {
            auto* const graph = committedGraph(engine);
            if (graph == nullptr || graph->tracks.size() != 1) return false;
            auto& track = *graph->tracks.front();
            if (track.runtime == nullptr ||
                !addChainDevice(track.runtime->effects(), "effect:first",
                                std::make_unique<TestChainProcessor>(1, 1.0f, 0, processOrder),
                                48'000.0, 32, error) ||
                !addChainDevice(track.runtime->effects(), "effect:second",
                                std::make_unique<TestChainProcessor>(2, 1.0f, 0, processOrder),
                                48'000.0, 32, error))
                return false;
        }

        // Act
        if (!engine.play()) return false;
        std::array<float, 32> left{};
        std::array<float, 32> right{};
        std::array<float*, 2> outputs{left.data(), right.data()};
        engine.mix(outputs.data(), 2, static_cast<int>(left.size()));

        // Assert
        return processOrder == std::vector<int>{1, 2};
    }

    static bool canonicalTrackStateSurvivesReusableDeviceCommit() {
        // Arrange
        juce::AudioFormatManager formats;
        formats.registerBasicFormats();
        TimelineEngine engine;
        juce::String error;
        const auto first = makeInstrumentSnapshot("track:state");
        if (!loadTestSnapshot(engine, first, formats, 48'000.0, 32, error)) return false;
        InstrumentTrace trace;
        auto rack = PluginRackTestPeer::installInstrument(
            std::make_unique<TestInstrumentProcessor>(trace), 48'000.0, 32, error);
        if (rack == nullptr) return false;
        auto* rackPointer = rack.get();
        if (!TimelineEngineTestPeer::installTrackInstrument(engine, "track:state",
                                                            "instrument:state", std::move(rack)))
            return false;
        PluginRackTestPeer::setProcessorLatency(*rackPointer, 128);

        auto second = makeInstrumentSnapshot("track:state");
        auto& secondTrack = second.graph.tracks.front();
        second.revision = 2;
        secondTrack.gainDb = -6.0;
        secondTrack.pan = 0.5;
        secondTrack.muted = true;
        secondTrack.solo = true;
        secondTrack.armed = true;
        secondTrack.instrument = Vst3InstrumentSpec{
            "instrument:state", "test-instrument.vst3", {std::nullopt, {}, false}};
        secondTrack.midiClips.push_back(
            MidiClipSpec{"midi:test", 0, 960, false, false, {{0, 120, 64, 100, 1}}, {}});
        second.graph.automation.push_back({AutomationTargetKind::trackVolume,
                                           secondTrack.id,
                                           {},
                                           AutomationInterpolationSpec::linear,
                                           {{480, -3.0}}});

        // Act
        if (engine.loadSnapshot(second, formats, 48'000.0, 32, error, false) !=
                SnapshotLoadResult::prepared ||
            !(engine.commitPreparedSnapshot(error) == RealtimeRequest::accepted))
            return false;

        // Assert
        auto* const graph = committedGraph(engine);
        if (graph == nullptr || graph->tracks.size() != 1) return false;
        const auto& runtime = *graph->tracks.front()->runtime;
        return runtime.instrument() != nullptr && runtime.instrument()->vst3Rack() == rackPointer &&
               runtime.instrument()->latencySamples() == 128 && runtime.gainDb == -6.0f &&
               runtime.pan == 0.5f && runtime.muted && runtime.solo && runtime.armed &&
               runtime.midiClips.size() == 1 && !runtime.volumeAutomation.empty();
    }

    static bool editorParameterUpdatesInstrumentRuntime() {
        // Arrange
        juce::AudioFormatManager formats;
        formats.registerBasicFormats();
        TimelineEngine engine;
        juce::String error;
        if (!loadTestSnapshot(engine, makeInstrumentSnapshot("track:editor-instrument"), formats,
                              48'000.0, 32, error))
            return false;
        auto rack = PluginRackTestPeer::installInstrument(std::make_unique<StateTestProcessor>(),
                                                          48'000.0, 32, error);
        if (rack == nullptr) return false;
        auto* rackPointer = rack.get();
        if (!installTrackInstrument(engine, "track:editor-instrument", "instrument:editor",
                                    std::move(rack)))
            return false;

        // Act: a projection carrying changed parameter values reuses the live instrument.
        auto candidate = makeTestSnapshot();
        candidate.revision = 2;
        auto track = makeInstrumentTrack("track:editor-instrument");
        track.instrument = Vst3InstrumentSpec{
            "instrument:editor", "test-instrument.vst3", {std::nullopt, {0.75f}, false}};
        candidate.graph.tracks.push_back(std::move(track));
        if (!loadTestSnapshot(engine, candidate, formats, 48'000.0, 32, error)) return false;
        if (!engine.play()) return false;
        std::array<float, 32> left{};
        std::array<float, 32> right{};
        std::array<float*, 2> outputs{left.data(), right.data()};
        engine.mix(outputs.data(), 2, static_cast<int>(left.size()));

        // Assert
        const auto state = rackPointer->captureState(error);
        if (!state.has_value() || state->parameterValues.empty() ||
            std::abs(state->parameterValues[0] - 0.75f) > 0.0001f)
            return false;

        PluginRackTestPeer::addParameterAndPublishCount(
            *rackPointer, new juce::AudioParameterFloat("added", "Added", 0.0f, 1.0f, 0.0f));
        std::vector<float> grownValues(701, 0.0f);
        grownValues[0] = 0.75f;
        grownValues[700] = 1.0f;
        auto grownCandidate = makeTestSnapshot();
        grownCandidate.revision = 3;
        auto grownTrack = makeInstrumentTrack("track:editor-instrument");
        grownTrack.instrument = Vst3InstrumentSpec{"instrument:editor",
                                                   "test-instrument.vst3",
                                                   {std::nullopt, std::move(grownValues), false}};
        grownCandidate.graph.tracks.push_back(std::move(grownTrack));
        if (!loadTestSnapshot(engine, grownCandidate, formats, 48'000.0, 32, error)) return false;
        engine.mix(outputs.data(), 2, static_cast<int>(left.size()));
        const auto grown = rackPointer->captureState(error);
        return grown.has_value() && grown->parameterValues.size() == 701u &&
               std::abs(grown->parameterValues[0] - 0.75f) <= 0.0001f &&
               std::abs(grown->parameterValues[700] - 1.0f) <= 0.0001f;
    }

    static bool pluginDevicesWarmUpAndReset() {
        juce::AudioFormatManager formats;
        formats.registerBasicFormats();
        TimelineEngine engine(true);
        juce::String error;
        if (!loadTestSnapshot(engine, makeInstrumentSnapshot("track:warm-up"), formats, 48'000.0,
                              32, error))
            return false;
        InstrumentTrace trace;
        auto rack = PluginRackTestPeer::installInstrument(
            std::make_unique<TestInstrumentProcessor>(trace), 48'000.0, 32, error);
        if (rack == nullptr ||
            !installTrackInstrument(engine, "track:warm-up", "instrument:warm-up", std::move(rack)))
            return false;
        const auto preparedResets = trace.resetCount;

        engine.warmUpPluginDevices(32);
        const auto warmedUp = trace.processBlockCount == 1 && trace.resetCount == preparedResets;
        engine.resetPluginDevices();

        return warmedUp && trace.resetCount == preparedResets + 1;
    }

    static bool timelineMidiUsesCurrentTransportContext() {
        // Arrange
        juce::AudioFormatManager formats;
        formats.registerBasicFormats();
        TimelineEngine engine;
        juce::String error;
        auto snapshot = makeInstrumentSnapshot("track:pdc");
        snapshot.graph.tracks.front().midiClips.push_back(
            MidiClipSpec{"midi:pdc", 0, 960, false, false, {{0, 120, 60, 100, 1}}, {}});
        if (!loadTestSnapshot(engine, snapshot, formats, 48'000.0, 32, error)) return false;

        InstrumentTrace trace;
        auto rack = PluginRackTestPeer::installInstrument(
            std::make_unique<TestInstrumentProcessor>(trace), 48'000.0, 32, error);
        if (rack == nullptr || !rack->prepareTimelineMidiCapacity(2, error)) return false;
        if (!TimelineEngineTestPeer::installTrackInstrument(engine, "track:pdc", "instrument:pdc",
                                                            std::move(rack)))
            return false;
        {
            auto* const graph = committedGraph(engine);
            if (graph == nullptr || graph->tracks.empty()) return false;
            for (auto& route : graph->mixer.trackRoutes) route->delay.prepare(4);
        }
        if (!(engine.enqueueTargetedMidi("track:pdc", juce::MidiMessage::noteOn(1, 72, 0.8f),
                                         error) == RealtimeRequest::accepted))
            return false;

        // Act
        if (!engine.play()) return false;
        std::array<float, 32> left{};
        std::array<float, 32> right{};
        const std::array<float*, 2> outputs{left.data(), right.data()};
        engine.mix(outputs.data(), 2, static_cast<int>(left.size()));

        // Assert playback context and MIDI refer to the same block.
        if (trace.midiSamplePositions.size() < 2 || trace.midiSamplePositions[0] != 0 ||
            trace.midiSamplePositions[1] != 0 || !trace.position ||
            !trace.position->getIsPlaying() || *trace.position->getTimeInSamples() != 0)
            return false;
        // Stopping inside the held note sends one stopped block that releases every channel.
        if (!engine.stop()) return false;
        for (int block = 0; block < 20; ++block)
            engine.mix(outputs.data(), 2, static_cast<int>(left.size()));
        return trace.position && !trace.position->getIsPlaying() &&
               trace.stoppedAllNotesOffCount == 16 && !trace.noteHeld;
    }

    static bool panicClosesInstrumentRuntime() {
        juce::AudioFormatManager formats;
        formats.registerBasicFormats();
        TimelineEngine engine;
        juce::String error;
        if (!loadTestSnapshot(engine, makeInstrumentSnapshot("track:panic-instrument"), formats,
                              48'000.0, 32, error))
            return false;

        InstrumentTrace trace;
        auto rack = PluginRackTestPeer::installInstrument(
            std::make_unique<TestInstrumentProcessor>(trace), 48'000.0, 32, error);
        if (rack == nullptr) return false;
        {
            auto* const graph = committedGraph(engine);
            if (graph == nullptr || graph->tracks.size() != 1) return false;
            auto& panicTrack = *graph->tracks.front();
            if (panicTrack.runtime == nullptr) return false;
            panicTrack.runtime->setInstrument(Vst3InstrumentRuntime::fromRack(std::move(rack)));
        }

        // Act
        std::array<float, 32> left{};
        std::array<float, 32> right{};
        std::array<float*, 2> outputs{left.data(), right.data()};
        if (!engine.panicAllInstrumentTracks()) return false;
        engine.mix(outputs.data(), 2, static_cast<int>(left.size()));
        if (!engine.play()) return false;
        engine.mix(outputs.data(), 2, static_cast<int>(left.size()));

        // Assert
        return trace.midiMessages.size() == 48u;
    }

    static bool audioDeviceRestartRebuildsRuntimeFormat() {
        // Arrange
        juce::AudioFormatManager formats;
        formats.registerBasicFormats();
        TimelineEngine engine;
        juce::String error;
        const auto snapshot = makeInstrumentSnapshot("track:audio-device");
        if (!loadTestSnapshot(engine, snapshot, formats, 48'000.0, 256, error) ||
            !loadTestSnapshot(engine, snapshot, formats, 48'000.0, 256, error, false) ||
            !(engine.commitPreparedSnapshot(error) == RealtimeRequest::accepted))
            return false;

        // Act
        engine.audioDeviceStarted();
        if (!loadTestSnapshot(engine, snapshot, formats, 44'100.0, 1024, error, false))
            return false;

        double preparedSampleRate = 0.0;
        int preparedBlockSize = 0;
        double trackSampleRate = 0.0;
        bool reusesEffects = true;
        {
            auto* const pending = pendingGraph(engine);
            if (pending == nullptr || pending->tracks.empty()) return false;
            preparedSampleRate = pending->outputSampleRate;
            preparedBlockSize = pending->preparedBlockSize;
            trackSampleRate = pending->tracks.front()->runtime->outputSampleRate;
            reusesEffects = pending->tracks.front()->reuseEffects;
        }
        if (reusesEffects || std::abs(preparedSampleRate - 44'100.0) > 0.1 ||
            preparedBlockSize != 1024 || std::abs(trackSampleRate - 44'100.0) > 0.1)
            return false;

        // Assert
        if (!(engine.commitPreparedSnapshot(error) == RealtimeRequest::accepted)) return false;
        (void)engine.beginBlock(1024);
        const auto status = engine.status();
        return status.graph.has_value() && std::abs(status.graph->sampleRate - 44'100.0) <= 0.1;
    }
};

namespace {

bool finalizeCapturedRecording(TimelineEngine& engine, juce::String& error) {
    const auto sequence = engine.enqueueArrangeRecordingStop();
    if (!sequence.has_value()) return false;
    engine.waitForCommandApplied(*sequence);
    if (!engine.finalizeRecording(error)) return false;
    return engine.processFinalizedRecording(TimelineEngineTestPeer::recordingSink(engine), error);
}

}  // namespace

}  // namespace riffra
