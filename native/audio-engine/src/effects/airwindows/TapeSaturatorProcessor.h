/* ========================================
 *  ToTape8 - ToTape8.h
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#pragma once

#include <array>
#include <cstdint>
#include <numbers>
#include <span>
#include <vector>

#include "../InternalDspPrimitives.h"
#include "../InternalEffectProcessor.h"
#include "../Oversampler.h"
#include "AirwindowsCommon.h"

namespace riffra::effects {

/// Tape saturator of the native effect catalog.
class TapeSaturatorProcessor final : public InternalEffectProcessor {
public:
    void prepare(double sampleRate, int maximumBlockSize) override;
    void setParameterValues(std::span<const double> values,
                            std::uint32_t immediateMask) noexcept override;
    void process(const InternalEffectBlock& block) noexcept override;
    void advanceSilence(int numSamples) noexcept override;
    void reset() noexcept override;
    [[nodiscard]] int latencySamples() const noexcept override { return Oversampler::kDelay; }
    [[nodiscard]] int tailSamples() const noexcept override { return tail; }

private:
    /// Slew limits of the interlocked bias stages.
    static constexpr std::size_t kBiasStages = 9;

    struct BiquadState final {
        double first = 0.0;
        double second = 0.0;
    };

    /// Encode, tape-core, bias, and decode state of one oversampled position.
    struct TapeState final {
        double iirEnc = 0.0;
        double iirDec = 0.0;
        double compEnc = 1.0;
        double compDec = 1.0;
        double avgEnc = 0.0;
        double avgDec = 0.0;
        double midRoller = 0.0;
        double lowCutoff = 0.0;
        double headBump = 0.0;
        BiquadState headBumpA;
        BiquadState headBumpB;
        std::array<double, kBiasStages> bias{};
    };

    struct Channel final {
        void clear() noexcept;

        Oversampler::Channel stage;
        std::array<TapeState, Oversampler::kMaximumFactor> positions{};
        /// Circular flutter delay at the oversampled rate.
        std::vector<double> flutterLine;
        /// Flutter delay at the current and the previous sample, in samples.
        double flutterDelay = 0.0;
        double previousFlutterDelay = 0.0;
        double sweep = std::numbers::pi;
        double nextMax = 0.5;
    };

    struct TapeSample final {
        double lows = 0.0;
        double highs = 0.0;
    };

    /// One head-bump biquad.
    struct HeadBumpFilter final {
        double a0 = 0.0;
        double a1 = 0.0;
        double a2 = 0.0;
        double b1 = 0.0;
        double b2 = 0.0;

        [[nodiscard]] double process(BiquadState& state, const double input) const noexcept {
            const auto filtered = input * a0 + state.first;
            state.first = input * a1 - filtered * b1 + state.second;
            state.second = input * a2 - filtered * b2;
            return filtered;
        }
    };

    /// Coefficients derived from the smoothed parameters at one control grid.
    struct Coefficients final {
        double dublyAmount = 0.0;
        double outlyAmount = 0.0;
        double encFreq = 0.0;
        double decFreq = 0.0;
        double midFreq = 0.0;
        double subFreq = 0.0;
        double flutDepth = 0.0;
        double flutFreq = 0.0;
        double bias = 0.0;
        double invUnderBias = 0.0;
        std::array<double, kBiasStages> biasSlew{};
        double headBumpDrive = 0.0;
        double headBumpDecay = 0.0;
        double headBumpMix = 0.0;
    };

    /// Smoothed parameter values that drive `updateCoefficients`.
    struct CoefficientParameters final {
        double tilt = 0.0;
        double shape = 0.0;
        double flutter = 0.0;
        double flutterSpeed = 0.0;
        double bias = 0.0;
        double headBump = 0.0;
        double headBumpHz = 0.0;

        [[nodiscard]] bool operator==(const CoefficientParameters&) const noexcept = default;
    };

    void beginSegment(int samples) noexcept;
    void updateCoefficients() noexcept;
    void setHeadBumpCoefficients(HeadBumpFilter& filter, double frequency) const noexcept;
    /// Runs the whole tape path for one value of one oversampled position.
    [[nodiscard]] double processTape(Channel& channel, std::size_t position,
                                     double sample) noexcept;
    [[nodiscard]] double encodeDubly(TapeState& state, double sample) const noexcept;
    [[nodiscard]] double decodeDubly(TapeState& state, double sample) const noexcept;
    [[nodiscard]] TapeSample processTapeCore(TapeState& state, double sample) const noexcept;
    [[nodiscard]] double applyBias(TapeState& state, double sample) const noexcept;
    [[nodiscard]] double processFlutter(Channel& channel, std::size_t position,
                                        double sample) noexcept;
    /// Moves the flutter delays of both channels on by one sample.
    void advanceFlutter() noexcept;
    void advanceSweep(std::size_t channel) noexcept;
    [[nodiscard]] double nextFlutterRate(std::size_t channel) noexcept;
    void clearSignalState() noexcept;

    ParameterSmoother driveDb;
    ParameterSmoother tilt;
    ParameterSmoother shape;
    ParameterSmoother flutter;
    ParameterSmoother flutterSpeed;
    ParameterSmoother bias;
    ParameterSmoother headBump;
    ParameterSmoother headBumpHz;
    ParameterSmoother mix;
    SegmentRamp inputGainRamp;
    SegmentRamp mixAmount;
    OutputTrim output;
    Coefficients coefficients;
    CoefficientParameters cachedCoefficientParameters;
    bool coefficientsValid = false;
    Oversampler oversampler;
    std::array<Channel, 2> channels;
    HeadBumpFilter headBumpA;
    HeadBumpFilter headBumpB;
    int flutterCount = 0;
    DeterministicRng rngLeft{kDeterministicRngLeftSeed};
    DeterministicRng rngRight{kDeterministicRngRightSeed};
    double sampleRate = 48000.0;
    double overallScale = 1.0;
    int tail = 0;
};

}  // namespace riffra::effects
