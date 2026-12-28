#include "OfflineRenderer.h"

#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <memory>
#include <optional>
#include <thread>
#include <utility>
#include <variant>

#if JUCE_WINDOWS
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#endif

#include "contract/generated/ExecutionGraph.gen.hpp"
#include "plugins/TimelineTimebase.h"
#include "timeline/TimelineEngine.h"

namespace riffra {

namespace {

std::unique_ptr<juce::AudioFormatWriter> createWriter(const juce::File& file,
                                                      const double sampleRate,
                                                      juce::String& error) {
    file.deleteFile();
    constexpr std::size_t kWriteBufferBytes = 256 * 1024;
    auto fileStream = std::make_unique<juce::FileOutputStream>(file, kWriteBufferBytes);
    if (!fileStream->openedOk()) {
        error = "Offline Render output could not be opened.";
        return {};
    }
    std::unique_ptr<juce::OutputStream> stream = std::move(fileStream);
    juce::WavAudioFormat wav;
    const auto options =
        juce::AudioFormatWriterOptions{}
            .withSampleRate(sampleRate)
            .withNumChannels(2)
            .withBitsPerSample(32)
            .withSampleFormat(juce::AudioFormatWriterOptions::SampleFormat::floatingPoint);
    auto writer = wav.createWriterFor(stream, options);
    if (writer == nullptr) error = "Offline Render WAV writer could not be created.";
    return writer;
}

bool normalizeFile(const juce::File& source, const juce::File& destination,
                   juce::AudioFormatManager& formats, const float gain,
                   const OfflineRenderer& renderer, juce::String& error) {
    auto sourceStream = source.createInputStream();
    if (sourceStream == nullptr || !sourceStream->openedOk()) {
        error = "Offline Render normalization source could not be reopened.";
        return false;
    }
    auto reader =
        std::unique_ptr<juce::AudioFormatReader>(formats.createReaderFor(std::move(sourceStream)));
    if (reader == nullptr) {
        error = "Offline Render normalization source could not be reopened.";
        return false;
    }
    auto writer = createWriter(destination, reader->sampleRate, error);
    if (writer == nullptr) return false;
    constexpr int blockSize = 65'536;
    juce::AudioBuffer<float> buffer(2, blockSize);
    std::int64_t position = 0;
    while (position < reader->lengthInSamples) {
        if (renderer.isCancelled()) {
            error = "Offline Render was cancelled.";
            return false;
        }
        const auto count =
            static_cast<int>(std::min<std::int64_t>(blockSize, reader->lengthInSamples - position));
        if (!reader->read(&buffer, 0, count, position, true, true)) {
            error = "Offline Render normalization source could not be read.";
            return false;
        }
        buffer.applyGain(0, count, gain);
        if (!writer->writeFromAudioSampleBuffer(buffer, 0, count)) {
            error = "Offline Render normalized WAV could not be written.";
            return false;
        }
        position += count;
    }
    writer.reset();
    return true;
}

/// Raises `peak` over the range and returns the index of its first non-finite frame, if any.
std::optional<int> scanOutput(const juce::AudioBuffer<float>& buffer, const int start,
                              const int count, float& peak) noexcept {
    const auto* const left = buffer.getReadPointer(0, start);
    const auto* const right = buffer.getReadPointer(1, start);
    for (int frame = 0; frame < count; ++frame) {
        if (!std::isfinite(left[frame]) || !std::isfinite(right[frame])) return frame;
        peak = std::max({peak, std::abs(left[frame]), std::abs(right[frame])});
    }
    return std::nullopt;
}

bool hasVst3Effect(const std::vector<EffectDeviceSpec>& effects) noexcept {
    return std::any_of(effects.begin(), effects.end(), [](const auto& effect) {
        return std::holds_alternative<Vst3EffectSpec>(effect);
    });
}

bool hostsPlugins(const ExecutionGraph& graph) noexcept {
    return hasVst3Effect(graph.mixer.masterEffects) ||
           std::any_of(graph.mixer.buses.begin(), graph.mixer.buses.end(),
                       [](const auto& bus) { return hasVst3Effect(bus.effects); }) ||
           std::any_of(graph.tracks.begin(), graph.tracks.end(), [](const auto& track) {
               return hasVst3Effect(track.effects) ||
                      (track.instrument.has_value() &&
                       std::holds_alternative<Vst3InstrumentSpec>(*track.instrument));
           });
}

}  // namespace

/// Waits in short slices for the paced loop. Windows' default scheduler tick (~15.6 ms)
/// stretches every slice, so the wait runs on a high-resolution timer; systems without one keep
/// the regular tick, which only makes the render slower than wall-clock time. Only a real-time
/// render asks for the timer, so an offline render makes no kernel call. A render owns one
/// waiter, so a timer is never shared with another render pacing in the same process.
class OfflineRenderer::PacingWaiter final {
public:
    explicit PacingWaiter(const bool createTimer) noexcept {
#if JUCE_WINDOWS
        if (createTimer)
            timer = CreateWaitableTimerExW(nullptr, nullptr, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                                           TIMER_ALL_ACCESS);
#else
        juce::ignoreUnused(createTimer);
#endif
    }
    ~PacingWaiter() {
#if JUCE_WINDOWS
        if (timer != nullptr) CloseHandle(timer);
#endif
    }

