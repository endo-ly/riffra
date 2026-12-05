#pragma once

#include <JuceHeader.h>

#include <algorithm>
#include <cmath>
#include <cstdint>

namespace riffra {

/// Suspends a realtime plugin chain after its output stays silent through the
/// plugin tail and a fixed hold window. The owner stops invoking the chain
/// while suspended and resumes on signal, sidechain input, pending activity,
/// or device automation.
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

    /// Records one processed block. `blocked` suppresses suspension while the
    /// chain has sidechain input, pending activity, or device automation.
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

}  // namespace riffra
