#pragma once

#include <JuceHeader.h>

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdint>
#include <map>
#include <utility>

namespace riffra {

class IdleSuspension final {
public:
    static constexpr double holdSeconds = 0.5;
    static constexpr double tailLimitSeconds = 2.0;
    static constexpr float silencePeak = 1.0e-6f;

    void prepare(const bool enabled, const double sampleRate,
                 const std::int64_t pluginTailSamples) noexcept {
        if (!enabled) {
            requiredSilenceSamples = 0;
            reset();
            return;
        }
        const auto rate = std::max(1.0, sampleRate);
        const auto tailLimit = static_cast<std::int64_t>(std::ceil(tailLimitSeconds * rate));
        requiredSilenceSamples = static_cast<std::int64_t>(std::ceil(holdSeconds * rate)) +
                                 std::clamp<std::int64_t>(pluginTailSamples, 0, tailLimit);
        reset();
    }

    void reset() noexcept {
        suspendedState = false;
        silentSamples = 0;
    }

    [[nodiscard]] bool suspended() const noexcept { return suspendedState; }

    [[nodiscard]] static bool carriesSignal(const juce::AudioBuffer<float>& buffer,
                                            const int sampleCount) noexcept {
        if (sampleCount <= 0) return false;
        const auto channels = std::min(2, buffer.getNumChannels());
        for (int channel = 0; channel < channels; ++channel) {
            const auto range = juce::FloatVectorOperations::findMinAndMax(
                buffer.getReadPointer(channel), sampleCount);
            if (std::max(-range.getStart(), range.getEnd()) > silencePeak) return true;
        }
        return false;
    }

    void observe(const int sampleCount, const bool blocked,
                 const juce::AudioBuffer<float>& output) noexcept {
        if (requiredSilenceSamples <= 0 || blocked || carriesSignal(output, sampleCount)) {
            suspendedState = false;
            silentSamples = 0;
            return;
        }
        silentSamples += std::max(0, sampleCount);
        suspendedState = silentSamples >= requiredSilenceSamples;
    }

    [[nodiscard]] bool requiresProcessing(const bool blocked, const juce::AudioBuffer<float>& input,
                                          const int sampleCount) const noexcept {
        if (!suspendedState || blocked) return true;
        return carriesSignal(input, sampleCount);
    }

private:
    bool suspendedState = false;
    std::int64_t silentSamples = 0;
    std::int64_t requiredSilenceSamples = 0;
};

/// Tracks active transient device automation previews and live parameter edits so
/// idle suspension wakes on preview start, change, and release.
class DeviceAutomationPreviewTracker final {
public:
    /// Control side (under graph registry lock): records or clears a preview token.
    void set(const juce::String& deviceId, const juce::String& parameterId,
             const std::uint64_t token, const bool activeValue) {
        const auto key = std::pair{deviceId, parameterId};
        if (activeValue) {
            activeTokens[key] = token;
        } else if (const auto found = activeTokens.find(key);
                   found != activeTokens.end() && found->second == token) {
            activeTokens.erase(found);
        }
        active.store(!activeTokens.empty(), std::memory_order_release);
        revision.fetch_add(1, std::memory_order_release);
    }

    /// Control side: wakes a suspended chain after a mid-gesture native parameter update.
    void notifyChange() noexcept { revision.fetch_add(1, std::memory_order_release); }

    /// Audio thread: whether a preview is active or changed since the last processed block.
    [[nodiscard]] bool hasPendingActivity() const noexcept {
        return active.load(std::memory_order_acquire) ||
               revision.load(std::memory_order_acquire) != processedRevision;
    }

    /// Audio thread: snapshots the revision before processing so a concurrent control-side
    /// preview update arriving during DSP remains pending for the next block.
    [[nodiscard]] std::uint64_t currentRevision() const noexcept {
        return revision.load(std::memory_order_acquire);
    }

    /// Audio thread: records that the current block processed up to `snapshotRevision`.
    void markProcessed(const std::uint64_t snapshotRevision) noexcept {
        processedRevision = snapshotRevision;
    }

private:
    std::map<std::pair<juce::String, juce::String>, std::uint64_t> activeTokens;
    std::atomic<bool> active{false};
    std::atomic<std::uint64_t> revision{0};
    std::uint64_t processedRevision = 0;
};

}  // namespace riffra
