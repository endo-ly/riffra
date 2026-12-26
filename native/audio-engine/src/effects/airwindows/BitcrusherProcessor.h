/* ========================================
 *  DeRez3 - DeRez3.h
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#pragma once

#include <cstdint>
#include <span>

#include "../InternalDspPrimitives.h"
#include "../InternalEffectProcessor.h"

namespace riffra::effects {

/// Bitcrusher of the native effect catalog.
class BitcrusherProcessor final : public InternalEffectProcessor {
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
    void beginSegment(int samples) noexcept;
    [[nodiscard]] double rezTarget() const noexcept;

    double sampleRate = 48000.0;
    ParameterSmoother rateHz;
    ParameterSmoother bits;
    ParameterSmoother mix;
    SegmentRamp rezRamp;
    SegmentRamp bitRamp;
    /// Quantizer steps of the latest bit depth.
    LatestResult<> quantizerSteps;
    SegmentRamp mixAmount;
    OutputTrim output;
    double cycle = 1.0;
    double anchorLeft = 0.0;
    double midLeft = 0.0;
    double farLeft = 0.0;
    double anchorRight = 0.0;
    double midRight = 0.0;
    double farRight = 0.0;
};

}  // namespace riffra::effects
