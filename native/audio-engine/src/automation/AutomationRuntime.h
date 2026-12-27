#pragma once

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdint>
#include <limits>
#include <optional>
#include <utility>
#include <vector>

namespace riffra {

/// Transient UI value layered over a prepared automation lane while a gesture is active.
class AutomationPreviewValue final {
public:
    void set(const std::uint64_t token, const float next) noexcept {
        previewToken.store(token, std::memory_order_relaxed);
        value.store(next, std::memory_order_relaxed);
        active.store(true, std::memory_order_release);
    }

    void clear(const std::uint64_t token) noexcept {
        if (previewToken.load(std::memory_order_acquire) == token)
            active.store(false, std::memory_order_release);
    }

    [[nodiscard]] std::optional<float> current() const noexcept {
        if (!active.load(std::memory_order_acquire)) return std::nullopt;
        return value.load(std::memory_order_relaxed);
    }

    /// Copies the transient state into `target`, used when a prepared queue
    /// grows to cover more parameters.
    void copyStateTo(AutomationPreviewValue& target) const noexcept {
        target.previewToken.store(previewToken.load(std::memory_order_relaxed),
                                  std::memory_order_relaxed);
        target.value.store(value.load(std::memory_order_relaxed), std::memory_order_relaxed);
        target.active.store(active.load(std::memory_order_acquire), std::memory_order_release);
    }

private:
    std::atomic<std::uint64_t> previewToken{0};
    std::atomic<float> value{0.0f};
    std::atomic<bool> active{false};
};

/// Prepared automation lane evaluated by a forward-only realtime cursor.
class AutomationRuntime final {
public:
    struct Point final {
        std::int64_t sample = 0;
        float value = 0.0f;
    };

    struct Segment final {
        std::int64_t endSample = 0;
        float startValue = 0.0f;
        float endValue = 0.0f;
    };

    class Cursor final {
    public:
        Cursor(const AutomationRuntime& lane, const std::int64_t sample) noexcept
            : points(lane.points),
              step(lane.step),
              amplitude(lane.amplitude),
              index(lane.indexFor(sample)),
              lastSample(sample - 1) {}

        [[nodiscard]] float valueAt(const std::int64_t sample, const float fallback) noexcept {
            return decoded(rawValueAt(sample, fallback));
        }

        [[nodiscard]] float linearGainAt(const std::int64_t sample,
                                         const float fallbackDb) noexcept {
            const auto value = rawValueAt(sample, amplitude ? 0.0f : fallbackDb);
            return amplitude ? value : std::pow(10.0f, value / 20.0f);
        }

        [[nodiscard]] Segment segmentAt(const std::int64_t sample, const std::int64_t blockEnd,
                                        const float fallback) noexcept {
            if (sample < lastSample) index = lowerBound(sample);
            while (index < points.size() && points[index].sample <= sample) ++index;
            lastSample = sample;
            const auto end = std::max(sample + 1, blockEnd);
            if (points.empty()) return {end, fallback, fallback};
            if (index == 0)
                return {std::min(end, points.front().sample), points.front().value,
                        points.front().value};
            if (index >= points.size()) return {end, points.back().value, points.back().value};

            const auto& left = points[index - 1];
            const auto& right = points[index];
            if (step) return {std::min(end, right.sample), left.value, left.value};
            const auto distance = right.sample - left.sample;
            if (distance <= 0) return {std::min(end, sample + 1), right.value, right.value};
            const auto segmentEnd = std::min(end, right.sample);
            const auto startAmount =
                static_cast<float>(sample - left.sample) / static_cast<float>(distance);
            const auto endAmount =
                static_cast<float>(segmentEnd - left.sample) / static_cast<float>(distance);
            return {segmentEnd, left.value + (right.value - left.value) * startAmount,
                    left.value + (right.value - left.value) * endAmount};
        }

    private:
        [[nodiscard]] float rawValueAt(const std::int64_t sample, const float fallback) noexcept {
            if (sample < lastSample) {
                index = lowerBound(sample);
            }
            while (index < points.size() && points[index].sample <= sample) ++index;
            lastSample = sample;
            if (points.empty()) return fallback;
            if (index == 0) return points.front().value;
            if (index >= points.size()) return points.back().value;
            const auto& left = points[index - 1];
            const auto& right = points[index];
            if (step) return left.value;
            const auto distance = right.sample - left.sample;
            if (distance <= 0) return right.value;
            const auto amount =
                static_cast<float>(sample - left.sample) / static_cast<float>(distance);
            const auto value = left.value + (right.value - left.value) * amount;
            return value;
        }

        float decoded(const float value) const noexcept {
            return amplitude ? (value > 0.0f ? 20.0f * std::log10(value) : -1000.0f) : value;
        }
        [[nodiscard]] std::size_t lowerBound(const std::int64_t sample) const noexcept {
            const auto found = std::lower_bound(
                points.begin(), points.end(), sample,
                [](const Point& point, const std::int64_t value) { return point.sample < value; });
            return static_cast<std::size_t>(found - points.begin());
        }

        const std::vector<Point>& points;
        bool step = false;
        bool amplitude = false;
        std::size_t index = 0;
        std::int64_t lastSample = -1;
    };

    void setPoints(std::vector<Point> next, const bool stepped = false,
                   const bool linearAmplitude = false) noexcept {
        amplitude = linearAmplitude;
        step = stepped;
        points = std::move(next);
    }

    [[nodiscard]] bool isAmplitude() const noexcept { return amplitude; }

    /// Whether the lane holds each point instead of interpolating towards the next.
    [[nodiscard]] bool stepped() const noexcept { return step; }

    [[nodiscard]] bool empty() const noexcept { return points.empty(); }

    /// Returns whether the lane value is not constant across `[startSample - 1, endSample)`.
    [[nodiscard]] bool changesInRange(const std::int64_t startSample,
                                      const std::int64_t endSample) const noexcept {
        if (points.size() <= 1 || endSample <= startSample) return false;
        const auto prev =
            startSample > std::numeric_limits<std::int64_t>::min() ? startSample - 1 : startSample;
        const auto last = endSample - 1;
        if (points.front().sample > last) return false;
        const auto idxPrev = indexFor(prev);
        if (idxPrev >= points.size()) return false;
        if (!step && idxPrev > 0 && points[idxPrev - 1].value != points[idxPrev].value) return true;
        const auto baseValue = idxPrev == 0 ? points.front().value : points[idxPrev - 1].value;
        auto idx = idxPrev;
        while (idx < points.size() && points[idx].sample <= last) {
            const auto firstAtSample = idx;
            while (idx + 1 < points.size() && points[idx + 1].sample == points[idx].sample) ++idx;
            if (!step && firstAtSample > 0 && points[firstAtSample].sample > startSample &&
                points[firstAtSample].value != baseValue)
                return true;
            if (points[idx].value != baseValue) return true;
            ++idx;
        }
        if (!step && idx > 0 && idx < points.size() && points[idx - 1].sample < last &&
            points[idx - 1].value != points[idx].value)
            return true;
        return false;
    }

    [[nodiscard]] Cursor cursorAt(const std::int64_t sample) const noexcept {
        return Cursor(*this, sample);
    }

private:
    [[nodiscard]] std::size_t indexFor(const std::int64_t sample) const noexcept {
        const auto found = std::upper_bound(
            points.begin(), points.end(), sample,
            [](const std::int64_t value, const Point& point) { return value < point.sample; });
        return static_cast<std::size_t>(found - points.begin());
    }

    bool step = false;
    bool amplitude = false;
    std::vector<Point> points;
};

}  // namespace riffra
