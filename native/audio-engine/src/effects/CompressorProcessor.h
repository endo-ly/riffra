#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <span>

#include "InternalDspPrimitives.h"
#include "InternalEffectProcessor.h"

namespace riffra::effects {

/// Feed-forward compressor with a clean gain law.
///
/// Detector source (self or external sidechain) → always-on sidechain high pass
/// → stereo-linked peak or 5 ms RMS detection → dB conversion → soft or hard
/// knee static gain → exponential attack/release → wet gain and makeup → dry/wet
/// blend → output trim.
class CompressorProcessor final : public InternalEffectProcessor {
public:
    void prepare(double sampleRate, int maximumBlockSize) override;
    void setParameterValues(std::span<const double> values,
                            std::uint32_t immediateMask) noexcept override;
    void process(const InternalEffectBlock& block) noexcept override;
    void advanceSilence(int numSamples) noexcept override;
    void reset() noexcept override;
    [[nodiscard]] int latencySamples() const noexcept override { return 0; }
    [[nodiscard]] int tailSamples() const noexcept override { return 0; }
    [[nodiscard]] InternalGainReduction consumeGainReduction() noexcept override;

private:
    /// Static gain law inputs of one control segment.
    struct Curve final {
        double thresholdDb = -18.0;
        double ratio = 2.0;
        double kneeDb = 6.0;
    };

    void beginSegment(int samples) noexcept;
    [[nodiscard]] double staticGainReduction(double levelDb, const Curve& curve) noexcept;
    void decayDetector(int samples) noexcept;

    double sampleRate = 48000.0;
    double rmsExponent = 0.0;
    double rmsDecay = 0.0;
    ParameterSmoother thresholdDb;
    ParameterSmoother ratio;
    ParameterSmoother attackMs;
    ParameterSmoother releaseMs;
    ParameterSmoother kneeDb;
    ParameterSmoother sidechainHz;
    ParameterSmoother makeupDb;
    ParameterSmoother mix;
    ParameterSmoother outputDb;
    Crossfade rmsDetector;
    SvfStage sidechainFilter;
    double rmsMeanSquare = 0.0;
    SegmentRamp makeupGain;
    SegmentRamp mixAmount;
    SegmentRamp outputGain;
    Curve curve;
    double attackCoefficient = 0.0;
    double releaseCoefficient = 0.0;
    double envelopeDb = 0.0;
    double peakReductionDb = 0.0;
    double sumReductionDb = 0.0;
    int measuredSamples = 0;
};

}  // namespace riffra::effects
