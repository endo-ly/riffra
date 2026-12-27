#pragma once

#include <JuceHeader.h>

#include <array>
#include <atomic>
#include <cstdint>
#include <memory>
#include <optional>
#include <vector>

#include "MetronomeClicks.h"
#include "MixerRuntime.h"
#include "TimelineReadAheadSource.h"
#include "TrackRuntime.h"
#include "contract/ExecutionGraph.h"
#include "plugins/TimelineTimebase.h"

namespace riffra {

/// Values of a prepared graph that never change after it is built.
struct GraphSummary final {
    std::uint64_t trackCount = 0;
    std::uint64_t instrumentRuntimeCount = 0;
    std::uint64_t pluginCount = 0;
    std::uint64_t maximumLatencySamples = 0;
    std::vector<juce::String> automationWarnings;
    std::vector<juce::String> armedTrackIds;
    /// Whether any Audio Track monitors its live input.
    bool monitorLiveInput = false;
    /// Physical input channels routed to monitored Audio Tracks, as a bit set.
    std::uint32_t monitoringInputChannels = 0;
    /// Whether an armed Instrument Track receives live MIDI input.
    bool armedInstrumentTrack = false;
};

/// A fully prepared Arrangement Graph.
///
/// Prepared on the control side while each VST3 lifecycle step is marshalled to
/// the message thread, published to the audio thread by one realtime command,
/// and destroyed on the message thread after the audio thread retires it. Only
/// per-track runtime state changes after publication.
struct PreparedTimeline final {
    struct Clip final {
        juce::String id;
        std::unique_ptr<juce::PositionableAudioSource> readerSource;
        TimelineReadAheadSource* bufferingSource = nullptr;
        juce::PositionableAudioSource* positionableSource = nullptr;
        std::unique_ptr<juce::ResamplingAudioSource> resamplingSource;
        juce::AudioBuffer<float> scratch;
        std::int64_t startSample = 0;
        std::int64_t sourceStartFrame = 0;
        std::int64_t sourceEndFrame = 0;
        std::int64_t durationSamples = 0;
        std::int64_t expectedSourceFrame = -1;
        double sourceSampleRate = 0.0;
        float gain = 1.0f;
        float pan = 0.0f;
        float leftGain = 1.0f;
        float rightGain = 1.0f;
        std::int64_t fadeInSamples = 0;
        std::int64_t fadeOutSamples = 0;
        int fadeShape = 1;
        bool loop = false;
        bool muted = false;
        ProcessingStage processingStage = ProcessingStage::PreEffects;
    };

    struct Track final {
        juce::String id;
        /// Ordered by start sample.
        std::vector<std::unique_ptr<Clip>> clips;
        std::unique_ptr<TrackRuntime> runtime;
        juce::String instrumentDeviceId;
        std::vector<EffectDeviceSpec> effects;
        std::optional<InstrumentSpec> instrument;
        /// Whether the prepared chain can update the committed chain's routing in place.
        bool reuseEffects = false;
        /// Instrument reuse projection applied atomically at commit.
        std::optional<PendingPluginReuse> pendingInstrumentReuse;
    };

    /// Precomputed dependency graph and runtime scratch for lock-free track dispatch.
    struct TrackDag final {
        struct DispatchEntry final {
            std::uint32_t costUs = 0;
            std::uint32_t index = 0;
        };

        struct Node final {
            Track* track = nullptr;
            /// Number of unique upstream tracks that must finish before this track runs.
            std::uint32_t dependencyCount = 0;
            /// Downstream track indices unblocked when this track finishes.
            std::vector<std::uint32_t> dependents;
            /// Sidechain routes feeding this track's effects, in deterministic graph order.
            std::vector<MixerRoute*> incomingSidechainRoutes;
        };

        std::vector<Node> nodes;
        /// Node indices with zero upstream dependencies.
        std::vector<std::uint32_t> roots;
        /// Cached heaviest-first root dispatch order.
        std::vector<std::uint32_t> sortedRoots;
        std::vector<DispatchEntry> sortedEntries;
        std::uint32_t sortedGeneration = 0;
        bool orderValid = false;
        /// Preallocated per-block runtime scratch (sized to `nodes.size()`).
        std::unique_ptr<std::atomic<std::uint32_t>[]> remainingDependencies;
        std::unique_ptr<std::atomic<std::uint32_t>[]> readySlots;

