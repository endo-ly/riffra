/* ========================================
 *  Airwindows common parts
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#pragma once

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <span>

#include "../InternalDspPrimitives.h"
#include "../InternalEffectProcessor.h"

namespace riffra::effects {

/// Fixed initial seed of the left deterministic random generator.
inline constexpr std::uint32_t kDeterministicRngLeftSeed = 0x5EED1234U;
/// Fixed initial seed of the right deterministic random generator.
inline constexpr std::uint32_t kDeterministicRngRightSeed = 0x5EED5678U;

/// Xorshift32 generator with a fixed seed, so musical randomness is
/// reproducible and `reset` returns it to the seeded state.
class DeterministicRng final {
public:
    explicit DeterministicRng(const std::uint32_t seed = kDeterministicRngLeftSeed) noexcept
        : initialSeed(seed), state(seed) {}

    void reset() noexcept { state = initialSeed; }

    std::uint32_t nextUInt32() noexcept {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        return state;
    }

private:
    std::uint32_t initialSeed = kDeterministicRngLeftSeed;
    std::uint32_t state = kDeterministicRngLeftSeed;
};

/// Catalog indices of the reverb wrapper parameters.
struct ReverbWrapperIndices final {
    std::size_t preDelayMs = 0;
    std::size_t hpHz = 0;
    std::size_t lpHz = 0;
    std::size_t mix = 0;
    std::size_t outputDb = 0;
};

/// Compile-time wrapper parameter indices of one reverb catalog entry.
template <std::size_t Size>
consteval ReverbWrapperIndices reverbWrapperIndices(
    const std::array<InternalParameterSpec, Size>& parameters) {
    return {catalogIndex(parameters, "pre_delay_ms"), catalogIndex(parameters, "hp_hz"),
            catalogIndex(parameters, "lp_hz"), catalogIndex(parameters, "mix"),
            catalogIndex(parameters, "output_db")};
}

/// Tracks how many tank steps ago a tank delay last took an audible value.
class TankActivity final {
public:
    void beginStep() noexcept { ++steps; }

    /// Records one value written to a tank delay in the current step.
    void track(const double value) noexcept {
        if (std::abs(value) > kLoudThreshold) lastLoudStep = steps;
    }

    /// Whether an audible value was written within the last `delaySteps` steps.
    [[nodiscard]] bool pendingWithin(const int delaySteps) const noexcept {
        return steps - lastLoudStep <= delaySteps;
    }

    void reset() noexcept { *this = {}; }

private:
    /// Magnitude above which a tank write keeps the processor awake.
    static constexpr double kLoudThreshold = 1.0e-6;

    std::int64_t steps = 0;
    std::int64_t lastLoudStep = -(std::int64_t{1} << 40);
};

/// Pre-delay, wet filtering, dry/wet blend, and output trim around a reverb
/// tank.
///
/// The tank is a callback that receives the delayed stereo input and writes
/// the stereo wet signal: `processTankSample(inL, inR, wetL, wetR)`.
class ReverbWrapper final {
public:
    void prepare(const double sampleRate) {
        rate = std::max(1.0, sampleRate);
        highPassCoefficients.invalidate();
        lowPassCoefficients.invalidate();
        preDelayMs.prepare(rate, ParameterSmoother::Domain::linear, kPreDelaySmoothingSeconds);
        hpHz.prepare(rate, ParameterSmoother::Domain::logarithmic);
        lpHz.prepare(rate, ParameterSmoother::Domain::logarithmic);
        mix.prepare(rate, ParameterSmoother::Domain::linear);
        output.prepare(rate);
        preDelayLine.prepare(static_cast<int>(std::ceil(kMaximumPreDelaySeconds * rate)));
        highPass.prepare();
        lowPass.prepare();
    }

    /// Applies the wrapper parameters of one catalog projection.
    void setTargets(const std::span<const double> values, const ReverbWrapperIndices& indices,
                    const std::uint32_t immediateMask) noexcept {
        applyParameter(preDelayMs, values, indices.preDelayMs, immediateMask);
        applyParameter(hpHz, values, indices.hpHz, immediateMask);
        applyParameter(lpHz, values, indices.lpHz, immediateMask);
        applyParameter(mix, values, indices.mix, immediateMask);
        output.setTarget(values[indices.outputDb], isImmediate(immediateMask, indices.outputDb));
    }

    /// Runs pre-delay, then `processTankSample`, then the wet filters, the
    /// dry/wet blend against the latency-compensated dry signal, and the trim.
    /// At the head of every control grid, `beginTankSegment(kControlGridSamples)`
    /// runs beside the wrapper's own segment start, so the tank advances its
    /// segment ramps on the same grid.
    template <typename BeginSegmentFn, typename TankFn>
    void process(const InternalEffectBlock& block, BeginSegmentFn&& beginTankSegment,
                 TankFn&& processTankSample) noexcept {
        if (block.numSamples <= 0 || block.output == nullptr) return;
        const auto channelCount = std::min(2, block.outputChannelCount);
        if (channelCount <= 0) return;
        auto offset = 0;
        auto phase = block.controlPhase;
        while (offset < block.numSamples) {
            const auto segment = std::min(block.numSamples - offset, kControlGridSamples - phase);
            if (phase == 0) {
                beginSegment(kControlGridSamples);
                beginTankSegment(kControlGridSamples);
            }
            for (auto sample = 0; sample < segment; ++sample) {
                const auto index = offset + sample;
                const auto inputLeft = block.inputSample(0, index);
                const auto inputRight = block.inputSample(1, index);
                const auto dryLeft = block.drySample(0, index);
                const auto dryRight = block.drySample(1, index);
                const auto delay = preDelayRamp.next();
                preDelayLine.write(static_cast<float>(inputLeft), static_cast<float>(inputRight));
                const auto delayedLeft = readPreDelay(0, inputLeft, delay);
                const auto delayedRight = readPreDelay(1, inputRight, delay);
                auto wetLeft = 0.0;
                auto wetRight = 0.0;
                processTankSample(delayedLeft, delayedRight, wetLeft, wetRight);
                highPass.advance();
                lowPass.advance();
                wetLeft = lowPass.process(highPass.process(wetLeft, 0), 0);
                wetRight = lowPass.process(highPass.process(wetRight, 1), 1);
                lastWetPeak = std::max(std::abs(wetLeft), std::abs(wetRight));
                const auto wetAmount = mixAmount.next();
                const auto trim = output.next();
                if (block.output[0] != nullptr) {
                    const auto blended = dryLeft + (wetLeft - dryLeft) * wetAmount;
                    block.output[0][index] = static_cast<float>(blended * trim);
                }
                if (channelCount > 1 && block.output[1] != nullptr) {
                    const auto blended = dryRight + (wetRight - dryRight) * wetAmount;
                    block.output[1][index] = static_cast<float>(blended * trim);
                }
            }
            offset += segment;
            phase = (phase + segment) % kControlGridSamples;
        }
    }

    [[nodiscard]] bool hasPendingActivity(const bool tankHasActivity) const noexcept {
        return preDelayLine.hasPendingActivity() || tankHasActivity || lastWetPeak > 1.0e-6;
    }

    void reset() noexcept {
        preDelayMs.snapToTarget();
        hpHz.snapToTarget();
        lpHz.snapToTarget();
        mix.snapToTarget();
        output.snapToTarget();
        preDelayRamp.snapTo(preDelaySamples());
        mixAmount.snapTo(mix.value() * 0.01);
        highPass.reset();
        highPass.snapTo(currentHighPass());
        lowPass.reset();
        lowPass.snapTo(currentLowPass());
        preDelayLine.clear();
        lastWetPeak = 0.0;
    }

    void advanceSilence(const int numSamples) noexcept {
        if (numSamples <= 0) return;
        preDelayMs.advance(numSamples);
        hpHz.advance(numSamples);
        lpHz.advance(numSamples);
        mix.advance(numSamples);
        output.advanceSilence(numSamples);
        preDelayRamp.snapToTarget();
        mixAmount.snapTo(mix.value() * 0.01);
        highPass.reset();
        lowPass.reset();
        preDelayLine.clear();
        lastWetPeak = 0.0;
    }

private:
    static constexpr double kPreDelaySmoothingSeconds = 0.020;
    static constexpr double kMaximumPreDelaySeconds = 0.250;

    void beginSegment(const int samples) noexcept {
        preDelayMs.advance(samples);
        hpHz.advance(samples);
        lpHz.advance(samples);
        mix.advance(samples);
        output.beginSegment(samples);
        preDelayRamp.moveTo(preDelaySamples(), samples);
        mixAmount.moveTo(mix.value() * 0.01, samples);
        highPass.moveTo(currentHighPass(), samples);
        lowPass.moveTo(currentLowPass(), samples);
    }

    [[nodiscard]] const SvfCoefficients& currentHighPass() noexcept {
        return highPassCoefficients.of(hpHz.value(), [this](const double hz) {
            return makeHighPass(hz, rate, kButterworthQ);
        });
    }

    [[nodiscard]] const SvfCoefficients& currentLowPass() noexcept {
        return lowPassCoefficients.of(
            lpHz.value(), [this](const double hz) { return makeLowPass(hz, rate, kButterworthQ); });
    }

    /// Pre-delayed sample `delay` frames before the frame just written. The
    /// line cannot reach below one frame, so a sub-frame delay blends the
    /// current frame with the previous one.
    [[nodiscard]] double readPreDelay(const int channel, const double current,
                                      const double delay) const noexcept {
        if (delay < 1.0)
            return current +
                   (static_cast<double>(preDelayLine.read(channel, 1.0)) - current) * delay;
        return static_cast<double>(preDelayLine.read(channel, delay));
    }

    [[nodiscard]] double preDelaySamples() const noexcept {
        return std::clamp(preDelayMs.value() * 0.001 * rate, 0.0, kMaximumPreDelaySeconds * rate);
    }

    double rate = 48000.0;
    ParameterSmoother preDelayMs;
    ParameterSmoother hpHz;
    ParameterSmoother lpHz;
    ParameterSmoother mix;
    SegmentRamp preDelayRamp;
    SegmentRamp mixAmount;
    LatestResult<SvfCoefficients> highPassCoefficients;
    LatestResult<SvfCoefficients> lowPassCoefficients;
    SvfStage highPass;
    SvfStage lowPass;
    FractionalDelayLine preDelayLine;
    OutputTrim output;
    double lastWetPeak = 0.0;
};

}  // namespace riffra::effects
