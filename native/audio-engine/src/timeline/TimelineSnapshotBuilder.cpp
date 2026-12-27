#include "TimelineSnapshotBuilder.h"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <exception>
#include <iostream>
#include <limits>
#include <map>
#include <memory>
#include <mutex>
#include <sstream>
#include <thread>
#include <utility>
#include <vector>

#include "ArrangementGraph.h"
#include "MidiScheduler.h"
#include "TrackRuntime.h"
#include "effects/InternalEffectRuntime.h"
#include "instruments/SonalloyInstrumentRuntime.h"
#include "instruments/Vst3InstrumentRuntime.h"
#include "plugins/PluginRackHelpers.h"

namespace riffra {
namespace {

constexpr int kReadAheadSamples = 32768;
// Device instances are prepared with headroom so later graphs with denser MIDI
// can keep sharing them; a graph that needs more receives new instances.
constexpr std::size_t kSharedDeviceMidiCapacity = 256;

/// Enabled sidechain connections grouped by target device.
using SidechainTargetMap = std::map<juce::String, std::vector<const SidechainSendSpec*>>;

/// Automation lanes of one graph, addressed by the target they drive.
using AutomationLaneIndex =
    std::map<std::pair<AutomationTargetKind, juce::String>, const AutomationLaneSpec*>;

AutomationLaneIndex indexAutomationLanes(const ExecutionGraph& graph) {
    AutomationLaneIndex lanes;
    for (const auto& lane : graph.automation) lanes.try_emplace({lane.kind, lane.id}, &lane);
    return lanes;
}

/// Records the first failure of a parallel phase; later failures are dropped.
class FirstFailure final {
public:
    explicit FirstFailure(juce::String& error) : error(error) {}

    [[nodiscard]] bool failed() const noexcept {
        return failedFlag.load(std::memory_order_acquire);
    }

    void record(const juce::String& message) {
        const std::lock_guard lock(mutex);
        if (failedFlag.load(std::memory_order_relaxed)) return;
        error = message;
        failedFlag.store(true, std::memory_order_release);
    }

private:
    std::mutex mutex;
    std::atomic<bool> failedFlag{false};
    juce::String& error;
};

/// Runs `body` for every index in [0, count) with as many threads as the machine offers.
template <typename Body>
void parallelFor(const std::size_t count, Body&& body) {
    if (count == 0) return;
    const auto workerCount =
        std::min<std::size_t>(count, std::max<std::size_t>(1, std::thread::hardware_concurrency()));
    if (workerCount <= 1) {
        for (std::size_t index = 0; index < count; ++index) body(index);
        return;
    }
    std::atomic<std::size_t> next{0};
    std::mutex exceptionMutex;
    std::exception_ptr firstException;
    const auto work = [&body, &next, &exceptionMutex, &firstException, count] {
        try {
            for (auto index = next.fetch_add(1); index < count; index = next.fetch_add(1))
                body(index);
        } catch (...) {
            const std::lock_guard lock(exceptionMutex);
            if (firstException == nullptr) firstException = std::current_exception();
        }
    };
    std::vector<std::thread> workers;
    workers.reserve(workerCount - 1);
    for (std::size_t worker = 1; worker < workerCount; ++worker) workers.emplace_back(work);
    work();
    for (auto& worker : workers) worker.join();
    if (firstException != nullptr) std::rethrow_exception(firstException);
}

juce::String instrumentFailure(const juce::String& trackId, const juce::String& deviceId,
                               const juce::String& detail) {
    return trackId + " device " + deviceId + " failed at instrument: " + detail;
}

/// Audio sources every Track's clips are opened against.
struct ClipSources final {
    juce::AudioFormatManager& formats;
    juce::TimeSliceThread& readAheadThread;
    bool offline = false;
};

/// Per-device sidechain alignment inside one prepared effect chain.
struct SidechainAlignment final {
    juce::String deviceId;
    /// Timeline latency the device main input carries, matching the latest
    /// auxiliary source.
    std::int64_t alignedLatency = 0;
    /// Extra delay inserted in front of the device main input.
    int mainInputDelay = 0;
    std::vector<const SidechainSendSpec*> sends;
};

struct MixerAudibility final {
    bool hasSolo = false;

    [[nodiscard]] bool mainRoute(const bool trackSolo, const bool groupSolo) const noexcept {
        return !hasSolo || trackSolo || groupSolo;
    }

    [[nodiscard]] bool sendRoute(const bool trackSolo, const bool returnSolo) const noexcept {
        return !hasSolo || trackSolo || returnSolo;
    }

