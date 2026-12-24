#include <gtest/gtest.h>

#include <algorithm>
#include <array>
#include <cstddef>
#include <vector>

#include "effects/InternalEffectTestSupport.h"

namespace riffra::effects {
namespace {

using test::StereoBuffer;

constexpr double kSampleRate = 48'000.0;
constexpr int kBlockSize = 480;

const auto kType = test::effectType(InternalEffectKind::gate);

/// Largest attenuation the gate applies to `input`, in negative dB.
double largestAttenuation(InternalEffectRuntime& gate, const StereoBuffer& input) {
    auto largest = 0.0;
    for (std::size_t offset = 0; offset < input.size(); offset += kBlockSize) {
        test::render(gate, test::take(input, offset, kBlockSize), kBlockSize);
        largest = std::min(largest, static_cast<double>(gate.consumeGainReduction().peakDb));
    }
    return largest;
}

/// Tone at `levelDb` that lasts `milliseconds`.
StereoBuffer tone(const double levelDb, const int milliseconds) {
    return test::sine(static_cast<std::size_t>(milliseconds) * 48, kSampleRate, 1'000.0,
                      decibelsToGain(levelDb));
}

TEST(GateProcessorTest, StaysOpenWhileTheLevelMovesInsideTheHysteresis) {
    // Arrange
    auto gate = test::makeRuntime(kType, kSampleRate, kBlockSize,
                                  test::valuesWith(kType, {{"hold_ms", 0.0}}));
    test::render(*gate, tone(-20.0, 100), kBlockSize);

    // Act
    test::render(*gate, tone(-44.0, 100), kBlockSize);
    const auto insideDb = gate->consumeGainReduction().peakDb;
    test::render(*gate, tone(-50.0, 1'000), kBlockSize);
    const auto reopened = largestAttenuation(*gate, tone(-44.0, 100));

    // Assert
    EXPECT_NEAR(insideDb, 0.0, 0.01);
    EXPECT_LT(reopened, -30.0);
}

TEST(GateProcessorTest, HoldsBeforeItCloses) {
    // Arrange
    auto gate = test::makeRuntime(
        kType, kSampleRate, kBlockSize,
        test::valuesWith(kType, {{"hold_ms", 200.0}, {"release_ms", 5.0}, {"range_db", 40.0}}));
    test::render(*gate, tone(-34.0, 100), kBlockSize);
    gate->consumeGainReduction();

    // Act
    const auto held = largestAttenuation(*gate, test::silence(200 * 48));
    const auto released = largestAttenuation(*gate, test::silence(100 * 48));

    // Assert
    EXPECT_NEAR(held, 0.0, 0.01);
    EXPECT_NEAR(released, -40.0, 0.01);
}

TEST(GateProcessorTest, OpensWithinItsAttackFromFullAttenuation) {
    // Arrange
    constexpr int kAttackSamples = 480;
    auto gate = test::makeRuntime(kType, kSampleRate, kBlockSize,
                                  test::valuesWith(kType, {{"attack_ms", 10.0}}));
    auto input = StereoBuffer(3 * kAttackSamples);
    std::fill(input.left.begin(), input.left.end(), 0.5f);

    // Act
    const auto output = test::render(*gate, input, kBlockSize);

    // Assert: one time constant opens 63% of the way.
    EXPECT_NEAR(output.left[kAttackSamples] / input.left[kAttackSamples], 0.63f, 0.02f);
}

TEST(GateProcessorTest, AttenuatesNoFurtherThanItsRange) {
    // Arrange
    auto gate = test::makeRuntime(
        kType, kSampleRate, kBlockSize,
        test::valuesWith(kType, {{"range_db", 20.0}, {"release_ms", 5.0}, {"ratio", 20.0}}));
    const auto input = tone(-60.0, 200);

    // Act
    const auto output = test::render(*gate, input, kBlockSize);

    // Assert
    EXPECT_NEAR(test::steadyGainDecibels(input.left, output.left, kSampleRate, 1'000.0, 4'800),
                -20.0, 0.01);
}

TEST(GateProcessorTest, FollowsTheExternalSidechain) {
    // Arrange
    const auto quiet = tone(-60.0, 100);
    const auto loud = tone(-10.0, 100);
    const auto gainWithKey = [](const StereoBuffer& input, const StereoBuffer& key) {
        auto gate = test::makeRuntime(kType, kSampleRate, kBlockSize);
        auto output = StereoBuffer(input.size());
        for (std::size_t offset = 0; offset < input.size(); offset += kBlockSize) {
            const std::array<const float*, 2> inputs{input.left.data() + offset,
                                                     input.right.data() + offset};
            const std::array<const float*, 2> keys{key.left.data() + offset,
                                                   key.right.data() + offset};
            const std::array<float*, 2> outputs{output.left.data() + offset,
                                                output.right.data() + offset};
            gate->process(inputs.data(), 2, keys.data(), 2, outputs.data(), 2, kBlockSize, nullptr,
                          {}, static_cast<std::int64_t>(offset), true, nullptr);
        }
        return test::steadyGainDecibels(input.left, output.left, kSampleRate, 1'000.0, 2'400);
    };

    // Act
    const auto openedByKey = gainWithKey(quiet, loud);
    const auto closedByKey = gainWithKey(loud, quiet);

    // Assert
    EXPECT_NEAR(openedByKey, 0.0, 0.01);
    EXPECT_LT(closedByKey, -70.0);
}

TEST(GateProcessorTest, AdvancesSilenceLikeRenderingIt) {
    // The skipped spans end while the gate is held, releasing, and closed.
    for (const auto milliseconds : {30, 150, 2'000}) {
        SCOPED_TRACE(milliseconds);
        // Arrange
        const auto silence = test::silence(static_cast<std::size_t>(milliseconds) * 48);
        const auto input = tone(-20.0, 100);
        auto skipped = test::makeRuntime(kType, kSampleRate, kBlockSize);
        auto rendered = test::makeRuntime(kType, kSampleRate, kBlockSize);
        test::render(*skipped, input, kBlockSize);
        test::render(*rendered, input, kBlockSize);

        // Act
        skipped->advanceSilence(static_cast<int>(silence.size()));
        test::render(*rendered, silence, kBlockSize);

        // Assert
        EXPECT_LT(test::maximumDifference(test::render(*skipped, input, kBlockSize),
                                          test::render(*rendered, input, kBlockSize)),
                  1.0e-6);
    }
}

}  // namespace
}  // namespace riffra::effects
