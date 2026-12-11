#pragma once

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <numbers>

namespace riffra::effects {

/// Length of the fixed automation control grid, in samples.
///
/// Every native effect evaluates its automation, its parameter smoothers, and
/// its filter coefficients on this grid, aligned to the absolute timeline
/// sample position, so the output never depends on the audio block size.
inline constexpr int kControlGridSamples = 32;

/// Time constant of a continuous parameter smoother. The trajectory reaches
/// 95% of a jump after 15 ms.
inline constexpr double kParameterSmoothingSeconds = 0.005;

/// Length of the linear crossfade applied to discrete switches and to bypass.
inline constexpr double kCrossfadeSeconds = 0.015;

/// Magnitudes below this value are flushed so denormal arithmetic never runs.
inline constexpr double kDenormalThreshold = 1.0e-30;

/// Smallest frequency and Q accepted by a logarithmic smoother.
inline constexpr double kLogDomainFloor = 1.0e-6;

/// Distance at which a smoother snaps onto its target.
inline constexpr double kSettleEpsilon = 1.0e-9;

/// Second-order Butterworth quality of a 12 dB/oct filter stage.
inline constexpr double kButterworthQ = 0.70710678118654752;
/// Cascaded stage qualities of a 24 dB/oct fourth-order Butterworth filter.
inline constexpr double kButterworthFirstQ = 0.54119610;
inline constexpr double kButterworthSecondQ = 1.30656296;

/// Whether a parameter index should snap immediately on the current control grid.
[[nodiscard]] inline bool isImmediate(const std::uint32_t mask, const std::size_t index) noexcept {
    return index < 32 && ((mask >> index) & 1U) != 0;
}

[[nodiscard]] inline double decibelsToGain(const double decibels) noexcept {
    return std::pow(10.0, decibels / 20.0);
}

[[nodiscard]] inline double gainToDecibels(const double gain) noexcept {
    return gain > 0.0 ? 20.0 * std::log10(gain) : -200.0;
}

/// Replaces a magnitude that would decay into the denormal range with zero.
[[nodiscard]] inline double flushDenormal(const double value) noexcept {
    return std::abs(value) < kDenormalThreshold ? 0.0 : value;
}

/// Exponential smoother of one physical parameter value.
///
/// The smoother advances by whole control segments, so its position depends
/// only on the number of samples elapsed. Logarithmic smoothing keeps the
/// geometric trajectory Hz and Q need, while dB and percent values are smoothed
/// directly.
class ParameterSmoother final {
public:
    enum class Domain { linear, logarithmic };

    void prepare(const double sampleRate, const Domain smoothingDomain) noexcept {
        domain = smoothingDomain;
        exponent = -1.0 / (kParameterSmoothingSeconds * std::max(1.0, sampleRate));
    }

    void snapTo(const double physical) noexcept { current = target = toDomain(physical); }

    void snapToTarget() noexcept { current = target; }

    void setTarget(const double physical) noexcept { target = toDomain(physical); }

    [[nodiscard]] double value() const noexcept { return fromDomain(current); }

    [[nodiscard]] double targetValue() const noexcept { return fromDomain(target); }

    void advance(const int samples) noexcept {
        if (samples <= 0) return;
        current = target + (current - target) * std::exp(exponent * static_cast<double>(samples));
        if (std::abs(current - target) <= kSettleEpsilon * std::max(1.0, std::abs(target)))
            current = target;
    }

private:
    [[nodiscard]] double toDomain(const double physical) const noexcept {
        return domain == Domain::logarithmic ? std::log(std::max(physical, kLogDomainFloor))
                                             : physical;
    }

    [[nodiscard]] double fromDomain(const double value_) const noexcept {
        return domain == Domain::logarithmic ? std::exp(value_) : value_;
    }

    Domain domain = Domain::linear;
    double exponent = 0.0;
    double current = 0.0;
    double target = 0.0;
};

/// Linear crossfade progress between two configurations, in `0..=1`.
///
/// Discrete switches and the effect bypass use it: both endpoints are exact, so
/// a settled crossfade never colours the signal.
class Crossfade final {
public:
    void prepare(const double sampleRate) noexcept {
        step = 1.0 / std::max(1.0, kCrossfadeSeconds * sampleRate);
    }

    void snapTo(const double progress) noexcept { current = goal = std::clamp(progress, 0.0, 1.0); }

    void snapToGoal() noexcept { current = goal; }

