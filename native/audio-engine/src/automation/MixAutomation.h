#pragma once

#include <JuceHeader.h>

#include <algorithm>
#include <cmath>
#include <limits>
#include <optional>

#include "AutomationRuntime.h"

namespace riffra {

/// Per-sample linear gains of one prepared automation segment.
///
/// A lane that interpolates linearly in dB produces a geometric gain sequence, so a segment needs
/// one exponential for its start value and one for the per-sample ratio.
class MixGainRamp final {
public:
    /// Starts a segment at `sample`; `cursor` must read the lane this ramp drives.
    void restart(AutomationRuntime::Cursor& cursor, const bool amplitude, const std::int64_t sample,
                 const std::int64_t blockEnd) noexcept {
        const auto segment = cursor.segmentAt(sample, blockEnd, 0.0f);
        remaining = std::max<std::int64_t>(1, segment.endSample - sample);
        const auto count = static_cast<double>(remaining);
        linear = amplitude;
        if (amplitude) {
            gain = static_cast<double>(segment.startValue);
            step = (static_cast<double>(segment.endValue) - gain) / count;
            return;
        }
        gain = std::pow(10.0, static_cast<double>(segment.startValue) / 20.0);
        ratio = std::pow(
            10.0, static_cast<double>(segment.endValue - segment.startValue) / (20.0 * count));
    }

    /// Gain of the current sample; the ramp advances by one sample.
    [[nodiscard]] float next() noexcept {
        const auto value =
            linear ? std::max(0.0f, static_cast<float>(gain)) : static_cast<float>(gain);
        if (linear)
            gain += step;
        else
            gain *= ratio;
        --remaining;
        return value;
    }

    [[nodiscard]] bool expired() const noexcept { return remaining <= 0; }

private:
    std::int64_t remaining = 0;
    double gain = 1.0;
    double ratio = 1.0;
    double step = 0.0;
    bool linear = false;
};

/// Sample-accurate dB and pan ramps with constant work between point boundaries.
class MixAutomationCursor final {
public:
    struct Gains {
        float left;
        float right;
    };

    MixAutomationCursor(const AutomationRuntime& gainLane, const AutomationRuntime& panLane,
                        const std::int64_t start, const int count, const float gainDb,
                        const float pan, const bool unityCenterStereo, const bool active,
                        const std::optional<float> gainPreview = std::nullopt,
                        const std::optional<float> panPreview = std::nullopt,
                        const bool linearBalance = false) noexcept
        : gainCursor(gainLane.cursorAt(start)),
          panCursor(panLane.cursorAt(start)),
          sample(start),
          end(start + count),
          staticGain(std::max(-1000.0f, gainPreview.value_or(gainDb))),
          staticLinearGain(std::pow(10.0f, staticGain / 20.0f)),
          staticPan(panPreview.value_or(pan)),
          direct(linearBalance || gainLane.isAmplitude()),
          linearBalance(linearBalance),
          scale(unityCenterStereo ? std::sqrt(2.0f) : 1.0f),
          gainAutomated(active && !gainPreview.has_value() && !gainLane.empty()),
          panAutomated(active && !panPreview.has_value() && !panLane.empty()) {}

    [[nodiscard]] Gains next() noexcept {
        if (direct) {
            const auto value =
                gainAutomated ? gainCursor.linearGainAt(sample, staticGain) : staticLinearGain;
            const auto pan = panAutomated ? panCursor.valueAt(sample, staticPan) : staticPan;
            ++sample;
            if (linearBalance)
                return {value * (pan > 0.0f ? 1.0f - pan : 1.0f),
                        value * (pan <= 0.0f ? 1.0f + pan : 1.0f)};
            if (pan != directPan) {
                const auto angle = (pan + 1.0f) * juce::MathConstants<float>::pi * 0.25f;
                cosine = std::cos(angle);
                sine = std::sin(angle);
                directPan = pan;
            }
            return {value * std::min(1.0f, cosine * scale), value * std::min(1.0f, sine * scale)};
        }
        if (sample >= segmentEnd) prepareSegment();
        const Gains result{gain * std::min(1.0f, cosine * scale),
                           gain * std::min(1.0f, sine * scale)};
        gain *= gainRatio;
        const auto nextCosine = cosine * deltaCosine - sine * deltaSine;
        sine = sine * deltaCosine + cosine * deltaSine;
        cosine = nextCosine;
        ++sample;
        return result;
    }

private:
    void prepareSegment() noexcept {
        auto volume = gainAutomated ? gainCursor.segmentAt(sample, end, staticGain)
                                    : AutomationRuntime::Segment{end, staticGain, staticGain};
        auto pan = panAutomated ? panCursor.segmentAt(sample, end, staticPan)
                                : AutomationRuntime::Segment{end, staticPan, staticPan};
        segmentEnd = std::min(volume.endSample, pan.endSample);
        if (gainAutomated) volume = gainCursor.segmentAt(sample, segmentEnd, staticGain);
        if (panAutomated) pan = panCursor.segmentAt(sample, segmentEnd, staticPan);
        const auto count = static_cast<float>(std::max<std::int64_t>(1, segmentEnd - sample));
        gain = std::pow(10.0f, volume.startValue / 20.0f);
        gainRatio = std::pow(10.0f, (volume.endValue - volume.startValue) / (20.0f * count));
        const auto angle = (pan.startValue + 1.0f) * juce::MathConstants<float>::pi * 0.25f;
        const auto delta =
            (pan.endValue - pan.startValue) * juce::MathConstants<float>::pi * 0.25f / count;
        cosine = std::cos(angle);
        sine = std::sin(angle);
        deltaCosine = std::cos(delta);
        deltaSine = std::sin(delta);
    }

    AutomationRuntime::Cursor gainCursor;
    AutomationRuntime::Cursor panCursor;
    std::int64_t sample;
    std::int64_t end;
    std::int64_t segmentEnd = std::numeric_limits<std::int64_t>::min();
    float staticGain, staticLinearGain, staticPan;
    bool direct, linearBalance;
    float scale;
    bool gainAutomated, panAutomated;
    float gain = 1.0f, gainRatio = 1.0f;
    /// Pan `cosine` and `sine` belong to when the lanes are read sample by sample.
    float directPan = std::numeric_limits<float>::quiet_NaN();
    float cosine = 1.0f, sine = 0.0f, deltaCosine = 1.0f, deltaSine = 0.0f;
};

}  // namespace riffra
