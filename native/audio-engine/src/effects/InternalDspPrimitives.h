#pragma once

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <numbers>
#include <utility>
#include <vector>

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

/// Integrator gain at the highest frequency a prewarped stage accepts.
inline constexpr double kMaximumSvfGain = 31.820515953773853;

/// Magnitude above which a frame keeps a fractional delay line alive.
inline constexpr float kDelaySignalFloor = 1.0e-6f;

/// Frequency of the DC blocker that guards a feedback loop.
inline constexpr double kDcBlockerHz = 10.0;

/// Largest phase distance from the transport that a synced oscillator keeps
/// without flagging a discontinuity, in cycles.
inline constexpr double kLfoDiscontinuityCycles = 0.01;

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

/// Latest result of a costly function of one value.
///
/// Consecutive samples and in-phase channels often ask for the same input, so
/// the function runs only when the input differs from the previous one. Whatever
/// else the function reads must stay fixed until `invalidate`.
template <typename Result = double>
class LatestResult final {
public:
    template <typename Function>
    [[nodiscard]] const Result& of(const double value, Function&& function) noexcept {
        if (value != input) {
            result = function(value);
            input = value;
        }
        return result;
    }

    void invalidate() noexcept { input = kNoInput; }

private:
    /// NaN compares unequal to every input.
    static constexpr double kNoInput = std::numeric_limits<double>::quiet_NaN();

    double input = kNoInput;
    Result result{};
};

/// Exponential smoother of one physical parameter value.
///
/// The smoother advances by whole control segments, so its position depends
/// only on the number of samples elapsed. Logarithmic smoothing keeps the
/// geometric trajectory Hz and Q need, while dB and percent values are smoothed
/// directly.
class ParameterSmoother final {
public:
    enum class Domain { linear, logarithmic };

    void prepare(const double sampleRate, const Domain smoothingDomain,
                 const double smoothingSeconds = kParameterSmoothingSeconds) noexcept {
        domain = smoothingDomain;
        exponent = -1.0 / (smoothingSeconds * std::max(1.0, sampleRate));
    }

    void snapTo(const double physical) noexcept { current = target = toDomain(physical); }

    void snapToTarget() noexcept { current = target; }

    void setTarget(const double physical) noexcept { target = toDomain(physical); }

    [[nodiscard]] double value() const noexcept { return fromDomain(current); }

