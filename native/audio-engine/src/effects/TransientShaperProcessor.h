#pragma once

#include <cstdint>
#include <span>
#include <vector>

#include "InternalDspPrimitives.h"
#include "InternalEffectProcessor.h"

namespace riffra::effects {

/// Transient Shaper of the native effect catalog.
///
/// A stereo-linked peak detector feeds two envelope pairs. The attack pair
/// compares a 1 ms envelope with a reference envelope of `attack_speed_ms` and
/// boosts the gain while the fast envelope leads. The sustain pair compares a
/// slow envelope with a short one and changes the gain of the decaying part of
/// a sound. Both pairs read the detector in decibels, so the amount of gain
/// does not depend on the input level.
class TransientShaperProcessor final : public InternalEffectProcessor {
public:
    void prepare(double sampleRate, int maximumBlockSize) override;
    void setParameterValues(std::span<const double> values,
                            std::uint32_t immediateMask) noexcept override;
    void process(const InternalEffectBlock& block) noexcept override;
    void advanceSilence(int numSamples) noexcept override;
    void reset() noexcept override;
    [[nodiscard]] int latencySamples() const noexcept override { return 0; }
    [[nodiscard]] int tailSamples() const noexcept override { return 0; }

private:
    /// Sliding-window maximum that holds the peak of a low note between its
    /// zero crossings, so the rectified waveform no longer modulates the gain.
    class PeakHold final {
    public:
        void prepare(int windowSamples);
        void reset() noexcept;
        [[nodiscard]] int windowSamples() const noexcept { return window; }
        double process(double input) noexcept;

    private:
        std::vector<double> recent;
        std::vector<std::int64_t> queue;
        std::int64_t written = 0;
        int head = 0;
        int size = 0;
        int window = 1;
    };

    void beginSegment(int samples) noexcept;
    void updateEnvelopeTimes() noexcept;
    void followDetector(double level) noexcept;
    [[nodiscard]] double gainTargetDb(double attackLevel, double referenceLevel,
                                      double sustainSlowLevel,
                                      double sustainFastLevel) const noexcept;
    void decayEnvelopes(int samples) noexcept;

    double sampleRate = 48000.0;
    double gainExponent = 0.0;
    double gainCoefficient = 0.0;
    double gainDb = 0.0;
    ParameterSmoother attack;
    ParameterSmoother sustain;
    ParameterSmoother attackSpeed;
    ParameterSmoother sustainRelease;
    ParameterSmoother mix;
    SegmentRamp mixAmount;
    OutputTrim output;
    PeakHold hold;
    OnePoleEnvelope attackFast;
    OnePoleEnvelope attackReference;
    OnePoleEnvelope sustainSlow;
    OnePoleEnvelope sustainFast;
};

}  // namespace riffra::effects
