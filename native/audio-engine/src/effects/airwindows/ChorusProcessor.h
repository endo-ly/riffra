/* ========================================
 *  ChorusEnsemble - ChorusEnsemble.h
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#pragma once

#include <array>
#include <cstdint>
#include <span>
#include <vector>

#include "../InternalDspPrimitives.h"
#include "../InternalEffectProcessor.h"

namespace riffra::effects {

/// Four-tap modulated chorus ensemble of the native effect catalog.
///
/// The modulation rate and depth are physical values: the phase advances by
/// the rate in radians per sample and the taps sweep over the depth in
/// samples, so both describe the same modulation at every sample rate.
class ChorusProcessor final : public InternalEffectProcessor {
public:
    void prepare(double sampleRate, int maximumBlockSize) override;
    void setParameterValues(std::span<const double> values,
                            std::uint32_t immediateMask) noexcept override;
    void process(const InternalEffectBlock& block) noexcept override;
    void advanceSilence(int numSamples) noexcept override;
    void reset() noexcept override;
    [[nodiscard]] int latencySamples() const noexcept override { return 0; }
    [[nodiscard]] int tailSamples() const noexcept override { return tail; }

private:
    void beginSegment(int samples) noexcept;
    void clearDelay() noexcept;
    [[nodiscard]] double sweepIncrement() const noexcept;

    double sampleRate = 48000.0;
    int tail = 0;
    int loopLimit = 0;
    ParameterSmoother rateHz;
    ParameterSmoother depthMs;
    ParameterSmoother mix;
    SegmentRamp rateAmount;
    SegmentRamp depthAmount;
    SegmentRamp mixAmount;
    OutputTrim output;
    SvfStage wetHighPass;
    std::array<std::vector<float>, 2> delayLines;
    double sweep = 0.0;
    int gcount = 0;
    double airPrevL = 0.0;
    double airEvenL = 0.0;
    double airOddL = 0.0;
    double airFactorL = 0.0;
    double airPrevR = 0.0;
    double airEvenR = 0.0;
    double airOddR = 0.0;
    double airFactorR = 0.0;
    bool fpFlip = true;
};

}  // namespace riffra::effects
