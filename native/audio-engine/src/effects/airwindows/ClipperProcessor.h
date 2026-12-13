/* ========================================
 *  ADClip8 - ADClip8.h
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#pragma once

#include <array>
#include <cstdint>
#include <span>

#include "../InternalDspPrimitives.h"
#include "../InternalEffectProcessor.h"

namespace riffra::effects {

/// Clipper of the native effect catalog.
class ClipperProcessor final : public InternalEffectProcessor {
public:
    void prepare(double sampleRate, int maximumBlockSize) override;
    void setParameterValues(std::span<const double> values,
                            std::uint32_t immediateMask) noexcept override;
    void process(const InternalEffectBlock& block) noexcept override;
    void advanceSilence(int numSamples) noexcept override;
    void reset() noexcept override;
    [[nodiscard]] int latencySamples() const noexcept override { return 6; }
    [[nodiscard]] int tailSamples() const noexcept override { return 0; }

private:
    OutputTrim output;
    /// Six-frame stereo ring that holds the wet signal at the
    /// declared latency.
    std::array<std::array<double, 2>, 6> ring{};
    std::size_t ringIndex = 0;
};

}  // namespace riffra::effects