    void setGoal(const double progress) noexcept { goal = std::clamp(progress, 0.0, 1.0); }

    [[nodiscard]] double goalValue() const noexcept { return goal; }

    /// Progress at the current position, after advancing by `samples`.
    double advance(const int samples) noexcept {
        const auto distance = goal - current;
        const auto reach = step * std::max(0, samples);
        current = std::abs(distance) <= reach ? goal : current + std::copysign(reach, distance);
        return current;
    }

    [[nodiscard]] double value() const noexcept { return current; }

private:
    double current = 0.0;
    double goal = 0.0;
    double step = 0.0;
};

/// One derived value that moves linearly to its next control-grid value.
class SegmentRamp final {
public:
    void snapTo(const double value) noexcept {
        current = target = value;
        step = 0.0;
        remaining = 0;
    }

    void moveTo(const double value, const int samples) noexcept {
        target = value;
        remaining = std::max(0, samples);
        step = remaining > 0 ? (target - current) / static_cast<double>(remaining) : 0.0;
        if (remaining == 0) current = target;
    }

    void snapToTarget() noexcept {
        current = target;
        step = 0.0;
        remaining = 0;
    }

    [[nodiscard]] double next() noexcept {
        if (remaining > 0) {
            current += step;
            if (--remaining == 0) current = target;
        }
        return current;
    }

private:
    double current = 0.0;
    double target = 0.0;
    double step = 0.0;
    int remaining = 0;
};

/// Output mixing of one SVF stage: `m0 * input + m1 * band + m2 * low`.
struct SvfMix final {
    double m0 = 1.0;
    double m1 = 0.0;
    double m2 = 0.0;
    bool operator==(const SvfMix&) const = default;
};

/// Coefficients of one linear trapezoidal ZDF-SVF stage.
struct SvfCoefficients final {
    double a1 = 1.0;
    double a2 = 0.0;
    double a3 = 0.0;
    SvfMix mix;
    bool operator==(const SvfCoefficients&) const = default;
};

/// Pre-warped integrator and resonance gains of one stage.
struct SvfTuning final {
    double g = 0.0;
    double k = 0.0;
};

[[nodiscard]] inline SvfTuning tuneSvf(const double hz, const double sampleRate,
                                       const double q) noexcept {
    const auto frequency = std::min(hz, sampleRate * 0.48);
    return {std::tan(std::numbers::pi * frequency / sampleRate), 1.0 / std::max(q, 1.0e-3)};
}

[[nodiscard]] inline SvfCoefficients makeSvfCoefficients(const SvfTuning tuning,
                                                         const SvfMix mix) noexcept {
    const auto a1 = 1.0 / (1.0 + tuning.g * (tuning.g + tuning.k));
    const auto a2 = tuning.g * a1;
    return {a1, a2, tuning.g * a2, mix};
}

/// Coefficients of a bell peak of `gainDb` at `hz` with quality `q`.
[[nodiscard]] inline SvfCoefficients makeBell(const double hz, const double sampleRate,
                                              const double q, const double gainDb) noexcept {
    const auto tuning = tuneSvf(hz, sampleRate, q);
    const auto amplitude = decibelsToGain(gainDb * 0.5);
    return makeSvfCoefficients(tuning, {1.0, tuning.k * (amplitude * amplitude - 1.0), 0.0});
}

/// Coefficients of a low shelf of `gainDb` at `hz` with quality `q`.
[[nodiscard]] inline SvfCoefficients makeLowShelf(const double hz, const double sampleRate,
                                                  const double q, const double gainDb) noexcept {
    const auto tuning = tuneSvf(hz, sampleRate, q);
    const auto amplitude = decibelsToGain(gainDb * 0.5);
    return makeSvfCoefficients(tuning,
                               {1.0, tuning.k * (amplitude - 1.0), amplitude * amplitude - 1.0});
}

/// Coefficients of a high shelf of `gainDb` at `hz` with quality `q`.
[[nodiscard]] inline SvfCoefficients makeHighShelf(const double hz, const double sampleRate,
                                                   const double q, const double gainDb) noexcept {
    const auto tuning = tuneSvf(hz, sampleRate, q);
    const auto amplitude = decibelsToGain(gainDb * 0.5);
    return makeSvfCoefficients(tuning,
                               {amplitude * amplitude, tuning.k * (1.0 - amplitude) * amplitude,
                                1.0 - amplitude * amplitude});
}

/// Coefficients of a second-order high pass at `hz` with quality `q`.
[[nodiscard]] inline SvfCoefficients makeHighPass(const double hz, const double sampleRate,
                                                  const double q) noexcept {
    const auto tuning = tuneSvf(hz, sampleRate, q);
    return makeSvfCoefficients(tuning, {1.0, -tuning.k, -1.0});
}

/// Coefficients of a second-order low pass at `hz` with quality `q`.
[[nodiscard]] inline SvfCoefficients makeLowPass(const double hz, const double sampleRate,
                                                 const double q) noexcept {
    const auto tuning = tuneSvf(hz, sampleRate, q);
    return makeSvfCoefficients(tuning, {0.0, 0.0, 1.0});
}

/// The same integrator gains with a pass-through mix, used to fade a stage out.
[[nodiscard]] inline SvfCoefficients withPassThroughMix(
    const SvfCoefficients& coefficients) noexcept {
    return {coefficients.a1, coefficients.a2, coefficients.a3, {}};
}

/// Linear blend of two stage configurations.
[[nodiscard]] inline SvfCoefficients blendSvf(const SvfCoefficients& from,
                                              const SvfCoefficients& to,
                                              const double amount) noexcept {
    const auto lerp = [amount](const double a, const double b) { return a + (b - a) * amount; };
    return {
        lerp(from.a1, to.a1),
        lerp(from.a2, to.a2),
        lerp(from.a3, to.a3),
        {lerp(from.mix.m0, to.mix.m0), lerp(from.mix.m1, to.mix.m1), lerp(from.mix.m2, to.mix.m2)}};
}

/// One SVF stage with per-channel state whose coefficients move linearly
/// between control-grid values.
class SvfStage final {
public:
    void prepare() noexcept {
        state.fill({});
        active = target = from = {};
        step = {};
        remaining = 0;
    }

