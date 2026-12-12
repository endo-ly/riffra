#pragma once

#include <JuceHeader.h>

#include <cstdint>
#include <vector>

namespace riffra {

/// One recorded raw segment: its file frame range and the timeline sample of
/// its first frame.
struct CapturedSegment final {
    std::uint64_t rawStartSample = 0;
    std::uint64_t rawEndSample = 0;
    std::int64_t timelineStartSample = 0;
};

class ArrangementCaptureSink {
public:
    virtual ~ArrangementCaptureSink() = default;
    virtual bool beginAudioTrackCapture(const juce::String& trackId,
                                        std::uint64_t audioClockStartSample,
                                        std::uint64_t timelineStartSample) noexcept = 0;
    virtual void writeAudioTrack(const juce::String& trackId, const float* raw,
                                 int rawSampleCount) noexcept = 0;
    virtual bool endAudioTrackCapture(const juce::String& trackId,
                                      std::uint64_t audioClockEndSample,
                                      std::uint64_t timelineEndSample) noexcept = 0;
    virtual void markLoopBoundary(std::uint64_t audioSample) noexcept = 0;
    virtual void writeMidiTrack(const juce::String& trackId, const juce::String& sourceDeviceId,
                                const juce::MidiMessage& message,
                                std::uint64_t audioSample) noexcept = 0;
    virtual void writeMidiTrack(const juce::String& trackId, std::uint16_t sourceIndex,
                                const juce::MidiMessage& message,
                                std::uint64_t audioSample) noexcept = 0;
    virtual void setMidiSourceIds(const std::vector<juce::String>& sourceIds) = 0;
    virtual void setCaptureRange(std::uint64_t startAudioSample, std::uint64_t endAudioSample,
                                 std::uint64_t startTimelineSample,
                                 std::uint64_t endTimelineSample) noexcept = 0;

    /// Flush the raw writer and prepare for offline reading.
    /// Returns the path to the raw WAV file, or empty on failure.
    virtual juce::File prepareRawForReading(const juce::String& trackId) noexcept {
        juce::ignoreUnused(trackId);
        return {};
    }

    /// Returns the raw file segment boundaries for a track.
    virtual std::vector<CapturedSegment> getRawSegments(const juce::String& trackId) noexcept {
        juce::ignoreUnused(trackId);
        return {};
    }

    /// Offline processed audio track writer used after recording stops.
    /// This method may wait for the writer FIFO and returns true only when all
    /// samples are successfully committed.
    virtual bool writeProcessedAudioTrackOffline(const juce::String& trackId,
                                                 const float* const* processed, int sampleCount,
                                                 int timeoutMs) noexcept {
        juce::ignoreUnused(trackId, processed, sampleCount, timeoutMs);
        return false;
    }

    /// Captures the prepared auxiliary signal in the same sample order as the raw take.
    virtual void writeSidechain(const juce::String& trackId, const juce::String& deviceId,
                                const float* const* channels, int sampleCount) noexcept {
        juce::ignoreUnused(trackId, deviceId, channels, sampleCount);
    }
    /// Flushes the captured auxiliary input for offline replay; empty means unavailable.
    virtual juce::File prepareSidechainForReading(const juce::String& trackId,
                                                  const juce::String& deviceId) noexcept {
        juce::ignoreUnused(trackId, deviceId);
        return {};
    }
    /// Retains a diagnostic when a processed variant cannot reproduce its inputs.
    virtual void processedVariantUnavailable(const juce::String& trackId,
                                             const juce::String& reason) noexcept {
        juce::ignoreUnused(trackId, reason);
    }
};

}  // namespace riffra
