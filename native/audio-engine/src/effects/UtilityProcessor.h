#pragma once

#include <cstdint>
#include <span>

#include "InternalDspPrimitives.h"
#include "InternalEffectProcessor.h"

namespace riffra::effects {

/// Channel utility: input trim, polarity, mono bass, stereo width, output trim.
///
/// The Mid component never reaches a filter, so an already mono low end stays
/// bit-exact; only the Side component passes a 24 dB/oct Butterworth high pass.
class UtilityProcessor final : public InternalEffectProcessor {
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

    double sampleRate = 48000.0;
    ParameterSmoother inputDb;
    ParameterSmoother width;
    ParameterSmoother monoBelowHz;
    ParameterSmoother outputDb;
    Crossfade monoBass;
    Crossfade invertLeft;
    Crossfade invertRight;
    SvfStage sideFirst;
    SvfStage sideSecond;
    SegmentRamp inputGain;
    SegmentRamp outputGain;
    SegmentRamp widthAmount;
    SegmentRamp monoBlend;
    SegmentRamp leftPolarity;
    SegmentRamp rightPolarity;
};

}  // namespace riffra::effects
