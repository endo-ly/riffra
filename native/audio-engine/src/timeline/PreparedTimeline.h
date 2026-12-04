#pragma once

#include <JuceHeader.h>

#include <array>
#include <cstdint>
#include <memory>
#include <optional>
#include <vector>

#include "MetronomeClicks.h"
#include "MixerRuntime.h"
#include "TimelineReadAheadSource.h"
#include "TimelineTimebase.h"
#include "TrackRuntime.h"
#include "contract/ExecutionGraph.h"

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
/// Built on the message thread, published to the audio thread by one realtime
/// command, and destroyed on the message thread after the audio thread retires
/// it. Only per-track runtime state changes after publication.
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
        std::vector<std::unique_ptr<Clip>> clips;
        std::unique_ptr<TrackRuntime> runtime;
        juce::String instrumentDeviceId;
        std::vector<PluginDeviceSpec> effects;
        std::optional<InstrumentSpec> instrument;
        // The effect chain is shared with the committed graph only when both
        // topology and persisted state match it. A state change receives newly
        // prepared plugin instances so state application never mutates a
        // published graph.
        bool reuseEffects = false;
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
    std::vector<std::vector<Track*>> processingStages;
    std::int64_t mixEndSample = 0;
    std::int64_t fadeOutSamples = 0;
    std::vector<std::int64_t> timebaseChangeSamples;
    bool recording = false;

    /// Sets the loop range and caches the transport positions that
    /// `transportAt()` reports for it.
    void setLoopRange(const std::int64_t startSample, const std::int64_t endSample) noexcept {
        const auto ppq = static_cast<double>(timebase.ppq);
        loopStartSample = startSample;
        loopEndSample = endSample;
        loopStartPpq = timebase.sampleToExactTick(loopStartSample, outputSampleRate) / ppq;
        loopEndPpq = timebase.sampleToExactTick(loopEndSample, outputSampleRate) / ppq;
    }

    [[nodiscard]] PluginTransportPosition transportAt(std::int64_t sample,
                                                      bool playing) const noexcept {
        sample = std::max<std::int64_t>(0, sample);
        const auto tick = timebase.sampleToExactTick(sample, outputSampleRate);
        const auto meter = timebase.meterAt(tick);
        const auto ppq = static_cast<double>(timebase.ppq);
        return {sample,
                outputSampleRate,
                tick / ppq,
                timebase.tempoAt(static_cast<std::uint64_t>(tick)),
                meter.barStartTick / ppq,
                meter.numerator,
                meter.denominator,
                playing,
                playing && recording,
                loopEnabled,
                loopStartPpq,
                loopEndPpq};
    }

    void beginAutomationRead() noexcept {
        for (auto& track : tracks)
            for (auto& binding : track->runtime->deviceAutomation)
                binding.rack->beginAutomationRead();
        for (auto& bus : mixer.buses)
            for (auto& binding : bus->deviceAutomation) binding.rack->beginAutomationRead();
        for (auto& binding : mixer.masterDeviceAutomation) binding.rack->beginAutomationRead();
    }

    void restoreAutomation() noexcept {
        for (auto& track : tracks)
            for (auto& binding : track->runtime->deviceAutomation)
                binding.rack->restoreAutomation();
        for (auto& bus : mixer.buses)
            for (auto& binding : bus->deviceAutomation) binding.rack->restoreAutomation();
        for (auto& binding : mixer.masterDeviceAutomation) binding.rack->restoreAutomation();
    }

    [[nodiscard]] Track* findTrack(const juce::String& trackId) const noexcept {
        for (const auto& track : tracks)
            if (track->id == trackId) return track.get();
        return nullptr;
    }

private:
    /// Transport positions of `loopStartSample` and `loopEndSample`, which the
    /// audio thread reports on every processed block.
    double loopStartPpq = 0.0;
    double loopEndPpq = 0.0;
};

}  // namespace riffra