    void reset() noexcept {
        state.fill({});
        active = target;
        from = target;
        step = {};
        remaining = 0;
    }

    /// Adopts the next control-grid coefficients without a ramp.
    void snapTo(const SvfCoefficients& coefficients) noexcept {
        active = target = from = coefficients;
        step = {};
        remaining = 0;
    }

    /// Starts a linear coefficient move to `coefficients` across `samples`.
    void moveTo(const SvfCoefficients& coefficients, const int samples) noexcept {
        target = coefficients;
        from = active;
        remaining = std::max(0, samples);
        if (remaining == 0) {
            active = target;
            step = {};
            return;
        }
        step.a1 = (target.a1 - from.a1) / remaining;
        step.a2 = (target.a2 - from.a2) / remaining;
        step.a3 = (target.a3 - from.a3) / remaining;
        step.mix.m0 = (target.mix.m0 - from.mix.m0) / remaining;
        step.mix.m1 = (target.mix.m1 - from.mix.m1) / remaining;
        step.mix.m2 = (target.mix.m2 - from.mix.m2) / remaining;
    }

    void advanceSilence() noexcept {
        active = target;
        from = target;
        step = {};
        remaining = 0;
    }

    /// Moves every coefficient one sample towards the control-grid target.
    void advance() noexcept {
        if (remaining <= 0) return;
        active.a1 += step.a1;
        active.a2 += step.a2;
        active.a3 += step.a3;
        active.mix.m0 += step.mix.m0;
        active.mix.m1 += step.mix.m1;
        active.mix.m2 += step.mix.m2;
        if (--remaining == 0) active = target;
    }

    [[nodiscard]] double process(const double input, const int channel) noexcept {
        auto& channelState = state[static_cast<std::size_t>(channel)];
        const auto v3 = input - channelState.low;
        const auto band = active.a1 * channelState.band + active.a2 * v3;
        const auto low = channelState.low + active.a2 * channelState.band + active.a3 * v3;
        channelState.band = flushDenormal(2.0 * band - channelState.band);
        channelState.low = flushDenormal(2.0 * low - channelState.low);
        return active.mix.m0 * input + active.mix.m1 * band + active.mix.m2 * low;
    }

private:
    struct ChannelState final {
        double band = 0.0;
        double low = 0.0;
    };

    std::array<ChannelState, 2> state{};
    SvfCoefficients active;
    SvfCoefficients from;
    SvfCoefficients target;
    SvfCoefficients step;
    int remaining = 0;
};

}  // namespace riffra::effects
