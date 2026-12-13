/* ========================================
 *  ToTape8 - ToTape8.h
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#pragma once

#include <array>
#include <cstdint>
#include <numbers>
#include <span>

#include "../InternalDspPrimitives.h"
#include "../InternalEffectProcessor.h"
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
    [[nodiscard]] int latencySamples() const noexcept override { return 0; }
    [[nodiscard]] int tailSamples() const noexcept override { return tail; }

private:
    /// Per-channel encode, tape-core, and decode state.
    struct Channel final {
        double iirEnc = 0.0;
        double iirDec = 0.0;
        double compEnc = 1.0;
        double compDec = 1.0;
        double avgEnc = 0.0;
        double avgDec = 0.0;
        double midRoller = 0.0;
        double lowCutoff = 0.0;
        double headBump = 0.0;

        void reset() noexcept { *this = {}; }
    };

    struct TapeSample final {
        double lows = 0.0;
        double highs = 0.0;
    };

    /// One head-bump biquad with one state pair per channel.
    struct HeadBumpFilter final {
        double a0 = 0.0;
        double a1 = 0.0;
        double a2 = 0.0;
        double b1 = 0.0;
        double b2 = 0.0;
        std::array<double, 2> first{};
        std::array<double, 2> second{};

        void clearState() noexcept {
            first = {};
            second = {};
        }

        [[nodiscard]] double processChannel(const double input, const int channel) noexcept {
            const auto index = static_cast<std::size_t>(channel);
            const auto output = input * a0 + first[index];
            first[index] = input * a1 - output * b1 + second[index];
            second[index] = input * a2 - output * b2;
            return output;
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
        double underBias = 0.0;
        double headBumpDrive = 0.0;
        double headBumpMix = 0.0;
    };

    void beginSegment(int samples) noexcept;
    void updateCoefficients() noexcept;
    void setHeadBumpCoefficients(HeadBumpFilter& filter, double frequency) const noexcept;
    [[nodiscard]] double encodeDubly(Channel& channel, double sample) noexcept;
    [[nodiscard]] double decodeDubly(Channel& channel, double sample) noexcept;
    [[nodiscard]] TapeSample processTapeCore(Channel& channel, double sample) noexcept;
    void applyBias(double& left, double& right) noexcept;
    void processFlutter(double& left, double& right) noexcept;
    void advanceFlutter(int samples) noexcept;
    void advanceSweep(int channel) noexcept;
    [[nodiscard]] double nextFlutterRate(int channel) noexcept;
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
    std::array<Channel, 2> channels{};
    HeadBumpFilter headBumpA;
    HeadBumpFilter headBumpB;
    std::array<std::array<double, 1002>, 2> flutterBuffer{};
    std::array<double, 2> sweep{std::numbers::pi, std::numbers::pi};
    std::array<double, 2> nextMax{0.5, 0.5};
    int flutterCount = 0;
    DeterministicRng rngLeft{kDeterministicRngLeftSeed};
    DeterministicRng rngRight{kDeterministicRngRightSeed};
    std::array<double, 27> gslew{};
    double sampleRate = 48000.0;
    double overallScale = 1.0;
    int tail = 0;
};

}  // namespace riffra::effects
