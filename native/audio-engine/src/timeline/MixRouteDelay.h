#pragma once
#include <JuceHeader.h>

#include "automation/MixAutomation.h"
namespace riffra {
/// Prepared stereo delay used on every edge entering a mixing junction.
class MixRouteDelay final {
public:
    void prepare(const int samples) {
        delaySamples = samples;
        buffer.setSize(2, samples);
        reset();
    }

    void reset() noexcept {
        buffer.clear();
        position = 0;
        lowLatencyActive = false;
    }

    void add(const juce::AudioBuffer<float>& source, juce::AudioBuffer<float>& destination,
             const int sampleCount, const float gain, const bool audible, const bool lowLatency,
             const AutomationRuntime* automation = nullptr,
             const std::int64_t rangeStart = 0) noexcept {
        if (lowLatency != lowLatencyActive) {
            buffer.clear();
            position = 0;
            lowLatencyActive = lowLatency;
        }
        // A bypassed or zero-length delay never reads the ring, so it only transfers the input.
        if (lowLatency || delaySamples == 0) {
            addDirect(source, destination, sampleCount, gain, audible, automation, rangeStart);
            return;
        }
        if (automation == nullptr) {
            addDelayed(source, destination, sampleCount, gain, audible);
            return;
        }
        addDelayedAutomation(source, destination, sampleCount, audible, *automation, rangeStart);
    }

private:
    void addDirect(const juce::AudioBuffer<float>& source, juce::AudioBuffer<float>& destination,
                   const int sampleCount, const float gain, const bool audible,
                   const AutomationRuntime* automation, const std::int64_t rangeStart) noexcept {
        if (!audible) return;
        if (automation == nullptr) {
            for (int channel = 0; channel < 2; ++channel)
                juce::FloatVectorOperations::addWithMultiply(destination.getWritePointer(channel),
                                                             source.getReadPointer(channel), gain,
                                                             sampleCount);
            return;
        }
        auto* const targetLeft = destination.getWritePointer(0);
        auto* const targetRight = destination.getWritePointer(1);
        const auto* const inputLeft = source.getReadPointer(0);
        const auto* const inputRight = source.getReadPointer(1);
        auto cursor = automation->cursorAt(rangeStart);
        const auto amplitude = automation->isAmplitude();
        const auto blockEnd = rangeStart + sampleCount;
        auto ramp = MixGainRamp{};
        ramp.restart(cursor, amplitude, rangeStart, blockEnd);
        for (int sample = 0; sample < sampleCount; ++sample) {
            if (ramp.expired()) ramp.restart(cursor, amplitude, rangeStart + sample, blockEnd);
            const auto sampleGain = ramp.next();
            targetLeft[sample] += inputLeft[sample] * sampleGain;
            targetRight[sample] += inputRight[sample] * sampleGain;
        }
    }

    void addDelayed(const juce::AudioBuffer<float>& source, juce::AudioBuffer<float>& destination,
                    const int sampleCount, const float gain, const bool audible) noexcept {
        const auto size = buffer.getNumSamples();
        auto time = position;
        for (int offset = 0; offset < sampleCount;) {
            const auto count = std::min(sampleCount - offset, size - time);
            for (int channel = 0; channel < 2; ++channel) {
                auto* const ring = buffer.getWritePointer(channel, time);
                juce::FloatVectorOperations::add(destination.getWritePointer(channel, offset), ring,
                                                 count);
                if (audible)
                    juce::FloatVectorOperations::copyWithMultiply(
                        ring, source.getReadPointer(channel, offset), gain, count);
                else
                    juce::FloatVectorOperations::clear(ring, count);
            }
            time += count;
            if (time >= size) time = 0;
            offset += count;
        }
        position = time;
    }

    void addDelayedAutomation(const juce::AudioBuffer<float>& source,
                              juce::AudioBuffer<float>& destination, const int sampleCount,
                              const bool audible, const AutomationRuntime& automation,
                              const std::int64_t rangeStart) noexcept {
        auto* const ringLeft = buffer.getWritePointer(0);
        auto* const ringRight = buffer.getWritePointer(1);
        auto* const targetLeft = destination.getWritePointer(0);
        auto* const targetRight = destination.getWritePointer(1);
        const auto* const inputLeft = source.getReadPointer(0);
        const auto* const inputRight = source.getReadPointer(1);
        auto cursor = automation.cursorAt(rangeStart);
        const auto amplitude = automation.isAmplitude();
        const auto size = buffer.getNumSamples();
        const auto blockEnd = rangeStart + sampleCount;
        auto ramp = MixGainRamp{};
        ramp.restart(cursor, amplitude, rangeStart, blockEnd);
        auto time = position;
        for (int sample = 0; sample < sampleCount; ++sample) {
            if (ramp.expired()) ramp.restart(cursor, amplitude, rangeStart + sample, blockEnd);
            const auto sampleGain = audible ? ramp.next() : 0.0f;
            targetLeft[sample] += ringLeft[time];
            targetRight[sample] += ringRight[time];
            ringLeft[time] = inputLeft[sample] * sampleGain;
            ringRight[time] = inputRight[sample] * sampleGain;
            if (++time >= size) time = 0;
        }
        position = time;
    }

    juce::AudioBuffer<float> buffer;
    int delaySamples = 0;
    int position = 0;
    bool lowLatencyActive = false;
};

}  // namespace riffra
