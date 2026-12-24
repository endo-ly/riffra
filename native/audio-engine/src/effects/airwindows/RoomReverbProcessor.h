/* ========================================
 *  kWoodRoom - kWoodRoom.h
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <span>
#include <vector>

#include "../InternalDspPrimitives.h"
#include "../InternalEffectProcessor.h"
#include "AirwindowsCommon.h"

namespace riffra::effects {

/// Room reverb of the native effect catalog.
///
/// The tank runs near 22.05 kHz at every sample rate. A three by three early
/// reflection network feeds a six by six late network whose channels exchange
/// their feedback, and a Bezier curve reconstructs the output between tank
/// steps. Pre-delay, wet filtering, the dry/wet blend, and the output trim are
/// the shared `ReverbWrapper`.
class RoomReverbProcessor final : public InternalEffectProcessor {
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
        return wrapper.hasPendingActivity(activity.pendingWithin(maximumDelaySteps));
    }

private:
    static constexpr std::size_t kEarlyLines = 3;
    static constexpr std::size_t kLateLines = 6;

    /// Delay of a whole number of tank steps.
    class TankDelay final {
    public:
        void prepare(int maximumSteps);
        void clear() noexcept;
        /// Clears the delay and sets its length, at most the prepared one.
        void restart(int steps) noexcept;
        /// Stores one value and returns the one stored `length` steps earlier.
        [[nodiscard]] double step(double input) noexcept;

    private:
        std::vector<double> buffer;
        int index = 0;
        int length = 1;
    };

    /// Square network of delays, indexed by channel, stage, and line.
    template <std::size_t Lines>
    using Network = std::array<std::array<std::array<TankDelay, Lines>, Lines>, 2>;

    /// Tank gains derived from the smoothed parameters.
    struct TankSettings final {
        double feedback = 0.0;
        /// Input share of the one-pole low pass in the feedback path.
        double damping = 1.0;
        double early = 0.0;
    };

    void beginTankSegment(int samples) noexcept;
    void processTankSample(double inputLeft, double inputRight, double& wetLeft,
                           double& wetRight) noexcept;
    void runTankStep(const TankSettings& settings) noexcept;
    template <std::size_t Lines>
    [[nodiscard]] std::array<double, Lines> runStages(
        std::array<std::array<TankDelay, Lines>, Lines>& stages,
        std::array<double, Lines> lines) noexcept;
    [[nodiscard]] double runEarly(std::size_t network, std::size_t channel, double input) noexcept;
    [[nodiscard]] TankSettings tankSettings() const noexcept;
    void snapSettings() noexcept;
    [[nodiscard]] int delaySteps(int referenceSteps) const noexcept;
    /// Clears one early network and voices it for the target distance.
    void voiceEarly(std::size_t network) noexcept;
    void clearTank() noexcept;

    ReverbWrapper wrapper;
    ParameterSmoother decay;
    ParameterSmoother damping;
    ParameterSmoother earlyLevel;
    SegmentRamp feedbackGain;
    SegmentRamp dampingShare;
    SegmentRamp earlyGain;
    int tail = 0;
    int stepSamples = 2;
    double tankRate = 22050.0;
    int maximumDelaySteps = 0;
    std::array<Network<kEarlyLines>, 2> early;
    /// Share of the active early network against the one it replaces.
    Crossfade earlyFade;
    /// Tank steps until the active early network has filled and its fade starts.
    int earlyFillSteps = 0;
    std::size_t activeEarly = 0;
    /// First early delay of the active network and of the latest projection.
    int activeStart = 0;
    int targetStart = 0;
    Network<kLateLines> late;
    std::array<std::array<double, kLateLines>, 2> feedbackLines{};
    /// Input summed since the last tank step.
    std::array<double, 2> pendingInput{};
    /// Last three tank outputs of each channel, newest first.
    std::array<std::array<double, 3>, 2> recentOutput{};
    int samplesSinceStep = 0;
    TankActivity activity;
};

}  // namespace riffra::effects
