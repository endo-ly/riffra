#pragma once

#include <array>
#include <cstddef>

namespace riffra::effects {

/// Stereo-linked peak of the samples and the interpolated values between them.
class TruePeakDetector final {
public:
    /// Distance of the measured sample behind the newest one.
    static constexpr int kDelay = 16;

    void prepare(double sampleRate) noexcept;
    void reset() noexcept;
    /// Takes the newest frame and returns the largest magnitude at the sample
    /// `kDelay` frames before it and on both sides up to its neighbours.
    [[nodiscard]] double process(double left, double right) noexcept;

private:
    /// Interpolation filter length per position between two samples.
    static constexpr int kTaps = 2 * kDelay;
    /// Maximum count of inter-sample phases (8x oversampling minus the integer sample).
    static constexpr std::size_t kMaxPhases = 7;

    /// Magnitude between the frames `kDelay` and `kDelay - 1` before the newest.
    [[nodiscard]] double interpolatedPeak() const noexcept;

    /// Transposed interpolation table indexed by `[tap][phase]`.
    std::array<std::array<double, kMaxPhases>, kTaps> interpolation{};
    std::size_t phaseCount = 0;
    /// Recent samples of each channel, written twice so that the newest
    /// `kTaps` always lie in one run.
    std::array<std::array<double, 2 * kTaps>, 2> recent{};
    int newest = 0;
    double previousInterpolatedPeak = 0.0;
};

}  // namespace riffra::effects