    PacingWaiter(const PacingWaiter&) = delete;
    PacingWaiter& operator=(const PacingWaiter&) = delete;

    void wait(const std::chrono::steady_clock::duration duration) const noexcept {
#if JUCE_WINDOWS
        LARGE_INTEGER due{};
        due.QuadPart = -std::max<std::int64_t>(
            1, std::chrono::duration_cast<std::chrono::nanoseconds>(duration).count() / 100);
        if (timer != nullptr && SetWaitableTimerEx(timer, &due, 0, nullptr, nullptr, nullptr, 0)) {
            WaitForSingleObject(timer, INFINITE);
            return;
        }
#endif
        std::this_thread::sleep_for(duration);
    }

private:
#if JUCE_WINDOWS
    HANDLE timer = nullptr;
#endif
};

OfflineRenderer::OfflineRenderer(Plan renderPlan, GainReductionTraces gainReductionTraces,
                                 std::unique_ptr<TimelineEngine> timelineEngine) noexcept
    : plan(std::move(renderPlan)),
      traces(std::move(gainReductionTraces)),
      engine(std::move(timelineEngine)) {}

OfflineRenderer::~OfflineRenderer() = default;

void OfflineRenderer::cancel() noexcept { cancelRequested.store(true, std::memory_order_release); }

bool OfflineRenderer::isCancelled() const noexcept {
    return cancelRequested.load(std::memory_order_acquire);
}

std::unique_ptr<OfflineRenderer> OfflineRenderer::prepare(const OfflineRenderRequestSpec& request,
                                                          juce::AudioFormatManager& formats,
                                                          juce::String& error) {
    const auto sampleRate = static_cast<double>(request.sampleRate);
    const auto blockSize = static_cast<int>(request.blockSize);
    const auto destination = juce::File(request.destination);
    if (request.endTick <= request.startTick || sampleRate <= 0.0 || blockSize <= 0) {
        error = "Offline Render request is invalid.";
        return nullptr;
    }
    if (!request.captures.empty() && request.normalize) {
        error = "Capture requires an unnormalized output.";
        return nullptr;
    }
    TimelineTimebase timelineTimebase;
    timelineTimebase.ppq = request.graph.timebase.ppq;
    timelineTimebase.tempoChanges = request.graph.timebase.tempoChanges;
    timelineTimebase.timeSignatureChanges = request.graph.timebase.timeSignatureChanges;
    const auto processStartSample =
        timelineTimebase.tickToSample(request.processStartTick, sampleRate);
    const auto startSample = timelineTimebase.tickToSample(request.startTick, sampleRate);
    const auto musicalEndSample = timelineTimebase.tickToSample(request.endTick, sampleRate);
    auto processFinalEvents = false;
    if (request.includeEndEvents) {
        for (const auto& track : request.graph.tracks) {
            for (const auto& clip : track.midiClips) {
                if (std::any_of(clip.instrumentControlEvents.begin(),
                                clip.instrumentControlEvents.end(),
                                [&clip, &request](const auto& control) {
                                    return clip.startTick + control.tick == request.endTick;
                                }))
                    processFinalEvents = true;
                if (std::any_of(clip.notes.begin(), clip.notes.end(),
                                [&clip, &request](const auto& note) {
                                    return clip.startTick + note.startTick + note.durationTicks ==
                                           request.endTick;
                                }))
                    processFinalEvents = true;
            }
        }
    }
    // The WAV write window is defined by tempo map, ticks, sample rate, and tail alone. Notes
    // and instrument controls ending exactly on the end tick need one extra processing sample
    // so their release applies before the write window closes, which must stay invisible to
    // the WAV length.
    const auto outputEndSample =
        musicalEndSample +
        static_cast<std::int64_t>(std::llround(request.tailSeconds * sampleRate));
    if (startSample < 0 || outputEndSample <= startSample) {
        error = "Offline Render range has no samples.";
        return nullptr;
    }
    if (request.captures.empty() && !destination.getParentDirectory().createDirectory()) {
        error = "Offline Render output directory could not be created.";
        return nullptr;
    }

    auto renderGraph = request.graph;
    renderGraph.metronomeEnabled = false;
    renderGraph.loopRange.enabled = false;
    const TimelineSnapshotSpec renderSnapshot{{}, 0, std::move(renderGraph)};

    auto timelineEngine = std::make_unique<TimelineEngine>(true);
    if (timelineEngine->loadSnapshot(renderSnapshot, formats, sampleRate, blockSize, error) !=
        SnapshotLoadResult::prepared)
        return nullptr;
    const auto createCaptureDirectory = [&error](const juce::String& path) {
        if (juce::File(path).getParentDirectory().createDirectory()) return true;
        error = "Capture output directory could not be created: " + path;
        return false;
    };
    if (!request.captures.empty()) {
        std::vector<OfflineCaptureTarget> targets;
        for (const auto& capture : request.captures) {
            if (!createCaptureDirectory(capture.destination)) return nullptr;
            targets.push_back(capture.target);
        }
        if (!timelineEngine->prepareOutputCapture(targets, error)) return nullptr;
    }
    GainReductionTraces traces;
    for (const auto& reduction : request.gainReductions) {
        if (!createCaptureDirectory(reduction.destination)) return nullptr;
        traces.push_back(std::make_unique<effects::GainReductionTrace>(
            startSample, outputEndSample - startSample,
            effects::GainReductionTrace::hopFramesFor(sampleRate)));
        if (!timelineEngine->attachGainReductionTrace(reduction.deviceId, *traces.back(), error))
            return nullptr;
    }
    const auto status = timelineEngine->status();
    const auto latencySamples = status.graph.has_value()
                                    ? static_cast<std::int64_t>(status.graph->maximumLatencySamples)
                                    : 0;
    // Latency compensation shifts each callback's audio later in the engine stream by the
    // graph maximum latency, so processing must continue until the stream passes the shifted
    // write window end. The shifted window already covers the extra processing sample for
    // notes and instrument controls ending exactly on the end tick whenever the graph
    // reports any latency.
    const auto processingEnd =
        std::max(outputEndSample + latencySamples,
                 processFinalEvents ? musicalEndSample + 1 : outputEndSample);
    const auto automationWarnings =
        status.graph ? status.graph->automationWarnings : std::vector<juce::String>{};
    Plan renderPlan{destination,
                    request.captures,
                    request.gainReductions,
                    sampleRate,
                    blockSize,
                    request.processStartTick,
                    processStartSample,
                    startSample,
                    outputEndSample,
                    processingEnd,
                    static_cast<float>(request.graph.masterGainDb),
                    request.normalize,
                    hostsPlugins(request.graph),
                    request.graph.pluginWarmUpSeconds,
                    request.renderMode,
                    latencySamples,
                    automationWarnings};
    return std::unique_ptr<OfflineRenderer>(
        new OfflineRenderer(std::move(renderPlan), std::move(traces), std::move(timelineEngine)));
}

juce::String OfflineRenderer::gainReductionDocument(const std::size_t index) const {
    const auto& trace = *traces[index];
    const wire::GainReductionTrace document{
        1,
        plan.gainReductions[index].deviceId,
        static_cast<std::uint32_t>(plan.sampleRate),
        static_cast<std::uint64_t>(plan.outputEndSample - plan.startSample),
        static_cast<std::uint32_t>(effects::GainReductionTrace::hopFramesFor(plan.sampleRate)),
        trace.peakDb(),
        trace.averageDb()};
    // Four decimals keep a long song compact and resolve far below audible differences.
    return juce::JSON::toString(
        wire::encodeGainReductionTrace(document),
        juce::JSON::FormatOptions{}.withSpacing(juce::JSON::Spacing::none).withMaxDecimalPlaces(4));
}

bool OfflineRenderer::warmUpPlugins() {
    // Plugins such as disk-streaming samplers keep loading their content after instantiation
    // and report no readiness; they only become audible after being processed for a while with
    // the message thread dispatching. The configured interval covers such loading with margin.
    const auto blockDuration = std::chrono::duration_cast<std::chrono::steady_clock::duration>(
        std::chrono::duration<double>(plan.blockSize / plan.sampleRate));
    const auto deadline = std::chrono::steady_clock::now() +
                          std::chrono::duration_cast<std::chrono::steady_clock::duration>(
                              std::chrono::duration<double>(plan.pluginWarmUpSeconds));
    const PacingWaiter waiter{false};
    while (!isCancelled()) {
        const auto now = std::chrono::steady_clock::now();
        if (now >= deadline) break;
        engine->warmUpPluginDevices(plan.blockSize);
        const auto remaining = deadline - std::chrono::steady_clock::now();
        waiter.wait(remaining < blockDuration ? remaining : blockDuration);
    }
    return !isCancelled();
}

bool OfflineRenderer::waitForPacing(const PacingWaiter& waiter,
                                    const std::chrono::steady_clock::time_point start,
                                    const std::int64_t processedSamples) {
    const auto target =
        start +
        std::chrono::duration_cast<std::chrono::steady_clock::duration>(
            std::chrono::duration<double>(static_cast<double>(processedSamples) / plan.sampleRate));
    constexpr auto slice = std::chrono::milliseconds(25);
    while (!isCancelled()) {
        const auto now = std::chrono::steady_clock::now();
        if (now >= target) return true;
        const auto remaining = target - now;
        waiter.wait(remaining < slice ? remaining : slice);
    }
    return false;
}

bool OfflineRenderer::render(juce::AudioFormatManager& formats, Result& result,
                             juce::String& error) {
    if (plan.hostsPlugins && plan.pluginWarmUpSeconds > 0.0) {
        if (!warmUpPlugins()) {
            error = "Offline Render was cancelled.";
            return false;
        }
        // The warm-up advanced the plugins' processing state; rendering starts from reset state.
        if (!juce::MessageManager::callSync([this] { engine->resetPluginDevices(); })) {
            error = "Offline Render could not reset the warmed-up plugins.";
            return false;
        }
    }
    // The render thread owns the engine's realtime state, so both requests apply immediately.
    if (!engine->seekToTick(plan.processStartTick).has_value() || !engine->play().has_value()) {
        error = "Offline Render transport could not start.";
        return false;
    }

    struct Output final {
        juce::File destination, partial, normalized;
        std::unique_ptr<juce::AudioFormatWriter> writer;
        float peak = 0.0f;
        bool published = false;
    };
    struct Outputs final {
        std::vector<Output> files;
        bool committed = false;
        ~Outputs() {
            for (auto& file : files) {
                file.writer.reset();
                file.partial.deleteFile();
                file.normalized.deleteFile();
                if (!committed && file.published) file.destination.deleteFile();
            }
        }
    } outputs;
    const auto addOutput = [&](const juce::File& destination) {
        if (!plan.captures.empty() && destination.exists()) {
            error = "Render output already exists: " + destination.getFullPathName();
            return false;
        }
        outputs.files.emplace_back();
        auto& output = outputs.files.back();
        output.destination = destination;
        output.partial = destination.getSiblingFile(destination.getFileName() + ".partial");
        output.normalized = destination.getSiblingFile(destination.getFileName() + ".normalized");
        output.partial.deleteFile();
        output.normalized.deleteFile();
        return true;
    };
    const auto addWave = [&](const juce::File& destination) {
        if (!addOutput(destination)) return false;
        auto& output = outputs.files.back();
        output.writer = createWriter(output.partial, plan.sampleRate, error);
        return output.writer != nullptr;
    };
    if (plan.captures.empty()) {
        if (!addWave(plan.destination)) return false;
    } else {
        for (const auto& capture : plan.captures)
            if (!addWave(juce::File(capture.destination))) return false;
    }
    // The WAVs come first in request order, followed by the gain reduction documents.
    const auto waveCount = outputs.files.size();
    for (const auto& reduction : plan.gainReductions)
        if (!addOutput(juce::File(reduction.destination))) return false;

    juce::AudioBuffer<float> buffer(2, plan.blockSize);
    // Latency compensation shifts produced audio later in the callback stream, so the write
    // window in engine-sample space is the requested timeline range moved by the latency.
    const auto writeBegin = plan.startSample + plan.latencySamples;
    const auto writeEnd = plan.outputEndSample + plan.latencySamples;
    std::uint64_t writtenFrames = 0;
    // Engine-stream position of the next block.
    std::int64_t position = plan.processStartSample;
    {
        const bool realtimePacing = plan.renderMode == RenderMode::realtime;
        // The pacing clock starts immediately before the production loop: the warm-up and the
        // plugin reset would otherwise count as render time and let the first blocks burst.
        const auto pacedStart = std::chrono::steady_clock::now();
        const PacingWaiter pacingWaiter{realtimePacing};
        std::optional<TimelineEngine::ScopedBatchDispatch> batchDispatch;
        if (!realtimePacing) batchDispatch.emplace(*engine);
        constexpr std::uint64_t kLoadWindowBlocks = 64;
        std::uint64_t renderedBlocks = 0;
        while (position < plan.processingEnd) {
            if (isCancelled()) {
                error = "Offline Render was cancelled.";
                return false;
            }
            const auto count = static_cast<int>(
                std::min<std::int64_t>(plan.blockSize, plan.processingEnd - position));
            buffer.clear();
            engine->mix(buffer.getArrayOfWritePointers(), 2, count);
            if (++renderedBlocks % kLoadWindowBlocks == 0) engine->closeTrackLoadWindow();
            engine->applyMasterGain(buffer.getArrayOfWritePointers(), 2, count, plan.masterGainDb);
            const auto stop = std::min(writeEnd, position + count);
            const auto from = std::max(writeBegin, position);
            if (stop > from) {
                const auto offsetInBlock = static_cast<int>(from - position);
                const auto writeCount = static_cast<int>(stop - from);
                for (std::size_t i = 0; i < waveCount; ++i) {
                    auto& output = outputs.files[i];
                    const auto writesMaster =
                        plan.captures.empty() ||
                        plan.captures[i].target.kind == OfflineCaptureKind::master;
                    const auto& source = writesMaster ? buffer : engine->captureBuffer(i);
                    if (const auto invalid =
                            scanOutput(source, offsetInBlock, writeCount, output.peak)) {
                        const auto frame = static_cast<double>(writtenFrames) + *invalid;
                        error = "Offline Render produced a non-finite sample at " +
                                juce::String(frame / plan.sampleRate, 3) +
                                " s: " + output.destination.getFullPathName();
                        return false;
                    }
                    if (!output.writer->writeFromAudioSampleBuffer(source, offsetInBlock,
                                                                   writeCount)) {
                        error = "Offline Render WAV could not be written: " +
                                output.destination.getFullPathName();
                        return false;
                    }
                }
                writtenFrames += static_cast<std::uint64_t>(writeCount);
            }
            position += count;
            // Pacing is measured by the samples this loop produced, not by the timeline position,
            // so a render that starts later than zero paces from its first block.
            if (realtimePacing &&
                !waitForPacing(pacingWaiter, pacedStart, position - plan.processStartSample)) {
                error = "Offline Render was cancelled.";
                return false;
            }
        }
    }
    for (auto& output : outputs.files) output.writer.reset();

    // Every stream sample of the requested range must reach the writer; latency shifts the
    // window, it never shrinks it.
    const auto expectedFrames = static_cast<std::uint64_t>(plan.outputEndSample - plan.startSample);
    if (writtenFrames != expectedFrames) {
        error = "Offline Render WAV frame count does not match the requested range.";
        return false;
    }

    for (std::size_t index = 0; index < plan.gainReductions.size(); ++index) {
        const auto& output = outputs.files[waveCount + index];
        if (!output.partial.replaceWithText(gainReductionDocument(index))) {
            error = "Gain reduction could not be written: " + output.destination.getFullPathName();
            return false;
        }
    }

    for (auto& output : outputs.files) {
        const auto normalizationGain =
            plan.normalize && output.peak > 0.0f ? 0.98f / output.peak : 1.0f;
        if (plan.normalize && std::abs(normalizationGain - 1.0f) > 0.000001f) {
            if (!normalizeFile(output.partial, output.normalized, formats, normalizationGain, *this,
                               error) ||
                !output.normalized.moveFileTo(output.destination)) {
                if (error.isEmpty())
                    error = "Offline Render normalized WAV could not be finalized.";
                return false;
            }
        } else if (!output.partial.moveFileTo(output.destination)) {
            error = "Offline Render output could not be finalized: " +
                    output.destination.getFullPathName();
            return false;
        }
        output.published = true;
    }
    outputs.committed = true;

    result.frames = writtenFrames;
    result.sampleRate = plan.sampleRate;
    result.automationWarnings = plan.automationWarnings;
    return true;
}

}  // namespace riffra
