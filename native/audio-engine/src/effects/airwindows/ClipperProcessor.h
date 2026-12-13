/* ========================================
 *  ADClip8 - ADClip8.h
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <span>

#include "../InternalDspPrimitives.h"
#include "../InternalEffectProcessor.h"
#include "AirwindowsCommon.h"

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
    /// One clip mode running its own cascade and padding ring, so a mode
    /// switch can crossfade between the outgoing and incoming modes.
    struct Voice final {
        std::array<AdClipOnly2Stage, 6> stages{};
        std::array<std::array<double, 2>, 6> padding{};
        std::size_t paddingHead = 0;
        int mode = 0;

        void reset() noexcept {
            for (auto& stage : stages) stage.reset();
            for (auto& frame : padding) frame = {};
            paddingHead = 0;
        }
    };

    void beginSegment(int samples) noexcept;
    [[nodiscard]] std::array<double, 2> processVoice(Voice& voice, double left, double right,
                                                     double totalGain, double ceiling) noexcept;

    ParameterSmoother boostDb;
    ParameterSmoother ceilingDb;
    ParameterSmoother mix;
    SegmentRamp boostGain;
    SegmentRamp ceilingGain;
    SegmentRamp mixAmount;
    OutputTrim output;
    std::array<Voice, 2> voices{};
    int activeVoice = 0;
    bool modeFading = false;
    int fadeElapsed = 0;
    int fadeTotal = 1;
};

}  // namespace riffra::effects
