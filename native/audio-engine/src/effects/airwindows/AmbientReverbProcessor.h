/* ========================================
 *  Galactic3 - Galactic3.h
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#pragma once

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <span>
#include <vector>

#include "../InternalDspPrimitives.h"
#include "../InternalEffectProcessor.h"
#include "AirwindowsCommon.h"

namespace riffra::effects {

/// Undersampled ambient reverb of the native effect catalog.
///
/// The input passes a vibrato predelay, is undersampled through a Bezier
/// reconstruction, and circulates in three Householder matrix stages.
/// Pre-delay, wet filtering, the dry/wet blend, and the output trim are the
/// shared `ReverbWrapper`.
class AmbientReverbProcessor final : public InternalEffectProcessor {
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
        const auto tankPending = bezSteps - lastLoudTankStep <= maxDelaySteps ||
                                 std::abs(bezSampL) > kTankLoudThreshold ||
                                 std::abs(bezSampR) > kTankLoudThreshold ||
                                 audioSamples - lastLoudVibSample <= 2 * delayVib;
        return wrapper.hasPendingActivity(tankPending);
    }

private:
    /// Magnitude above which a tank write keeps the processor awake.
    static constexpr double kTankLoudThreshold = 1.0e-6;

    /// One undersampled comb pair driven by the shared per-letter counter.
    struct TankComb final {
        std::vector<double> left;
        std::vector<double> right;
        int count = 1;

        void prepare(const int capacity) {
            left.assign(static_cast<std::size_t>(capacity), 0.0);
            right.assign(static_cast<std::size_t>(capacity), 0.0);
            count = 1;
        }

        void clear() noexcept {
            std::fill(left.begin(), left.end(), 0.0);
            std::fill(right.begin(), right.end(), 0.0);
            count = 1;
        }

        [[nodiscard]] std::array<double, 2> step(const double inL, const double inR,
                                                 const int delay) noexcept {
            left[static_cast<std::size_t>(count)] = inL;
            right[static_cast<std::size_t>(count)] = inR;
            ++count;
            if (count > delay) count = 0;
            return {left[static_cast<std::size_t>(count)], right[static_cast<std::size_t>(count)]};
        }
    };

    void beginTankSegment(int samples) noexcept;
    void processTankSample(double inputLeft, double inputRight, double& wetLeft,
                           double& wetRight) noexcept;
    void runTankStep() noexcept;
    void clearTankBuffers() noexcept;
    void deriveParameters(double replace, double brightness, double detune, double derezValue,
                          double bigness) noexcept;

    ReverbWrapper wrapper;
    ParameterSmoother replace;
    ParameterSmoother brightness;
    ParameterSmoother detune;
    ParameterSmoother derez;
    ParameterSmoother bigness;
    SegmentRamp replaceAmount;
    SegmentRamp brightnessAmount;
    SegmentRamp detuneAmount;
    SegmentRamp derezAmount;
    SegmentRamp bignessAmount;
    DeterministicRng rng;
    double overallScale = 1.0;
    double sqrtOverallScale = 1.0;
    int tail = 0;
    double regen = 0.0;
    double attenuate = 0.0;
    double lowpass = 0.0;
    double drift = 0.0;
    double derezValue = 1.0;
    std::array<int, 12> delays{};
    int maxDelaySteps = 0;
    int delayVib = 256;
    int countVib = 1;
    std::vector<double> vibL;
    std::vector<double> vibR;
    double vibM = 3.0;
    double oldfpd = 429496.7295;
    std::array<TankComb, 12> combs;
    double feedbackAL = 0.0;
    double feedbackBL = 0.0;
    double feedbackCL = 0.0;
    double feedbackDL = 0.0;
    double feedbackAR = 0.0;
    double feedbackBR = 0.0;
    double feedbackCR = 0.0;
    double feedbackDR = 0.0;
    double iirAL = 0.0;
    double iirAR = 0.0;
    double iirBL = 0.0;
    double iirBR = 0.0;
    double bezAL = 0.0;
    double bezAR = 0.0;
    double bezBL = 0.0;
    double bezBR = 0.0;
    double bezCL = 0.0;
    double bezCR = 0.0;
    double bezInL = 0.0;
    double bezInR = 0.0;
    double bezUnInL = 0.0;
    double bezUnInR = 0.0;
    double bezSampL = 0.0;
    double bezSampR = 0.0;
    double bezCycle = 1.0;
    std::int64_t bezSteps = 0;
    std::int64_t lastLoudTankStep = -(std::int64_t{1} << 40);
    std::int64_t audioSamples = 0;
    std::int64_t lastLoudVibSample = -(std::int64_t{1} << 40);
};

}  // namespace riffra::effects
