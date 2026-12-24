#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <span>

#include "InternalDspPrimitives.h"
#include "InternalEffectProcessor.h"

namespace riffra::effects {

/// Volume modulation that starts every cycle at its loudest point.
///
/// The gain follows a tempo-synced oscillator, and a 5 ms ramp smooths the snap
/// a seek or a sync switch produces.
class TremoloProcessor final : public InternalEffectProcessor {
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
    void beginSegment(const EffectTransport& transport, int samples) noexcept;

    ParameterSmoother rateHz;
    ParameterSmoother depth;
    ParameterSmoother stereoPhaseDegrees;
    TempoSyncedLfo lfo;
    Crossfade snapFade;
    SegmentRamp depthAmount;
    OutputTrim output;
    std::array<double, 2> gain{1.0, 1.0};
    std::array<double, 2> gainBeforeSnap{1.0, 1.0};
    bool syncTarget = false;
    std::size_t divisionTarget = 0;
    /// Whether the oscillator already follows the transport.
    bool lfoInitialized = false;
};

}  // namespace riffra::effects
