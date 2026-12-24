#include <gtest/gtest.h>

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <utility>
#include <vector>

#include "effects/InternalEffectTestSupport.h"

namespace riffra::effects {
namespace {

using test::StereoBuffer;

constexpr double kSampleRate = 48'000.0;
constexpr int kMaximumBlockSize = 512;
constexpr std::size_t kImpulseLength = 96'000;
constexpr std::size_t kSteadyBegin = 24'000;

const InternalEffectTypeSpec kType = [] {
    InternalEffectTypeSpec type;
    type.kind = InternalEffectKindSpec::reverb;
    type.mode = InternalEffectModeSpec::ambient;
    return type;
}();

/// First index whose magnitude exceeds one percent of the whole-buffer peak.
std::size_t firstArrival(const std::vector<float>& samples) {
    auto peak = 0.0f;
    for (const auto value : samples) peak = std::max(peak, std::abs(value));
    const auto threshold = peak * 0.01f;
    for (std::size_t index = 0; index < samples.size(); ++index)
        if (std::abs(samples[index]) > threshold) return index;
    return samples.size();
}

/// Summed magnitude of one channel inside `[begin, end)`.
double windowEnergy(const std::vector<float>& samples, const std::size_t begin,
                    const std::size_t end) {
    auto energy = 0.0;
    for (auto index = begin; index < std::min(end, samples.size()); ++index)
        energy += std::abs(static_cast<double>(samples[index]));
    return energy;
}

/// Time a decaying response needs to fall by 60 dB, from the slope of its
/// backward-integrated energy between -5 dB and -25 dB.
double reverberationSeconds(const std::vector<float>& samples) {
    std::vector<double> remaining(samples.size() + 1, 0.0);
    for (auto index = samples.size(); index-- > 0;)
        remaining[index] =
            remaining[index + 1] + static_cast<double>(samples[index]) * samples[index];
    const auto fallsBelow = [&remaining](const double decibels) {
        const auto threshold = remaining.front() * std::pow(10.0, decibels / 10.0);
        const auto position = std::find_if(remaining.begin(), remaining.end(),
                                           [&](const double energy) { return energy < threshold; });
        return static_cast<double>(position - remaining.begin());
    };
    return 3.0 * (fallsBelow(-25.0) - fallsBelow(-5.0)) / kSampleRate;
}

/// Render of one impulse response with the wet band opened up. The impulse
/// sits behind a short silence so every smoother has settled on its value
/// before it arrives.
StereoBuffer impulseResponse(const std::vector<double>& values) {
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);
    auto input = test::silence(kImpulseLength);
    input.left[4096] = input.right[4096] = 1.0f;
    return test::render(*effect, input, 256);
}

TEST(AmbientReverbProcessorTest, DelaysTheFirstReflectionByThePreDelay) {
    const auto plainValues = test::valuesWith(
        kType, {{"pre_delay_ms", 0.0}, {"mix", 100.0}, {"hp_hz", 20.0}, {"lp_hz", 20'000.0}});
    auto delayedValues = plainValues;
    delayedValues[test::parameterIndex(kType, "pre_delay_ms")] = 50.0;

    const auto plain = impulseResponse(plainValues);
    const auto shifted = impulseResponse(delayedValues);

    // The tank path is unchanged, so the first reflection moves by the full
    // 50 ms of pre-delay.
    const auto move = static_cast<double>(firstArrival(shifted.left)) -
                      static_cast<double>(firstArrival(plain.left));
    EXPECT_NEAR(move, 0.050 * kSampleRate, 64.0);
}

TEST(AmbientReverbProcessorTest, FiltersTheWetSignalAtBothBandEdges) {
    const auto wetGain = [](const double hz, const char* id, const double value) {
        auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                        test::valuesWith(kType, {{"mix", 100.0}, {id, value}}));
        const auto input = test::sine(kImpulseLength, kSampleRate, hz, 0.5);
        const auto output = test::render(*effect, input, 256);
        return test::steadyGainDecibels(input.left, output.left, kSampleRate, hz, kSteadyBegin);
    };

    // A 100 Hz tone passes the open low edge and is removed by a 2 kHz edge;
    // a 10 kHz tone does the reverse at the high edge.
    EXPECT_LT(wetGain(100.0, "hp_hz", 2'000.0), wetGain(100.0, "hp_hz", 20.0) - 10.0);
    EXPECT_LT(wetGain(10'000.0, "lp_hz", 500.0), wetGain(10'000.0, "lp_hz", 20'000.0) - 10.0);
}

TEST(AmbientReverbProcessorTest, LengthensTheTailWithSize) {
    const auto small = impulseResponse(test::valuesWith(kType, {{"size", 20.0}}));
    const auto large = impulseResponse(test::valuesWith(kType, {{"size", 100.0}}));

    // The larger tank circulates more slowly, so it still rings near the end
    // of the render where the small one has faded.
    const auto begin = static_cast<std::size_t>(1.4 * kSampleRate);
    const auto end = static_cast<std::size_t>(1.95 * kSampleRate);
    EXPECT_GT(windowEnergy(large.left, begin, end), 2.0 * windowEnergy(small.left, begin, end));
}

TEST(AmbientReverbProcessorTest, HoldsTheTailAndIgnoresNewInputWhileFrozen) {
    // Arrange: charge the tank, then freeze it.
    constexpr std::size_t kSecond = 48'000;
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                    test::valuesWith(kType, {{"mix", 100.0}}));
    static_cast<void>(test::render(*effect, test::whiteNoise(kSecond, 0.5, 7U), 256));
    effect->applyPreviewValues(test::valuesWith(kType, {{"mix", 100.0}, {"freeze", 1.0}}));

    // Act
    const auto frozen = test::render(*effect, test::whiteNoise(7 * kSecond, 0.5, 11U), 256);

    // Assert
    const auto early = test::rootMeanSquare(frozen.left, kSecond, 2 * kSecond);
    const auto late = test::rootMeanSquare(frozen.left, 6 * kSecond, 7 * kSecond);
    EXPECT_GT(test::decibels(early), -60.0);
    EXPECT_NEAR(test::decibels(late), test::decibels(early), 1.0);
}

TEST(AmbientReverbProcessorTest, TakesNewInputAtFullDecay) {
    // Arrange
    const auto input = test::whiteNoise(kImpulseLength, 0.5, 7U);
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                    test::valuesWith(kType, {{"decay", 100.0}, {"mix", 100.0}}));

    // Act
    const auto output = test::render(*effect, input, 256);

    // Assert
    EXPECT_GT(test::decibels(test::rootMeanSquare(output.left, kSteadyBegin, kImpulseLength)),
              -60.0);
}

TEST(AmbientReverbProcessorTest, KeepsTheReverberationTimeWhenLofiChanges) {
    // Arrange: a small tank keeps the measured decay inside the render.
    const auto decayTime = [](const double lofi) {
        return reverberationSeconds(
            impulseResponse(
                test::valuesWith(kType,
                                 {{"decay", 0.0}, {"size", 20.0}, {"lofi", lofi}, {"mix", 100.0}}))
                .left);
    };

    // Act
    const auto full = decayTime(0.0);
    const auto reduced = decayTime(50.0);

    // Assert
    EXPECT_NEAR(reduced / full, 1.0, 0.1) << full << " s, " << reduced << " s";
}

TEST(AmbientReverbProcessorTest, RepeatsExactlyAfterResetWhileDetuned) {
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                    test::valuesWith(kType, {{"detune", 80.0}, {"lofi", 30.0}}));
    const auto input = test::sine(kImpulseLength, kSampleRate, 1000.0, 0.5);

    const auto first = test::render(*effect, input, 256);
    effect->reset();
    const auto second = test::render(*effect, input, 256);

    // The vibrato drift restarts from its seeded state, so the two renders
    // agree sample for sample.
    EXPECT_EQ(test::maximumDifference(first, second), 0.0);
}

TEST(AmbientReverbProcessorTest, ReportsPendingActivityInsideTheTankAtFullLofi) {
    auto effect = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize,
                                    test::valuesWith(kType, {{"lofi", 100.0}, {"mix", 100.0}}));

    static_cast<void>(test::render(*effect, test::unitImpulse(256), 256));
    EXPECT_TRUE(effect->hasPendingActivity());

    // A second of silence has not flushed the undersampled tank yet.
    static_cast<void>(
        test::render(*effect, test::silence(static_cast<std::size_t>(kSampleRate)), 256));
    EXPECT_TRUE(effect->hasPendingActivity());
}

TEST(AmbientReverbProcessorTest, MatchesAnOfflineRenderAfterAdvanceSilence) {
    const auto values = test::valuesWith(kType, {{"detune", 60.0}, {"lofi", 40.0}});
    auto skipped = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);
    auto rendered = test::makeRuntime(kType, kSampleRate, kMaximumBlockSize, values);
    const auto probe = test::sine(4096, kSampleRate, 1000.0, 0.5);

    skipped->advanceSilence(8192);
    const auto afterSkip = test::render(*skipped, probe, 256);
    static_cast<void>(test::render(*rendered, test::silence(8192), 256));
    const auto afterSilence = test::render(*rendered, probe, 256);

    EXPECT_LT(test::maximumDifference(afterSkip, afterSilence), 1.0e-5);
}

}  // namespace
}  // namespace riffra::effects