    [[nodiscard]] bool busOutput(const bool busSolo, const bool hasInput,
                                 const bool hasAudibleInput, const bool muted) const noexcept {
        return hasInput && !muted && (!hasSolo || busSolo || hasAudibleInput);
    }
};

SidechainTargetMap collectSidechainTargets(const std::vector<SidechainSendSpec>& sends) {
    SidechainTargetMap targets;
    for (const auto& send : sends)
        if (send.enabled) targets[send.targetDeviceId].push_back(&send);
    return targets;
}

bool prepareRouteDelay(MixRouteDelay& delay, const std::int64_t samples, juce::String& error) {
    if (samples < 0 || samples >= std::numeric_limits<int>::max()) {
        error = "mix route latency exceeds the supported buffer size";
        return false;
    }
    delay.prepare(static_cast<int>(samples));
    return true;
}

/// Computes the sidechain alignment of every device in `specs`: the timeline
/// latency each main input must carry so its auxiliary inputs stay in sync,
/// and the extra delay inserted in front of it.
bool computeSidechainAlignment(const PluginChain& chain, const std::vector<EffectDeviceSpec>& specs,
                               const SidechainTargetMap& sendsByTargetDevice,
                               const PreparedTimeline& prepared, const std::int64_t baseLatency,
                               std::vector<SidechainAlignment>& entries, juce::String& error) {
    auto inputLatency = baseLatency;
    for (const auto& spec : specs) {
        const auto& deviceId = effectDeviceId(spec);
        SidechainAlignment entry;
        entry.deviceId = deviceId;
        const auto found = sendsByTargetDevice.find(deviceId);
        if (found != sendsByTargetDevice.end() && chain.sidechainBuffer(deviceId) != nullptr)
            entry.sends = found->second;
        std::int64_t latestSource = 0;
        for (const auto* send : entry.sends)
            latestSource =
                std::max(latestSource,
                         prepared.findTrack(send->sourceTrackId)->runtime->routeLatencySamples);
        entry.alignedLatency = std::max(inputLatency, latestSource);
        const auto delay = entry.alignedLatency - inputLatency;
        if (delay >= std::numeric_limits<int>::max()) {
            error = "sidechain alignment delay exceeds the supported buffer size";
            return false;
        }
        entry.mainInputDelay = static_cast<int>(delay);
        const auto* runtime = chain.findRuntime(deviceId);
        inputLatency += (runtime != nullptr ? runtime->latencySamples() : 0) + delay;
        entries.push_back(std::move(entry));
    }
    return true;
}

std::vector<std::pair<juce::String, int>> alignmentDelays(
    const std::vector<SidechainAlignment>& entries) {
    std::vector<std::pair<juce::String, int>> delays;
    delays.reserve(entries.size());
    for (const auto& entry : entries) delays.emplace_back(entry.deviceId, entry.mainInputDelay);
    return delays;
}

std::vector<juce::String> effectDeviceIds(const std::vector<EffectDeviceSpec>& specs) {
    std::vector<juce::String> ids;
    ids.reserve(specs.size());
    for (const auto& spec : specs) ids.push_back(effectDeviceId(spec));
    return ids;
}

AutomationRuntime prepareAutomation(const AutomationLaneIndex& lanes,
                                    const PreparedTimeline& prepared, AutomationTargetKind kind,
                                    const juce::String& id);

/// Creates the mixer routes feeding every prepared auxiliary input and records them in `routes`.
bool appendSidechainRoutes(const AutomationLaneIndex& lanes, PreparedTimeline& prepared,
                           PluginChain& chain, const std::vector<SidechainAlignment>& entries,
                           std::vector<MixerRoute*>& routes, juce::String& error) {
    for (const auto& entry : entries) {
        auto* destination = chain.sidechainBuffer(entry.deviceId);
        for (const auto* send : entry.sends) {
            auto& source = *prepared.findTrack(send->sourceTrackId)->runtime;
            auto route = std::make_unique<MixerRoute>();
            route->sendId = send->id;
            route->track = &source;
            if (send->position == SendPositionSpec::preFader) source.needsPreFaderOutput = true;
            route->source = send->position == SendPositionSpec::preFader
                                ? &source.preFaderOutputBuffer
                                : &source.trackOutputBuffer;
            route->destination = destination;
            route->gain.store(juce::Decibels::decibelsToGain(static_cast<float>(send->levelDb)));
            route->audible = !source.muted;
            route->levelAutomation = prepareAutomation(
                lanes, prepared, AutomationTargetKind::sidechainSendLevel, send->id);
            if (!prepareRouteDelay(route->delay, entry.alignedLatency - source.routeLatencySamples,
                                   error))
                return false;
            routes.push_back(route.get());
            prepared.mixer.sidechainRoutes.push_back(std::move(route));
        }
    }
    return true;
}

juce::String instrumentId(const std::optional<InstrumentSpec>& instrument) {
    if (!instrument.has_value()) return {};
    return std::visit([](const auto& value) { return value.id; }, *instrument);
}

AutomationRuntime prepareLane(const AutomationLaneSpec& lane, const PreparedTimeline& prepared) {
    AutomationRuntime runtime;
    std::vector<AutomationRuntime::Point> points;
    const auto amplitude = lane.interpolation == AutomationInterpolationSpec::linearAmplitude;
    points.reserve(lane.points.size() * (amplitude ? 2 : 1));
    for (const auto& point : lane.points) {
        const auto sample = prepared.timebase.tickToSample(point.tick, prepared.outputSampleRate);
        const auto value = amplitude ? static_cast<float>(std::pow(10.0, point.value / 20.0))
                                     : static_cast<float>(std::max(-1000.0, point.value));
        if (amplitude && !points.empty()) {
            const auto previous = points.back().value;
            while (!points.empty() && points.back().sample >= sample) points.pop_back();
            points.push_back({sample, previous});
            points.push_back(
                {sample + std::max<std::int64_t>(
                              1, std::llround(lane.transitionSeconds * prepared.outputSampleRate)),
                 value});
        } else
            points.push_back({sample, value});
    }
    runtime.setPoints(std::move(points), lane.interpolation == AutomationInterpolationSpec::step,
                      amplitude);
    return runtime;
}

AutomationRuntime prepareAutomation(const AutomationLaneIndex& lanes,
                                    const PreparedTimeline& prepared,
                                    const AutomationTargetKind kind, const juce::String& id) {
    const auto found = lanes.find({kind, id});
    if (found == lanes.end()) return {};
    return prepareLane(*found->second, prepared);
}

bool prepareDeviceAutomation(const ExecutionGraph& graph, PreparedTimeline& prepared,
                             const PluginStepDispatch& pluginSteps,
                             const CancellationToken* cancellation, juce::String& error) {
    for (const auto& lane : graph.automation) {
        if (lane.kind != AutomationTargetKind::deviceParameter) continue;
        if (cancellation != nullptr && cancellation->cancelled()) {
            error = kLoadCancelledMessage;
            return false;
        }
        EffectRuntime* device = nullptr;
        LivePluginRack* plugin = nullptr;
        InternalEffectRuntime* native = nullptr;
        std::int64_t inputLatency = 0;
        const PluginStateSpec* state = nullptr;
        std::vector<PluginParameterAutomation>* bindings = nullptr;
        const auto findEffect = [&](PluginChain& chain, const PluginChainAlignment& alignment,
                                    const std::vector<EffectDeviceSpec>& specs,
                                    std::vector<PluginParameterAutomation>& target) {
            const auto spec = std::find_if(specs.begin(), specs.end(), [&](const auto& candidate) {
                return effectDeviceId(candidate) == lane.id;
            });
            if (spec == specs.end()) return;
            inputLatency = chain.inputLatencySamples(lane.id, alignment);
            device = chain.findRuntime(lane.id);
            plugin = chain.findDevice(lane.id);
            native = chain.findInternalEffect(lane.id);
            if (const auto* vst3 = std::get_if<Vst3EffectSpec>(&*spec)) state = &vst3->state;
            bindings = &target;
        };
        for (auto& track : prepared.tracks) {
            auto& runtime = *track->runtime;
            if (track->instrument &&
                std::holds_alternative<Vst3InstrumentSpec>(*track->instrument)) {
                const auto& instrument = std::get<Vst3InstrumentSpec>(*track->instrument);
                if (instrument.id == lane.id && runtime.instrument() != nullptr) {
                    plugin = runtime.instrument()->vst3Rack();
                    state = &instrument.state;
                    bindings = &runtime.instrumentAutomation;
                }
            }
            findEffect(runtime.effects(), runtime.effectAlignment, track->effects,
                       runtime.deviceAutomation);
        }
        for (auto& bus : prepared.mixer.buses)
            findEffect(*bus->effects, bus->effectAlignment, bus->effectSpecs,
                       bus->deviceAutomation);
        findEffect(*prepared.mixer.masterEffects, prepared.mixer.masterEffectAlignment,
                   prepared.mixer.masterEffectSpecs, prepared.mixer.masterDeviceAutomation);
        juce::String warning;
        if ((plugin == nullptr && state == nullptr) && native == nullptr)
            warning = "automation device is unavailable";
        else {
            AutomationBindingFailure failure = AutomationBindingFailure::invalidParameter;
            std::optional<PluginParameterAutomation> binding;
            runPluginStep(pluginSteps, [&] {
                if (native != nullptr)
                    binding = native->bindAutomation(
                        lane.parameterId, prepareLane(lane, prepared),
                        lane.interpolation == AutomationInterpolationSpec::step, failure, warning);
                else if (plugin != nullptr && state != nullptr)
                    binding = plugin->bindAutomation(
                        lane.parameterId, prepareLane(lane, prepared), *state,
                        lane.interpolation == AutomationInterpolationSpec::step, failure, warning);
            });
            if (binding.has_value()) {
                binding->effect = native != nullptr ? static_cast<EffectRuntime*>(native) : device;
                binding->inputLatency = inputLatency;
                bindings->push_back(std::move(*binding));
            } else if (failure != AutomationBindingFailure::laneUnavailable) {
                error = lane.id + "/" + lane.parameterId + ": " + warning;
                return false;
            }
        }
        if (warning.isNotEmpty())
            prepared.summary.automationWarnings.push_back(lane.id + "/" + lane.parameterId + ": " +
                                                          warning);
    }
    const auto byDevice = [](const auto& left, const auto& right) {
        return std::less<EffectRuntime*>{}(left.effect, right.effect);
    };
    for (auto& track : prepared.tracks)
        std::sort(track->runtime->deviceAutomation.begin(), track->runtime->deviceAutomation.end(),
                  byDevice);
    for (auto& bus : prepared.mixer.buses)
        std::sort(bus->deviceAutomation.begin(), bus->deviceAutomation.end(), byDevice);
    std::sort(prepared.mixer.masterDeviceAutomation.begin(),
              prepared.mixer.masterDeviceAutomation.end(), byDevice);
    return true;
}

/// Compiles one Track's timeline MIDI and prepares its scheduler capacity.
bool prepareTrackMidi(const TrackSpec& spec, const PreparedTimeline& prepared,
                      TrackRuntime& runtime, juce::String& error) {
    const auto directInstrumentEvents =
        spec.instrument.has_value() &&
        std::holds_alternative<InternalInstrumentSpec>(*spec.instrument);
    std::uint64_t noteIdStride = 0;
    for (const auto& clip : spec.midiClips) noteIdStride += clip.notes.size();
    std::uint64_t nextTimelineNoteId = 0;
    for (const auto& clipSpec : spec.midiClips) {
        MidiCompileOptions options;
        options.startTick = clipSpec.startTick;
        options.directInstrumentEvents = directInstrumentEvents;
        options.noteIdBase = nextTimelineNoteId;
        nextTimelineNoteId += clipSpec.notes.size();
        const auto originalStart = options.startTick;
        const auto originalNoteBase = options.noteIdBase;
        const auto lastTempoTick = prepared.timebase.tempoChanges.back().tick;
        std::uint64_t iteration = 0;
        do {
            options.loop = clipSpec.loopEnabled && options.startTick >= lastTempoTick;
            options.noteIdBase = originalNoteBase + iteration * noteIdStride;
            MidiScheduler::CompiledMidiClip compiled;
            if (!MidiScheduler::compile(clipSpec, options, prepared.timebase,
                                        prepared.outputSampleRate, compiled, error,
                                        &runtime.midiNoteTransform))
                return false;
            compiled.noteIdStride = noteIdStride;
            runtime.midiClips.push_back(std::move(compiled));
            if (!clipSpec.loopEnabled || options.loop) break;
            if (++iteration > 100'000 ||
                iteration > (std::numeric_limits<std::uint64_t>::max() - originalStart) /
                                clipSpec.durationTicks) {
                error = "Timeline loop preparation exceeds the supported event range.";
                return false;
            }
            options.startTick = originalStart + iteration * clipSpec.durationTicks;
        } while (true);
    }
    std::size_t restorationCapacity = 0;
    for (const auto& clip : runtime.midiClips)
        for (const auto& event : clip.events)
            if (event.controlKind != MidiControlKind::none) ++restorationCapacity;
    if (restorationCapacity > 0) ++restorationCapacity;
    runtime.midiEventCapacity =
        MidiScheduler::maximumEventsPerBlock(runtime.midiClips, prepared.preparedBlockSize) +
        MidiScheduler::maximumRestoredInstrumentControls(runtime.midiClips) + restorationCapacity;
    runtime.instrumentEvents.resize(runtime.midiEventCapacity);
    runtime.instrumentEventOrdering.resize(runtime.midiEventCapacity);
    runtime.midiScheduleRefs.reserve(runtime.midiEventCapacity);
    if (!MidiScheduler::prepareBuffer(runtime.midiBuffer, runtime.midiEventCapacity)) {
        error = "Timeline MIDI requires an audio buffer larger than the native runtime allows.";
        return false;
    }
    return true;
}

/// Opens one Track's audio clips and primes their read-ahead buffers.
bool prepareTrackClips(const TrackSpec& spec, const PreparedTimeline& prepared,
                       const ClipSources& sources, PreparedTimeline::Track& track,
                       juce::String& error) {
    for (const auto& clipSpec : spec.audioClips) {
        const auto path = clipSpec.path;
        auto reader = std::unique_ptr<juce::AudioFormatReader>(
            sources.formats.createReaderFor(juce::File(path)));
        if (reader == nullptr || reader->lengthInSamples <= 0 || reader->sampleRate <= 0.0) {
            error = "Timeline source could not be opened: " + path;
            return false;
        }
        if (std::abs(static_cast<double>(clipSpec.sourceSampleRate) - reader->sampleRate) > 0.5 ||
            clipSpec.sourceEndFrame > static_cast<std::uint64_t>(reader->lengthInSamples)) {
            error = "Timeline source metadata does not match the audio file: " + path;
            return false;
        }
        auto clip = std::make_unique<PreparedTimeline::Clip>();
        clip->id = clipSpec.id;
        clip->processingStage = clipSpec.takeVariant == TakeVariantSpec::processed
                                    ? ProcessingStage::PostEffects
                                    : ProcessingStage::PreEffects;
        clip->sourceSampleRate = reader->sampleRate;
        clip->sourceStartFrame = static_cast<std::int64_t>(clipSpec.sourceStartFrame);
        clip->sourceEndFrame = static_cast<std::int64_t>(clipSpec.sourceEndFrame);
        clip->startSample =
            prepared.timebase.tickToSample(clipSpec.startTick, prepared.outputSampleRate);
        clip->durationSamples = static_cast<std::int64_t>(
            std::llround(static_cast<double>(clipSpec.durationFrames) * prepared.outputSampleRate /
                         clipSpec.durationSampleRate));
        clip->fadeInSamples = static_cast<std::int64_t>(
            std::llround(static_cast<double>(clipSpec.fadeInFrames) * prepared.outputSampleRate /
                         clipSpec.durationSampleRate));
        clip->fadeOutSamples = static_cast<std::int64_t>(
            std::llround(static_cast<double>(clipSpec.fadeOutFrames) * prepared.outputSampleRate /
                         clipSpec.durationSampleRate));
        clip->fadeShape = static_cast<int>(clipSpec.fadeShape);
        clip->gain = juce::Decibels::decibelsToGain(static_cast<float>(clipSpec.gainDb));
        // Clip pan is a linear balance around a unity centre; an equal-power law
        // would make every centred clip 3 dB quieter than the Score states.
        clip->pan = static_cast<float>(clipSpec.pan);
        clip->leftGain = clip->gain * (clip->pan > 0.0f ? 1.0f - clip->pan : 1.0f);
        clip->rightGain = clip->gain * (clip->pan < 0.0f ? 1.0f + clip->pan : 1.0f);
        clip->loop = clipSpec.loopEnabled;
        clip->muted = clipSpec.muted;
        if (!sources.offline) {
            const auto readAheadSamples =
                std::ceil(static_cast<double>(prepared.preparedBlockSize) * clip->sourceSampleRate /
                          prepared.outputSampleRate) +
                64.0;
            if (!std::isfinite(readAheadSamples) ||
                readAheadSamples >= static_cast<double>(std::numeric_limits<int>::max() - 2055)) {
                error = "Timeline source sample rate requires an unsupported buffer size.";
                return false;
            }
            auto buffered = std::make_unique<TimelineReadAheadSource>(
                std::move(reader), sources.readAheadThread,
                std::max(kReadAheadSamples, static_cast<int>(readAheadSamples) + 8));
            clip->bufferingSource = buffered.get();
            clip->bufferingSource->setNextReadPosition(clip->sourceStartFrame);
            const auto primed = static_cast<int>(
                std::min<std::int64_t>(static_cast<std::int64_t>(readAheadSamples),
                                       clip->sourceEndFrame - clip->sourceStartFrame));
            if (!buffered->primeInitial(primed)) {
                error = "Timeline source could not be read: " + clip->id;
                return false;
            }
            clip->readerSource = std::move(buffered);
        } else {
            clip->readerSource =
                std::make_unique<juce::AudioFormatReaderSource>(reader.release(), true);
        }
        clip->positionableSource = clip->readerSource.get();
        if (clip->sourceSampleRate != prepared.outputSampleRate) {
            clip->resamplingSource =
                std::make_unique<juce::ResamplingAudioSource>(clip->positionableSource, false, 2);
            clip->resamplingSource->setResamplingRatio(clip->sourceSampleRate /
                                                       prepared.outputSampleRate);
            clip->resamplingSource->prepareToPlay(prepared.preparedBlockSize,
                                                  prepared.outputSampleRate);
        } else {
            clip->positionableSource->prepareToPlay(prepared.preparedBlockSize,
                                                    prepared.outputSampleRate);
        }
        clip->scratch.setSize(2, prepared.preparedBlockSize, false, true, false);
        track.runtime->hasPreEffectsClips = track.runtime->hasPreEffectsClips ||
                                            clip->processingStage == ProcessingStage::PreEffects;
        track.runtime->hasPostEffectClips = track.runtime->hasPostEffectClips ||
                                            clip->processingStage == ProcessingStage::PostEffects;
        track.clips.push_back(std::move(clip));
    }
    std::stable_sort(
        track.clips.begin(), track.clips.end(),
        [](const auto& left, const auto& right) { return left->startSample < right->startSample; });
    return true;
}

/// Resolves the timeline parameter events of a Sonalloy instrument.
bool prepareSonalloyParameters(InstrumentRuntime& instrument,
                               std::vector<MidiScheduler::CompiledMidiClip>& clips,
                               juce::String& error) {
    auto* sonalloy = dynamic_cast<SonalloyInstrumentRuntime*>(&instrument);
    if (sonalloy == nullptr) return true;
    for (auto& clip : clips)
        for (auto& event : clip.events) {
            if (!event.instrumentEvent) continue;
            const auto type = event.instrumentEvent->event_type;
            if (type != SONALLOY_EVENT_PARAMETER_CHANGE && type != SONALLOY_EVENT_PARAMETER_RAMP)
                continue;
            if (!sonalloy->prepareParameterEvent(*event.instrumentEvent, event.parameter, error))
                return false;
        }
    return true;
}

}  // namespace

TimelineSnapshotBuilder::TimelineSnapshotBuilder(TimelineEngine& engine, LoadObserver observer,
                                                 PluginStepDispatch pluginSteps,
                                                 const CancellationToken* cancellation)
    : engine(engine),
      observer(std::move(observer)),
      pluginSteps(std::move(pluginSteps)),
      cancellation(cancellation) {}

bool TimelineSnapshotBuilder::wasCancelled() const noexcept {
    return cancellation != nullptr && cancellation->cancelled();
}

void TimelineSnapshotBuilder::report(const juce::String& owner, const juce::String& device,
                                     const juce::String& path, const LoadPhase phase) {
    const std::lock_guard lock(progressMutex);
    progress.phase = phase;
    progress.ownerId = owner;
    progress.deviceId = device;
    progress.pluginPath = path;
    if (phase == LoadPhase::deviceReady) ++progress.completedDevices;
    if (observer) observer(progress);
}

PluginLoadObserver TimelineSnapshotBuilder::pluginObserver(const juce::String& owner,
                                                           const juce::String& device,
                                                           const juce::String& path) {
    return [this, owner, device, path](LoadPhase phase) { report(owner, device, path, phase); };
}

DeviceLoadObserver TimelineSnapshotBuilder::deviceObserver(const juce::String& owner) {
    return [this, owner](const juce::String& device, const juce::String& path, LoadPhase phase) {
        report(owner, device, path, phase);
    };
}

bool TimelineSnapshotBuilder::build(const TimelineSnapshotSpec& snapshot,
                                    juce::AudioFormatManager& formats,
                                    const double outputSampleRate, const int maximumBlockSize,
                                    std::unique_ptr<PreparedTimeline>& prepared,
                                    juce::String& error) {
    using Track = PreparedTimeline::Track;
    using Clock = std::chrono::steady_clock;

    const auto buildStart = Clock::now();
    prepared.reset();
    if (!std::isfinite(outputSampleRate) || outputSampleRate <= 0.0 || maximumBlockSize <= 0) {
        error = "Timeline snapshot requires an active audio device.";
        return false;
    }
    if (wasCancelled()) {
        error = kLoadCancelledMessage;
        return false;
    }

    const auto& graph = snapshot.graph;
    progress = {};
    progress.totalDevices = static_cast<std::uint32_t>(graph.mixer.masterEffects.size());
    for (const auto& track : graph.tracks)
        progress.totalDevices += static_cast<std::uint32_t>(track.effects.size()) +
                                 (track.instrument.has_value() ? 1u : 0u);
    for (const auto& bus : graph.mixer.buses)
        progress.totalDevices += static_cast<std::uint32_t>(bus.effects.size());
    report({}, {}, {}, LoadPhase::queued);
    const auto sendsByTargetDevice = collectSidechainTargets(graph.mixer.sidechainSends);
    const auto processingMode =
        engine.offlineMode ? PluginProcessingMode::offline : PluginProcessingMode::realtime;
    prepared = std::make_unique<PreparedTimeline>();
    prepared->projectId = snapshot.projectId;
    prepared->revision = snapshot.revision;
    prepared->timebase.ppq = graph.timebase.ppq;
    prepared->timebase.tempoChanges = graph.timebase.tempoChanges;
    prepared->timebase.timeSignatureChanges = graph.timebase.timeSignatureChanges;
    prepared->outputSampleRate = outputSampleRate;
    for (const auto& change : graph.timebase.tempoChanges)
        prepared->timebaseChangeSamples.push_back(
            prepared->timebase.tickToSample(change.tick, outputSampleRate));
    for (const auto& change : graph.timebase.timeSignatureChanges)
        prepared->timebaseChangeSamples.push_back(
            prepared->timebase.tickToSample(change.tick, outputSampleRate));
    std::sort(prepared->timebaseChangeSamples.begin(), prepared->timebaseChangeSamples.end());
    prepared->timebaseChangeSamples.erase(
        std::unique(prepared->timebaseChangeSamples.begin(), prepared->timebaseChangeSamples.end()),
        prepared->timebaseChangeSamples.end());
    for (const auto& lane : graph.automation)
        for (const auto& point : lane.points) {
            const auto sample = prepared->timebase.tickToSeconds(point.tick) * outputSampleRate;
            const auto limit = static_cast<double>(std::numeric_limits<std::int64_t>::max()) -
                               std::numeric_limits<int>::max();
            if (!std::isfinite(sample) || sample < 0.0 || sample >= limit) {
                error =
                    "automation tick cannot be represented at the active sample rate: " + lane.id;
                return false;
            }
        }
    prepared->preparedBlockSize = maximumBlockSize;
    prepared->masterGainDb = static_cast<float>(graph.masterGainDb);
    if (graph.metronomeEnabled)
        prepared->metronome = renderMetronomeClicks(graph.metronomeSound, outputSampleRate);
    prepared->loopEnabled = graph.loopRange.enabled;
    prepared->setLoopRange(
        prepared->timebase.tickToSample(graph.loopRange.startTick, outputSampleRate),
        prepared->timebase.tickToSample(graph.loopRange.endTick, outputSampleRate));
    if (graph.punchRange.has_value()) {
        prepared->punchStartSample =
            prepared->timebase.tickToSample(graph.punchRange->startTick, outputSampleRate);
        prepared->punchEndSample =
            prepared->timebase.tickToSample(graph.punchRange->endTick, outputSampleRate);
        prepared->punchEnabled = true;
    }

    const auto structureStart = Clock::now();
    const auto lanes = indexAutomationLanes(graph);
    for (const auto& trackSpec : graph.tracks) {
        auto track = std::make_unique<Track>();
        track->runtime = std::make_unique<TrackRuntime>();
        track->id = trackSpec.id;
        track->runtime->outputSampleRate = outputSampleRate;
        track->runtime->preparedBlockSize = maximumBlockSize;
        track->runtime->instrumentTrack = trackSpec.kind == TrackKindSpec::instrument;
        track->runtime->armed = trackSpec.armed;
        track->runtime->midiDeviceId = trackSpec.midiInput.deviceId.value_or(juce::String());
        track->runtime->midiSourceIndex = engine.midiSources.indexFor(track->runtime->midiDeviceId);
        track->runtime->midiChannel = trackSpec.midiInput.channel.has_value()
                                          ? static_cast<int>(*trackSpec.midiInput.channel)
                                          : 0;
        track->runtime->gainDb.store(static_cast<float>(trackSpec.gainDb),
                                     std::memory_order_release);
        track->runtime->pan.store(static_cast<float>(trackSpec.pan), std::memory_order_release);
        track->runtime->muted = trackSpec.muted;
        track->runtime->solo = trackSpec.solo;
        prepared->hasSolo = prepared->hasSolo || track->runtime->solo;
        track->runtime->monitorInput = trackSpec.monitorInput;
        track->runtime->audioInputChannel =
            trackSpec.audioInput.has_value() ? static_cast<int>(trackSpec.audioInput->channelIndex)
                                             : -1;

        track->runtime->volumeAutomation =
            prepareAutomation(lanes, *prepared, AutomationTargetKind::trackVolume, trackSpec.id);
        track->runtime->panAutomation =
            prepareAutomation(lanes, *prepared, AutomationTargetKind::trackPan, trackSpec.id);

        track->effects = trackSpec.effects;
        track->instrument = trackSpec.instrument;
        track->instrumentDeviceId = instrumentId(track->instrument);
        if (track->instrument.has_value()) {
            track->runtime->midiNoteTransform = std::visit(
                [](const auto& instrument) { return MidiNoteTransform(instrument.midi); },
                *track->instrument);
        }
        track->runtime->linearBalance = trackSpec.panLaw == "linearBalance";
        track->runtime->unityCenterStereo = trackSpec.panLaw == "unityCenterStereo";
        track->runtime->mixBuffer.setSize(2, maximumBlockSize, false, true, false);
        track->runtime->processedBuffer.setSize(2, maximumBlockSize, false, true, false);
        track->runtime->trackOutputBuffer.setSize(2, maximumBlockSize, false, true, false);
        track->runtime->postEffectClipBuffer.setSize(2, maximumBlockSize, false, true, false);
        track->runtime->liveInputBuffer.setSize(2, maximumBlockSize, false, true, false);
        if (!trackSpec.externalAudioSourceTrackIds.empty())
            track->runtime->externalInputBuffer.setSize(2, maximumBlockSize, false, true, false);
        prepared->tracks.push_back(std::move(track));
    }
    const auto structureEnd = Clock::now();

    // MIDI compilation and clip read-ahead only touch their own Track, so they
    // run in parallel while the audio thread still processes the committed graph.
    const auto sourcesStart = Clock::now();
    const ClipSources clipSources{formats, engine.readAheadThread, engine.offlineMode};
    std::vector<std::size_t> sourceTrackIndices;
    sourceTrackIndices.reserve(prepared->tracks.size());
    for (std::size_t index = 0; index < prepared->tracks.size(); ++index) {
        if (!graph.tracks[index].midiClips.empty() || !graph.tracks[index].audioClips.empty())
            sourceTrackIndices.push_back(index);
    }
    FirstFailure sourceFailure(error);
    parallelFor(sourceTrackIndices.size(), [&](const std::size_t slot) {
        if (sourceFailure.failed() || wasCancelled()) return;
        const auto index = sourceTrackIndices[slot];
        auto& track = *prepared->tracks[index];
        juce::String detail;
        if (!prepareTrackMidi(graph.tracks[index], *prepared, *track.runtime, detail) ||
            !prepareTrackClips(graph.tracks[index], *prepared, clipSources, track, detail))
            sourceFailure.record(detail);
    });
    if (sourceFailure.failed()) return false;
    if (wasCancelled()) {
        error = kLoadCancelledMessage;
        return false;
    }
    const auto sourcesEnd = Clock::now();

    // Device instances already published are shared through adopted runtimes,
    // never reloaded: the audio thread may be processing them. Every snapshot
    // still receives its own effect chain, so its routing table stays immutable
    // once published. The instrument block is shared independently, so dropping
    // or restoring it never rebuilds the effect chain.
    std::vector<bool> reuseInstrument(prepared->tracks.size(), false);
    std::vector<std::optional<ReplacedPluginRack>> replacedInstrumentRacks(prepared->tracks.size());
    std::vector<std::shared_ptr<PluginChain>> previousEffectChains(prepared->tracks.size());
    engine.graphRegistry.access([&](ControlGraphRegistry::State& graphs) {
        for (auto& track : prepared->tracks)
            track->runtime->key = graphs.trackKeys.keyFor(track->id);
        if (graphs.devicesNeedReprepare || graphs.latestCommitted == nullptr) return;
        for (std::size_t index = 0; index < prepared->tracks.size(); ++index) {
            auto& track = *prepared->tracks[index];
            const auto* existing = graphs.latestCommitted->findTrack(track.id);
            if (existing == nullptr ||
                existing->runtime->outputSampleRate != track.runtime->outputSampleRate ||
                existing->runtime->preparedBlockSize != track.runtime->preparedBlockSize)
                continue;
            previousEffectChains[index] = existing->runtime->effectChainHandle();
            track.reuseEffects =
                sameEffectTopology(existing->effects, track.effects) &&
                existing->runtime->effects().usesSameSidechainTargets(graph.mixer.sidechainSends);
            if (!track.instrument.has_value() ||
                !sameInstrumentTopology(existing->instrument, track.instrument) ||
                existing->runtime->timelineMidiCapacity() < track.runtime->midiEventCapacity)
                continue;
            const auto* vst3 = std::get_if<Vst3InstrumentSpec>(&*track.instrument);
            if (vst3 == nullptr) {
                reuseInstrument[index] = true;
                track.runtime->shareInstrumentWith(*existing->runtime);
                continue;
            }
            auto* existingRack = existing->runtime->instrument() != nullptr
                                     ? existing->runtime->instrument()->vst3Rack()
                                     : nullptr;
            if (existingRack == nullptr) continue;
            replacedInstrumentRacks[index] =
                ReplacedPluginRack{existingRack->persistedProgramIndex()};
            const auto branch = classifyPluginReuse(*existingRack, vst3->state);
            if (!branch.has_value()) continue;
            existingRack->refreshPreparedLatencySamples();
            reuseInstrument[index] = true;
            track.pendingInstrumentReuse = PendingPluginReuse{*branch, vst3->state};
            track.runtime->shareInstrumentWith(*existing->runtime);
        }
    });

    // The cache compiles a definition once per process specification, so tracks
    // sharing a preset wait for one compilation instead of repeating it.
    const auto instrumentsStart = Clock::now();
    std::vector<std::size_t> internalTrackIndices;
    for (std::size_t index = 0; index < prepared->tracks.size(); ++index) {
        const auto& track = *prepared->tracks[index];
        if (!reuseInstrument[index] && track.instrument.has_value() &&
            std::holds_alternative<InternalInstrumentSpec>(*track.instrument))
            internalTrackIndices.push_back(index);
    }
    FirstFailure instrumentErrors(error);
    parallelFor(internalTrackIndices.size(), [&](const std::size_t slot) {
        if (instrumentErrors.failed() || wasCancelled()) return;
        const auto index = internalTrackIndices[slot];
        auto& track = *prepared->tracks[index];
        const auto& internal = std::get<InternalInstrumentSpec>(*track.instrument);
        report(track.id, track.instrumentDeviceId, {}, LoadPhase::creating);
        juce::String detail;
        auto runtime = SonalloyInstrumentRuntime::create(
            internal.definitionJson, internal.definitionBaseDir, outputSampleRate, maximumBlockSize,
            detail, &engine.instrumentCache);
        if (runtime == nullptr) {
            instrumentErrors.record(instrumentFailure(track.id, track.instrumentDeviceId, detail));
            return;
        }
        if (!prepareSonalloyParameters(*runtime, track.runtime->midiClips, detail)) {
            instrumentErrors.record(track.id + ": " + detail);
            return;
        }
        track.runtime->setInstrument(std::move(runtime));
        report(track.id, track.instrumentDeviceId, {}, LoadPhase::deviceReady);
    });
    if (instrumentErrors.failed()) return false;
    if (wasCancelled()) {
        error = kLoadCancelledMessage;
        return false;
    }
    const auto instrumentsEnd = Clock::now();
    const auto chainsStart = Clock::now();

    // An instrument whose startup work is rendered before the graph is published.
    struct WarmUpTarget final {
        juce::String ownerId;
        juce::String deviceId;
        juce::String path;
        Vst3InstrumentRuntime* runtime = nullptr;
    };
    std::vector<WarmUpTarget> warmUpTargets;
    for (std::size_t index = 0; index < prepared->tracks.size(); ++index) {
        if (wasCancelled()) {
            error = kLoadCancelledMessage;
            return false;
        }
        auto& track = *prepared->tracks[index];
        if (!track.runtime->effects().load(
                track.effects, graph.mixer.sidechainSends, outputSampleRate, maximumBlockSize,
                processingMode, error, track.id + "/track-effect", deviceObserver(track.id),
                pluginSteps, cancellation, {previousEffectChains[index].get()}))
            return false;
        if (reuseInstrument[index]) {
            report(track.id, track.instrumentDeviceId, {}, LoadPhase::deviceReady);
        } else {
            const auto* vst3 = track.instrument.has_value()
                                   ? std::get_if<Vst3InstrumentSpec>(&*track.instrument)
                                   : nullptr;
            if (vst3 != nullptr) {
                juce::String detail;
                auto runtime = Vst3InstrumentRuntime::create(
                    vst3->path, track.instrumentDeviceId, outputSampleRate, maximumBlockSize,
                    processingMode, vst3->pluginIdentifier, vst3->state, detail,
                    pluginObserver(track.id, track.instrumentDeviceId, vst3->path), pluginSteps,
                    cancellation, replacedInstrumentRacks[index]);
                if (runtime == nullptr) {
                    if (wasCancelled()) {
                        error = kLoadCancelledMessage;
                        return false;
                    }
                    error = instrumentFailure(track.id, track.instrumentDeviceId, detail);
                    return false;
                }
                auto* created = runtime.get();
                track.runtime->setInstrument(std::move(runtime));
                if (processingMode == PluginProcessingMode::realtime)
                    warmUpTargets.push_back(
                        {track.id, track.instrumentDeviceId, vst3->path, created});
                else
                    report(track.id, track.instrumentDeviceId, {}, LoadPhase::deviceReady);
            }
            if (!track.runtime->prepareTimelineMidiCapacity(
                    std::max(track.runtime->midiEventCapacity, kSharedDeviceMidiCapacity), error))
                return false;
        }
        const auto* vst3Instrument = track.instrument.has_value()
                                         ? std::get_if<Vst3InstrumentSpec>(&*track.instrument)
                                         : nullptr;
        const auto playsOwnScore = vst3Instrument != nullptr && vst3Instrument->playsOwnScore;
        track.runtime->pluginTailSamples = track.runtime->totalPluginTailSamples();
        track.runtime->prepareIdleSuspension(!playsOwnScore);
    }
    const auto chainsEnd = Clock::now();

    // Startup rendering of one instrument overlaps the others.
    const auto warmUpStart = Clock::now();
    parallelFor(warmUpTargets.size(), [&](const std::size_t index) {
        if (wasCancelled()) return;
        const auto& target = warmUpTargets[index];
        report(target.ownerId, target.deviceId, target.path, LoadPhase::preparing);
        target.runtime->warmUp(outputSampleRate, maximumBlockSize);
        report(target.ownerId, target.deviceId, target.path, LoadPhase::deviceReady);
    });
    if (wasCancelled()) {
        error = kLoadCancelledMessage;
        return false;
    }
    const auto warmUpEnd = Clock::now();
    const auto routingStart = Clock::now();

    const auto trackCount = prepared->tracks.size();
    const auto findTrackIndex = [&](const juce::String& trackId) -> std::optional<std::uint32_t> {
        for (std::size_t candidate = 0; candidate < trackCount; ++candidate)
            if (prepared->tracks[candidate]->id == trackId)
                return static_cast<std::uint32_t>(candidate);
        return std::nullopt;
    };

    auto& dag = prepared->trackDag;
    dag.nodes.resize(trackCount);
    std::vector<std::vector<std::uint32_t>> upstreamIndices(trackCount);
    const auto addDependency = [&](const std::size_t downstream, const std::uint32_t upstream) {
        auto& deps = upstreamIndices[downstream];
        if (std::find(deps.begin(), deps.end(), upstream) == deps.end()) deps.push_back(upstream);
    };
    for (std::size_t index = 0; index < trackCount; ++index) {
        dag.nodes[index].track = prepared->tracks[index].get();
        auto& runtime = *prepared->tracks[index]->runtime;
        auto* sonalloy = dynamic_cast<SonalloyInstrumentRuntime*>(runtime.instrument());
        const auto& sourceIds = snapshot.graph.tracks[index].externalAudioSourceTrackIds;
        if ((sonalloy != nullptr && sonalloy->requiredInputChannels() > 0) != !sourceIds.empty()) {
            error = prepared->tracks[index]->id +
                    ": instrument external audio input does not match the route.";
            return false;
        }
        for (const auto& sourceId : sourceIds) {
            const auto sourceIndex = findTrackIndex(sourceId);
            if (!sourceIndex.has_value() || *sourceIndex == index) {
                error = prepared->tracks[index]->id +
                        ": external audio source is missing or refers to itself.";
                return false;
            }
            runtime.externalAudioSources.push_back(
                {prepared->tracks[*sourceIndex]->runtime.get(), {}});
            addDependency(index, *sourceIndex);
        }
        const auto& effects = prepared->tracks[index]->effects;
        for (const auto& send : snapshot.graph.mixer.sidechainSends) {
            if (!send.enabled) continue;
            if (!std::any_of(effects.begin(), effects.end(),
                             [&](const auto& spec) {
                                 return effectDeviceId(spec) == send.targetDeviceId;
                             }) ||
                runtime.effects().sidechainBuffer(send.targetDeviceId) == nullptr)
                continue;
            const auto sourceIndex = findTrackIndex(send.sourceTrackId);
            if (!sourceIndex.has_value()) {
                error = prepared->tracks[index]->id + ": sidechain source track is missing.";
                return false;
            }
            addDependency(index, *sourceIndex);
        }
    }
    for (std::size_t index = 0; index < trackCount; ++index) {
        dag.nodes[index].dependencyCount =
            static_cast<std::uint32_t>(upstreamIndices[index].size());
        for (const auto upstream : upstreamIndices[index])
            dag.nodes[upstream].dependents.push_back(static_cast<std::uint32_t>(index));
    }

    std::vector<std::uint32_t> remainingDeps(trackCount);
    std::vector<std::uint32_t> ready;
    ready.reserve(trackCount);
    for (std::size_t index = 0; index < trackCount; ++index) {
        remainingDeps[index] = dag.nodes[index].dependencyCount;
        if (remainingDeps[index] == 0) ready.push_back(static_cast<std::uint32_t>(index));
    }
    std::size_t visited = 0;
    for (std::size_t cursor = 0; cursor < ready.size(); ++cursor) {
        const auto index = ready[cursor];
        ++visited;
        auto* track = prepared->tracks[index].get();
        auto& runtime = *track->runtime;
        for (const auto& input : runtime.externalAudioSources)
            runtime.externalInputLatency =
                std::max(runtime.externalInputLatency, input.source->routeLatencySamples);
        const auto sourceLatency = runtime.externalInputLatency;
        for (auto& input : runtime.externalAudioSources)
            input.delay.prepare(
                static_cast<int>(sourceLatency - input.source->routeLatencySamples));
        const auto instrumentLatency =
            runtime.instrument() != nullptr ? runtime.instrument()->latencySamples() : 0;
        std::vector<SidechainAlignment> entries;
        if (!computeSidechainAlignment(runtime.effects(), track->effects, sendsByTargetDevice,
                                       *prepared, sourceLatency + instrumentLatency, entries,
                                       error))
            return false;
        if (!runtime.effectAlignment.prepare(effectDeviceIds(track->effects),
                                             alignmentDelays(entries), maximumBlockSize, error))
            return false;
        if (!appendSidechainRoutes(lanes, *prepared, runtime.effects(), entries,
                                   dag.nodes[index].incomingSidechainRoutes, error))
            return false;
        runtime.pluginDelaySamples = runtime.pluginLatencySamples();
        runtime.routeLatencySamples = sourceLatency + runtime.pluginDelaySamples;
        runtime.postEffectCompensationDelaySamples = runtime.routeLatencySamples;
        for (auto& clip : runtime.midiClips) clip.startSample += sourceLatency;
        for (const auto dependent : dag.nodes[index].dependents) {
            if (--remainingDeps[dependent] == 0) ready.push_back(dependent);
        }
    }
    if (visited != trackCount) {
        error = "Track routes contain a cycle.";
        return false;
    }
    dag.prepare();

    auto& summary = prepared->summary;
    summary.trackCount = prepared->tracks.size();
    for (const auto& track : prepared->tracks) {
        const auto& runtime = *track->runtime;
        summary.pluginCount += static_cast<std::uint64_t>(runtime.effects().size());
        summary.maximumLatencySamples = std::max<std::uint64_t>(
            summary.maximumLatencySamples, static_cast<std::uint64_t>(runtime.routeLatencySamples));
        if (runtime.armed) summary.armedTrackIds.push_back(track->id);
        if (runtime.instrument() != nullptr) ++summary.instrumentRuntimeCount;
        summary.armedInstrumentTrack |= runtime.instrumentTrack && runtime.armed;
        summary.monitorLiveInput |= runtime.monitorInput;
        if (runtime.monitorInput && runtime.audioInputChannel >= 0)
            summary.monitoringInputChannels |= std::uint32_t{1}
                                               << static_cast<unsigned>(runtime.audioInputChannel);
    }

    const auto originalTimebaseChanges = prepared->timebaseChangeSamples;
    for (auto& track : prepared->tracks) {
        if (!track->runtime->externalAudioSources.empty())
            for (const auto change : originalTimebaseChanges)
                prepared->timebaseChangeSamples.push_back(change +
                                                          track->runtime->externalInputLatency);
    }
    report({}, {}, {}, LoadPhase::routing);
    if (wasCancelled()) {
        error = kLoadCancelledMessage;
        return false;
    }
    if (!prepareMixer(graph, *prepared, processingMode, sendsByTargetDevice, error)) return false;
    if (wasCancelled()) {
        error = kLoadCancelledMessage;
        return false;
    }
    report({}, {}, {}, LoadPhase::routing);
    if (!prepareDeviceAutomation(graph, *prepared, pluginSteps, cancellation, error)) return false;
    std::sort(prepared->timebaseChangeSamples.begin(), prepared->timebaseChangeSamples.end());
    prepared->timebaseChangeSamples.erase(
        std::unique(prepared->timebaseChangeSamples.begin(), prepared->timebaseChangeSamples.end()),
        prepared->timebaseChangeSamples.end());
    prepared->mixEndSample =
        prepared->timebase.tickToSample(graph.musicalEndTick, outputSampleRate);
    for (const auto& track : prepared->tracks) {
        for (const auto& clip : track->clips)
            prepared->mixEndSample =
                std::max(prepared->mixEndSample, clip->startSample + clip->durationSamples);
    }
    for (const auto& track : graph.tracks)
        for (const auto& clip : track.midiClips) {
            const auto end = prepared->timebase.tickToSample(clip.startTick + clip.durationTicks,
                                                             outputSampleRate);
            prepared->mixEndSample = std::max(prepared->mixEndSample, end);
            for (const auto& event : clip.instrumentControlEvents)
                if (event.tick == clip.durationTicks)
                    prepared->mixEndSample = std::max(prepared->mixEndSample, end + 1);
            for (const auto& note : clip.notes)
                if (note.startTick + note.durationTicks == clip.durationTicks)
                    prepared->mixEndSample = std::max(prepared->mixEndSample, end + 1);
        }
    prepared->mixEndSample +=
        static_cast<std::int64_t>(std::llround(graph.tailSeconds * outputSampleRate));
    prepared->fadeOutSamples =
        static_cast<std::int64_t>(std::llround(graph.fadeOutSeconds * outputSampleRate));
    if (prepared->fadeOutSamples > prepared->mixEndSample) {
        error = "Mix fade duration exceeds the final mix duration.";
        return false;
    }
    const auto elapsed = [](const Clock::time_point start, const Clock::time_point end) {
        return std::chrono::duration_cast<std::chrono::milliseconds>(end - start).count();
    };
    const auto buildEnd = Clock::now();
    std::size_t audioClipCount = 0;
    for (const auto& track : prepared->tracks) audioClipCount += track->clips.size();
    std::ostringstream log;
    log << "timeline-build total=" << elapsed(buildStart, buildEnd) << "ms"
        << " structure=" << elapsed(structureStart, structureEnd) << "ms"
        << " sources=" << elapsed(sourcesStart, sourcesEnd) << "ms"
        << " instruments=" << elapsed(instrumentsStart, instrumentsEnd) << "ms"
        << " chains=" << elapsed(chainsStart, chainsEnd) << "ms"
        << " warmUp=" << elapsed(warmUpStart, warmUpEnd) << "ms"
        << " routing=" << elapsed(routingStart, buildEnd) << "ms"
        << " tracks=" << prepared->tracks.size() << " audioClips=" << audioClipCount
        << " instrumentRuntimes=" << prepared->summary.instrumentRuntimeCount
        << " devices=" << progress.totalDevices << " warmedUp=" << warmUpTargets.size();
    std::cerr << log.str() << std::endl;
    if (wasCancelled()) {
        error = kLoadCancelledMessage;
        return false;
    }
    report({}, {}, {}, LoadPhase::prepared);
    return true;
}

bool TimelineSnapshotBuilder::prepareMixer(const ExecutionGraph& graph, PreparedTimeline& prepared,
                                           const PluginProcessingMode mode,
                                           const SidechainTargetMap& sendsByTargetDevice,
                                           juce::String& error) {
    auto& mixer = prepared.mixer;
    const auto lanes = indexAutomationLanes(graph);
    mixer.masterGainAutomation =
        prepareAutomation(lanes, prepared, AutomationTargetKind::masterGain, {});
    const auto blockSize = prepared.preparedBlockSize;
    const auto sampleRate = prepared.outputSampleRate;
    mixer.masterInput.setSize(2, blockSize);
    mixer.masterOutput.setSize(2, blockSize);
    prepared.hasSolo = std::any_of(graph.tracks.begin(), graph.tracks.end(),
                                   [](const auto& track) { return track.solo; }) ||
                       std::any_of(graph.mixer.buses.begin(), graph.mixer.buses.end(),
                                   [](const auto& bus) { return bus.solo; });
    const MixerAudibility audibility{prepared.hasSolo};
    for (const auto& spec : graph.mixer.buses) {
        auto bus = std::make_unique<MixerChannel>();
        bus->id = spec.id;
        bus->effectSpecs = spec.effects;
        bus->gainAutomation =
            prepareAutomation(lanes, prepared, AutomationTargetKind::busGain, spec.id);
        bus->panAutomation =
            prepareAutomation(lanes, prepared, AutomationTargetKind::busPan, spec.id);
        bus->gainDb.store(static_cast<float>(spec.gainDb));
        bus->pan.store(static_cast<float>(spec.pan));
        bus->linearBalance = spec.panLaw == "linearBalance";
        bus->unityCenterStereo = spec.panLaw == "unityCenterStereo";
        bus->audible = false;
        bus->input.setSize(2, blockSize);
        bus->output.setSize(2, blockSize);
        std::shared_ptr<PluginChain> previousChain;
        engine.graphRegistry.access([&](ControlGraphRegistry::State& graphs) {
            const auto* previous = graphs.latestCommitted;
            if (previous == nullptr || graphs.devicesNeedReprepare ||
                previous->preparedBlockSize != blockSize ||
                previous->outputSampleRate != sampleRate)
                return;
            const auto* existing = previous->mixer.findBus(spec.id);
            if (existing == nullptr ||
                !existing->effects->usesSameSidechainTargets(graph.mixer.sidechainSends))
                return;
            previousChain = existing->effects;
        });
        if (!bus->effects->load(spec.effects, graph.mixer.sidechainSends, sampleRate, blockSize,
                                mode, error, spec.id + "/bus-effect", deviceObserver(spec.id),
                                pluginSteps, cancellation, {previousChain.get()}))
            return false;
        bus->prepareIdleSuspension(true, sampleRate);
        prepared.summary.pluginCount += static_cast<std::uint64_t>(bus->effects->size());
        mixer.parallelChannels.push_back(bus.get());
        mixer.buses.push_back(std::move(bus));
    }
    mixer.masterEffectSpecs = graph.mixer.masterEffects;
    std::shared_ptr<PluginChain> previousMasterChain;
    engine.graphRegistry.access([&](ControlGraphRegistry::State& graphs) {
        const auto* previous = graphs.latestCommitted;
        if (previous == nullptr || graphs.devicesNeedReprepare ||
            previous->preparedBlockSize != blockSize || previous->outputSampleRate != sampleRate ||
            !previous->mixer.masterEffects->usesSameSidechainTargets(graph.mixer.sidechainSends))
            return;
        previousMasterChain = previous->mixer.masterEffects;
    });
    if (!mixer.masterEffects->load(mixer.masterEffectSpecs, graph.mixer.sidechainSends, sampleRate,
                                   blockSize, mode, error, "master-effect",
                                   deviceObserver("master"), pluginSteps, cancellation,
                                   {previousMasterChain.get()}))
        return false;
    mixer.masterIdleSuspension.prepare(true, sampleRate, mixer.masterEffects->tailSamples());
    prepared.summary.pluginCount += static_cast<std::uint64_t>(mixer.masterEffects->size());
    const auto hasPreparedSidechainTarget = [&](const juce::String& deviceId) {
        for (const auto& track : prepared.tracks)
            if (track->runtime->effects().sidechainBuffer(deviceId) != nullptr) return true;
        for (const auto& bus : mixer.buses)
            if (bus->effects->sidechainBuffer(deviceId) != nullptr) return true;
        return mixer.masterEffects->sidechainBuffer(deviceId) != nullptr;
    };
    const auto busSpec = [&](const juce::String& id) -> const MixBusSpec* {
        for (const auto& spec : graph.mixer.buses)
            if (spec.id == id) return &spec;
        return nullptr;
    };
    const auto addTrackRoute = [&](TrackRuntime& track, MixerChannel* destination,
                                   const bool preFader, const float gain, const bool audible,
                                   const bool allowLowLatencyBypass, const juce::String& sendId) {
        auto route = std::make_unique<MixerRoute>();
        route->track = &track;
        route->destinationBus = destination;
        if (preFader) track.needsPreFaderOutput = true;
        route->source = preFader ? &track.preFaderOutputBuffer : &track.trackOutputBuffer;
        route->destination = destination != nullptr ? &destination->input : &mixer.masterInput;
        route->gain.store(gain);
        route->audible = audible;
        route->allowLowLatencyBypass = allowLowLatencyBypass;
        route->sendId = sendId;
        route->levelAutomation =
            prepareAutomation(lanes, prepared, AutomationTargetKind::sendLevel, sendId);
        if (destination != nullptr) {
            destination->hasInput = true;
            destination->hasAudibleInput = destination->hasAudibleInput || audible;
            if (allowLowLatencyBypass)
                destination->lowLatencySources.push_back(&track);
            else
                destination->hasNonLowLatencyInput = true;
            destination->inputLatency =
                std::max(destination->inputLatency, track.routeLatencySamples);
        } else {
            mixer.masterInputLatency =
                std::max(mixer.masterInputLatency, track.routeLatencySamples);
        }
        mixer.trackRoutes.push_back(std::move(route));
    };
    for (std::size_t index = 0; index < graph.tracks.size(); ++index) {
        const auto& spec = graph.tracks[index];
        auto& track = *prepared.tracks[index]->runtime;
        const auto* group = spec.outputBusId ? busSpec(*spec.outputBusId) : nullptr;
        const auto hasEnabledSend =
            std::any_of(graph.mixer.sends.begin(), graph.mixer.sends.end(),
                        [&](const auto& send) { return send.trackId == spec.id && send.enabled; });
        const auto hasExternalAudioDependents =
            std::any_of(prepared.tracks.begin(), prepared.tracks.end(), [&](const auto& candidate) {
                return std::any_of(candidate->runtime->externalAudioSources.begin(),
                                   candidate->runtime->externalAudioSources.end(),
                                   [&](const auto& input) { return input.source == &track; });
            });
        const auto isSidechainSource =
            std::any_of(graph.mixer.sidechainSends.begin(), graph.mixer.sidechainSends.end(),
                        [&](const auto& send) {
                            return send.enabled && send.sourceTrackId == spec.id &&
                                   hasPreparedSidechainTarget(send.targetDeviceId);
                        });
        const auto ownsSidechainTarget = std::any_of(
            prepared.tracks[index]->effects.begin(), prepared.tracks[index]->effects.end(),
            [&](const auto& effect) {
                return track.effects().sidechainBuffer(effectDeviceId(effect)) != nullptr;
            });
        const auto mainSelected = audibility.mainRoute(spec.solo, group != nullptr && group->solo);
        track.needsRoutedOutput = hasExternalAudioDependents;
        track.mainOutputAudible =
            mainSelected && !spec.muted && (group == nullptr || !group->muted);
        const auto lowLatencyPdcCandidate =
            (track.instrumentTrack || track.monitorInput) && !hasEnabledSend &&
            !isSidechainSource && !ownsSidechainTarget &&
            spec.externalAudioSourceTrackIds.empty() && !hasExternalAudioDependents &&
            track.volumeAutomation.empty() && track.panAutomation.empty();
        addTrackRoute(track, spec.outputBusId ? mixer.findBus(*spec.outputBusId) : nullptr, false,
                      1.0f, mainSelected && !spec.muted, lowLatencyPdcCandidate, {});
        for (const auto& send : graph.mixer.sends) {
            if (send.trackId != spec.id || !send.enabled) continue;
            const auto* target = busSpec(send.returnBusId);
            addTrackRoute(
                track, mixer.findBus(send.returnBusId), send.position == SendPositionSpec::preFader,
                juce::Decibels::decibelsToGain(static_cast<float>(send.levelDb)),
                !spec.muted && audibility.sendRoute(spec.solo, target->solo), false, send.id);
        }
    }
    for (std::size_t busIndex = 0; busIndex < mixer.buses.size(); ++busIndex) {
        auto& bus = *mixer.buses[busIndex];
        std::vector<SidechainAlignment> entries;
        if (!computeSidechainAlignment(*bus.effects, bus.effectSpecs, sendsByTargetDevice, prepared,
                                       bus.inputLatency, entries, error))
            return false;
        if (!bus.effectAlignment.prepare(effectDeviceIds(bus.effectSpecs), alignmentDelays(entries),
                                         blockSize, error))
            return false;
        if (!appendSidechainRoutes(lanes, prepared, *bus.effects, entries,
                                   mixer.busAndMasterSidechainRoutes, error))
            return false;
    }
    for (auto& bus : mixer.buses) {
        const auto* spec = busSpec(bus->id);
        bus->audible =
            audibility.busOutput(spec->solo, bus->hasInput, bus->hasAudibleInput, spec->muted);
        bus->outputLatency = bus->hasInput ? bus->inputLatency + bus->effects->latencySamples() +
                                                 bus->effectAlignment.latencySamples()
                                           : 0;
        if (bus->hasInput)
            mixer.masterInputLatency = std::max(mixer.masterInputLatency, bus->outputLatency);
    }
    {
        std::vector<SidechainAlignment> entries;
        if (!computeSidechainAlignment(*mixer.masterEffects, mixer.masterEffectSpecs,
                                       sendsByTargetDevice, prepared, mixer.masterInputLatency,
                                       entries, error))
            return false;
        if (!mixer.masterEffectAlignment.prepare(effectDeviceIds(mixer.masterEffectSpecs),
                                                 alignmentDelays(entries), blockSize, error))
            return false;
        if (!appendSidechainRoutes(lanes, prepared, *mixer.masterEffects, entries,
                                   mixer.busAndMasterSidechainRoutes, error))
            return false;
    }
    for (auto& route : mixer.trackRoutes) {
        const auto target =
            std::find_if(mixer.buses.begin(), mixer.buses.end(),
                         [&](const auto& bus) { return route->destination == &bus->input; });
        const auto targetLatency =
            target != mixer.buses.end() ? (*target)->inputLatency : mixer.masterInputLatency;
        if (!prepareRouteDelay(route->delay, targetLatency - route->track->routeLatencySamples,
                               error))
            return false;
        if (route->allowLowLatencyBypass) {
            const auto downstreamEffectLatency =
                route->destinationBus != nullptr
                    ? route->destinationBus->effects->latencySamples() +
                          route->destinationBus->effectAlignment.latencySamples()
                    : 0;
            route->track->timelinePdcDelaySamples = std::max<std::int64_t>(
                0, mixer.masterInputLatency - route->track->routeLatencySamples -
                       downstreamEffectLatency);
        }
    }
    for (auto& bus : mixer.buses) {
        auto route = std::make_unique<MixerRoute>();
        route->sourceBus = bus.get();
        route->source = &bus->output;
        route->destination = &mixer.masterInput;
        route->audible = bus->hasInput;
        const auto delaySamples = bus->hasInput ? mixer.masterInputLatency - bus->outputLatency : 0;
        if (!prepareRouteDelay(route->delay, delaySamples, error)) return false;
        mixer.busRoutes.push_back(std::move(route));
    }
    for (auto& track : prepared.tracks) {
        auto& runtime = *track->runtime;
        // Buffers that only some routing configurations read.
        if (runtime.needsRoutedOutput)
            runtime.routedOutputBuffer.setSize(2, blockSize, false, true, false);
        if (runtime.needsPreFaderOutput)
            runtime.preFaderOutputBuffer.setSize(2, blockSize, false, true, false);
        if (runtime.postEffectCompensationDelaySamples + runtime.timelinePdcDelaySamples +
                prepared.preparedBlockSize >=
            std::numeric_limits<int>::max()) {
            error = "timeline clip compensation exceeds the supported buffer size";
            return false;
        }
        runtime.prepareTimelineInputDelay(static_cast<int>(runtime.timelinePdcDelaySamples));
        runtime.postEffectDelayBuffer.setSize(
            2,
            static_cast<int>(runtime.postEffectCompensationDelaySamples +
                             runtime.timelinePdcDelaySamples + prepared.preparedBlockSize + 1),
            false, true, false);
        runtime.postEffectDelayBuffer.clear();
    }
    const auto finalLatency = mixer.masterInputLatency + mixer.masterEffects->latencySamples() +
                              mixer.masterEffectAlignment.latencySamples();
    prepared.summary.maximumLatencySamples = static_cast<std::uint64_t>(finalLatency);
    return true;
}

}  // namespace riffra