        void prepare() {
            roots.clear();
            for (std::uint32_t index = 0; index < static_cast<std::uint32_t>(nodes.size());
                 ++index) {
                if (nodes[index].dependencyCount == 0) roots.push_back(index);
            }
            sortedRoots = roots;
            sortedEntries.resize(roots.size());
            sortedGeneration = 0;
            orderValid = false;
            remainingDependencies =
                nodes.empty() ? nullptr
                              : std::make_unique<std::atomic<std::uint32_t>[]>(nodes.size());
            readySlots = nodes.empty()
                             ? nullptr
                             : std::make_unique<std::atomic<std::uint32_t>[]>(nodes.size());
        }
    };

    /// Assigned by the registry when the graph is committed.
    std::uint64_t serial = 0;
    juce::String projectId;
    std::uint64_t meterEpoch = 0;
    std::uint64_t revision = 0;
    TimelineTimebase timebase;
    double outputSampleRate = 0.0;
    int preparedBlockSize = 512;
    bool loopEnabled = false;
    std::int64_t loopStartSample = 0;
    std::int64_t loopEndSample = 0;
    bool punchEnabled = false;
    std::int64_t punchStartSample = 0;
    std::int64_t punchEndSample = 0;
    /// Present while the metronome is enabled.
    std::optional<MetronomeClicks> metronome;
    float masterGainDb = 0.0f;
    bool hasSolo = false;
    GraphSummary summary;
    MixerRuntime mixer;
    std::vector<std::unique_ptr<Track>> tracks;
    TrackDag trackDag;
    std::int64_t mixEndSample = 0;
    std::int64_t fadeOutSamples = 0;
    std::vector<std::int64_t> timebaseChangeSamples;
    bool recording = false;

    void setLoopRange(const std::int64_t startSample, const std::int64_t endSample) noexcept {
        const auto ppq = static_cast<double>(timebase.ppq);
        loopStartSample = startSample;
        loopEndSample = endSample;
        loopStartPpq = timebase.sampleToExactTick(loopStartSample, outputSampleRate) / ppq;
        loopEndPpq = timebase.sampleToExactTick(loopEndSample, outputSampleRate) / ppq;
    }

    [[nodiscard]] PluginTransportPosition transportAt(std::int64_t sample,
                                                      bool playing) const noexcept {
        return timebase.transportAt(sample, outputSampleRate, playing, recording, loopEnabled,
                                    loopStartPpq, loopEndPpq);
    }

    /// Starts automation read on every plugin bound by a lane. Native effects
    /// publish their own analysis state, so only plugins need the handshake.
    void beginAutomationRead() noexcept {
        visitAutomationPlugins([](LivePluginRack& rack) { rack.beginAutomationRead(); });
    }

    /// Restores every plugin's static parameter values after an automation read.
    void restoreAutomation() noexcept {
        visitAutomationPlugins([](LivePluginRack& rack) { rack.restoreAutomation(); });
    }

    /// Runs `visit` with the plugin of every lane the graph binds. Instrument
    /// lanes visit the Track's instrument rack; effect lanes visit their effect.
    template <typename Visit>
    void visitAutomationPlugins(Visit&& visit) noexcept {
        const auto visitRack = [&visit](LivePluginRack* rack) {
            if (rack != nullptr) visit(*rack);
        };
        for (auto& track : tracks) {
            if (!track->runtime->instrumentAutomation.empty() &&
                track->runtime->instrument() != nullptr)
                visitRack(track->runtime->instrument()->vst3Rack());
            for (auto& binding : track->runtime->deviceAutomation)
                visitRack(binding.effect != nullptr ? binding.effect->vst3() : nullptr);
        }
        for (auto& bus : mixer.buses)
            for (auto& binding : bus->deviceAutomation)
                visitRack(binding.effect != nullptr ? binding.effect->vst3() : nullptr);
        for (auto& binding : mixer.masterDeviceAutomation)
            visitRack(binding.effect != nullptr ? binding.effect->vst3() : nullptr);
    }

    [[nodiscard]] Track* findTrack(const juce::String& trackId) const noexcept {
        for (const auto& track : tracks)
            if (track->id == trackId) return track.get();
        return nullptr;
    }

private:
    double loopStartPpq = 0.0;
    double loopEndPpq = 0.0;
};

}  // namespace riffra
