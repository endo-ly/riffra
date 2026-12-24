#pragma once

#include <algorithm>
#include <atomic>
#include <cstdint>

namespace riffra {

/// Detects sustained near-clipping input levels that indicate acoustic
/// feedback (howl) when software monitoring with a microphone and speakers.
/// The detector is intentionally conservative: it requires the input peak to
/// stay above 0.97 for at least kSustainedMs of contiguous samples before
/// flagging feedback, and resets the accumulator when the level drops below
/// 0.5 so legitimate loud passages do not trigger false positives. Input is
/// ignored while software monitoring is disabled.
class FeedbackDetector {
public:
    void prepare(const double sampleRate) noexcept {
        currentSampleRate = sampleRate > 0.0 ? sampleRate : 48000.0;
        reset();
    }

    void reset() noexcept {
        sustainedSamples = 0;
        feedbackSuspected.store(false, std::memory_order_relaxed);
    }

    void observe(const float peak, const int numSamples, const bool monitoringEnabled) noexcept {
        if (!monitoringEnabled) {
            sustainedSamples.store(0, std::memory_order_release);
            feedbackSuspected.store(false, std::memory_order_release);
            return;
        }
        if (peak >= kPeakThreshold) {
            const auto observedSamples =
                sustainedSamples.fetch_add(static_cast<std::uint64_t>(std::max(0, numSamples)),
                                           std::memory_order_acq_rel) +
                static_cast<std::uint64_t>(std::max(0, numSamples));
            const auto threshold =
                static_cast<std::uint64_t>(currentSampleRate * kSustainedMs / 1000.0);
            if (observedSamples >= threshold)
                feedbackSuspected.store(true, std::memory_order_release);
        } else if (peak < kReleaseThreshold) {
            sustainedSamples.store(0, std::memory_order_release);
        }
    }

    [[nodiscard]] bool isSuspected() const noexcept {
        return feedbackSuspected.load(std::memory_order_acquire);
    }

    bool consumeSuspected() noexcept {
        return feedbackSuspected.exchange(false, std::memory_order_acq_rel);
    }

private:
    static constexpr float kPeakThreshold = 0.97f;
    static constexpr float kReleaseThreshold = 0.5f;
    static constexpr double kSustainedMs = 250.0;
    double currentSampleRate = 48000.0;
    std::atomic<std::uint64_t> sustainedSamples{0};
    std::atomic<bool> feedbackSuspected{false};
};

}  // namespace riffra
