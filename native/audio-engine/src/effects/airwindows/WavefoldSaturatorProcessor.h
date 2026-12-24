/* ========================================
 *  Fracture2 - Fracture2.h
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#pragma once

#include <array>
#include <cstdint>
#include <span>

#include "../InternalDspPrimitives.h"
#include "../InternalEffectProcessor.h"
#include "../Oversampler.h"

namespace riffra::effects {

/// Wavefold saturator of the native effect catalog.
class WavefoldSaturatorProcessor final : public InternalEffectProcessor {
public:
    void prepare(double sampleRate, int maximumBlockSize) override;
    void setParameterValues(std::span<const double> values,
                            std::uint32_t immediateMask) noexcept override;
    void process(const InternalEffectBlock& block) noexcept override;
    void advanceSilence(int numSamples) noexcept override;
    void reset() noexcept override;
    [[nodiscard]] int latencySamples() const noexcept override { return Oversampler::kDelay; }
    [[nodiscard]] int tailSamples() const noexcept override { return Oversampler::kDelay; }
    [[nodiscard]] bool hasPendingActivity() const noexcept override { return signalTail.pending(); }

private:
    void beginSegment(int samples) noexcept;
    void clearSignal() noexcept;

    ParameterSmoother driveDb;
    ParameterSmoother threshold;
    ParameterSmoother mix;
    Crossfade stageBlend;
    SegmentRamp densityRamp;
    SegmentRamp thresholdRamp;
    SegmentRamp mixAmount;
    OutputTrim output;
    Oversampler oversampler;
    std::array<Oversampler::Channel, 2> channels;
    SignalTail signalTail;
    int stages = 0;
    int previousStages = 0;
};

}  // namespace riffra::effects
