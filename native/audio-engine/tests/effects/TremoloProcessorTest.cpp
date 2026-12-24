#include <gtest/gtest.h>

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <initializer_list>
#include <utility>

#include "effects/InternalEffectTestSupport.h"

namespace riffra::effects {
namespace {

using test::StereoBuffer;

constexpr double kSampleRate = 48'000.0;
constexpr int kMaximumBlockSize = 512;

const auto kType = test::effectType(InternalEffectKind::tremolo);

/// Gain one setting applies to every sample of a played timeline.
StereoBuffer renderedGain(const std::size_t size,
                          const std::initializer_list<std::pair<const char*, double>> settings,
                          const std::int64_t startSample = 0) {
    const TimelineTimebase timebase;
    const auto transport = test::timelineTransport(timebase, kSampleRate, 0, true);
    auto effect =
        test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, test::valuesWith(kType, settings));
    StereoBuffer unity(size);
    std::fill(unity.left.begin(), unity.left.end(), 1.0f);
    std::fill(unity.right.begin(), unity.right.end(), 1.0f);
    return test::render(*effect, unity, 512, {}, startSample, &transport);
}

TEST(TremoloProcessorTest, StartsEveryCycleAtItsLoudestPoint) {
    // A 4 Hz cycle lasts 12,000 samples.
    const auto gain = renderedGain(24'000, {{"rate_hz", 4.0}, {"depth", 80.0}});

    EXPECT_NEAR(gain.left[0], 1.0f, 1.0e-6f);
    EXPECT_NEAR(gain.left[3'000], 0.6f, 1.0e-4f);
    EXPECT_NEAR(gain.left[6'000], 0.2f, 1.0e-4f);
    EXPECT_NEAR(gain.left[12'000], 1.0f, 1.0e-4f);
}

TEST(TremoloProcessorTest, TradesTheLevelBetweenTheChannelsAtOppositePhases) {
    const auto gain =
        renderedGain(12'000, {{"rate_hz", 4.0}, {"depth", 100.0}, {"stereo_phase_deg", 180.0}});

    for (std::size_t index = 0; index < gain.size(); ++index)
        ASSERT_NEAR(gain.left[index] + gain.right[index], 1.0f, 1.0e-6f) << index;
    EXPECT_NEAR(gain.left[0], 1.0f, 1.0e-6f);
}

TEST(TremoloProcessorTest, FollowsTheBeatsOfTheTransport) {
    // At 120 BPM a beat lasts 24,000 samples; the render starts on the half beat.
    const auto quarter = test::choiceForValue(kType, "note_division", 1.0);

    const auto gain =
        renderedGain(36'000, {{"sync", 1.0}, {"note_division", quarter}, {"depth", 100.0}}, 12'000);

    EXPECT_NEAR(gain.left[0], 0.0f, 1.0e-6f);
    EXPECT_NEAR(gain.left[12'000], 1.0f, 1.0e-6f);
    EXPECT_NEAR(gain.left[24'000], 0.0f, 1.0e-6f);
}

TEST(TremoloProcessorTest, RampsTheGainAfterASeek) {
    // Arrange: the first block ends on the beat, the next one starts on the
    // half beat of a later bar.
    const TimelineTimebase timebase;
    const auto transport = test::timelineTransport(timebase, kSampleRate, 0, true);
    auto effect = test::makeRuntime(
        kType, kSampleRate, kMaximumBlockSize,
        test::valuesWith(kType,
                         {{"sync", 1.0},
                          {"note_division", test::choiceForValue(kType, "note_division", 1.0)},
                          {"depth", 100.0}}));
    StereoBuffer unity(24'000);
    std::fill(unity.left.begin(), unity.left.end(), 1.0f);
    test::render(*effect, unity, 512, {}, 0, &transport);

    // Act
    const auto after = test::render(*effect, unity, 512, {}, 24'000 * 8 + 12'000, &transport);

    // Assert: the gain falls to zero across 240 samples instead of jumping.
    EXPECT_NEAR(after.left[0], 1.0f, 0.01f);
    EXPECT_NEAR(after.left[120], 0.5f, 0.01f);
    EXPECT_NEAR(after.left[240], 0.0f, 0.01f);
}

}  // namespace
}  // namespace riffra::effects
