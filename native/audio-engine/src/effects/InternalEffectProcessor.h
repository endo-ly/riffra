#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <span>
#include <string_view>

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

/// One audio block handed to a native effect.
struct InternalEffectBlock final {
    const float* const* input = nullptr;
    int inputChannelCount = 0;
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
    double bpm = 120.0;
    double ppqPosition = 0.0;
    std::int64_t samplePosition = 0;
    bool transportPlaying = false;
    /// Whether a transport carried the musical position; false when the effect
    /// runs without a timeline.
    bool hasTransport = false;
};

/// Peak and average gain reduction of one block, in negative dB.
struct InternalGainReduction final {
    float peakDb = 0.0f;
    float averageDb = 0.0f;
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

}  // namespace riffra::effects
