#pragma once

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <vector>

#include "InternalDspPrimitives.h"
#include "InternalEffectProcessor.h"

namespace riffra::effects {

/// Gain reduction of one effect over a song range, collected into hops of equal length.
///
/// The constructor allocates every hop, so the thread that processes the effect records without
/// allocating. The values are read after processing has finished.
class GainReductionTrace final {
public:
    GainReductionTrace(const std::int64_t rangeStart, const std::int64_t frames,
                       const int framesPerHop)
        : startSample(rangeStart),
          hopFrames(framesPerHop),
          hops(static_cast<std::size_t>((frames + framesPerHop - 1) / framesPerHop)) {}

    /// Hop length for about 250 values per second. Every hop holds whole control grid segments.
    [[nodiscard]] static int hopFramesFor(const double sampleRate) noexcept {
        constexpr double kValuesPerSecond = 250.0;
        const auto segments = std::lround(sampleRate / kValuesPerSecond / kControlGridSamples);
        return kControlGridSamples * static_cast<int>(std::max(1L, segments));
    }

    /// Adds one processed segment that starts at `contentSample` of the song.
    void record(const std::int64_t contentSample, const int samples,
                const InternalGainReduction reduction) noexcept {
        if (contentSample < startSample) return;
        const auto index = static_cast<std::size_t>((contentSample - startSample) / hopFrames);
        if (index >= hops.size()) return;
        auto& hop = hops[index];
        hop.peakDb = std::min(hop.peakDb, static_cast<double>(reduction.peakDb));
        hop.sumDb += static_cast<double>(reduction.averageDb) * samples;
        hop.samples += samples;
    }

    /// Deepest reduction of each hop.
    [[nodiscard]] std::vector<double> peakDb() const {
        return values([](const Hop& hop) { return hop.peakDb; });
    }

    /// Mean reduction of each hop.
    [[nodiscard]] std::vector<double> averageDb() const {
        return values([](const Hop& hop) { return hop.sumDb / hop.samples; });
    }

private:
    struct Hop final {
        double peakDb = 0.0;
        double sumDb = 0.0;
        int samples = 0;
    };

    template <typename Read>
    [[nodiscard]] std::vector<double> values(const Read read) const {
        std::vector<double> result;
        result.reserve(hops.size());
        for (const auto& hop : hops) {
            // A final hop shorter than one segment can lie inside the segment before it.
            const auto continued = result.empty() ? 0.0 : result.back();
            result.push_back(hop.samples > 0 ? read(hop) : continued);
        }
        return result;
    }

    std::int64_t startSample;
    int hopFrames;
    std::vector<Hop> hops;
};

}  // namespace riffra::effects
