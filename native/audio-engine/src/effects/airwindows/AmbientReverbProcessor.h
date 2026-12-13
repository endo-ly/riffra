/* ========================================
 *  Galactic3 - Galactic3.h
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#pragma once

#include <cstdint>
#include <span>

#include "../InternalDspPrimitives.h"
#include "../InternalEffectProcessor.h"

namespace riffra::effects {

/// Ambient reverb of the native effect catalog.
class AmbientReverbProcessor final : public InternalEffectProcessor {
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
    OutputTrim output;
    double sampleRate = 48000.0;
    int tail = 0;
};

}  // namespace riffra::effects
