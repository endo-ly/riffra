#pragma once

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <span>
#include <string_view>

#include "InternalDspPrimitives.h"
#include "InternalEffectCatalog.h"

namespace riffra::effects {

/// Largest parameter count of any catalog entry.
inline constexpr std::size_t kMaximumInternalParameters = 32;

/// Compile-time index of one catalog parameter.
///
/// A parameter missing from the generated catalog fails to compile, so a
/// regenerated catalog can never silently reorder a processor's mapping.
template <std::size_t Size>
consteval std::size_t catalogIndex(const std::array<InternalParameterSpec, Size>& parameters,
                                   const std::string_view id) {
    for (std::size_t index = 0; index < Size; ++index)
        if (parameters[index].id == id) return index;
    throw "internal effect catalog parameter is missing";
}

/// Label index that one projection value of a discrete parameter selects.
///
/// The parameter must declare its choices; the projection value is rounded and
/// clamped into them.
[[nodiscard]] inline std::size_t choiceIndex(const InternalParameterSpec& parameter,
                                             const double value) noexcept {
    const auto last = static_cast<long>(parameter.choiceCount) - 1;
    return static_cast<std::size_t>(std::clamp<long>(std::lround(value), 0, last));
}

/// Physical value of one choice of a discrete parameter.
[[nodiscard]] inline double choiceValue(const InternalParameterSpec& parameter,
                                        const std::size_t index) noexcept {
    return parameter.choiceValues[index];
}

/// Physical value of the choice that one projection value selects.
[[nodiscard]] inline double selectedChoiceValue(const InternalParameterSpec& parameter,
                                                const double value) noexcept {
    return choiceValue(parameter, choiceIndex(parameter, value));
}

/// One audio block handed to a native effect.
///
/// The runtime hands over `input`, `delayedDry`, and a connected `sidechain` as
/// two channels and fills a source it does not have with silence, so a
/// processor reads them without a channel count or a channel pointer test.
struct InternalEffectBlock final {
    const float* const* input = nullptr;
    /// Input delayed by the latency of this effect, identical to `input` when it
    /// has none. The dry side of a mix reads from here.
    const float* const* delayedDry = nullptr;
    /// Auxiliary input carrying the sidechain source; null when unconnected.
    const float* const* sidechain = nullptr;
    int sidechainChannelCount = 0;
    float* const* output = nullptr;
    int outputChannelCount = 0;
    int numSamples = 0;
    /// Offset of the first sample inside the absolute automation control grid.
    int controlPhase = 0;
    /// Musical position of the first sample of the block on a control-grid head.
    EffectTransport transport;

    /// Sample of one input channel.
    [[nodiscard]] double inputSample(const int channel, const int index) const noexcept {
        return input[channel][index];
    }

    /// Sample of one channel of the latency-compensated dry signal.
    [[nodiscard]] double drySample(const int channel, const int index) const noexcept {
        return delayedDry[channel][index];
    }
};

/// Peak and average gain reduction of one block, in negative dB.
struct InternalGainReduction final {
    float peakDb = 0.0f;
    float averageDb = 0.0f;
};

/// Collects the gain reduction of the samples between two meter publications.
class GainReductionMeter final {
public:
    void record(const double reductionDb) noexcept {
        peakDb = std::min(peakDb, reductionDb);
        sumDb += reductionDb;
        ++samples;
    }

    /// Returns the collected reduction and starts the next measurement.
    [[nodiscard]] InternalGainReduction consume() noexcept {
        InternalGainReduction reduction;
        if (samples > 0) {
            reduction.peakDb = static_cast<float>(peakDb);
            reduction.averageDb = static_cast<float>(sumDb / samples);
        }
        reset();
        return reduction;
    }

    void reset() noexcept { *this = {}; }

private:
    double peakDb = 0.0;
    double sumDb = 0.0;
    int samples = 0;
};

/// Prepared digital signal processor of one native effect.
///
/// The owner creates, configures, and destroys a processor on its worker
/// thread; `process` runs on the audio thread. Every buffer and every filter
/// state is allocated by `prepare`.
class InternalEffectProcessor {
public:
    virtual ~InternalEffectProcessor() = default;

    /// Allocates and primes the processor. Worker thread, before publication.
    virtual void prepare(double sampleRate, int maximumBlockSize) = 0;

    /// Sets the physical parameter targets in catalog index order.
    ///
    /// `linear` automation lanes are evaluated directly, so their parameters
    /// reach the next block without smoothing; the remaining ones follow their
    /// smoother. The immediate mask carries one bit per catalog parameter index.
    virtual void setParameterValues(std::span<const double> values,
                                    std::uint32_t immediateMask) noexcept = 0;

    /// Processes one block on the audio thread.
    virtual void process(const InternalEffectBlock& block) noexcept = 0;

    /// Advances the analysed state of silence without producing output.
    virtual void advanceSilence(int numSamples) noexcept = 0;

    /// Clears every filter state and snaps every smoother to its target.
    virtual void reset() noexcept = 0;

    [[nodiscard]] virtual int latencySamples() const noexcept = 0;
    [[nodiscard]] virtual int tailSamples() const noexcept = 0;

    /// Whether analysed state still produces signal, so a suspended channel
    /// keeps processing its tail.
    [[nodiscard]] virtual bool hasPendingActivity() const noexcept { return false; }

    /// Gain reduction of the last block, consumed by the meter publication.
    [[nodiscard]] virtual InternalGainReduction consumeGainReduction() noexcept { return {}; }
};

/// Applies one projected value to a parameter smoother.
///
/// A parameter the mask marks immediate snaps onto its value, so the control
/// grid that carries it never smooths the change.
inline void applyParameter(ParameterSmoother& smoother, const std::span<const double> values,
                           const std::size_t index, const std::uint32_t immediateMask) noexcept {
    if (isImmediate(immediateMask, index))
        smoother.snapTo(values[index]);
    else
        smoother.setTarget(values[index]);
}

/// Applies the catalog defaults of one effect as an immediate projection.
template <std::size_t Size>
void setCatalogDefaults(InternalEffectProcessor& processor,
                        const std::array<InternalParameterSpec, Size>& parameters) {
    auto defaults = std::array<double, kMaximumInternalParameters>{};
    for (std::size_t index = 0; index < Size; ++index)
        defaults[index] = parameters[index].defaultValue;
    processor.setParameterValues(std::span<const double>(defaults.data(), Size), ~0U);
}

}  // namespace riffra::effects
