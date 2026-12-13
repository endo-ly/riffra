/* ========================================
 *  kPlateA - kPlateA.h
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#pragma once

#include <array>
#include <cstdint>
#include <span>

#include "../InternalDspPrimitives.h"
#include "../InternalEffectProcessor.h"
#include "AirwindowsCommon.h"

namespace riffra::effects {

/// Householder-matrix plate reverb of the native effect catalog.
///
/// The tank runs at a rate reduced by the downsample factor of the sample
/// rate and interpolates its output between tank steps. Pre-delay, wet
/// filtering, the dry/wet blend, and the output trim are the shared
/// `ReverbWrapper`.
class PlateReverbProcessor final : public InternalEffectProcessor {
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
        return wrapper.hasPendingActivity(tankSteps - lastLoudTankStep <= kMaximumTankDelaySteps);
    }

private:
    static constexpr int kEarlyA = 61;
    static constexpr int kEarlyB = 499;
    static constexpr int kEarlyC = 107;
    static constexpr int kEarlyD = 127;
    static constexpr int kEarlyE = 607;
    static constexpr int kEarlyF = 313;
    static constexpr int kEarlyG = 563;
    static constexpr int kEarlyH = 47;
    static constexpr int kEarlyI = 409;
    static constexpr int kPredelay = 24010;
    static constexpr int kDelayA = 631;
    static constexpr int kDelayB = 281;
    static constexpr int kDelayC = 97;
    static constexpr int kDelayD = 709;
    static constexpr int kDelayE = 307;
    static constexpr int kDelayF = 149;
    static constexpr int kDelayG = 313;
    static constexpr int kDelayH = 37;
    static constexpr int kDelayI = 659;
    static constexpr int kDelayJ = 701;
    static constexpr int kDelayK = 13;
    static constexpr int kDelayL = 733;
    static constexpr int kDelayM = 773;
    static constexpr int kDelayN = 23;
    static constexpr int kDelayO = 61;
    static constexpr int kDelayP = 787;
    static constexpr int kDelayQ = 83;
    static constexpr int kDelayR = 691;
    static constexpr int kDelayS = 5;
    static constexpr int kDelayT = 587;
    static constexpr int kDelayU = 829;
    static constexpr int kDelayV = 449;
    static constexpr int kDelayW = 53;
    static constexpr int kDelayX = 503;
    static constexpr int kDelayY = 181;
    /// Longest tank delay, in tank steps; the longest early delay is shorter.
    static constexpr int kMaximumTankDelaySteps = kDelayU;
    /// Magnitude above which a tank write keeps the processor awake.
    static constexpr double kTankLoudThreshold = 1.0e-6;

    /// Fixed-frequency stereo band-pass of the tank matrix.
    struct FixedBiquad final {
        double a0 = 0.0;
        double a1 = 0.0;
        double a2 = 0.0;
        double b1 = 0.0;
        double b2 = 0.0;
        double left1 = 0.0;
        double left2 = 0.0;
        double right1 = 0.0;
        double right2 = 0.0;

        void clear() noexcept { left1 = left2 = right1 = right2 = 0.0; }

        [[nodiscard]] double processLeft(const double input) noexcept {
            const auto output = input * a0 + left1;
            left1 = input * a1 - output * b1 + left2;
            left2 = input * a2 - output * b2;
            return output;
        }

        [[nodiscard]] double processRight(const double input) noexcept {
            const auto output = input * a0 + right1;
            right1 = input * a1 - output * b1 + right2;
            right2 = input * a2 - output * b2;
            return output;
        }
    };

    void beginTankSegment(int samples) noexcept;
    void processTankSample(double inputLeft, double inputRight, double& wetLeft,
                           double& wetRight) noexcept;
    void runTankStep(double& inputLeft, double& inputRight) noexcept;
    void clearTank() noexcept;
    [[nodiscard]] double stepAllpass(double input, std::span<double> buffer, int& count,
                                     int length) noexcept;
    [[nodiscard]] double stepComb(double value, std::span<double> buffer, int& count,
                                  int length) noexcept;
    static FixedBiquad makeFixedBiquad(double frequency, double resonance) noexcept;

    ReverbWrapper wrapper;
    ParameterSmoother decay;
    SegmentRamp decayAmount;
    double currentDecay = 50.0;
    int tail = 0;
    int cycleEnd = 1;
    int cycle = 0;
    int predelayLength = 0;
    double iirAmount = 0.0;
    std::array<FixedBiquad, 4> fixedBiquads;
    double iirAL = 0.0;
    double iirAR = 0.0;
    double iirBL = 0.0;
    double iirBR = 0.0;
    double gainIn = 1.0;
    double gainOutL = 1.0;
    double gainOutR = 1.0;
    double prevInAL = 0.0;
    double prevInAR = 0.0;
    double prevInBL = 0.0;
    double prevInBR = 0.0;
    double prevOutAL = 0.0;
    double prevOutAR = 0.0;
    double prevMulchAL = 0.0;
    double prevMulchAR = 0.0;
    double prevMulchBL = 0.0;
    double prevMulchBR = 0.0;
    double prevMulchCL = 0.0;
    double prevMulchCR = 0.0;
    double prevMulchDL = 0.0;
    double prevMulchDR = 0.0;
    double prevMulchEL = 0.0;
    double prevMulchER = 0.0;
    double feedbackAL = 0.0;
    double feedbackBL = 0.0;
    double feedbackCL = 0.0;
    double feedbackDL = 0.0;
    double feedbackEL = 0.0;
    double feedbackER = 0.0;
    double feedbackJR = 0.0;
    double feedbackOR = 0.0;
    double feedbackTR = 0.0;
    double feedbackYR = 0.0;
    std::array<double, 7> lastRefL{};
    std::array<double, 7> lastRefR{};
    std::int64_t tankSteps = 0;
    std::int64_t lastLoudTankStep = -(std::int64_t{1} << 40);
    bool stepLoud = false;

    std::array<double, kEarlyA + 5> eAL{};
    std::array<double, kEarlyB + 5> eBL{};
    std::array<double, kEarlyC + 5> eCL{};
    std::array<double, kEarlyD + 5> eDL{};
    std::array<double, kEarlyE + 5> eEL{};
    std::array<double, kEarlyF + 5> eFL{};
    std::array<double, kEarlyG + 5> eGL{};
    std::array<double, kEarlyH + 5> eHL{};
    std::array<double, kEarlyI + 5> eIL{};
    std::array<double, kEarlyA + 5> eAR{};
    std::array<double, kEarlyB + 5> eBR{};
    std::array<double, kEarlyC + 5> eCR{};
    std::array<double, kEarlyD + 5> eDR{};
    std::array<double, kEarlyE + 5> eER{};
    std::array<double, kEarlyF + 5> eFR{};
    std::array<double, kEarlyG + 5> eGR{};
    std::array<double, kEarlyH + 5> eHR{};
    std::array<double, kEarlyI + 5> eIR{};
    int earlyAL = 1;
    int earlyBL = 1;
    int earlyCL = 1;
    int earlyDL = 1;
    int earlyEL = 1;
    int earlyFL = 1;
    int earlyGL = 1;
    int earlyHL = 1;
    int earlyIL = 1;
    int earlyAR = 1;
    int earlyBR = 1;
    int earlyCR = 1;
    int earlyDR = 1;
    int earlyER = 1;
    int earlyFR = 1;
    int earlyGR = 1;
    int earlyHR = 1;
    int earlyIR = 1;

    std::array<double, kDelayA + 5> aAL{};
    std::array<double, kDelayB + 5> aBL{};
    std::array<double, kDelayC + 5> aCL{};
    std::array<double, kDelayD + 5> aDL{};
    std::array<double, kDelayE + 5> aEL{};
    std::array<double, kDelayF + 5> aFL{};
    std::array<double, kDelayG + 5> aGL{};
    std::array<double, kDelayH + 5> aHL{};
    std::array<double, kDelayI + 5> aIL{};
    std::array<double, kDelayJ + 5> aJL{};
    std::array<double, kDelayK + 5> aKL{};
    std::array<double, kDelayL + 5> aLL{};
    std::array<double, kDelayM + 5> aML{};
    std::array<double, kDelayN + 5> aNL{};
    std::array<double, kDelayO + 5> aOL{};
    std::array<double, kDelayP + 5> aPL{};
    std::array<double, kDelayQ + 5> aQL{};
    std::array<double, kDelayR + 5> aRL{};
    std::array<double, kDelayS + 5> aSL{};
    std::array<double, kDelayT + 5> aTL{};
    std::array<double, kDelayU + 5> aUL{};
    std::array<double, kDelayV + 5> aVL{};
    std::array<double, kDelayW + 5> aWL{};
    std::array<double, kDelayX + 5> aXL{};
    std::array<double, kDelayY + 5> aYL{};
    std::array<double, kDelayA + 5> aAR{};
    std::array<double, kDelayB + 5> aBR{};
    std::array<double, kDelayC + 5> aCR{};
    std::array<double, kDelayD + 5> aDR{};
    std::array<double, kDelayE + 5> aER{};
    std::array<double, kDelayF + 5> aFR{};
    std::array<double, kDelayG + 5> aGR{};
    std::array<double, kDelayH + 5> aHR{};
    std::array<double, kDelayI + 5> aIR{};
    std::array<double, kDelayJ + 5> aJR{};
    std::array<double, kDelayK + 5> aKR{};
    std::array<double, kDelayL + 5> aLR{};
    std::array<double, kDelayM + 5> aMR{};
    std::array<double, kDelayN + 5> aNR{};
    std::array<double, kDelayO + 5> aOR{};
    std::array<double, kDelayP + 5> aPR{};
    std::array<double, kDelayQ + 5> aQR{};
    std::array<double, kDelayR + 5> aRR{};
    std::array<double, kDelayS + 5> aSR{};
    std::array<double, kDelayT + 5> aTR{};
    std::array<double, kDelayU + 5> aUR{};
    std::array<double, kDelayV + 5> aVR{};
    std::array<double, kDelayW + 5> aWR{};
    std::array<double, kDelayX + 5> aXR{};
    std::array<double, kDelayY + 5> aYR{};
    int countAL = 1;
    int countBL = 1;
    int countCL = 1;
    int countDL = 1;
    int countEL = 1;
    int countFL = 1;
    int countGL = 1;
    int countHL = 1;
    int countIL = 1;
    int countJL = 1;
    int countKL = 1;
    int countLL = 1;
    int countML = 1;
    int countNL = 1;
    int countOL = 1;
    int countPL = 1;
    int countQL = 1;
    int countRL = 1;
    int countSL = 1;
    int countTL = 1;
    int countUL = 1;
    int countVL = 1;
    int countWL = 1;
    int countXL = 1;
    int countYL = 1;
    int countAR = 1;
    int countBR = 1;
    int countCR = 1;
    int countDR = 1;
    int countER = 1;
    int countFR = 1;
    int countGR = 1;
    int countHR = 1;
    int countIR = 1;
    int countJR = 1;
    int countKR = 1;
    int countLR = 1;
    int countMR = 1;
    int countNR = 1;
    int countOR = 1;
    int countPR = 1;
    int countQR = 1;
    int countRR = 1;
    int countSR = 1;
    int countTR = 1;
    int countUR = 1;
    int countVR = 1;
    int countWR = 1;
    int countXR = 1;
    int countYR = 1;
    std::array<double, kPredelay + 5> aZL{};
    std::array<double, kPredelay + 5> aZR{};
    int countZ = 1;
};

}  // namespace riffra::effects
