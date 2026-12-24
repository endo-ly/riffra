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
#include "../Oversampler.h"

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
    [[nodiscard]] int latencySamples() const noexcept override { return Oversampler::kDelay; }
    [[nodiscard]] int tailSamples() const noexcept override { return Oversampler::kDelay; }
    [[nodiscard]] bool hasPendingActivity() const noexcept override { return signalTail.pending(); }

private:
    struct Channel final {
        void clear() noexcept;

        Oversampler::Channel stage;
        /// Last saturated value of every oversampled position.
        std::array<double, Oversampler::kMaximumFactor> previous{};
    };

    void beginSegment(int samples) noexcept;
    void clearSignal() noexcept;

    ParameterSmoother drive;
    ParameterSmoother mix;
    SegmentRamp driveAmount;
    SegmentRamp preGain;
    SegmentRamp mixAmount;
    OutputTrim output;
    Oversampler oversampler;
    std::array<Channel, 2> channels;
    SignalTail signalTail;
};

}  // namespace riffra::effects
