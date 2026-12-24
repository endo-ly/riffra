#pragma once

#include <cstdint>
#include <span>

#include "InternalDspPrimitives.h"
#include "InternalEffectProcessor.h"

namespace riffra::effects {

/// Downward expander with hysteresis and hold.
///
/// Detector source (self or external sidechain) → sidechain high or band pass →
/// stereo-linked peak → open and close decision → expansion bounded by the
/// range → exponential attack in amplitude and release in decibels → output trim.
class GateProcessor final : public InternalEffectProcessor {
public:
    void prepare(double sampleRate, int maximumBlockSize) override;
    void setParameterValues(std::span<const double> values,
                            std::uint32_t immediateMask) noexcept override;
    void process(const InternalEffectBlock& block) noexcept override;
    void advanceSilence(int numSamples) noexcept override;
    void reset() noexcept override;
    [[nodiscard]] int latencySamples() const noexcept override { return 0; }
    [[nodiscard]] int tailSamples() const noexcept override { return 0; }
    [[nodiscard]] InternalGainReduction consumeGainReduction() noexcept override;

private:
    /// Derived parameters of one control segment.
    struct Settings final {
        double openDb = 0.0;
        double closeDb = 0.0;
        double floorDb = 0.0;
        double slope = 0.0;
        double attack = 0.0;
        double release = 0.0;
        int holdSamples = 0;
    };

    void beginSegment(int samples) noexcept;
    /// Advances the detector and the gain by one frame.
    void followDetector(double left, double right) noexcept;

    double sampleRate = 48000.0;
    double detectorRelease = 0.0;
    ParameterSmoother thresholdDb;
    ParameterSmoother hysteresisDb;
    ParameterSmoother rangeDb;
    ParameterSmoother ratio;
    ParameterSmoother attackMs;
    ParameterSmoother holdMs;
    ParameterSmoother releaseMs;
    SidechainFilter sidechainFilter;
    OutputTrim output;
    Settings settings;
    double detectorLevel = 0.0;
    double gainDb = 0.0;
    int samplesBelowClose = 0;
    bool open = false;
    GainReductionMeter reductionMeter;
};

}  // namespace riffra::effects
