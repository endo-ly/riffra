#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <span>

#include "InternalDspPrimitives.h"
#include "InternalEffectProcessor.h"
namespace riffra::effects {

/// Parametric EQ with switchable high and low pass.
///
/// Input → HPF (12/24 dB/oct Butterworth) → Bands 1..5 → LPF (12/24 dB/oct) →
/// output trim. Every filter is a linear trapezoidal ZDF-SVF running in double
/// precision, and every discrete switch crossfades over 15 ms.
class EqProcessor final : public InternalEffectProcessor {
public:
    static constexpr int kBandCount = 5;

    void prepare(double sampleRate, int maximumBlockSize) override;
    void setParameterValues(std::span<const double> values,
                            std::uint32_t immediateMask) noexcept override;
    void process(const InternalEffectBlock& block) noexcept override;
    void advanceSilence(int numSamples) noexcept override;
    void reset() noexcept override;
    [[nodiscard]] int latencySamples() const noexcept override { return 0; }
    [[nodiscard]] int tailSamples() const noexcept override;

private:
    /// One switchable Butterworth high or low pass built from two stages.
    struct EdgeFilter final {
        void prepare(double sampleRate) noexcept;
        void setTarget(int slopeIndex, bool enabled) noexcept;
        void snapToTargets() noexcept;
        void advance(int samples) noexcept;
        void reset() noexcept;

        ParameterSmoother hz;
        Crossfade enabled;
        Crossfade slope;
        SvfStage stages[2];
        std::array<SvfCoefficients, 2> fromCoefficients{};
        std::array<SvfCoefficients, 2> activeCoefficients{};
        bool lowPass = false;
        bool sloping = false;
        int slopeIndex = 1;
    };

    /// One peaking or shelving band.
    struct Band final {
        void prepare(double sampleRate) noexcept;
        void setTarget(int shapeIndex, bool enabled) noexcept;
        void snapToTargets() noexcept;
        void advance(int samples) noexcept;
        void reset() noexcept;

        ParameterSmoother hz;
        ParameterSmoother q;
        ParameterSmoother gainDb;
        Crossfade enabled;
        Crossfade shapeBlend;
        SvfStage stage;
        SvfCoefficients fromCoefficients{};
        SvfCoefficients activeCoefficients{};
        int shapeIndex = 0;
        bool shaping = false;
    };

    void beginSegment(int samples) noexcept;

    double sampleRate = 48000.0;
    EdgeFilter highPass;
    EdgeFilter lowPass;
    std::array<Band, kBandCount> bands;
    ParameterSmoother outputDb;
    SegmentRamp outputGain;
};

}  // namespace riffra::effects