    void advance(const int samples) noexcept {
        if (samples <= 0 || current == target) return;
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
    void prepare(const double sampleRate,
                 const double crossfadeSeconds = kCrossfadeSeconds) noexcept {
        step = 1.0 / std::max(1.0, crossfadeSeconds * sampleRate);
    }

    void snapTo(const double progress) noexcept { current = goal = std::clamp(progress, 0.0, 1.0); }

    void snapToGoal() noexcept { current = goal; }

    void setGoal(const double progress) noexcept { goal = std::clamp(progress, 0.0, 1.0); }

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

/// Prewarped integrator gain of one frequency, clamped below Nyquist.
[[nodiscard]] inline double svfGain(const double hz, const double sampleRate) noexcept {
    const auto frequency = std::min(hz, sampleRate * 0.48);
    return std::tan(std::numbers::pi * frequency / sampleRate);
}

[[nodiscard]] inline SvfTuning tuneSvf(const double hz, const double sampleRate,
                                       const double q) noexcept {
    return {svfGain(hz, sampleRate), 1.0 / std::max(q, 1.0e-3)};
}

/// Rounds a sample toward `ceiling` through a C1-continuous knee.
///
/// Magnitudes up to half of `ceiling` pass unchanged; larger ones approach the
/// ceiling asymptotically, so a feedback loop can never exceed it. `ceiling`
/// must be positive.
[[nodiscard]] inline double softLimit(const double value, const double ceiling) noexcept {
    const auto knee = 0.5 * ceiling;
    const auto magnitude = std::abs(value);
    if (magnitude <= knee) return value;
    return std::copysign(knee + knee * std::tanh((magnitude - knee) / knee), value);
}

[[nodiscard]] inline SvfCoefficients makeSvfCoefficients(const SvfTuning tuning,
                                                         const SvfMix mix) noexcept {
    const auto a1 = 1.0 / (1.0 + tuning.g * (tuning.g + tuning.k));
    const auto a2 = tuning.g * a1;
    return {a1, a2, tuning.g * a2, mix};
}

/// Coefficients of a bell peak of `gainDb` at `hz` with quality `q`.
///
/// The resonance gain is scaled by the amplitude so that a boost and a cut of
/// the same size are exact inverses of each other.
[[nodiscard]] inline SvfCoefficients makeBell(const double hz, const double sampleRate,
                                              const double q, const double gainDb) noexcept {
    const auto amplitude = decibelsToGain(gainDb * 0.5);
    const auto k = 1.0 / (std::max(q, 1.0e-3) * amplitude);
    return makeSvfCoefficients({svfGain(hz, sampleRate), k},
                               {1.0, k * (amplitude * amplitude - 1.0), 0.0});
}

/// Coefficients of a low shelf of `gainDb` at `hz` with quality `q`.
[[nodiscard]] inline SvfCoefficients makeLowShelf(const double hz, const double sampleRate,
                                                  const double q, const double gainDb) noexcept {
    const auto amplitude = decibelsToGain(gainDb * 0.5);
    const auto k = 1.0 / std::max(q, 1.0e-3);
    const auto g = std::min(svfGain(hz, sampleRate) / std::sqrt(amplitude), kMaximumSvfGain);
    return makeSvfCoefficients({g, k}, {1.0, k * (amplitude - 1.0), amplitude * amplitude - 1.0});
}

/// Coefficients of a high shelf of `gainDb` at `hz` with quality `q`.
[[nodiscard]] inline SvfCoefficients makeHighShelf(const double hz, const double sampleRate,
                                                   const double q, const double gainDb) noexcept {
    const auto amplitude = decibelsToGain(gainDb * 0.5);
    const auto k = 1.0 / std::max(q, 1.0e-3);
    const auto g = std::min(svfGain(hz, sampleRate) * std::sqrt(amplitude), kMaximumSvfGain);
    return makeSvfCoefficients({g, k}, {amplitude * amplitude, k * (1.0 - amplitude) * amplitude,
                                        1.0 - amplitude * amplitude});
}

/// Coefficients of a band pass of `hz` with quality `q`, normalized to 0 dB at
/// the centre frequency.
[[nodiscard]] inline SvfCoefficients makeBandPass(const double hz, const double sampleRate,
                                                  const double q) noexcept {
    const auto tuning = tuneSvf(hz, sampleRate, q);
    return makeSvfCoefficients(tuning, {0.0, tuning.k, 0.0});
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
        if (remaining == 0 && active == coefficients) return;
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

/// Second-order filter in front of a level detector.
///
/// A mode switch moves the coefficients across one control grid like any other
/// frequency or quality change.
class SidechainFilter final {
public:
    void prepare(const double value) noexcept {
        sampleRate = std::max(1.0, value);
        frequency.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
        quality.prepare(sampleRate, ParameterSmoother::Domain::logarithmic);
        stage.prepare();
    }

    /// Selects the band pass, normalized to 0 dB at its centre, instead of the
    /// high pass.
    void setBandPass(const bool selected) noexcept { bandPass = selected; }

    void setFrequency(const double hz, const bool immediate) noexcept {
        applyTarget(frequency, hz, immediate);
    }

    void setQuality(const double q, const bool immediate) noexcept {
        applyTarget(quality, q, immediate);
    }

    void beginSegment(const int samples) noexcept {
        frequency.advance(samples);
        quality.advance(samples);
        stage.moveTo(coefficients(), samples);
    }

    /// Filters one frame of both detector channels.
    [[nodiscard]] std::array<double, 2> process(const double left, const double right) noexcept {
        stage.advance();
        return {stage.process(left, 0), stage.process(right, 1)};
    }

    /// Clears the filter state and settles a running coefficient move.
    void clear() noexcept { stage.reset(); }

    void reset() noexcept {
        frequency.snapToTarget();
        quality.snapToTarget();
        stage.reset();
        stage.snapTo(coefficients());
    }

private:
    static void applyTarget(ParameterSmoother& smoother, const double value,
                            const bool immediate) noexcept {
        if (immediate)
            smoother.snapTo(value);
        else
            smoother.setTarget(value);
    }

    [[nodiscard]] SvfCoefficients coefficients() const noexcept {
        return bandPass ? makeBandPass(frequency.value(), sampleRate, quality.value())
                        : makeHighPass(frequency.value(), sampleRate, quality.value());
    }

    double sampleRate = 48000.0;
    ParameterSmoother frequency;
    ParameterSmoother quality;
    SvfStage stage;
    bool bandPass = false;
};

/// Smoothed output trim every native effect applies after its dry/wet blend.
class OutputTrim final {
public:
    void prepare(const double sampleRate) noexcept {
        decibels.prepare(sampleRate, ParameterSmoother::Domain::linear);
        gain.snapTo(decibelsToGain(decibels.value()));
    }

    /// Sets the trim target; an immediate request snaps every stage at once.
    void setTarget(const double trimDb, const bool immediate) noexcept {
        if (immediate) {
            decibels.snapTo(trimDb);
            gain.snapTo(decibelsToGain(trimDb));
            return;
        }
        decibels.setTarget(trimDb);
    }

    /// Advances the smoother over one control segment and starts the gain ramp.
    void beginSegment(const int samples) noexcept {
        decibels.advance(samples);
        gain.moveTo(decibelsToGain(decibels.value()), samples);
    }

    /// Advances the analysed trim over `samples` of unprocessed input.
    void advanceSilence(const int samples) noexcept {
        decibels.advance(samples);
        gain.snapTo(decibelsToGain(decibels.value()));
    }

    /// Snaps the gain ramp onto the smoother's current value, for a segment
    /// whose samples were not rendered.
    void settleSegment() noexcept { gain.snapTo(decibelsToGain(decibels.value())); }

    /// Snaps every stage to the current target, as `reset` requires.
    void snapToTarget() noexcept {
        decibels.snapToTarget();
        gain.snapTo(decibelsToGain(decibels.value()));
    }

    [[nodiscard]] double next() noexcept { return gain.next(); }

private:
    ParameterSmoother decibels;
    SegmentRamp gain;
};

/// Ring of recent frames with fractional readout.
///
/// Storage is 32-bit float so a four second line stays small, while the cubic
/// Hermite interpolation runs in double precision. The reachable delay starts
/// one frame behind the newest frame; taps older than the written history read
/// silence.
class FractionalDelayLine final {
public:
    /// Allocates `maximumDelaySamples` reachable frames for both channels.
    /// `maximumDelaySamples` must be positive.
    void prepare(int maximumDelaySamples);

    /// Zeroes the history and the pending-activity record.
    void clear() noexcept;

    /// Appends one frame and advances the write cursor.
    void write(float left, float right) noexcept;

    /// Reads one channel `delaySamples` frames before the most recent frame.
    /// The delay is clamped into the reachable range.
    [[nodiscard]] float read(int channel, double delaySamples) const noexcept;

    /// Whether a frame above `kDelaySignalFloor` is still stored in the line, so
    /// reading it can still produce signal.
    [[nodiscard]] bool hasPendingActivity() const noexcept;

private:
    [[nodiscard]] float sampleAt(int channel, std::int64_t distance) const noexcept;

    std::array<std::vector<float>, 2> frames;
    std::array<std::int64_t, 2> lastLoudFrame{-1, -1};
    std::size_t length = 0;
    std::size_t writeIndex = 0;
    std::int64_t written = 0;
    int maximumDelay = 0;
};

/// Maximum of the most recent samples, over a window fixed by `prepare`.
class PeakHold final {
public:
    void prepare(int windowSamples);
    void reset() noexcept;
    [[nodiscard]] int windowSamples() const noexcept { return window; }
    [[nodiscard]] double process(double input) noexcept;

private:
    std::vector<double> recent;
    std::vector<std::int64_t> queue;
    std::int64_t written = 0;
    int head = 0;
    int size = 0;
    int window = 1;
};

/// Counts how long the latest audible input still reaches the output.
class SignalTail final {
public:
    void prepare(const int samples) noexcept {
        length = samples;
        reset();
    }
    void reset() noexcept { remaining = 0; }
    /// Records the level of one input frame.
    void track(const double level) noexcept {
        remaining = level > kDelaySignalFloor ? length : std::max(0, remaining - 1);
    }
    [[nodiscard]] bool pending() const noexcept { return remaining > 0; }

private:
    int length = 0;
    int remaining = 0;
};

/// Mean of the most recent gains. The running sum is replaced by a freshly
/// accumulated one on every lap, so rounding never builds up.
class MovingAverage final {
public:
    void prepare(int windowSamples);
    /// Fills the window with unity gain.
    void reset() noexcept;
    [[nodiscard]] double process(double input) noexcept;

private:
    std::vector<double> recent;
    std::size_t index = 0;
    double sum = 0.0;
    double lapSum = 0.0;
};

/// Peak envelope follower with independent attack and release time constants.
///
/// Each time constant is the 63.2% reach time of a step, so a detector window in
/// milliseconds maps directly onto it.
class OnePoleEnvelope final {
public:
    void prepare(const double sampleRate, const double attackSeconds,
                 const double releaseSeconds) noexcept {
        rate = std::max(1.0, sampleRate);
        setTimeConstants(attackSeconds, releaseSeconds);
    }

    void setTimeConstants(const double attackSeconds, const double releaseSeconds) noexcept {
        attackCoefficient = coefficientFor(attackSeconds);
        releaseExponent = -1.0 / (std::max(releaseSeconds, 1.0e-6) * rate);
        releaseCoefficient = std::exp(releaseExponent);
    }

    void reset() noexcept { level = 0.0; }

    /// Follows the rectified input, attacking on a rise and releasing on a fall.
    [[nodiscard]] double process(const double input) noexcept {
        const auto target = std::abs(input);
        const auto coefficient = target > level ? attackCoefficient : releaseCoefficient;
        level = flushDenormal(target + (level - target) * coefficient);
        return level;
    }

    [[nodiscard]] double value() const noexcept { return level; }

    /// Decays the level analytically over `samples` of silence.
    void advanceSilence(const int samples) noexcept {
        if (samples <= 0) return;
        level = flushDenormal(level * std::exp(releaseExponent * static_cast<double>(samples)));
    }

private:
    [[nodiscard]] double coefficientFor(const double seconds) const noexcept {
        return std::exp(-1.0 / (std::max(seconds, 1.0e-6) * rate));
    }

    double rate = 48000.0;
    double attackCoefficient = 0.0;
    double releaseCoefficient = 0.0;
    double releaseExponent = 0.0;
    double level = 0.0;
};

/// One-pole coefficient reaching 63.2% of a step after `milliseconds`.
[[nodiscard]] inline double timestepCoefficient(const double milliseconds,
                                                const double sampleRate) noexcept {
    const auto seconds = std::max(milliseconds, 1.0e-4) * 0.001;
    return std::exp(-1.0 / (seconds * sampleRate));
}

/// Coefficient of a first-order all pass at `hz`.
[[nodiscard]] inline double onePoleAllpassCoefficient(const double hz,
                                                      const double sampleRate) noexcept {
    const auto tangent = std::tan(std::numbers::pi * std::min(hz, sampleRate * 0.45) / sampleRate);
    return (tangent - 1.0) / (tangent + 1.0);
}

/// First-order all pass with instance state.
class OnePoleAllpass final {
public:
    void reset() noexcept { previousInput = previousOutput = 0.0; }

    void setCoefficient(const double value) noexcept { coefficient = value; }

    [[nodiscard]] double process(const double input) noexcept {
        const auto output = coefficient * input + previousInput - coefficient * previousOutput;
        previousInput = input;
        previousOutput = flushDenormal(output);
        return previousOutput;
    }

private:
    double coefficient = 0.0;
    double previousInput = 0.0;
    double previousOutput = 0.0;
};

/// First-order high pass that removes the DC a feedback loop would accumulate.
class DcBlocker final {
public:
    void prepare(const double sampleRate) noexcept {
        pole = std::exp(-2.0 * std::numbers::pi * kDcBlockerHz / std::max(1.0, sampleRate));
    }

    void reset() noexcept { previousInput = previousOutput = 0.0; }

    [[nodiscard]] double process(const double input) noexcept {
        const auto output = input - previousInput + pole * previousOutput;
        previousInput = input;
        previousOutput = flushDenormal(output);
        return previousOutput;
    }

private:
    double pole = 0.0;
    double previousInput = 0.0;
    double previousOutput = 0.0;
};

/// Fractional part of a value, always in `0..=1`.
[[nodiscard]] inline double cycleFraction(const double value) noexcept {
    return value - std::floor(value);
}

/// Musical position a native effect reads at a control-grid head.
struct EffectTransport final {
    double bpm = 120.0;
    double ppqPosition = 0.0;
    std::int64_t samplePosition = 0;
    bool playing = false;
    /// Whether a timeline supplied the position; false when the effect runs
    /// without one.
    bool hasTransport = false;
};

/// Low-frequency oscillator whose phase follows the transport.
///
/// A synced oscillator counts its cycle in beats, an asynchronous one in hertz.
/// The phase is aligned at the head of every control grid, so a processor never
/// depends on the audio block size and an offline render reproduces a live one.
class TempoSyncedLfo final {
public:
    void prepare(const double rate) noexcept {
        sampleRate = std::max(1.0, rate);
        reset();
    }

    void reset() noexcept {
        phase = 0.0;
        increment = 0.0;
        expectedSample = 0;
        tracking = false;
        snapWithoutCrossfade = false;
        discontinuity = false;
    }

    /// Sets the cycle length: `cycleBeats` beats when synced and `rateHz`
    /// otherwise, plus the phase offset of the right channel in degrees.
    void setTargets(const bool synced, const double cycleBeats, const double rateHz,
                    const double stereoPhaseDegrees) noexcept {
        sync = synced;
        beats = std::max(cycleBeats, 1.0e-6);
        hertz = std::max(rateHz, 0.0);
        stereoPhase = std::clamp(stereoPhaseDegrees, 0.0, 360.0) / 360.0;
    }

    /// Aligns the phase to the transport at the head of one control grid.
    void advanceControlGrid(const EffectTransport& transport) noexcept {
        discontinuity = false;
        const auto snap = std::exchange(snapWithoutCrossfade, false);
        const auto playing = transport.hasTransport && transport.playing;
        if (sync) {
            increment = transport.bpm / (60.0 * sampleRate * beats);
            if (playing) {
                if (transport.samplePosition < 0) {
                    // The pre-roll before the timeline start holds the first
                    // sample of the cycle instead of jumping.
                    phase = 0.0;
                } else {
                    const auto target = cycleFraction(transport.ppqPosition / beats);
                    if (!snap && cycleDistance(phase, target) > kLfoDiscontinuityCycles)
                        discontinuity = true;
                    phase = target;
                }
            }
            tracking = false;
            return;
        }
        increment = hertz / sampleRate;
        if (!playing) {
            tracking = false;
            return;
        }
        const auto position = std::max<std::int64_t>(0, transport.samplePosition);
        if (!tracking || transport.samplePosition != expectedSample) {
            phase = cycleFraction(hertz * static_cast<double>(position) / sampleRate);
            discontinuity = !snap;
        }
        tracking = true;
        expectedSample = transport.samplePosition;
    }

    /// Advances one frame.
    void advanceFrame() noexcept {
        phase = cycleFraction(phase + increment);
        if (tracking) ++expectedSample;
    }

    /// Advances the oscillator over `samples` of unprocessed input.
    void advanceSilence(const int samples) noexcept {
        if (samples <= 0) return;
        phase = cycleFraction(phase + increment * static_cast<double>(samples));
        if (tracking) expectedSample += samples;
        snapWithoutCrossfade = true;
    }

    /// Position of one channel inside its cycle, in `[0, 1)`.
    [[nodiscard]] double cyclePosition(const int channel) const noexcept {
        return cycleFraction(phase + (channel == 0 ? 0.0 : stereoPhase));
    }

    /// Sine value of one channel at the current phase, in `-1..=1`.
    [[nodiscard]] double value(const int channel) const noexcept {
        return std::sin(2.0 * std::numbers::pi * cyclePosition(channel));
    }

    /// Whether the last control grid snapped the phase onto the transport.
    [[nodiscard]] bool snapped() const noexcept { return discontinuity; }

private:
    /// Shortest distance of two phases around the cycle, in `0..=0.5`.
    [[nodiscard]] static double cycleDistance(const double left, const double right) noexcept {
        const auto difference = std::abs(cycleFraction(left) - cycleFraction(right));
        return std::min(difference, 1.0 - difference);
    }

    double sampleRate = 48000.0;
    double phase = 0.0;
    double increment = 0.0;
    double beats = 1.0;
    double hertz = 1.0;
    double stereoPhase = 0.0;
    std::int64_t expectedSample = 0;
    bool sync = false;
    bool tracking = false;
    bool snapWithoutCrossfade = false;
    bool discontinuity = false;
};

inline void FractionalDelayLine::prepare(const int maximumDelaySamples) {
    maximumDelay = maximumDelaySamples;
    // The window of the largest delay reaches two frames past it.
    length = static_cast<std::size_t>(maximumDelay) + 3;
    for (auto& channel : frames) channel.assign(length, 0.0f);
    clear();
}

inline void FractionalDelayLine::clear() noexcept {
    for (auto& channel : frames) std::fill(channel.begin(), channel.end(), 0.0f);
    lastLoudFrame = {-1, -1};
    written = 0;
    writeIndex = 0;
}

inline void FractionalDelayLine::write(const float left, const float right) noexcept {
    frames[0][writeIndex] = left;
    frames[1][writeIndex] = right;
    if (std::abs(left) > kDelaySignalFloor) lastLoudFrame[0] = written;
    if (std::abs(right) > kDelaySignalFloor) lastLoudFrame[1] = written;
    ++written;
    if (++writeIndex == length) writeIndex = 0;
}

inline float FractionalDelayLine::sampleAt(const int channel,
                                           const std::int64_t distance) const noexcept {
    if (distance >= written) return 0.0f;
    const auto newest = static_cast<std::int64_t>(writeIndex == 0 ? length - 1 : writeIndex - 1);
    const auto index = newest - distance;
    return frames[channel][static_cast<std::size_t>(
        index < 0 ? index + static_cast<std::int64_t>(length) : index)];
}

inline float FractionalDelayLine::read(const int channel,
                                       const double delaySamples) const noexcept {
    const auto delay = std::clamp(delaySamples, 1.0, static_cast<double>(maximumDelay));
    const auto whole = static_cast<std::int64_t>(std::floor(delay));
    const auto offset = 1.0 - (delay - static_cast<double>(whole));
    // The interpolation window of a position `whole + offset` frames behind the
    // newest frame covers the four frames stored at `whole + 2` to `whole - 1`.
    const auto y0 = static_cast<double>(sampleAt(channel, whole + 2));
    const auto y1 = static_cast<double>(sampleAt(channel, whole + 1));
    const auto y2 = static_cast<double>(sampleAt(channel, whole));
    const auto y3 = static_cast<double>(sampleAt(channel, whole - 1));
    const auto c0 = y1;
    const auto c1 = 0.5 * (y2 - y0);
    const auto c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    const auto c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
    return static_cast<float>(((c3 * offset + c2) * offset + c1) * offset + c0);
}

inline bool FractionalDelayLine::hasPendingActivity() const noexcept {
    for (const auto last : lastLoudFrame)
        if (last >= 0 && written - 1 - last <= maximumDelay) return true;
    return false;
}

inline void PeakHold::prepare(const int windowSamples) {
    window = std::max(1, windowSamples);
    recent.assign(static_cast<std::size_t>(window), 0.0);
    queue.assign(static_cast<std::size_t>(window), 0);
    reset();
}

inline void PeakHold::reset() noexcept {
    std::fill(recent.begin(), recent.end(), 0.0);
    written = 0;
    head = 0;
    size = 0;
}

inline double PeakHold::process(const double input) noexcept {
    const auto index = written++;
    recent[static_cast<std::size_t>(index % window)] = input;
    while (size > 0) {
        const auto front = queue[static_cast<std::size_t>(head)];
        if (front > index - window) break;
        head = head + 1 == window ? 0 : head + 1;
        --size;
    }
    while (size > 0) {
        const auto last = (head + size - 1) % window;
        if (recent[static_cast<std::size_t>(queue[static_cast<std::size_t>(last)] % window)] >
            input)
            break;
        --size;
    }
    queue[static_cast<std::size_t>((head + size) % window)] = index;
    ++size;
    return recent[static_cast<std::size_t>(queue[static_cast<std::size_t>(head)] % window)];
}

inline void MovingAverage::prepare(const int windowSamples) {
    recent.resize(static_cast<std::size_t>(windowSamples));
    reset();
}

inline void MovingAverage::reset() noexcept {
    std::fill(recent.begin(), recent.end(), 1.0);
    index = 0;
    sum = static_cast<double>(recent.size());
    lapSum = 0.0;
}

inline double MovingAverage::process(const double input) noexcept {
    sum += input - recent[index];
    lapSum += input;
    recent[index] = input;
    if (++index == recent.size()) {
        index = 0;
        sum = lapSum;
        lapSum = 0.0;
    }
    return sum / static_cast<double>(recent.size());
}

}  // namespace riffra::effects
