/* ========================================
 *  PurestDrive - PurestDrive.h
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#pragma once

#include <array>
#include <cstdint>
#include <span>

#include "../InternalDspPrimitives.h"
#include "../InternalEffectProcessor.h"

namespace riffra::effects {

/// Drive saturator of the native effect catalog.
class DriveSaturatorProcessor final : public InternalEffectProcessor {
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

    ParameterSmoother drive;
    ParameterSmoother mix;
    SegmentRamp driveAmount;
    SegmentRamp preGain;
    SegmentRamp mixAmount;
    OutputTrim output;
    std::array<double, 2> previousSample{};
};

}  // namespace riffra::effects
