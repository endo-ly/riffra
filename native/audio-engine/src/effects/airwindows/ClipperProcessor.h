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
    [[nodiscard]] int latencySamples() const noexcept override {
        return static_cast<int>(kLatencyFrames);
    }
    [[nodiscard]] int tailSamples() const noexcept override { return 0; }

private:
    /// Fixed latency of every configuration, equal to the longest cascade.
    static constexpr std::size_t kLatencyFrames = 6;

    enum class OutputMode { normal, gainMatched, overshoot };

    /// Discrete selection one voice runs.
    struct Configuration final {
        OutputMode outputMode = OutputMode::normal;
        std::size_t stages = 1;

        bool operator==(const Configuration&) const = default;
    };

    /// One configuration running its own cascade and padding ring, so a switch
    /// can crossfade between the outgoing and incoming configurations.
    struct Voice final {
        std::array<AdClipOnly2Stage, kLatencyFrames> stages{};
        std::array<std::array<double, 2>, kLatencyFrames> padding{};
        std::size_t paddingHead = 0;
        Configuration configuration;

        void reset() noexcept {
            for (auto& stage : stages) stage.reset();
            for (auto& frame : padding) frame = {};
            paddingHead = 0;
        }

        [[nodiscard]] std::array<double, 2> process(double left, double right, double totalGain,
                                                    double ceiling) noexcept;

    private:
        [[nodiscard]] std::array<double, 2> delay(const std::array<double, 2>& frame,
                                                  std::size_t frames) noexcept;
    };

    void beginSegment(int samples) noexcept;

    ParameterSmoother boostDb;
    ParameterSmoother ceilingDb;
    ParameterSmoother mix;
    SegmentRamp boostGain;
    SegmentRamp ceilingGain;
    SegmentRamp mixAmount;
    OutputTrim output;
    std::array<Voice, 2> voices{};
    std::size_t activeVoice = 0;
    Crossfade voiceFade;
};

}  // namespace riffra::effects
