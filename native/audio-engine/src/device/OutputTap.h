#pragma once

#include <JuceHeader.h>

#include <atomic>
#include <cstdint>
#include <vector>

#include "concurrency/SeqLockFrame.h"
#include "timeline/RealtimeFrame.h"

namespace riffra {

/// Copies the engine's final output for a listener outside the audio device.
class OutputTap final {
public:
    OutputTap();

    OutputTap(const OutputTap&) = delete;
    OutputTap& operator=(const OutputTap&) = delete;

    // Control side.
    void open(bool silenceDevice) noexcept;
    void close() noexcept;
    [[nodiscard]] bool deviceSilenced() const noexcept;

    // Device lifecycle side; the callback is stopped.
    void prepare(double sampleRate) noexcept;

    // Audio thread only. `clock` is the audio clock at the end of the block.
    void process(float* const* output, int channels, int samples, AudioClock clock) noexcept;

    // Reader thread only. Returns the clock at the end of the frames read.
    [[nodiscard]] int available() const noexcept;
    [[nodiscard]] AudioClock read(float* interleavedStereo, int frames) noexcept;
    void discard() noexcept;
    [[nodiscard]] double sampleRate() const noexcept;

private:
    static constexpr std::size_t kFrameCapacity = 65'536;
    static constexpr double kSilenceReleaseSeconds = 0.05;

    struct Published final {
        std::uint64_t writtenFrames = 0;
        std::uint64_t continuityStart = 0;
        AudioClock clock{};
        double sampleRate = 0.0;
    };

    void publishMetadata() noexcept;
    void discardFrames(std::uint64_t frames) noexcept;
    void writeStereoFrames(int destinationStart, int count, int sourceOffset, float* const* output,
                           int channels) noexcept;
    void copyInterleaved(int sourceStart, int count, int outputFrameOffset,
                         float* interleavedStereo) const noexcept;
    void applyDeviceSilence(float* const* output, int channels, int samples) noexcept;

    std::vector<float> ring;
    juce::AbstractFifo fifo{kFrameCapacity};
    SeqLockFrame<Published> published;
    std::atomic<bool> silenceRequested{false};
    double sampleRateValue = 0.0;
    float rampStep = 1.0f;
    float deviceGain = 1.0f;
    std::uint64_t writtenFrames = 0;
    std::uint64_t continuityStart = 0;
    std::uint64_t consumedFrames = 0;
    AudioClock lastClock{};
    bool gapPending = false;
};

}  // namespace riffra
