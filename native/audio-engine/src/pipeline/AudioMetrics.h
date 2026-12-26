#pragma once

#include <atomic>
#include <chrono>
#include <cstddef>
#include <cstdint>

#include "concurrency/SeqLockFrame.h"

namespace riffra {

struct CallbackWindow final {
    std::uint64_t windowEndAudioSample = 0;
    std::uint32_t callbackCount = 0;
    std::uint32_t overruns = 0;
    std::uint32_t averageCallbackDurationUs = 0;
    std::uint32_t maximumCallbackDurationUs = 0;
};

/// Thread-safe counters and peak meters produced by the realtime pipeline.
///
/// Peak values are consumed with exchange semantics so each projection period
/// observes only the audio processed since the previous read.
class AudioMetrics final {
public:
    struct TransientMeterSnapshot final {
        float inputPeak = 0.0f;
        float outputPeak = 0.0f;
        float outputPeakLeft = 0.0f;
        float outputPeakRight = 0.0f;
    };

    // Thread-safe. Writers run on the Audio thread and readers run on a
    // control or telemetry thread.
    [[nodiscard]] TransientMeterSnapshot consumeTransientMeters(
        std::uint64_t expectedProjectEpoch) const noexcept;
    [[nodiscard]] TransientMeterSnapshot peekTransientMeters(
        std::uint64_t expectedProjectEpoch) const noexcept;
    [[nodiscard]] std::uint64_t requestedProjectEpoch() const noexcept;
    [[nodiscard]] std::uint64_t invalidSampleCount() const noexcept;
    [[nodiscard]] std::uint64_t callbackCount() const noexcept;
    [[nodiscard]] CallbackWindow callbackWindow() const noexcept { return closedWindow.read(); }
    [[nodiscard]] std::uint64_t callbackOverruns() const noexcept;
    [[nodiscard]] std::uint64_t clippedSamples() const noexcept;

    // Audio thread only, except for the device reset called while the audio
    // boundary is controlled. Project epochs are requested by the graph
    // publication thread and applied at the beginning of an audio block.
    void requestProjectEpoch(std::uint64_t projectEpoch) noexcept;
    void beginProjectBlock(std::uint64_t projectEpoch) noexcept;
    /// Keeps the output peaks, so the block that tripped a protection stays readable.
    void recordSilencedBlock(std::uint64_t projectEpoch, float inputPeak) noexcept;
    void recordBlock(std::uint64_t projectEpoch, float inputPeak, float outputPeak,
                     float outputPeakLeft, float outputPeakRight, std::uint64_t clippedSamples,
                     std::uint64_t invalidSamples) noexcept;
    bool recordCallbackDuration(std::chrono::steady_clock::time_point started, int numSamples,
                                double sampleRate) noexcept;
    // Clears only values belonging to the current transient meter window.
    // Cumulative diagnostics remain available across graph boundaries.
    void resetTransientMeters() noexcept;
    void resetForDevice() noexcept;

private:
    friend class AudioMetricsTestPeer;
    friend class AudioRenderPipeline;
    /// Closes elapsed windows before DSP; callbacks belong to the window of their end sample.
    bool beginCallback(int numSamples, double sampleRate) noexcept;

    bool recordCallbackDurationUs(std::uint64_t durationUs, int numSamples,
                                  double sampleRate) noexcept;
    void closeWindow() noexcept;
    [[nodiscard]] bool projectEpochIsCurrent(std::uint64_t projectEpoch) const noexcept;
    static void holdPeak(std::atomic<float>& peak, float value) noexcept;

    static constexpr std::size_t kCacheLine = 64;

    // Written by the audio thread every block and read by telemetry.
    alignas(kCacheLine) mutable std::atomic<float> inputPeakValue{0.0f};
    mutable std::atomic<float> outputPeakValue{0.0f};
    mutable std::atomic<float> outputPeakLeftValue{0.0f};
    mutable std::atomic<float> outputPeakRightValue{0.0f};
    std::atomic<std::uint64_t> invalidSamples{0};
    std::atomic<std::uint64_t> callbackCountValue{0};
    std::atomic<std::uint64_t> callbackOverrunsValue{0};
    std::atomic<std::uint64_t> clippedSamplesValue{0};

    // Read by both sides and rarely written: epochs change with the graph, the window once a
    // second.
    alignas(kCacheLine) std::atomic<std::uint64_t> requestedProjectEpochValue{0};
    std::atomic<std::uint64_t> activeProjectEpochValue{0};
    SeqLockFrame<CallbackWindow> closedWindow;

    // Audio thread only.
    alignas(kCacheLine) CallbackWindow currentWindow{};
    std::uint64_t windowTotalDurationUs = 0;
    std::uint64_t audioSample = 0;
    std::uint64_t nextWindowEndAudioSample = 0;
};

}  // namespace riffra
