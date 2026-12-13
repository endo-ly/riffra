/* ========================================
 *  Pressure5 - Pressure5.h
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#pragma once

#include <array>
#include <cstdint>
#include <span>

#include "../InternalDspPrimitives.h"
#include "../InternalEffectProcessor.h"

namespace riffra::effects {

/// Character compressor of the native effect catalog.
class CharacterCompressorProcessor final : public InternalEffectProcessor {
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
        double threshold = 1.0;
        double makeupGain = 1.0;
        double release = 0.0;
        double fastest = 0.0;
        double mewinessRef = 0.0;
        double pawsClaws = 0.0;
    };

    /// State of one channel of a fixed ultrasonic biquad.
    struct BiquadState final {
        double first = 0.0;
        double second = 0.0;
    };

    void beginSegment(int samples) noexcept;
    [[nodiscard]] double biquad(const int filter, const int channel, double input) noexcept;
    void advanceMuSilence() noexcept;

    double overallScale = 1.0;
    ParameterSmoother pressure;
    ParameterSmoother speed;
    ParameterSmoother mewiness;
    ParameterSmoother pawClaw;
    ParameterSmoother mix;
    SegmentRamp mixAmount;
    OutputTrim output;
    Settings settings;
    std::array<double, 5> biquadCoefficients{};
    bool preFilterActive = false;
    bool postFilterActive = false;
    std::array<BiquadState, 2> preState{};
    std::array<BiquadState, 2> postState{};
    double muSpeedA = 10000.0;
    double muSpeedB = 10000.0;
    double muCoefficientA = 1.0;
    double muCoefficientB = 1.0;
    bool flip = false;
    double slewMax = 0.0;
    double lastSampleLeft = 0.0;
    double lastSampleRight = 0.0;
    double peakReductionDb = 0.0;
    double sumReductionDb = 0.0;
    int measuredSamples = 0;
};

}  // namespace riffra::effects
