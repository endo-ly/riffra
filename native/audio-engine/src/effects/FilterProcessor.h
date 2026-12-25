#pragma once

#include <array>
#include <cstdint>
#include <memory>
#include <span>
#include <vector>

#include "InternalDspPrimitives.h"
#include "InternalEffectProcessor.h"

namespace riffra::effects {

/// Response shape the `filter_type` parameter selects, in its label order.
enum class FilterShape : std::size_t { lowPass = 0, bandPass = 1, highPass = 2 };

/// Slope the `slope` parameter selects, in its label order.
enum class FilterSlope : std::size_t { twelveDecibels = 0, twentyFourDecibels = 1 };

/// Filter of the native effect catalog.
///
/// The drive stage and the ZDF-SVF stages run inside 4x linear-phase FIR
/// oversampling, which suppresses the aliasing of the saturation. The dry side
/// of the mix reads the delayed input the runtime provides, which keeps the
/// effect phase-correct against the latency of the oversampling filters.
class FilterProcessor final : public InternalEffectProcessor {
public:
    FilterProcessor();
    ~FilterProcessor() override;

    void prepare(double sampleRate, int maximumBlockSize) override;
    void setParameterValues(std::span<const double> values,
                            std::uint32_t immediateMask) noexcept override;
    void process(const InternalEffectBlock& block) noexcept override;
    void advanceSilence(int numSamples) noexcept override;
    void reset() noexcept override;
    [[nodiscard]] int latencySamples() const noexcept override { return latency; }
    [[nodiscard]] int tailSamples() const noexcept override;

private:
    struct Oversampling;

    void beginSegment(int samples) noexcept;
    void updateCoefficients() noexcept;
    [[nodiscard]] bool usesSecondStage() const noexcept {
        return slope == FilterSlope::twentyFourDecibels;
    }

    double sampleRate = 48000.0;
    int latency = 0;
    FilterShape shape = FilterShape::lowPass;
    FilterSlope slope = FilterSlope::twentyFourDecibels;
    bool shapeChanging = false;
    ParameterSmoother cutoff;
    ParameterSmoother resonance;
    ParameterSmoother driveDb;
    ParameterSmoother mix;
    SegmentRamp driveRamp;
    /// Full-scale gain of the latest drive.
    LatestResult<> driveNormalizer;
    SegmentRamp mixAmount;
    Crossfade shapeBlend;
    OutputTrim output;
    std::array<SvfStage, 2> stages;
    std::array<SvfCoefficients, 2> fromCoefficients;
    std::array<SvfCoefficients, 2> activeCoefficients;
    std::unique_ptr<Oversampling> oversampling;
    std::array<std::vector<double>, 2> inputBuffer;
    std::array<std::vector<double>, 2> outputBuffer;
};

}  // namespace riffra::effects
