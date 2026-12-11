#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <span>

#include "InternalDspPrimitives.h"
#include "InternalEffectProcessor.h"

namespace riffra::effects {

/// Tempo-synced stereo delay with a filtered feedback loop.
///
/// The dry signal enters a 2x2 loop matrix that crossfades between the stereo
/// and ping-pong layouts, passes a high pass and a low pass, and is written into
/// a fractional delay line. The read taps crossfade whenever the musical time
/// changes, so a switch never sweeps the read position through the whole line.
/// A dry-linked envelope ducks the echoes while the input plays.
class DelayProcessor final : public InternalEffectProcessor {
public:
    void prepare(double sampleRate, int maximumBlockSize) override;
    void setParameterValues(std::span<const double> values,
                            std::uint32_t immediateMask) noexcept override;
    void process(const InternalEffectBlock& block) noexcept override;
    void advanceSilence(int numSamples) noexcept override;
    void reset() noexcept override;
    [[nodiscard]] int latencySamples() const noexcept override { return 0; }
    [[nodiscard]] int tailSamples() const noexcept override { return tail; }
    [[nodiscard]] bool hasPendingActivity() const noexcept override {
        return line.hasPendingActivity();
    }

private:
    void beginSegment(const EffectTransport& transport, int samples) noexcept;
    void switchTap(double leftSeconds, double rightSeconds) noexcept;

    double sampleRate = 48'000.0;
    int tail = 0;
    ParameterSmoother timeMs;
    ParameterSmoother stereoOffsetMs;
    ParameterSmoother syncedSeconds;
    ParameterSmoother feedback;
    ParameterSmoother highPassHz;
    ParameterSmoother lowPassHz;
    ParameterSmoother ducking;
    ParameterSmoother mix;
    Crossfade routing;
    Crossfade tapFade;
    SegmentRamp routingAmount;
    SegmentRamp feedbackAmount;
    SegmentRamp duckingAmount;
    SegmentRamp mixAmount;
    std::array<SegmentRamp, 2> tapRamp;
    SvfStage highPass;
    SvfStage lowPass;
    OnePoleEnvelope duckingEnvelope;
    FractionalDelayLine line;
    OutputTrim output;
    /// Read distance of the incoming tap, in samples.
    std::array<double, 2> tapSamples{};
    /// Read distance of the tap that a running crossfade fades out, in samples.
    std::array<double, 2> outgoingSamples{};
    bool syncTarget = true;
    bool syncActive = true;
    std::size_t divisionTarget = 0;
    std::size_t divisionActive = 0;
    /// Whether the read taps already follow the transport.
    bool tapInitialized = false;
};

}  // namespace riffra::effects
